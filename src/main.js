/* Crate — desktop app shell: settings, themes, toasts and app updates.
 * The app itself (project versions + collab) is in projects.js.
 * In a normal browser this page only forwards to the collab site.
 */
"use strict";

const TAURI = window.__TAURI__ || null;
const IS_DESKTOP = !!TAURI;

if (!IS_DESKTOP && location.protocol.startsWith("http")) location.replace("/collab/");

const $ = (id) => document.getElementById(id);
const el = (tag, cls, text) => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
};

// ------------------------------------------------------------------ settings
const SETTINGS_KEY = "crate.settings.v1";
const defaults = { theme: "crate-ember" };
let settings = { ...defaults };
try { settings = { ...defaults, ...JSON.parse(localStorage.getItem(SETTINGS_KEY) || "{}") }; } catch {}
// Crate 0.6: the iOS-style Crate theme is the new default. Anyone still on the
// old default (Industrial) moves over once; picking Industrial again sticks.
if (!settings.themeV2) {
  if (!settings.theme || settings.theme === "industrial") settings.theme = "crate-ember";
  // 0.7.17: Crate Ember is the new look; move the old default over once (a picked theme stays)
  if (!settings.emberIntro) { if (settings.theme === "crate") settings.theme = "crate-ember"; settings.emberIntro = true; }
  settings.themeV2 = true;
}
function saveSettings() {
  try { localStorage.setItem(SETTINGS_KEY, JSON.stringify(settings)); } catch {}
}
saveSettings();

// Truncate long paths from the left ("…/Projects/Psy") without bidi flipping the slashes.
function ltrInRtl(box, text) {
  const inner = el("span", "", text);
  inner.dir = "ltr";
  box.append(inner);
  return box;
}
let toastTimer;
function toast(msg, ms = 2600) {
  const t = $("toast");
  t.textContent = msg;
  t.classList.remove("hidden");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => t.classList.add("hidden"), ms);
}

