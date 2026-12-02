import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import RFB from "@novnc/novnc";

const $ = (id) => document.getElementById(id);
const statusEl = $("status");
const setStatus = (msg, err = false) => { statusEl.textContent = msg; statusEl.className = err ? "err" : ""; };

let sessionId = null;
let connectedCodespace = null;
window.skySession = () => sessionId;
let term = null, fit = null, rfb = null;

// ---------- profiles (host/user/port/key path only; never key contents) ----------
let profiles = [];
async function loadProfiles() {
  try { profiles = JSON.parse(await invoke("profiles_get")); } catch { profiles = []; }
  renderProfiles();
}
async function saveProfiles() { await invoke("profiles_set", { json: JSON.stringify(profiles) }); }
function renderProfiles() {
  const box = $("profiles");
  box.innerHTML = "";
  profiles.forEach((p, i) => {
    const row = document.createElement("div");
    row.className = "prof";
    const b = document.createElement("button");
    b.textContent = p.name || `${p.user}@${p.host}`;
    b.onclick = () => {
      $("provider").value = p.provider || "generic"; applyProvider();
      $("name").value = p.name || ""; $("host").value = p.host || ""; $("user").value = p.user || "";
      $("port").value = p.port || 22; $("keypath").value = p.keyPath || ""; $("ibmachine").value = p.machine || "";
      if (p.provider === "codespaces") refreshCodespaces(p.machine);
    };
    const x = document.createElement("button");
    x.textContent = "×";
    x.onclick = async () => { profiles.splice(i, 1); await saveProfiles(); renderProfiles(); };
    row.append(b, x);
    box.append(row);
  });
}

// ---------- terminal ----------
function ensureTerm() {
  if (term) return;
  term = new Terminal({ fontFamily: "ui-monospace, Menlo, Consolas, monospace", fontSize: 14, cursorBlink: true, theme: { background: "#0f1115" } });
  fit = new FitAddon();
  term.loadAddon(fit);
  term.open($("term"));
  term.onData((data) => sessionId && invoke("term_write", { id: sessionId, data }));
  term.onResize(({ cols, rows }) => sessionId && invoke("term_resize", { id: sessionId, cols, rows }));
  new ResizeObserver(() => { if (!$("term").hidden) fit.fit(); }).observe($("term"));
}

await listen("term-out", (e) => {
  if (e.payload.id !== sessionId || !term) return;
  const bin = atob(e.payload.data);
  const bytes = Uint8Array.from(bin, (c) => c.charCodeAt(0));
  term.write(bytes);
});
await listen("term-closed", (e) => { if (e.payload === sessionId) { setStatus("Shell closed by server."); showConnected(false); } });

// ---------- connect / disconnect ----------
function showConnected(on) {
  $("tabs").hidden = !on;
  $("empty").hidden = on;
  $("term").hidden = !on;
  $("desk").hidden = true;
  if (!on) { teardown(); sessionId = null; }
}
function teardown() {
  if (rfb) { try { rfb.disconnect(); } catch {} rfb = null; }
  if (term) { term.dispose(); term = null; $("term").innerHTML = ""; }
  $("screen").innerHTML = "";
  $("installdesk").hidden = true; $("deskmsg").textContent = "";
}


