//! skydesk-core: SSH session, interactive shell and VNC-over-SSH bridge.
//!
//! No GUI code lives here so it can be compiled and tested anywhere.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use futures_util::{SinkExt, StreamExt};
use russh::{
    ChannelMsg, Disconnect,
    client::{self, Handle},
    keys::{self, HashAlg, PrivateKeyWithHashAlg},
};
use tokio::{net::TcpListener, sync::mpsc};
use tokio_tungstenite::tungstenite::{
    Message,
    handshake::server::{ErrorResponse, Request, Response},
    http::{HeaderValue, StatusCode},
};

pub struct ConnectOpts {
    pub host: String,
    pub port: u16,
    pub user: String,
    /// OpenSSH / PEM private key text.
    pub key_pem: String,
    pub passphrase: Option<String>,
    /// File used for trust-on-first-use host key pinning.
    pub known_hosts: PathBuf,
    /// Optional OpenSSH user certificate (for providers that issue short-lived certs).
    pub cert: Option<String>,
    /// Optional host CA public key (OpenSSH format). When set, the server must present a
    /// host certificate signed by this CA instead of using trust-on-first-use.
    pub host_ca: Option<String>,
}

/// Host key check: trust on first use, then pin. A changed key is rejected.
struct Handler {
    id: String,
    host: String,
    known_hosts: PathBuf,
    host_ca: Option<russh::keys::PublicKey>,
    /// Transport is already authenticated (e.g. GitHub's Codespaces tunnel): skip host key pinning.
    accept_any: bool,
}

impl client::Handler for Handler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        if self.accept_any {
            return Ok(true);
        }
        if let Some(ca) = &self.host_ca {
            let Some(cert) = key.certificate() else { return Ok(false) };
            let ca_fp = ca.fingerprint(HashAlg::Sha256);
            return Ok(cert.validate([&ca_fp]).is_ok()
                && cert.valid_principals().iter().any(|p| p == &self.host));
        }
        let fp = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        let existing = fs::read_to_string(&self.known_hosts).unwrap_or_default();
        for line in existing.lines() {
            if let Some((id, saved)) = line.split_once(' ') {
                if id == self.id {
                    return Ok(saved.trim() == fp);
                }
            }
        }
        if let Some(parent) = self.known_hosts.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut all = existing;
        if !all.is_empty() && !all.ends_with('\n') {
            all.push('\n');
        }
        all.push_str(&format!("{} {}\n", self.id, fp));
        let _ = fs::write(&self.known_hosts, all);
        Ok(true)
    }
}

pub struct Session {
    handle: Handle<Handler>,
    /// Helper process (e.g. `gh codespace ssh --stdio`) whose pipes carry the SSH traffic.
    _child: Option<tokio::process::Child>,
}

pub enum ShellInput {
    Data(Vec<u8>),
    Resize { cols: u32, rows: u32 },
    Close,
}

/// A running local WebSocket endpoint that tunnels to the remote VNC port.
pub struct VncBridge {
    pub port: u16,
    pub token: String,
}

impl Session {
    pub async fn connect(opts: ConnectOpts) -> Result<Arc<Self>> {
        Self::connect_inner(opts, None).await
    }

    /// Connect over the stdin/stdout of a helper command instead of TCP, e.g.
    /// `gh codespace ssh -c NAME --stdio`. Host key checking is skipped because the helper
    /// reaches the server through an already-authenticated channel.
    pub async fn connect_via_command(
        program: &str,
        args: Vec<String>,
        opts: ConnectOpts,
    ) -> Result<Arc<Self>> {
        Self::connect_inner(opts, Some((program.to_owned(), args))).await
    }

