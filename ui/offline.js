import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";

const $ = (id) => document.getElementById(id);
const msg = (t, err = false) => { $("offmsg").textContent = t; $("offmsg").style.color = err ? "#ff7b7b" : ""; };
const prof = () => $("offprof").value;

let term = null, fit = null, cwd = "", openFile = null;

async function fillProfiles() {
  let list = [];
  try { list = JSON.parse(await invoke("profiles_get")); } catch {}
  const sel = $("offprof");
  sel.innerHTML = "";
  (list.length ? list : [{ name: "default" }]).forEach((p) => {
    const o = document.createElement("option");
    o.value = o.textContent = p.name;
    sel.append(o);
  });
}

async function browse(rel) {
  cwd = rel;
  $("offpath").textContent = "/" + rel;
  const box = $("offlist");
  box.innerHTML = "";
  const add = (label, size, fn) => {
    const d = document.createElement("div");
    d.className = "fi";
    d.innerHTML = `<span></span><small>${size}</small>`;
    d.firstChild.textContent = label;
    d.onclick = fn;
    box.append(d);
  };
  if (rel) add("..", "", () => browse(rel.split("/").slice(0, -1).join("/")));
  try {
    const items = await invoke("mirror_list", { profile: prof(), rel });
    if (!items.length && !rel) msg("Empty. Connect, then press Pull from server.");
    items.forEach((e) => {
      const full = rel ? `${rel}/${e.name}` : e.name;
      add(e.dir ? e.name + "/" : e.name, e.dir ? "" : fmt(e.size), () => (e.dir ? browse(full) : open(full)));
    });
  } catch (e) { msg(String(e), true); }
}
const fmt = (n) => (n > 1048576 ? (n / 1048576).toFixed(1) + " MB" : n > 1024 ? (n / 1024).toFixed(0) + " KB" : n + " B");

async function open(rel) {
  try {
    $("offtext").value = await invoke("mirror_read", { profile: prof(), rel });
    $("offtext").disabled = false; $("offsave").disabled = false;
    $("offfile").textContent = rel;
    openFile = rel;
  } catch (e) { msg(String(e), true); }
}

$("offsave").onclick = async () => {
  if (!openFile) return;
  try {
    await invoke("mirror_write", { profile: prof(), rel: openFile, content: $("offtext").value });
    msg("Saved locally. Push when you are back online.");
  } catch (e) { msg(String(e), true); }
};

async function sync(cmd, label) {
  const id = window.skySession && window.skySession();
  if (!id) return msg("Not connected: connect first (it needs internet), then " + label + ".", true);
  msg(label + "…");
  try { msg(await invoke(cmd, { id, profile: prof(), remote: $("offremote").value || "~" })); browse(cwd); }
  catch (e) { msg(String(e), true); }
}
$("offpull").onclick = () => sync("mirror_pull", "pulling");
$("offpush").onclick = () => sync("mirror_push", "pushing");

async function startTerm() {
  if (term) { term.dispose(); term = null; $("offterm").innerHTML = ""; }
  term = new Terminal({ fontFamily: "ui-monospace, Menlo, Consolas, monospace", fontSize: 13, cursorBlink: true, theme: { background: "#0f1115" } });
  fit = new FitAddon();
  term.loadAddon(fit);
  term.open($("offterm"));
  fit.fit();
  term.onData((data) => invoke("local_term_write", { data }));
  term.onResize(({ cols, rows }) => invoke("local_term_resize", { cols, rows }));
  try { await invoke("local_term_open", { profile: prof(), cols: term.cols, rows: term.rows }); }
  catch (e) { term.write("Could not start local shell: " + e); }
}

await listen("local-out", (e) => {
  if (!term) return;
  term.write(Uint8Array.from(atob(e.payload), (c) => c.charCodeAt(0)));
});
new ResizeObserver(() => { if (term && !$("off").hidden) fit.fit(); }).observe($("offterm"));

async function show() {
  $("off").hidden = false;
  await fillProfiles();
  msg(window.skySession && window.skySession() ? "Connected: you can pull/push." : "Offline: working on your saved copy.");
  openFile = null; $("offtext").value = ""; $("offtext").disabled = true; $("offsave").disabled = true;
  await browse("");
  await startTerm();
}
$("openoff").onclick = show;
$("offprof").onchange = async () => { await browse(""); await startTerm(); };
$("offclose").onclick = async () => {
  $("off").hidden = true;
  await invoke("local_term_close");
  if (term) { term.dispose(); term = null; $("offterm").innerHTML = ""; }
};