// ---------- cloud providers ----------
const PROVIDERS = {
  generic: { user: "ubuntu", port: "22", host: "", hint: "Any server that accepts SSH keys." },
  oracle: { user: "ubuntu", port: "22", host: "", hint: "Host: the instance's public IP.\nUser: ubuntu (Ubuntu image) or opc (Oracle Linux).\nAdd your .pub key when creating the instance." },
  aws: { user: "ec2-user", port: "22", host: "", hint: "Host: the instance's public IP or DNS.\nUser: ec2-user (Amazon Linux) or ubuntu (Ubuntu).\nUse the .pem key file AWS gave you." },
  hoody: { user: "root", port: "22", host: "", hint: "Host looks like:\n{projectId}-{computerId}-ssh.{serverName}.computers.hoody.com\nUser is always root. In the Hoody Hub open the computer's Connect tab > Add a key, and paste your PUBLIC key. Each computer needs its own key." },
  codespaces: { hint: "Needs the GitHub CLI (gh) installed and logged in on this PC:\n  gh auth login\n  gh auth refresh -h github.com -s codespace\nPick your Codespace, then Connect. A stopped Codespace is started automatically (can take about a minute). The first time, run `gh codespace ssh -c NAME` once in a terminal so gh creates its key." },
  instabox: { hint: "Needs your InstaBox API key and the machine ID. SkyDesk gets a short-lived certificate for your key automatically each time you connect, and checks the server against InstaBox's CA. The API key is never saved.\nTerminal works; the Desktop tab uses TigerVNC and may not work on InstaBox's own desktop." },
};
function applyProvider() {
  const p = $("provider").value, cfg = PROVIDERS[p];
  $("hint").textContent = cfg.hint;
  const ib = p === "instabox", cs = p === "codespaces";
  $("sshfields").hidden = ib || cs;
  $("ibfields").hidden = !ib;
  $("csfields").hidden = !cs;
  if (cs && !$("csname").options.length) refreshCodespaces();
  if (cs && !$("keypath").value) $("keypath").value = "~/.ssh/codespaces.auth";
  if (!ib && !cs) { $("user").value = cfg.user; $("port").value = cfg.port; }
}
async function refreshCodespaces(keep) {
  const sel = $("csname");
  sel.innerHTML = "";
  try {
    const list = JSON.parse(await invoke("list_codespaces"));
    list.forEach((c) => {
      const o = document.createElement("option");
      o.value = c.name;
      o.textContent = `${c.displayName || c.name} (${c.repository}) - ${c.state}`;
      sel.append(o);
    });
    if (!list.length) setStatus("No Codespaces found on this GitHub account.", true);
    if (keep) sel.value = keep;
  } catch (e) { setStatus(String(e), true); }
}
$("csrefresh").onclick = () => refreshCodespaces();
$("provider").onchange = applyProvider;
applyProvider();

$("form").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const provider = $("provider").value;
  const ib = provider === "instabox", cs = provider === "codespaces";
  const csName = $("csname").value;
  const machine = $("ibmachine").value.trim();
  const host = ib ? "api.instabox.sh" : cs ? csName : $("host").value.trim();
  const user = ib ? machine : cs ? "" : $("user").value.trim();
  const port = ib ? 2222 : parseInt($("port").value || "22", 10);
  const keyPath = $("keypath").value.trim();
  if (cs && !csName) return setStatus("Pick a Codespace (press Refresh).", true);
  if (cs) { setStatus("Connecting… a stopped Codespace takes about a minute to start."); }
  if (cs ? false : ib ? !machine || !$("ibkey").value.trim() : !host || !user) return setStatus(ib ? "Enter the API key and machine ID." : "Enter host and user.", true);
  setStatus("Connecting…");
  $("connect").disabled = true;
  const keyArgs = { keyPath: keyPath || null, keyPem: $("keypem").value || null, passphrase: $("pass").value || null };
  try {
    sessionId = cs
      ? await invoke("connect_codespace", { name: csName, user: null, keyPath: keyArgs.keyPath })
      : ib
      ? await invoke("connect_instabox", { apiKey: $("ibkey").value, machineId: machine, ...keyArgs })
      : await invoke("connect", { host, port, user, ...keyArgs });
    connectedCodespace = cs ? csName : null;
    if ($("save").checked) {
      const entry = { name: $("name").value.trim() || (cs ? csName : ib ? machine : `${user}@${host}`), provider, host, user, port, keyPath, machine: cs ? csName : machine };
      const i = profiles.findIndex((p) => p.name === entry.name);
      if (i >= 0) profiles[i] = entry; else profiles.push(entry);
      await saveProfiles(); renderProfiles();
    }
    $("keypem").value = ""; $("pass").value = ""; $("ibkey").value = ""; // don't keep secrets in the form
    showConnected(true);
    ensureTerm();
    fit.fit();
    await invoke("open_shell", { id: sessionId, cols: term.cols, rows: term.rows });
    term.focus();
    setStatus(`Connected to ${cs ? csName : ib ? machine : user + "@" + host}`);
  } catch (e) {
    setStatus(String(e), true);
    sessionId = null;
  } finally {
    $("connect").disabled = false;
  }
});

