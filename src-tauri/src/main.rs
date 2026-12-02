#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{
    collections::HashMap,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc, Mutex,
    },
};

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::Serialize;
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use skydesk_core::{ConnectOpts, Session, ShellInput};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_updater::UpdaterExt;
use tokio::sync::mpsc::UnboundedSender;

#[derive(Default)]
struct AppState {
    next_id: AtomicU32,
    sessions: Mutex<HashMap<u32, Arc<Session>>>,
    shells: Mutex<HashMap<u32, UnboundedSender<ShellInput>>>,
    local: Mutex<Option<LocalTerm>>,
}

struct LocalTerm {
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
}

#[derive(Serialize)]
struct Entry {
    name: String,
    dir: bool,
    size: u64,
}

#[derive(Serialize)]
struct DesktopInfo {
    port: u16,
    token: String,
}

#[derive(Serialize, Clone)]
struct TermOut {
    id: u32,
    data: String, // base64
}

fn data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn expand_home(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(p)
}

fn session(state: &State<'_, AppState>, id: u32) -> Result<Arc<Session>, String> {
    state
        .sessions
        .lock()
        .unwrap()
        .get(&id)
        .cloned()
        .ok_or_else(|| "not connected".to_string())
}

fn read_key(key_path: Option<String>, key_pem: Option<String>) -> Result<String, String> {
    match key_pem.filter(|s| !s.trim().is_empty()) {
        Some(p) => Ok(p),
        None => {
            let path = key_path
                .filter(|s| !s.trim().is_empty())
                .ok_or("give a key file path or paste the key")?;
            std::fs::read_to_string(expand_home(path.trim()))
                .map_err(|e| format!("cannot read key file: {e}"))
        }
    }
}

// ---------------- GitHub Codespaces (through the GitHub CLI tunnel) ----------------

const GH_HINT: &str = "Install the GitHub CLI from https://cli.github.com, then run:\n  gh auth login\n  gh auth refresh -h github.com -s codespace";