    async fn connect_inner(
        opts: ConnectOpts,
        via: Option<(String, Vec<String>)>,
    ) -> Result<Arc<Self>> {
        let key = keys::decode_secret_key(&opts.key_pem, opts.passphrase.as_deref())
            .context("could not read the SSH key (wrong passphrase or unsupported format?)")?;

        let mut cfg = client::Config {
            nodelay: true,
            keepalive_interval: Some(Duration::from_secs(20)),
            keepalive_max: 6,
            inactivity_timeout: None,
            ..Default::default()
        };
        let host_ca = match opts.host_ca.as_deref() {
            Some(t) => Some(
                russh::keys::PublicKey::from_openssh(t.trim()).context("bad host CA key")?,
            ),
            None => None,
        };
        if host_ca.is_some() {
            // Ask the server for a host *certificate* so it can be checked against the CA.
            use russh::keys::{Algorithm, EcdsaCurve};
            cfg.preferred.host_key_certificates = std::borrow::Cow::Owned(vec![
                Algorithm::Ed25519,
                Algorithm::Rsa { hash: Some(HashAlg::Sha512) },
                Algorithm::Rsa { hash: Some(HashAlg::Sha256) },
                Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 },
            ]);
        }
        let config = Arc::new(cfg);
        let handler = Handler {
            id: format!("{}:{}", opts.host, opts.port),
            host: opts.host.clone(),
            known_hosts: opts.known_hosts,
            host_ca,
            accept_any: via.is_some(),
        };

        let mut child_keep = None;
        let mut handle = if let Some((program, args)) = via {
            use std::process::Stdio;
            let mut cmd = tokio::process::Command::new(&program);
            cmd.args(&args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            #[cfg(windows)]
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            let mut child = cmd
                .spawn()
                .with_context(|| format!("could not start `{program}` (is it installed and in PATH?)"))?;
            let stream = tokio::io::join(child.stdout.take().unwrap(), child.stdin.take().unwrap());
            // Keep the helper's error output so failures are explainable.
            let errbuf = Arc::new(std::sync::Mutex::new(String::new()));
            if let Some(mut e) = child.stderr.take() {
                let errbuf = Arc::clone(&errbuf);
                tokio::spawn(async move {
                    use tokio::io::AsyncReadExt;
                    let mut b = [0u8; 1024];
                    while let Ok(n) = e.read(&mut b).await {
                        if n == 0 {
                            break;
                        }
                        let mut g = errbuf.lock().unwrap();
                        if g.len() < 4000 {
                            g.push_str(&String::from_utf8_lossy(&b[..n]));
                        }
                    }
                });
            }
            let r = tokio::time::timeout(
                Duration::from_secs(180), // a stopped Codespace needs time to start
                client::connect_stream(config, stream, handler),
            )
            .await;
            let h = match r {
                Ok(Ok(h)) => h,
                other => {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    let why = errbuf.lock().unwrap().trim().to_owned();
                    let base = match other {
                        Ok(Err(e)) => format!("connection failed: {e}"),
                        _ => "timed out waiting for the tunnel".to_owned(),
                    };
                    bail!("{base}{}", if why.is_empty() { String::new() } else { format!("\n{why}") });
                }
            };
            child_keep = Some(child);
            h
        } else {
            tokio::time::timeout(
                Duration::from_secs(20),
                client::connect(config, (opts.host.as_str(), opts.port), handler),
            )
            .await
            .map_err(|_| anyhow!("connection timed out"))?
            .map_err(|e| anyhow!("connection failed (or host key changed): {e}"))?
        };

        let auth = if let Some(cert_text) = opts.cert.as_deref() {
            let cert = russh::keys::Certificate::from_openssh(cert_text.trim())
                .context("could not read the SSH certificate")?;
            handle
                .authenticate_openssh_cert(opts.user, Arc::new(key), cert)
                .await?
        } else {
            let hash = handle.best_supported_rsa_hash().await?.flatten();
            handle
                .authenticate_publickey(
                    opts.user,
                    PrivateKeyWithHashAlg::new(Arc::new(key), hash),
                )
                .await?
        };
        if !auth.success() {
            bail!("authentication failed: the server rejected this key/user");
        }
        Ok(Arc::new(Self { handle, _child: child_keep }))
    }

