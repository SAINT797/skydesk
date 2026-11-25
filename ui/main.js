import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import RFB from "@novnc/novnc";

const $ = (id) => document.getElementById(id);
const statusEl = $("status");
const setStatus = (msg, err = false) => { statusEl.textContent = msg; statusEl.className = err ? "err" : ""; };

let sessionId = null;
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
      $("name").value = p.name || ""; $("host").value = p.host; $("user").value = p.user;
      $("port").value = p.port; $("keypath").value = p.keyPath || "";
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

$("form").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const host = $("host").value.trim(), user = $("user").value.trim(), port = parseInt($("port").value || "22", 10);
  const keyPath = $("keypath").value.trim();
  setStatus("Connecting…");
  $("connect").disabled = true;
  try {
    sessionId = await invoke("connect", {
      host, port, user,
      keyPath: keyPath || null,
      keyPem: $("keypem").value || null,
      passphrase: $("pass").value || null,
    });
    if ($("save").checked) {
      const entry = { name: $("name").value.trim() || `${user}@${host}`, host, user, port, keyPath };
      const i = profiles.findIndex((p) => p.name === entry.name);
      if (i >= 0) profiles[i] = entry; else profiles.push(entry);
      await saveProfiles(); renderProfiles();
    }
    $("keypem").value = ""; $("pass").value = ""; // don't keep secrets in the form
    showConnected(true);
    ensureTerm();
    fit.fit();
    await invoke("open_shell", { id: sessionId, cols: term.cols, rows: term.rows });
    term.focus();
    setStatus(`Connected to ${user}@${host}`);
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