async fn gh(args: &[&str]) -> Result<String, String> {
    let mut cmd = tokio::process::Command::new("gh");
    cmd.args(args).stdin(std::process::Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let out = tokio::time::timeout(std::time::Duration::from_secs(120), cmd.output())
        .await
        .map_err(|_| "the GitHub CLI timed out".to_string())?
        .map_err(|e| format!("could not run `gh` ({e}).\n{GH_HINT}"))?;
    if !out.status.success() {
        return Err(format!(
            "{}\n{GH_HINT}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn valid_cs_name(n: &str) -> bool {
    !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

#[tauri::command]
async fn list_codespaces() -> Result<String, String> {
    gh(&["codespace", "list", "--json", "name,displayName,repository,state"]).await
}

#[tauri::command]
async fn stop_codespace(name: String) -> Result<(), String> {
    if !valid_cs_name(&name) {
        return Err("bad codespace name".into());
    }
    gh(&["codespace", "stop", "-c", &name]).await.map(|_| ())
}

#[tauri::command]
async fn connect_codespace(
    app: AppHandle,
    state: State<'_, AppState>,
    name: String,
    user: Option<String>,
    key_path: Option<String>,
) -> Result<u32, String> {
    if !valid_cs_name(&name) {
        return Err("pick a codespace first".into());
    }
    // `--config` prints the user and key gh uses for this codespace (and creates the key on first use).
    let (mut cfg_user, mut cfg_key) = (None, None);
    if let Ok(cfg) = gh(&["codespace", "ssh", "-c", &name, "--config"]).await {
        for line in cfg.lines() {
            let t = line.trim();
            if let Some(v) = t.strip_prefix("User ") {
                cfg_user.get_or_insert(v.trim().to_string());
            } else if let Some(v) = t.strip_prefix("IdentityFile ") {
                cfg_key.get_or_insert(v.trim().trim_matches('"').to_string());
            }
        }
    }
    let user = user
        .filter(|s| !s.trim().is_empty())
        .or(cfg_user)
        .unwrap_or_else(|| "vscode".into());
    let key = key_path
        .filter(|s| !s.trim().is_empty())
        .or(cfg_key)
        .unwrap_or_else(|| "~/.ssh/codespaces.auth".into());
    let key_file = expand_home(key.trim());
    let pem = std::fs::read_to_string(&key_file).map_err(|_| {
        format!(
            "key not found at {}.\nRun this once in a terminal to create it, then try again:\n  gh codespace ssh -c {name}",
            key_file.display()
        )
    })?;
    let args = vec![
        "codespace".to_string(), "ssh".into(), "-c".into(), name.clone(),
        "--stdio".into(), "--".into(), "-i".into(), key_file.to_string_lossy().into_owned(),
    ];
    let sess = Session::connect_via_command(
        "gh",
        args,
        ConnectOpts {
            host: name,
            port: 0,
            user,
            key_pem: pem,
            passphrase: None,
            known_hosts: data_dir(&app)?.join("known_hosts"),
            cert: None,
            host_ca: None,
        },
    )
    .await
    .map_err(|e| format!("{e:#}"))?;
    let id = state.next_id.fetch_add(1, Ordering::SeqCst) + 1;
    state.sessions.lock().unwrap().insert(id, sess);
    Ok(id)
}

#[tauri::command]
async fn connect_instabox(
    app: AppHandle,
    state: State<'_, AppState>,
    api_key: String,
    machine_id: String,
    key_path: Option<String>,
    key_pem: Option<String>,
    passphrase: Option<String>,
) -> Result<u32, String> {
    let pem = read_key(key_path, key_pem)?;
    let sess = Session::connect_instabox(
        api_key.trim(),
        machine_id.trim(),
        pem,
        passphrase.filter(|s| !s.is_empty()),
        data_dir(&app)?.join("known_hosts"),
    )
    .await
    .map_err(|e| format!("{e:#}"))?;
    let id = state.next_id.fetch_add(1, Ordering::SeqCst) + 1;
    state.sessions.lock().unwrap().insert(id, sess);
    Ok(id)
}

#[tauri::command]
async fn check_update(app: AppHandle) -> Result<Option<String>, String> {
    let u = app
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?;
    Ok(u.map(|u| u.version))
}

#[tauri::command]
async fn install_update(app: AppHandle) -> Result<(), String> {
    let u = app
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?
        .ok_or("already up to date")?;
    u.download_and_install(|_, _| {}, || {})
        .await
        .map_err(|e| e.to_string())?;
    app.restart()
}

#[tauri::command]
async fn connect(
    app: AppHandle,
    state: State<'_, AppState>,
    host: String,
    port: u16,
    user: String,
    key_path: Option<String>,
    key_pem: Option<String>,
    passphrase: Option<String>,
) -> Result<u32, String> {
    let pem = match key_pem.filter(|s| !s.trim().is_empty()) {
        Some(p) => p,
        None => {
            let path = key_path
                .filter(|s| !s.trim().is_empty())
                .ok_or("give a key file path or paste the key")?;
            std::fs::read_to_string(expand_home(path.trim()))
                .map_err(|e| format!("cannot read key file: {e}"))?
        }
    };
    let sess = Session::connect(ConnectOpts {
        host,
        port,
        user,
        key_pem: pem,
        passphrase: passphrase.filter(|s| !s.is_empty()),
        known_hosts: data_dir(&app)?.join("known_hosts"),
        cert: None,
        host_ca: None,
    })
    .await
    .map_err(|e| format!("{e:#}"))?;

    let id = state.next_id.fetch_add(1, Ordering::SeqCst) + 1;
    state.sessions.lock().unwrap().insert(id, sess);
    Ok(id)
}

#[tauri::command]
async fn open_shell(
    app: AppHandle,
    state: State<'_, AppState>,
    id: u32,
    cols: u32,
    rows: u32,
) -> Result<(), String> {
    let sess = session(&state, id)?;
    let out_app = app.clone();
    let close_app = app.clone();
    let tx = sess
        .open_shell(
            cols,
            rows,
            move |bytes| {
                let _ = out_app.emit(
                    "term-out",
                    TermOut {
                        id,
                        data: B64.encode(bytes),
                    },
                );
            },
            move || {
                let _ = close_app.emit("term-closed", id);
            },
        )
        .await
        .map_err(|e| format!("{e:#}"))?;
    state.shells.lock().unwrap().insert(id, tx);
    Ok(())
}

#[tauri::command]
fn term_write(state: State<'_, AppState>, id: u32, data: String) -> Result<(), String> {
    if let Some(tx) = state.shells.lock().unwrap().get(&id) {
        let _ = tx.send(ShellInput::Data(data.into_bytes()));
    }
    Ok(())
}

#[tauri::command]
fn term_resize(state: State<'_, AppState>, id: u32, cols: u32, rows: u32) -> Result<(), String> {
    if let Some(tx) = state.shells.lock().unwrap().get(&id) {
        let _ = tx.send(ShellInput::Resize { cols, rows });
    }
    Ok(())
}

/// Starts (or confirms) a VNC desktop on the server. Output is "OK" or "NEEDS_INSTALL" plus logs.
#[tauri::command]
async fn start_remote_desktop(state: State<'_, AppState>, id: u32) -> Result<String, String> {
    let sess = session(&state, id)?;
    let (out, code) = sess
        .run_script(include_str!("remote_start.sh"))
        .await
        .map_err(|e| format!("{e:#}"))?;
    if code == Some(0) {
        Ok("OK".into())
    } else if out.contains("NEEDS_INSTALL") {
        Ok("NEEDS_INSTALL".into())
    } else {
        Err(out)
    }
}

#[tauri::command]
async fn open_desktop_bridge(
    state: State<'_, AppState>,
    id: u32,
    remote_port: u16,
) -> Result<DesktopInfo, String> {
    let sess = session(&state, id)?;
    let origins = vec![
        "tauri://localhost".to_string(),
        "http://tauri.localhost".to_string(),
        "https://tauri.localhost".to_string(),
        "http://localhost:1420".to_string(),
    ];
    let b = sess
        .start_vnc_bridge(remote_port, origins)
        .await
        .map_err(|e| format!("{e:#}"))?;
    Ok(DesktopInfo {
        port: b.port,
        token: b.token,
    })
}

#[tauri::command]
async fn disconnect(state: State<'_, AppState>, id: u32) -> Result<(), String> {
    if let Some(tx) = state.shells.lock().unwrap().remove(&id) {
        let _ = tx.send(ShellInput::Close);
    }
    let s = state.sessions.lock().unwrap().remove(&id);
    if let Some(s) = s {
        s.disconnect().await;
    }
    Ok(())
}

#[tauri::command]
fn profiles_get(app: AppHandle) -> Result<String, String> {
    let p = data_dir(&app)?.join("profiles.json");
    Ok(std::fs::read_to_string(p).unwrap_or_else(|_| "[]".into()))
}

#[tauri::command]
fn profiles_set(app: AppHandle, json: String) -> Result<(), String> {
    serde_json::from_str::<serde_json::Value>(&json).map_err(|e| e.to_string())?;
    std::fs::write(data_dir(&app)?.join("profiles.json"), json).map_err(|e| e.to_string())
}

// ---------------- offline workspace ----------------

fn safe_name(s: &str) -> String {
    let n: String = s
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' })
        .collect();
    let n = n.trim_matches('.').to_string();
    if n.is_empty() { "default".into() } else { n }
}

fn mirror_root(app: &AppHandle, profile: &str) -> Result<PathBuf, String> {
    let p = data_dir(app)?.join("mirror").join(safe_name(profile));
    std::fs::create_dir_all(&p).map_err(|e| e.to_string())?;
    Ok(p)
}

/// Join a user-supplied relative path onto the mirror root, refusing anything that escapes it.
fn inside(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let mut out = root.to_path_buf();
    for c in Path::new(rel).components() {
        match c {
            Component::Normal(x) => out.push(x),
            Component::CurDir => {}
            _ => return Err("invalid path".into()),
        }
    }
    Ok(out)
}

#[tauri::command]
async fn mirror_pull(
    app: AppHandle,
    state: State<'_, AppState>,
    id: u32,
    profile: String,
    remote: String,
) -> Result<String, String> {
    let sess = session(&state, id)?;
    let root = mirror_root(&app, &profile)?;
    let bytes = sess.pull_dir(&remote, &root).await.map_err(|e| format!("{e:#}"))?;
    Ok(format!("Pulled {:.1} MB into the offline copy.", bytes as f64 / 1_048_576.0))
}

#[tauri::command]
async fn mirror_push(
    app: AppHandle,
    state: State<'_, AppState>,
    id: u32,
    profile: String,
    remote: String,
) -> Result<String, String> {
    let sess = session(&state, id)?;
    let root = mirror_root(&app, &profile)?;
    let n = sess.push_changed(&remote, &root).await.map_err(|e| format!("{e:#}"))?;
    Ok(if n == 0 { "No local changes to send.".into() } else { format!("Sent {n} changed file(s) to the server.") })
}

#[tauri::command]
fn mirror_list(app: AppHandle, profile: String, rel: String) -> Result<Vec<Entry>, String> {
    let dir = inside(&mirror_root(&app, &profile)?, &rel)?;
    let mut v: Vec<Entry> = std::fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with(".skydesk-") {
                return None;
            }
            let m = e.metadata().ok()?;
            Some(Entry { name, dir: m.is_dir(), size: m.len() })
        })
        .collect();
    v.sort_by(|a, b| b.dir.cmp(&a.dir).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(v)
}

#[tauri::command]
fn mirror_read(app: AppHandle, profile: String, rel: String) -> Result<String, String> {
    let p = inside(&mirror_root(&app, &profile)?, &rel)?;
    if std::fs::metadata(&p).map_err(|e| e.to_string())?.len() > 2_000_000 {
        return Err("file too large to edit here (2 MB max); use the terminal".into());
    }
    let bytes = std::fs::read(p).map_err(|e| e.to_string())?;
    String::from_utf8(bytes).map_err(|_| "binary file: cannot edit as text".to_string())
}

#[tauri::command]
fn mirror_write(app: AppHandle, profile: String, rel: String, content: String) -> Result<(), String> {
    let p = inside(&mirror_root(&app, &profile)?, &rel)?;
    std::fs::write(p, content).map_err(|e| e.to_string())
}

#[tauri::command]
fn local_term_open(
    app: AppHandle,
    state: State<'_, AppState>,
    profile: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    local_term_close(state.clone());
    let cwd = mirror_root(&app, &profile)?;
    let pair = native_pty_system()
        .openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })
        .map_err(|e| e.to_string())?;
    let shell = std::env::var("SHELL")
        .or_else(|_| std::env::var("COMSPEC"))
        .unwrap_or_else(|_| if cfg!(windows) { "powershell.exe".into() } else { "/bin/sh".into() });
    let mut cmd = CommandBuilder::new(shell);
    cmd.cwd(cwd);
    cmd.env("TERM", "xterm-256color");
    let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            let _ = app.emit("local-out", B64.encode(&buf[..n]));
        }
        let _ = app.emit("local-closed", ());
    });
    *state.local.lock().unwrap() = Some(LocalTerm { writer, master: pair.master, child });
    Ok(())
}

#[tauri::command]
fn local_term_write(state: State<'_, AppState>, data: String) {
    if let Some(t) = state.local.lock().unwrap().as_mut() {
        let _ = t.writer.write_all(data.as_bytes());
        let _ = t.writer.flush();
    }
}

#[tauri::command]
fn local_term_resize(state: State<'_, AppState>, cols: u16, rows: u16) {
    if let Some(t) = state.local.lock().unwrap().as_ref() {
        let _ = t.master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
    }
}

#[tauri::command]
fn local_term_close(state: State<'_, AppState>) {
    if let Some(mut t) = state.local.lock().unwrap().take() {
        let _ = t.child.kill();
    }
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            connect,
            connect_instabox,
            list_codespaces,
            stop_codespace,
            connect_codespace,
            check_update,
            install_update,
            open_shell,
            term_write,
            term_resize,
            start_remote_desktop,
            open_desktop_bridge,
            disconnect,
            profiles_get,
            profiles_set,
            mirror_pull,
            mirror_push,
            mirror_list,
            mirror_read,
            mirror_write,
            local_term_open,
            local_term_write,
            local_term_resize,
            local_term_close
        ])
        .run(tauri::generate_context!())
        .expect("error while running SkyDesk");
}