    /// InstaBox: exchange an API key + your public key for a short-lived SSH certificate,
    /// then connect with it. `machine_id` looks like `m_xxxxxxxx`.
    pub async fn connect_instabox(
        api_key: &str,
        machine_id: &str,
        key_pem: String,
        passphrase: Option<String>,
        known_hosts: PathBuf,
    ) -> Result<Arc<Self>> {
        let key = keys::decode_secret_key(&key_pem, passphrase.as_deref())
            .context("could not read the SSH key (wrong passphrase or unsupported format?)")?;
        let public = key.public_key().to_openssh().context("cannot encode public key")?;

        if !machine_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            bail!("machine ID looks wrong (expected something like m_abc123)");
        }
        let mut idem = [0u8; 16];
        getrandom::fill(&mut idem).map_err(|e| anyhow!("no randomness: {e}"))?;
        let idem: String = idem.iter().map(|b| format!("{b:02x}")).collect();

        let resp = reqwest::Client::new()
            .post(format!("https://api.instabox.sh/v1/machines/{machine_id}/connections"))
            .header("X-API-Key", api_key.trim())
            .header("Idempotency-Key", idem)
            .json(&serde_json::json!({ "publicKey": public }))
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .context("could not reach api.instabox.sh (no internet?)")?;
        let status = resp.status();
        let body: serde_json::Value = resp.json().await.unwrap_or_default();
        if !status.is_success() {
            bail!("InstaBox refused the request ({status}): {body}");
        }
        let get = |k: &str| body.get(k).and_then(|v| v.as_str()).map(str::to_owned);
        let cert = get("certificate").context("InstaBox reply had no certificate")?;
        let host = get("host").unwrap_or_else(|| "api.instabox.sh".into());
        let user = get("username").unwrap_or_else(|| machine_id.to_owned());
        let port = body.get("port").and_then(|v| v.as_u64()).unwrap_or(2222) as u16;
        let host_ca = body
            .get("hostTrust")
            .and_then(|h| h.get("publicKey"))
            .and_then(|v| v.as_str())
            .map(str::to_owned);