// ------------------------------------------------------------------ theme
const THEMES = [...document.querySelectorAll("#theme option")].map((o) => o.value);
const darkQuery = window.matchMedia("(prefers-color-scheme: dark)");
// Holidays: 1 December – 6 January (Epiphany), the Christmas theme takes over when
// "Holiday themes" is on. Your own theme stays saved and comes back afterwards.
const inChristmas = (d = new Date()) => d.getMonth() === 11 || (d.getMonth() === 0 && d.getDate() <= 6);
function applyTheme(t) {
  if (t === "uplink") t = "wasteland"; // renamed
  if (!THEMES.includes(t)) t = "crate";
  $("theme").value = t;
  if (settings.seasonal !== false && inChristmas()) t = "christmas";
  // "crate" follows the system's light/dark setting, like iOS.
  document.documentElement.dataset.theme = t === "crate" ? (darkQuery.matches ? "crate-dark" : "crate-light") : t;
  // Windows 11: match the title bar to the theme (dark or light).
  if (TAURI?.window?.getCurrentWindow) {
    const bg = getComputedStyle(document.documentElement).getPropertyValue("--bg").trim();
    const m = bg.match(/^#?([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})/i);
    const light = m ? (0.299 * parseInt(m[1], 16) + 0.587 * parseInt(m[2], 16) + 0.114 * parseInt(m[3], 16)) > 140 : false;
    TAURI.window.getCurrentWindow().setTheme(light ? "light" : "dark").catch(() => {});
  }
}
$("theme").onchange = (e) => { settings.theme = e.target.value; saveSettings(); applyTheme(settings.theme); };
darkQuery.addEventListener?.("change", () => { if (settings.theme === "crate") applyTheme("crate"); });

// ------------------------------------------------------------------ settings dialog
function openSettings() { $("settings").classList.remove("hidden"); }
function closeSettings() { $("settings").classList.add("hidden"); }
$("open-settings").onclick = openSettings;
$("set-cancel").onclick = closeSettings;
document.addEventListener("keydown", (e) => {
  if (e.key !== "Escape") return;
  if (!$("settings").classList.contains("hidden")) return closeSettings();
  if (["INPUT", "SELECT", "TEXTAREA"].includes(document.activeElement.tagName)) document.activeElement.blur();
});

// ------------------------------------------------------------------ feel like an app, not a web page
// The window is drawn by Windows' WebView2, which still has browser shortcuts: Ctrl+S
// ("Save page as Crate.html"), Ctrl+P (print), Ctrl+U (source), F5/Ctrl+R (reload) and a
// browser right-click menu. Switch those off in the desktop app; keep copy/paste in text fields.
if (IS_DESKTOP) {
  document.addEventListener("keydown", (e) => {
    const k = e.key.toLowerCase();
    const mod = e.ctrlKey || e.metaKey;
    if (mod && k === "f") {                       // Ctrl+F = our own search
      e.preventDefault();
      $("pj-search")?.focus();
      $("pj-search")?.select();
      return;
    }
    if ((mod && ["s", "p", "u", "r", "g", "j", "h", "o", "n", "t"].includes(k)) || k === "f5" || k === "f7" || (mod && e.shiftKey && ["i", "j", "c"].includes(k)) || k === "f12") {
      e.preventDefault();
      e.stopPropagation();
    }
  }, true);
  document.addEventListener("contextmenu", (e) => {
    const t = e.target;
    if (t.closest?.("input, textarea, [contenteditable=true]")) return; // keep cut/copy/paste there
    e.preventDefault();
  });
}

// ------------------------------------------------------------------ app updates (desktop)
// The app asks https://crate.evrytkn.com/updates/latest.json (served by crate-server,
// which reads the newest GitHub release). Installers are signed; the app checks the signature.
const updater = {
  pending: null,
  async check(manual = false) {
    if (!IS_DESKTOP) return;
    try {
      // Update channel: the server picks (home test server = demo, published server = stable)
      // unless this app chose one in Settings → Updates.
      const ch = settings.updateChannel || "server";
      const opts = { timeout: 15000 };
      if (ch !== "server") opts.headers = [["X-Crate-Channel", ch]];
      const u = await TAURI.core.invoke("plugin:updater|check", opts);
      if (!u) { if (manual) toast(`Crate is up to date`); return; }
      this.pending = u;
      $("update-text").textContent = `Crate ${u.version} is available (you have ${u.currentVersion})`;
      $("update-bar").classList.remove("hidden");
    } catch (e) {
      console.warn("update check failed", e);
      if (manual) toast(`Couldn't check for updates: ${e.message || e}`, 5000);
    }
  },
  async install() {
    const u = this.pending;
    if (!u) return;
    const bar = $("update-bar");
    bar.innerHTML = "";
    const label = el("span", "", `Downloading Crate ${u.version}…`);
    const prog = document.createElement("progress");
    prog.max = 1; prog.value = 0;
    bar.append(label, prog);
    let total = 0, got = 0;
    const ch = new TAURI.core.Channel();
    ch.onmessage = (ev) => {
      if (ev.event === "Started") total = ev.data.contentLength || 0;
      if (ev.event === "Progress") { got += ev.data.chunkLength; if (total) prog.value = got / total; }
      if (ev.event === "Finished") label.textContent = "Installing… Crate restarts by itself";
    };
    try {
      await TAURI.core.invoke("plugin:updater|download_and_install", { rid: u.rid, onEvent: ch });
      await TAURI.core.invoke("plugin:process|restart");
    } catch (e) {
      label.textContent = `Update failed: ${e.message || e}`;
    }
  },
};
if (IS_DESKTOP) {
  $("update-go").onclick = () => updater.install();
  $("update-later").onclick = () => $("update-bar").classList.add("hidden");
  $("set-check-update").onclick = () => updater.check(true);
  $("set-channel").value = settings.updateChannel || "server";
  // Switching Stable ⇄ Demo installs that channel's build right away (also back to an
  // older Stable): the installer replaces this Crate in place, settings and history stay.
  $("set-channel").onchange = async (e) => {
    settings.updateChannel = e.target.value;
    saveSettings();
    const want = e.target.value; // "server" | "stable" | "demo"
    const ver = await TAURI.app?.getVersion?.().catch(() => "") || "";
    const have = /-demo/.test(ver) ? "demo" : "stable";
    const box = $("set-channel-switch");
    box.innerHTML = "";
    box.classList.add("hidden");
    if (want === "server" || want === have) return updater.check(true);
    const label = want === "demo" ? "Demo test build" : "Stable version";
    box.classList.remove("hidden");
    box.append(el("div", "hint", `You're on the ${have === "demo" ? "Demo test build" : "Stable version"} (${ver}). Switching installs the newest ${label} over it and restarts Crate. Your projects, history and sign-in stay.`));
    const go = el("button", "btn", `Switch to the ${label} now`);
    const later = el("button", "btn ghost", "Later");
    later.onclick = () => box.classList.add("hidden");
    go.onclick = async () => {
      go.disabled = true;
      const prog = document.createElement("progress");
      prog.max = 1; prog.value = 0;
      const st = el("div", "hint", "Downloading…");
      box.append(prog, st);
      const ch = new TAURI.core.Channel();
      ch.onmessage = (m) => { if (m.total) prog.value = m.got / m.total; };
      try {
        const v = await TAURI.core.invoke("switch_channel", { channel: want, onEvent: ch });
        if (!v) { st.textContent = `You already have the newest ${label}.`; go.disabled = false; return; }
        st.textContent = `Installed Crate ${v}. Restarting…`;
        await TAURI.core.invoke("plugin:process|restart");
      } catch (err) {
        st.textContent = `Switch failed: ${err.message || err}`;
        go.disabled = false;
      }
    };
    box.append(el("div", "row", ""), go, later);
  };
  fetch("https://crate.evrytkn.com/updates/channel").then((r) => r.json()).then((j) => {
    $("set-channel").options[0].textContent = `Server default (${j.default})`;
  }).catch(() => {});
  TAURI.app?.getVersion?.().then((v) => ($("set-version").textContent = `You have Crate ${v}`)).catch(() => {});
  setTimeout(() => updater.check(), 4000);                // shortly after start
  setInterval(() => updater.check(), 6 * 60 * 60 * 1000); // and every 6 hours (Crate lives in the tray)
}

// ------------------------------------------------------------------ Discord Rich Presence
if (IS_DESKTOP) {
  if (settings.rpc === undefined) settings.rpc = true;
  if (settings.rpcNames === undefined) settings.rpcNames = true;
  const sendRpc = () => TAURI.core.invoke("presence_config", { enabled: !!settings.rpc, showNames: !!settings.rpcNames }).catch(() => {});
  $("set-rpc").checked = settings.rpc;
  $("set-rpc-names").checked = settings.rpcNames;
  $("set-rpc-names").disabled = !settings.rpc;
  $("set-rpc").onchange = (e) => { settings.rpc = e.target.checked; $("set-rpc-names").disabled = !settings.rpc; saveSettings(); sendRpc(); };
  $("set-rpc-names").onchange = (e) => { settings.rpcNames = e.target.checked; saveSettings(); sendRpc(); };
  sendRpc();
  const rpcStatus = () => TAURI.core.invoke("presence_status").then((t) => ($("set-rpc-status").textContent = t)).catch(() => {});
  $("open-settings").addEventListener("click", rpcStatus);
  setInterval(() => { if (!document.hidden && !$("settings").classList.contains("hidden")) rpcStatus(); }, 3000);
}

// ------------------------------------------------------------------ low power mode
// Blur (backdrop-filter) and animations are the heaviest things for WebView2 on
// older or integrated GPUs. Default: on for PCs with 4 or fewer CPU threads.
// on by itself for slower PCs: 4 threads or less, or 4 GB RAM or less (deviceMemory is rounded down)
if (settings.lowPower === undefined) settings.lowPower = (navigator.hardwareConcurrency || 8) <= 4 || (navigator.deviceMemory || 8) <= 4;
const applyLowPower = () => document.documentElement.classList.toggle("lowpower", !!settings.lowPower);
$("set-lowpower").checked = settings.lowPower;
$("set-seasonal").checked = settings.seasonal !== false;
$("set-seasonal").onchange = (e) => { settings.seasonal = e.target.checked; saveSettings(); applyTheme(settings.theme); };
$("set-lowpower").onchange = (e) => { settings.lowPower = e.target.checked; saveSettings(); applyLowPower(); };
applyLowPower();

// ------------------------------------------------------------------ boot
applyTheme(settings.theme);