$("disconnect").onclick = async () => {
  if (sessionId) await invoke("disconnect", { id: sessionId });
  showConnected(false);
  setStatus("Disconnected.");
  if (connectedCodespace && $("csstop").checked) {
    const n = connectedCodespace; connectedCodespace = null;
    setStatus("Disconnected. Stopping the Codespace to save your hours…");
    try { await invoke("stop_codespace", { name: n }); setStatus("Disconnected. Codespace stopped."); }
    catch (e) { setStatus("Disconnected, but could not stop the Codespace: " + e, true); }
  }
};

// ---------- tabs ----------
document.querySelectorAll("#tabs [data-tab]").forEach((b) => {
  b.onclick = () => {
    document.querySelectorAll("#tabs [data-tab]").forEach((x) => x.classList.toggle("on", x === b));
    $("term").hidden = b.dataset.tab !== "term";
    $("desk").hidden = b.dataset.tab !== "desk";
    if (b.dataset.tab === "term" && fit) { fit.fit(); term.focus(); }
  };
});

// ---------- remote desktop (VNC over the SSH tunnel) ----------
const REMOTE_VNC_PORT = 5901;

$("startdesk").onclick = async () => {
  const msg = $("deskmsg");
  msg.textContent = "Starting remote desktop…";
  $("installdesk").hidden = true;
  try {
    const r = await invoke("start_remote_desktop", { id: sessionId });
    if (r === "NEEDS_INSTALL") {
      msg.textContent = "No VNC server found on the VM.";
      $("installdesk").hidden = false;
      return;
    }
    const info = await invoke("open_desktop_bridge", { id: sessionId, remotePort: REMOTE_VNC_PORT });
    if (rfb) { try { rfb.disconnect(); } catch {} }
    $("screen").innerHTML = "";
    rfb = new RFB($("screen"), `ws://127.0.0.1:${info.port}/${info.token}`, { wsProtocols: ["binary"] });
    rfb.scaleViewport = true;
    rfb.resizeSession = true;
    rfb.addEventListener("connect", () => (msg.textContent = "Connected."));
    rfb.addEventListener("disconnect", () => (msg.textContent = "Desktop disconnected."));
  } catch (e) {
    msg.textContent = String(e);
  }
};

// Types the install command into the terminal so you can see exactly what runs (and enter sudo password).
$("installdesk").onclick = () => {
  const cmd =
    "if command -v apt-get >/dev/null; then sudo apt-get update && sudo apt-get install -y xfce4 xfce4-goodies tigervnc-standalone-server dbus-x11; " +
    "elif command -v dnf >/dev/null; then sudo dnf install -y @xfce-desktop-environment tigervnc-server; " +
    "else echo 'Unsupported distro: install XFCE + TigerVNC manually'; fi\n";
  document.querySelector('#tabs [data-tab="term"]').click();
  invoke("term_write", { id: sessionId, data: cmd });
  setStatus("Install running in the terminal. When it finishes, open the Desktop tab and click Start again.");
};

loadProfiles();

// ---------- auto-update ----------
(async () => {
  try {
    const v = await invoke("check_update");
    if (!v) return;
    $("updmsg").textContent = `SkyDesk ${v} is available.`;
    $("update").hidden = false;
    $("updgo").onclick = async () => {
      $("updgo").disabled = true; $("updmsg").textContent = "Downloading update…";
      try { await invoke("install_update"); } catch (e) { $("updmsg").textContent = "Update failed: " + e; $("updgo").disabled = false; }
    };
  } catch { /* offline or no release yet: ignore */ }
})();