        Self::connect(ConnectOpts {
            host,
            port,
            user,
            key_pem,
            passphrase,
            known_hosts,
            cert: Some(cert),
            host_ca,
        })
        .await
    }

    /// Open an interactive PTY shell. Output is delivered through `on_output`.
    pub async fn open_shell(
        &self,
        cols: u32,
        rows: u32,
        on_output: impl Fn(Vec<u8>) + Send + 'static,
        on_close: impl FnOnce() + Send + 'static,
    ) -> Result<mpsc::UnboundedSender<ShellInput>> {
        let mut channel = self.handle.channel_open_session().await?;
        channel
            .request_pty(false, "xterm-256color", cols, rows, 0, 0, &[])
            .await?;
        channel.request_shell(false).await?;

        let (tx, mut rx) = mpsc::unbounded_channel::<ShellInput>();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    input = rx.recv() => match input {
                        Some(ShellInput::Data(d)) => {
                            if channel.data(&d[..]).await.is_err() { break; }
                        }
                        Some(ShellInput::Resize { cols, rows }) => {
                            let _ = channel.window_change(cols, rows, 0, 0).await;
                        }
                        Some(ShellInput::Close) | None => {
                            let _ = channel.eof().await;
                            let _ = channel.close().await;
                            break;
                        }
                    },
                    msg = channel.wait() => match msg {
                        Some(ChannelMsg::Data { data }) => on_output(data.to_vec()),
                        Some(ChannelMsg::ExtendedData { data, .. }) => on_output(data.to_vec()),
                        Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => break,
                        _ => {}
                    },
                }
            }
            on_close();
        });
        Ok(tx)
    }

    /// Run a shell script on the remote host (`bash -s`), returning combined output + exit code.
    pub async fn run_script(&self, script: &str) -> Result<(String, Option<u32>)> {
        let mut channel = self.handle.channel_open_session().await?;
        channel.exec(true, "bash -s").await?;
        channel.data(script.as_bytes()).await?;
        channel.eof().await?;

        let mut out = Vec::new();
        let mut code = None;
        while let Some(msg) = channel.wait().await {
            match msg {
                ChannelMsg::Data { data } => out.extend_from_slice(&data),
                ChannelMsg::ExtendedData { data, .. } => out.extend_from_slice(&data),
                ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        Ok((String::from_utf8_lossy(&out).into_owned(), code))
    }

    /// Start a local WebSocket server (127.0.0.1, random port, secret path token)
    /// that tunnels each connection to `127.0.0.1:remote_port` on the server over SSH.
    /// Point noVNC at `ws://127.0.0.1:{port}/{token}`.
    pub async fn start_vnc_bridge(
        self: &Arc<Self>,
        remote_port: u16,
        allowed_origins: Vec<String>,
    ) -> Result<VncBridge> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let token = random_token();

        let this = Arc::clone(self);
        let tok = token.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else { break };
                let this = Arc::clone(&this);
                let tok = tok.clone();
                let origins = allowed_origins.clone();
                tokio::spawn(async move {
                    let _ = this.bridge_one(stream, remote_port, &tok, &origins).await;
                });
            }
        });
        Ok(VncBridge { port, token })
    }

    async fn bridge_one(
        &self,
        stream: tokio::net::TcpStream,
        remote_port: u16,
        token: &str,
        origins: &[String],
    ) -> Result<()> {
        let expected_path = format!("/{token}");
        let callback = |req: &Request, mut resp: Response| -> Result<Response, ErrorResponse> {
            let forbid = || {
                let mut r = ErrorResponse::new(Some("forbidden".into()));
                *r.status_mut() = StatusCode::FORBIDDEN;
                r
            };
            if req.uri().path() != expected_path {
                return Err(forbid());
            }
            // Browsers always send Origin; only our own app window may connect.
            if let Some(origin) = req.headers().get("origin").and_then(|v| v.to_str().ok()) {
                if !origins.iter().any(|o| o == origin) {
                    return Err(forbid());
                }
            }
            // noVNC requests the "binary" subprotocol.
            if req.headers().get("sec-websocket-protocol").is_some() {
                resp.headers_mut().insert(
                    "Sec-WebSocket-Protocol",
                    HeaderValue::from_static("binary"),
                );
            }
            Ok(resp)
        };
        let ws = tokio_tungstenite::accept_hdr_async(stream, callback).await?;
        let (mut ws_tx, mut ws_rx) = ws.split();

        let mut channel = self
            .handle
            .channel_open_direct_tcpip("127.0.0.1", remote_port as u32, "127.0.0.1", 0)
            .await
            .context("could not reach the remote VNC port (is the remote desktop running?)")?;

        loop {
            tokio::select! {
                m = ws_rx.next() => match m {
                    Some(Ok(Message::Binary(b))) => channel.data(&b[..]).await?,
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                },
                c = channel.wait() => match c {
                    Some(ChannelMsg::Data { data }) => {
                        ws_tx.send(Message::Binary(data.to_vec().into())).await?;
                    }
                    Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => break,
                    _ => {}
                },
            }
        }
        let _ = ws_tx.close().await;
        let _ = channel.close().await;
        Ok(())
    }

    /// Download a remote directory (tar.gz over SSH) and unpack it into `local`.
    /// Returns the number of bytes received.
    pub async fn pull_dir(&self, remote: &str, local: &Path) -> Result<u64> {
        use tokio::io::AsyncWriteExt;
        fs::create_dir_all(local)?;
        if let Ok(since) = fs::metadata(local.join(SYNC_MARKER)).and_then(|m| m.modified()) {
            let n = count_changed(local, since);
            if n > 0 {
                bail!("{n} local file(s) have unpushed changes: push them first so a pull cannot overwrite your edits");
            }
        }
        let tmp = local.join(".skydesk-pull.tar.gz");
        let mut file = tokio::fs::File::create(&tmp).await?;

        let mut channel = self.handle.channel_open_session().await?;
        channel
            .exec(true, format!("cd {} && tar czf - .", remote_dir(remote)))
            .await?;
        let mut total = 0u64;
        let mut err = Vec::new();
        let mut code = None;
        while let Some(msg) = channel.wait().await {
            match msg {
                ChannelMsg::Data { data } => {
                    total += data.len() as u64;
                    file.write_all(&data).await?;
                }
                ChannelMsg::ExtendedData { data, .. } => err.extend_from_slice(&data),
                ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        file.flush().await?;
        drop(file);
        // tar exits 1 for "file changed as we read it"; that is still a usable archive.
        if matches!(code, Some(c) if c > 1) {
            let _ = fs::remove_file(&tmp);
            bail!("remote tar failed: {}", String::from_utf8_lossy(&err).trim());
        }
        let (tmp2, dest) = (tmp.clone(), local.to_path_buf());
        tokio::task::spawn_blocking(move || -> Result<()> {
            let f = fs::File::open(&tmp2)?;
            let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(f));
            ar.set_preserve_permissions(true);
            ar.unpack(&dest)?; // refuses paths that escape `dest`
            Ok(())
        })
        .await??;
        let _ = fs::remove_file(&tmp);
        touch_marker(local)?;
        Ok(total)
    }

    /// Upload files in `local` modified since the last pull/push into the remote directory.
    /// Returns how many files were sent.
    pub async fn push_changed(&self, remote: &str, local: &Path) -> Result<usize> {
        let since = fs::metadata(local.join(SYNC_MARKER))
            .and_then(|m| m.modified())
            .context("nothing pulled yet: pull from the server first")?;
        let root = local.to_path_buf();
        let (bytes, count) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, usize)> {
            let enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            let mut b = tar::Builder::new(enc);
            let mut n = 0;
            let mut stack = vec![root.clone()];
            while let Some(dir) = stack.pop() {
                for e in fs::read_dir(&dir)? {
                    let e = e?;
                    let path = e.path();
                    let name = e.file_name().to_string_lossy().into_owned();
                    if name.starts_with(".skydesk-") {
                        continue;
                    }
                    let ft = e.file_type()?;
                    if ft.is_dir() {
                        stack.push(path);
                    } else if ft.is_file() && e.metadata()?.modified()? >= since {
                        let rel = path.strip_prefix(&root)?.to_path_buf();
                        b.append_path_with_name(&path, rel)?;
                        n += 1;
                    }
                }
            }
            Ok((b.into_inner()?.finish()?, n))
        })
        .await??;
        if count == 0 {
            return Ok(0);
        }

        let mut channel = self.handle.channel_open_session().await?;
        channel
            .exec(true, format!("cd {} && tar xzf -", remote_dir(remote)))
            .await?;
        for chunk in bytes.chunks(32 * 1024) {
            channel.data(chunk).await?;
        }
        channel.eof().await?;
        let mut err = Vec::new();
        let mut code = None;
        while let Some(msg) = channel.wait().await {
            match msg {
                ChannelMsg::ExtendedData { data, .. } => err.extend_from_slice(&data),
                ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        if code.unwrap_or(0) != 0 {
            bail!("remote tar failed: {}", String::from_utf8_lossy(&err).trim());
        }
        touch_marker(local)?;
        Ok(count)
    }

    pub async fn disconnect(&self) {
        let _ = self
            .handle
            .disconnect(Disconnect::ByApplication, "bye", "en")
            .await;
    }
}

fn random_token() -> String {
    let mut buf = [0u8; 16];
    getrandom::fill(&mut buf).expect("OS randomness unavailable");
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

const SYNC_MARKER: &str = ".skydesk-synced";

fn touch_marker(local: &Path) -> Result<()> {
    // Rewriting the file updates its mtime; anything edited after this counts as a local change.
    fs::write(local.join(SYNC_MARKER), b"")?;
    Ok(())
}

fn sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Shell-safe remote directory; `~` and `~/x` expand to $HOME.
fn remote_dir(p: &str) -> String {
    let p = p.trim();
    if p.is_empty() || p == "~" {
        "\"$HOME\"".into()
    } else if let Some(rest) = p.strip_prefix("~/") {
        format!("\"$HOME\"/{}", sq(rest))
    } else {
        sq(p)
    }
}

fn count_changed(root: &Path, since: std::time::SystemTime) -> usize {
    let mut n = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(".skydesk-") {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(e.path());
            } else if ft.is_file() && e.metadata().and_then(|m| m.modified()).map_or(false, |m| m > since) {
                n += 1;
            }
        }
    }
    n
}
