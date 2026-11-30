/* Crate Collab — web pages for shared projects.
 * Sign-in: /collab/login (Cloudflare Access, Google) puts a
 * Crate token in localStorage; every API call sends it as a Bearer token.
 */
"use strict";

const TOKEN_KEY = "crate.collab.token";
const $ = (id) => document.getElementById(id);
const el = (tag, cls, text) => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
};
const token = () => localStorage.getItem(TOKEN_KEY) || "";
let me = null;
let names = {};
let avatars = {}; // email → picture address

function toast(msg, ms = 3000) {
  const t = $("toast");
  t.textContent = msg;
  t.classList.remove("hidden");
  clearTimeout(toast.t);
  toast.t = setTimeout(() => t.classList.add("hidden"), ms);
}
let handles = {}; // email → username
const nameOf = (email) => names[email] || (email || "").split("@")[0];
const handleOf = (email) => (handles[email] ? "@" + handles[email] : "");
let checked = new Set(); // emails with a blue check

// ---- holiday look: 1 December – 6 January the site goes Christmas (Settings → Holiday look)
const HOLIDAY_KEY = "crate.collab.holiday"; // "auto" | "on" | "off"
const inChristmas = (d = new Date()) => d.getMonth() === 11 || (d.getMonth() === 0 && d.getDate() <= 6);
function applyHoliday() {
  const mode = localStorage.getItem(HOLIDAY_KEY) || "auto";
  const on = mode === "on" || (mode === "auto" && inChristmas());
  document.documentElement.classList.toggle("xmas", on);
  document.querySelector('meta[name="theme-color"]')?.setAttribute("content", on ? "#142a20" : "#18191c");
}
applyHoliday();
let golds = new Set(); // emails with a gold check (the owner's close friends)
/** A blue check for this person, or nothing. */
// Crate's own badges: shapes no social network uses, so a screenshot of a Crate
// profile can't pass for a platform's verified badge.
// Crate badges: diamond = check level, rounded square = role. 24×24, colours via CSS vars.
const D_OUT = '<rect x="2.6" y="2.6" width="18.8" height="18.8" rx="4.2" transform="rotate(45 12 12)"';
const D_IN = '<rect x="5.6" y="5.6" width="12.8" height="12.8" rx="3.4" transform="rotate(45 12 12)"';
const SQ_OUT = '<rect x="1.5" y="1.5" width="21" height="21" rx="6.5"';
const SQ_IN = '<rect x="4.2" y="4.2" width="15.6" height="15.6" rx="4.6"';
const svg = (inner) => `<svg viewBox="0 0 24 24" width="1em" height="1em" aria-hidden="true">${inner}</svg>`;
const BADGE_SVG = {
  verified: svg(`${D_OUT} fill="#ff7a1a"/><path d="M7.6 12.3l3 3 5.8-6" fill="none" stroke="#fff" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"/>`),
  friend: svg(`${D_OUT} fill="#ff7a1a"/>${D_IN} fill="#0b0b0c"/><path d="M8.9 12.2l2.2 2.2 4.1-4.3" fill="none" stroke="#ff7a1a" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/>`),
  vip: svg(`${D_OUT} fill="#ffd84a"/>${D_IN} fill="#0b0b0c"/><path d="M8.9 12.2l2.2 2.2 4.1-4.3" fill="none" stroke="#ffd84a" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/>`),
  mod: svg(`${SQ_OUT} fill="#56575b"/>${SQ_IN} fill="#0b0b0c"/><path fill="#fff" d="M15.9 7.3c-1.3-.5-2.9-.1-3.7 1.1-.6.8-.7 1.8-.4 2.7l-4 4.3c-.5.5-.5 1.3 0 1.7.5.5 1.2.4 1.7-.1l3.9-4.3c.9.3 1.9.1 2.7-.5 1.1-.9 1.5-2.4 1-3.7l-1.6 1.7-1.6-.4-.5-1.5z"/>`),
  admin: svg(`${SQ_OUT} fill="#56575b"/>${SQ_IN} fill="#0b0b0c"/><path fill="#fff" d="M15.9 7.3c-1.3-.5-2.9-.1-3.7 1.1-.6.8-.7 1.8-.4 2.7l-4 4.3c-.5.5-.5 1.3 0 1.7.5.5 1.2.4 1.7-.1l3.9-4.3c.9.3 1.9.1 2.7-.5 1.1-.9 1.5-2.4 1-3.7l-1.6 1.7-1.6-.4-.5-1.5z"/>`),
  donator: svg(`${SQ_OUT} fill="#ff7a1a"/>${SQ_IN} fill="#0b0b0c"/><g fill="#fff" shape-rendering="crispEdges"><rect x="5.2" y="8.6" width="13.6" height="1"/><rect x="5.6" y="9.6" width="5" height="1"/><rect x="6" y="10.6" width="4.2" height="1"/><rect x="6.6" y="11.6" width="3" height=".9"/><rect x="11.4" y="9.6" width="1.2" height="1"/><rect x="13.4" y="9.6" width="5" height="1"/><rect x="13.8" y="10.6" width="4.2" height="1"/><rect x="14.4" y="11.6" width="3" height=".9"/></g><g fill="#ff7a1a" shape-rendering="crispEdges"><rect x="6.6" y="9.6" width=".8" height=".8"/><rect x="8.2" y="9.6" width=".8" height=".8"/><rect x="7.4" y="10.6" width=".8" height=".8"/><rect x="14.4" y="9.6" width=".8" height=".8"/><rect x="16" y="9.6" width=".8" height=".8"/><rect x="15.2" y="10.6" width=".8" height=".8"/></g>`),
};
const BADGE_TITLE = {
  verified: "Checked by the server owner",
  friend: "Close friend of the server owner",
  vip: "VIP",
  mod: "Moderator",
  admin: "Admin",
  donator: "Supports Crate",
};
let badgeMap = {}; // email → ["vip"|"friend"|"verified", "mod", "donator"]
/** Someone's badges: one diamond (check / close friend / VIP) + role squares (mod, donator). */
function tick(email) {
  let list = badgeMap[email];
  if (!list) {
    // older server: only the check sets
    if (golds.has(email)) list = ["friend"];
    else if (checked.has(email)) list = ["verified"];
    else list = [];
  }
  if (!list.length) return document.createTextNode("");
  const wrap = el("span", "badges");
  for (const k of list) {
    if (!BADGE_SVG[k]) continue;
    const t = el("span", "tick b-" + k);
    t.innerHTML = BADGE_SVG[k];
    t.title = BADGE_TITLE[k];
    t.setAttribute("role", "img");
    t.setAttribute("aria-label", BADGE_TITLE[k]);
    wrap.append(t);
  }
  return wrap;
}
const initials = (s) => (s || "?").trim().slice(0, 1).toUpperCase();
/** Someone's profile picture, or the first letter of their name in a circle. */
function avatarOf(email, name, cls = "avatar") {
  const url = avatars[email];
  if (url) {
    const img = el("img", cls + " pic");
    img.src = url;
    img.alt = "";
    img.loading = "lazy";
    img.onerror = () => img.replaceWith(el("div", cls, initials(name)));
    return img;
  }
  return el("div", cls, initials(name));
}
function when(sec) {
  if (!sec) return "—";
  const d = Date.now() / 1000 - sec;
  if (d < 60) return "just now";
  if (d < 3600) return `${Math.floor(d / 60)} min ago`;
  if (d < 86400) return `${Math.floor(d / 3600)} h ago`;
  return new Date(sec * 1000).toLocaleDateString([], { day: "numeric", month: "short", year: "numeric" });
}
const fmtBytes = (b) => (b >= 1 << 30 ? (b / (1 << 30)).toFixed(1) + " GB" : b >= 1 << 20 ? (b / (1 << 20)).toFixed(1) + " MB" : Math.max(1, Math.round(b / 1024)) + " KB");

/** A storage bar: orange, amber past 80 %, red past 95 %. */
function meter(used, total) {
  const pct = total ? Math.min(100, (used / total) * 100) : 0;
  const m = el("div", "meter" + (pct > 95 ? " full" : pct > 80 ? " warn" : ""));
  m.setAttribute("role", "meter");
  m.setAttribute("aria-valuemin", "0");
  m.setAttribute("aria-valuemax", "100");
  m.setAttribute("aria-valuenow", String(Math.round(pct)));
  const f = el("div", "fill");
  f.style.width = pct.toFixed(1) + "%";
  m.append(f);
  return m;
}

// ------------------------------------------------------------------ API
async function api(method, path, body) {
  const res = await fetch("/collab/api" + path, {
    method,
    headers: { Authorization: `Bearer ${token()}`, ...(body ? { "Content-Type": "application/json" } : {}) },
    body: body ? JSON.stringify(body) : undefined,
  });
  if (res.status === 401) { signedOut(); throw new Error("Please sign in again"); }
  const j = await res.json().catch(() => ({}));
  if (!res.ok || j.ok === false) throw new Error(j.error || `Error ${res.status}`);
  return j;
}

/** Upload a file with progress (fetch has no upload progress). */
// Uploads over 16 MB go in 8 MB pieces (Cloudflare refuses single requests over 100 MB),
// paced to the speed the server asks for (rate_bps), so one big upload doesn't eat the
// whole line and the site stays usable. Pieces retry, and the server says where to resume.
const CHUNK = 8 * 1024 * 1024;
let uploadRate = 2_000_000; // bytes/s until the server tells us its setting
async function upload(path, file, onProgress) {
  if (!file || file.size <= 16 * 1024 * 1024) return uploadOnce("POST", path, file, onProgress);
  const id = [...crypto.getRandomValues(new Uint8Array(12))].map((b) => b.toString(16).padStart(2, "0")).join("");
  let off = 0, tries = 0;
  while (off < file.size) {
    const piece = file.slice(off, Math.min(off + CHUNK, file.size));
    const t0 = performance.now();
    try {
      const j = await uploadOnce("PUT", `/uploads/${id}?offset=${off}`, piece, (x) => onProgress && onProgress((off + x * piece.size) / file.size));
      off = j.size;
      tries = 0;
      if (j.rate_bps != null) uploadRate = j.rate_bps;
      // went faster than the set speed? breathe until this piece's share of time is used
      if (uploadRate > 0) {
        const wait = (piece.size / uploadRate) * 1000 - (performance.now() - t0);
        if (wait > 0) await new Promise((r) => setTimeout(r, wait));
      }
    } catch (e) {
      if (e.size != null) { off = e.size; continue; } // server is somewhere else: resume there
      if (++tries > 4) throw e;
      await new Promise((r) => setTimeout(r, 1500 * tries));
    }
  }
  onProgress && onProgress(1);
  return uploadOnce("POST", path + (path.includes("?") ? "&" : "?") + "chunked=" + id, null);
}

function uploadOnce(method, path, file, onProgress) {
  return new Promise((resolve, reject) => {
    const x = new XMLHttpRequest();
    x.open(method, "/collab/api" + path);
    x.setRequestHeader("Authorization", `Bearer ${token()}`);
    x.setRequestHeader("Content-Type", "application/octet-stream");
    x.upload.onprogress = (e) => e.lengthComputable && onProgress && onProgress(e.loaded / e.total);
    x.onload = () => {
      let j = {};
      try { j = JSON.parse(x.responseText); } catch {}
      if (x.status < 300 && j.ok !== false) return resolve(j);
      const e = new Error(j.error || (x.status === 413 ? "File is too big for one upload" : `Upload failed (${x.status})`));
      if (x.status === 409 && j.size != null) e.size = j.size;
      reject(e);
    };
    x.onerror = () => reject(new Error("Upload failed (network)"));
    x.send(file || "");
  });
}

/** Downloads go straight to the browser's own downloader through a signed link, so big
 * files don't sit in memory, can be paused/resumed, and the page stays usable meanwhile.
 * Falls back to the old way if the server is older. */
async function download(path, fileName, pid, hash) {
  if (pid && hash) {
    try {
      const j = await api("POST", `/projects/${pid}/play`, { hash, download: true, name: fileName });
      const a = document.createElement("a");
      a.href = j.url;
      a.download = fileName;
      document.body.append(a);
      a.click();
      a.remove();
      toast(`Downloading ${fileName} — see your browser's downloads`);
      return;
    } catch {}
  }
  toast(`Downloading ${fileName}…`, 10000);
  const res = await fetch("/collab/api" + path, { headers: { Authorization: `Bearer ${token()}` } });
  if (!res.ok) return toast("Download failed");
  const blob = await res.blob();
  const a = document.createElement("a");
  a.href = URL.createObjectURL(blob);
  a.download = fileName;
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 30000);
  toast(`Downloaded ${fileName}`);
}

// ------------------------------------------------------------------ sign in / out
function signedOut() {
  localStorage.removeItem(TOKEN_KEY);
  $("who").textContent = "";
  $("signout").classList.add("hidden");
  showAbout(false);
}

// ------------------------------------------------------------------ Ko-fi tip jar
// The server says which Ko-fi page (CRATE_KOFI); no page = no buttons.
var kofiName = null;
function setKofi(name) {
  if (!name || kofiName === name) return;
  kofiName = name;
  const url = `https://ko-fi.com/${encodeURIComponent(name)}`;
  for (const id of ["kofilink", "kofifoot"]) {
    const a = $(id);
    if (a) { a.href = url; a.classList.remove("hidden"); }
  }
}
fetch("/collab/api/health").then((r) => r.json()).then((j) => setKofi(j.kofi)).catch(() => {});

// ------------------------------------------------------------------ explainer (public, for friends)
let heroTimer = null;
let heroNames = null;
async function cycleHeroName() {
  clearInterval(heroTimer);
  if (!heroNames) {
    try {
      const r = await fetch("/collab/api/health");
      const j = await r.json();
      heroNames = Array.isArray(j.names) && j.names.length ? j.names : null;
    } catch (_) {}
    heroNames = heroNames || ["friends", "collaborators", "your team", "clients"];
  }
  const span = $("heroName");
  if (!span || heroNames.length < 2) return;
  if (matchMedia("(prefers-reduced-motion: reduce)").matches) { span.textContent = heroNames.join(" / "); return; }
  let i = 0;
  span.textContent = heroNames[0];
  heroTimer = setInterval(() => {
    const s = $("heroName");
    if (!s) { clearInterval(heroTimer); return; }
    s.classList.add("out");
    setTimeout(() => {
      i = (i + 1) % heroNames.length;
      s.textContent = heroNames[i];
      s.classList.remove("out");
    }, 280);
  }, 2400);
}
function showAbout(signedIn) {
  const app = $("app");
  app.innerHTML = "";
  const h = (tag, cls, html) => { const e = el(tag, cls); e.innerHTML = html; return e; };
  const cta = () => {
    const row = el("div", "row cta");
    if (signedIn) {
      const go = el("a", "btn accent", "Go to my projects →");
      go.href = "#/";
      row.append(go);
    } else {
      const b = el("a", "btn accent", "Sign in");
      b.href = "/collab/signin";
      row.append(b);
    }
    const d = el("a", "btn", "⤓ Download Crate for Windows");
    d.href = DOWNLOAD_URL;
    row.append(d);
    return row;
  };

  const hero = el("section", "hero");
  hero.append(h("h1", "", "Make music together with <span class='acc' id='heroName'>friends</span>"));
  hero.append(el("p", "lead", "Crate Collab is a shared workspace for producers and the people they work with: clients, collaborators and fellow artists. Every version of an FL Studio project is kept in one place, with clear notes on what changed, so files no longer travel back and forth by mail."));
  hero.append(cta());
  app.append(hero);
  cycleHeroName();

  const who = el("div", "who-for");
  for (const [t, d] of [
    ["For collaborators", "Work on the same project in turns. Each version is kept, the differences are shown, and missing plugins are solved with stems instead of guesswork."],
    ["For clients", "Follow the production as it progresses: every version with its notes. Give feedback and deliver your own parts, such as vocals or stems, directly to the project."],
  ]) {
    const c = el("div", "card");
    c.append(el("b", "", t), el("p", "dim", d));
    who.append(c);
  }
  app.append(who);

  app.append(el("h2", "", "How it works"));
  const how = el("div", "steps");
  for (const [n, t, d] of [
    ["1", "Share a project", "The project owner creates a shared project and adds the client or collaborator by @username or email."],
    ["2", "Send a version", "After saving in FL Studio, the version is sent to the project, either the project file alone or together with all of its samples. Earlier versions are kept, so nothing is overwritten."],
    ["3", "Review the changes", "Crate reads the project file and lists what changed between versions: tempo, plugins added or removed and new samples."],
    ["4", "Missing plugins", "Crate checks which plugins are installed on the receiving computer. For any that are missing, the owner can be asked for stems of exactly those channels."],
    ["5", "Receive the stems", "Requested stems are attached to the request and can be downloaded and placed in the project."],
  ]) {
    const c = el("div", "card step");
    c.append(el("div", "num", n), el("b", "", t), el("p", "dim", d));
    how.append(c);
  }
  app.append(how);

  app.append(el("h2", "", "Getting started"));
  const ol = el("ol", "start");
  ol.append(h("li", "", "<b>Sign in.</b> Use the button above to sign in with Google or Discord. If your account has not been granted access yet, your request is shown to the project owner, who approves it."));
  ol.append(h("li", "", `<b>Install Crate for Windows</b> (<a href="${DOWNLOAD_URL}">direct download</a>). Windows may show “Windows protected your PC / unknown publisher”; choose <i>More info → Run anyway</i>. No administrator rights are required.`));
  ol.append(h("li", "", "<b>Connect the app.</b> In Crate, open <b>Projects → Collab → Sign in</b> and use the same account. Your browser opens once to confirm."));
  ol.append(h("li", "", "<b>Open the shared project.</b> It appears under <i>Shared with you</i>. Select it and choose the folder where you keep your FL Studio projects."));
  app.append(ol);
  app.append(h("p", "dim", "Not on Windows? Everything except the automatic plugin check is also available in the browser: sign in, upload a project, and download versions and stems."));

  app.append(el("h2", "", "Frequently asked questions"));
  const faq = el("div", "faq");
  for (const [q, a] of [
    ["Are there any costs?", "Crate Collab is currently free to use. For client work, the fee is whatever was agreed with the producer for the project."],
    ["What if a collaborator uses Ableton or another DAW?", "An .flp file only opens in FL Studio, and there is no reliable conversion to Ableton. The dependable route is stems: open the project in Crate, select all channels and request stems. This produces one WAV per channel (plus MIDI on request), which works in Ableton, Logic and any other DAW. Bitwig can import .flp files directly, although third-party plugins will not sound the same."],
    ["Is FL Studio required?", "For full use, yes: Crate reads FL Studio project files (.flp) to show tempo, plugins and samples. Projects from other DAWs can be shared as well, without that detail."],
    ["Who can see a project?", "Only the people added to that project. Access to Crate Collab is granted by the server owner, and files are stored on a private server, not on a large public cloud."],
    ["What is uploaded?", "Only what is sent on purpose: a project version (with its samples when you choose “send with samples”), or stems for a request. Nothing else on your computer is uploaded."],
    ["Why does Windows show “unknown publisher”?", "The installer is not signed with a paid Microsoft certificate. Updates are signed with the developer's own key, and the app refuses any update that is not."],
    ["Does Crate update itself?", "Yes. When a new version is available, Crate offers “Install & restart”."],
    ["Is there a Mac version?", "Not yet. The browser version can be used in the meantime."],
  ]) {
    const d = el("details", "card");
    d.append(el("summary", "", q), el("p", "dim", a));
    faq.append(d);
  }
  app.append(faq);
  app.append(cta());
}

$("signout").onclick = () => signedOut();

// ------------------------------------------------------------------ app download + invites
const DOWNLOAD_URL = "/updates/windows";

function downloadBox() {
  const d = el("div", "dl");
  const a = el("a", "btn", "⤓ Download Crate for Windows");
  a.href = DOWNLOAD_URL;
  d.append(a);
  d.append(el("div", "dim small", "Windows 10/11 · installs without admin rights · updates itself. Windows may warn “unknown publisher”: click More info → Run anyway."));
  return d;
}

function inviteText(p) {
  const base = location.origin;
  return `Hey! I'd like to make music together in Crate 🎛️

1. Ask me to let you in (I add your Google email on the server).
2. Download the Crate app for Windows: ${base}${DOWNLOAD_URL}
   (Windows says "unknown publisher" → More info → Run anyway.)
3. In Crate → Projects → Collab → Sign in with Google (same account).
   Our project "${p.name}" shows up under "Shared with you".

No Windows? Use the web version: ${base}/collab/
How it works: ${base}/collab/#/about`;
}

// ------------------------------------------------------------------ router
async function route() {
  const hash = location.hash.replace(/^#\/?/, "");
  renderTabbar();
  if (hash === "about") {
    showAbout(!!token());
    toTop();
    return;
  }
  if (hash.startsWith("s/")) {
    // public project link: works signed in or not
    toTop();
    return showShared(hash.slice(2));
  }
  if (!token()) return signedOut();
  try {
    me = await api("GET", "/me");
    names = { ...names, ...me.names };
    avatars = { ...avatars, ...(me.avatars || {}) };
    if (me.avatar) avatars[me.email] = me.avatar;
    handles = { ...handles, ...(me.handles || {}) };
    for (const e of me.verified || []) checked.add(e);
    for (const e of me.gold || []) golds.add(e);
    Object.assign(badgeMap, me.badges || {});
    $("who").textContent = me.username ? `@${me.username}` : `${me.name || me.email}`;
    $("signout").classList.remove("hidden");
    $("demobadge")?.classList.toggle("hidden", !me.demo);
    if (me.demo) document.title = "Crate Collab (demo)";
    $("settingslink")?.classList.remove("hidden");
    $("peoplelink")?.classList.remove("hidden");
    $("librarylink")?.classList.remove("hidden");
    const adm = $("adminlink");
    if (adm) {
      adm.classList.toggle("hidden", !(me.owner || me.moderator));
      adm.textContent = me.waiting ? `Admin (${me.waiting})` : "Admin";
    }
  } catch (e) {
    return token() ? ($("app").innerHTML = `<div class="center">${e.message}</div>`) : undefined;
  }
  renderTabbar();
  const h = location.hash.replace(/^#\/?/, "");
  const [kind, id] = h.split("/");
  if (kind === "admin" && (me.owner || me.moderator)) return showAdmin();
  if (kind === "settings") return showSettings();
  if (kind === "people") return showPeople();
  if (kind === "library") return showLibrary(id);
  if (kind === "p" && id) return showProject(id);
  if (kind === "u" && id) return showPerson(decodeURIComponent(id));
  showHome();
}
window.addEventListener("hashchange", route);

// ------------------------------------------------------------------ iPhone / iPad tab bar
// Only in the iOS layout (html.ios, set in index.html when an iPhone or iPad opens the site).
const IOS = document.documentElement.classList.contains("ios");
/** Back to the top (in the Home Screen app the page scrolls inside body, not the window). */
function toTop() { window.scrollTo(0, 0); document.body.scrollTop = 0; }
const TAB_ICONS = {
  projects: '<path d="M4 6h16M4 12h16M4 18h10"/>',
  library: '<rect x="4" y="4" width="16" height="16" rx="3"/><circle cx="12" cy="12" r="3"/>',
  people: '<circle cx="9" cy="8" r="3.5"/><path d="M2.5 20c1-3.5 3.5-5 6.5-5s5.5 1.5 6.5 5"/><path d="M16 4.5a3.5 3.5 0 0 1 0 7M18 15c2 .6 3.2 2.2 3.7 5"/>',
  settings: '<circle cx="12" cy="8" r="4"/><path d="M4 21c1.5-4 4.5-6 8-6s6.5 2 8 6"/>',
  admin: '<path d="M12 3l8 3v6c0 4.5-3.4 8-8 9-4.6-1-8-4.5-8-9V6z"/>',
  about: '<circle cx="12" cy="12" r="9"/><path d="M12 11v6M12 7.5v.5"/>',
};
function renderTabbar() {
  if (!IOS) return;
  const bar = $("tabbar");
  const h = location.hash.replace(/^#\/?/, "").split("/")[0];
  const tabs = [["projects", "#/", "Projects"]];
  if (me) tabs.push(["library", "#/library", "Library"], ["people", "#/people", "People"], ["settings", "#/settings", "Profile"]);
  if (me && (me.owner || me.moderator)) tabs.push(["admin", "#/admin", "Admin"]);
  tabs.push(["about", "#/about", "About"]);
  const active = { "": "projects", p: "projects", library: "library", u: "people", people: "people", settings: "settings", admin: "admin", about: "about" }[h] || "projects";
  bar.innerHTML = "";
  for (const [k, href, label] of tabs) {
    const a = el("a", "tab" + (k === active ? " on" : ""));
    a.href = href;
    a.innerHTML = `<svg viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${TAB_ICONS[k]}</svg>`;
    a.append(el("span", "", label));
    if (k === "admin" && me && me.waiting) a.append(el("b", "tab-badge", String(me.waiting)));
    bar.append(a);
  }
}
if (IOS) window.addEventListener("hashchange", () => { renderTabbar(); toTop(); });

// ------------------------------------------------------------------ home = my profile
function projectCard(p) {
  const c = el("div", "card proj");
  c.append(el("b", "", p.name));
  const m = el("div", "meta");
  m.append(el("span", "", `${p.versions} version${p.versions === 1 ? "" : "s"}`));
  m.append(el("span", "", when(p.last)));
  if (p.open_requests) m.append(el("span", "", `${p.open_requests} stem request${p.open_requests > 1 ? "s" : ""}`));
  c.append(m);
  const who = [p.owner, ...p.members].map(nameOf).join(", ");
  c.append(el("div", "meta", who));
  c.onclick = () => (location.hash = `#/p/${p.id}`);
  return c;
}

function showHome() {
  const app = $("app");
  app.innerHTML = "";
  const prof = el("div", "profile");
  prof.append(avatarOf(me.email, me.name || me.email));
  const info = el("div");
  const myH = el("h1", "", me.name || me.email);
  myH.append(tick(me.email));
  info.append(myH);
  info.append(el("div", "dim", `${me.username ? "@" + me.username + " · " : ""}${me.since ? "collabing since " + when(me.since) : me.email}`));
  const edit = el("a", "btn small ghost", "Edit profile");
  edit.href = "#/settings";
  edit.style.marginTop = "10px";
  edit.style.display = "inline-flex";
  info.append(edit);
  if (me.storage && me.storage.quota && me.storage.used / me.storage.quota > 0.8) {
    info.append(el("div", "small warn-text", `Storage almost full: ${fmtBytes(me.storage.used)} of ${fmtBytes(me.storage.quota)}`));
  }
  prof.append(info);
  app.append(prof);

  app.append(el("h2", "", "Made together with"));
  const chips = el("div", "chips");
  const together = Object.entries(me.together || {}).sort((a, b) => b[1] - a[1]);
  if (!together.length) chips.append(el("span", "dim", "Nobody yet. Start a project and add someone by @username or email."));
  for (const [email, n] of together) {
    const ch = el("span", "chip", nameOf(email));
    ch.append(tick(email));
    ch.title = handleOf(email);
    ch.append(el("span", "n", n));
    ch.onclick = () => (location.hash = `#/u/${encodeURIComponent(email)}`);
    chips.append(ch);
  }
  app.append(chips);

  app.append(el("h2", "", `Projects (${me.projects.length})`));
  const grid = el("div", "grid");
  for (const p of [...me.projects].sort((a, b) => (b.last || 0) - (a.last || 0))) grid.append(projectCard(p));
  app.append(grid);

  if (IOS) {
    // On iPhone/iPad: no Windows download, but "Add to Home Screen" for the app feel
    if (!navigator.standalone) {
      app.append(el("h2", "", "Crate on your home screen"));
      app.append(el("div", "card dim", "Tap Share ⬆︎ in Safari, then “Add to Home Screen”. Crate then opens full screen like an app."));
    }
  } else {
    app.append(el("h2", "", "Crate app"));
    app.append(downloadBox());
  }

  app.append(el("h2", "", "New project"));
  const form = el("div", "card");
  const r1 = el("div", "row");
  const nm = el("input");
  nm.type = "text";
  nm.placeholder = "Project name, e.g. WANNA_DROP_THAT collab";
  r1.append(nm);
  const r2 = el("div", "row");
  r2.style.marginTop = "8px";
  const mem = el("input");
  mem.type = "text";
  mem.placeholder = "Collaborators: @username or Google email, comma separated";
  const go = el("button", "btn accent", "Create");
  r2.append(mem, go);
  go.onclick = async () => {
    try {
      const { project } = await api("POST", "/projects", { name: nm.value, members: mem.value.split(",").map((s) => s.trim()).filter(Boolean) });
      location.hash = `#/p/${project.id}`;
    } catch (e) { toast(e.message); }
  };
  form.append(r1, r2);
  app.append(form);
}

// ------------------------------------------------------------------ settings
/** Make a square 256 px picture from the chosen file (centre crop), as WebP or JPEG. */
function squarePicture(file) {
  return new Promise((resolve, reject) => {
    const url = URL.createObjectURL(file);
    const img = new Image();
    img.onload = () => {
      const size = 256, side = Math.min(img.naturalWidth, img.naturalHeight);
      const cv = document.createElement("canvas");
      cv.width = cv.height = size;
      const g = cv.getContext("2d");
      g.imageSmoothingQuality = "high";
      g.drawImage(img, (img.naturalWidth - side) / 2, (img.naturalHeight - side) / 2, side, side, 0, 0, size, size);
      URL.revokeObjectURL(url);
      cv.toBlob((b) => (b && b.type === "image/webp" ? resolve(b) : cv.toBlob((j) => (j ? resolve(j) : reject(new Error("Couldn't read that picture"))), "image/jpeg", 0.88)), "image/webp", 0.88);
    };
    img.onerror = () => { URL.revokeObjectURL(url); reject(new Error("That file isn't a picture this browser can open")); };
    img.src = url;
  });
}

function settingsSection(title, hint) {
  const sec = el("section", "card set-sec");
  sec.append(el("h2", "", title));
  if (hint) sec.append(el("div", "dim small", hint));
  return sec;
}

function showSettings() {
  const app = $("app");
  app.innerHTML = "";
  const back = el("a", "dim", "← My projects");
  back.href = "#/";
  app.append(back);
  const head = el("div", "pl-head");
  head.append(el("div", "eyebrow", "Settings"), el("h1", "", "Your profile"));
  app.append(head);
  const wrap = el("div", "settings");
  app.append(wrap);

  // ---- picture
  const pic = settingsSection("Profile picture", "Shown next to your name on projects, comments and the people list. Square works best; we crop it to the middle.");
  const pr = el("div", "row pic-row");
  const preview = avatarOf(me.email, me.name || me.email, "avatar big");
  const file = el("input");
  file.type = "file";
  file.accept = "image/png,image/jpeg,image/webp";
  file.id = "picfile";
  file.className = "visually-hidden";
  const choose = el("label", "btn small accent", me.avatar ? "Change picture" : "Upload picture");
  choose.htmlFor = "picfile";
  choose.tabIndex = 0;
  choose.onkeydown = (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); file.click(); } };
  file.onchange = async () => {
    const f = file.files && file.files[0];
    if (!f) return;
    if (f.size > 20 * 1024 * 1024) return toast("That picture is over 20 MB. Pick a smaller one.", 5000);
    try {
      const blob = await squarePicture(f);
      const res = await fetch("/collab/api/me/avatar", { method: "POST", headers: { Authorization: `Bearer ${token()}`, "Content-Type": blob.type }, body: blob });
      const j = await res.json().catch(() => ({}));
      if (!res.ok || j.ok === false) throw new Error(j.error || `Upload failed (${res.status})`);
      me.avatar = j.avatar;
      avatars[me.email] = j.avatar;
      toast("New profile picture saved");
      showSettings();
    } catch (e) { toast(e.message, 5000); }
    file.value = "";
  };
  pr.append(preview, file, choose);
  if (me.avatar) {
    const rm = el("button", "btn small ghost", "Remove");
    rm.onclick = async () => {
      try { await api("DELETE", "/me/avatar"); me.avatar = null; delete avatars[me.email]; toast("Picture removed"); showSettings(); } catch (e) { toast(e.message); }
    };
    pr.append(rm);
  }
  pic.append(pr);
  wrap.append(pic);

  // ---- names
  const nm = settingsSection("Name", "Your display name is what everyone sees. Your @username is how people add you to a project.");
  const nr = el("div", "row username-row");
  const nl = el("label", "dim", "Display name");
  nl.htmlFor = "dname";
  const ni = el("input");
  ni.id = "dname"; ni.value = me.display || ""; ni.maxLength = 40; ni.placeholder = me.name || ""; ni.autocomplete = "off";
  const nb = el("button", "btn small", "Save");
  ni.oninput = () => { nb.disabled = ni.value.trim() === (me.display || ""); };
  ni.oninput();
  nb.onclick = async () => {
    try {
      const r = await api("POST", "/me/name", { name: ni.value });
      names[me.email] = r.name;
      toast(ni.value.trim() ? `People now see you as ${r.name}` : "Back to your normal name");
      route();
    } catch (e) { toast(e.message, 5000); }
  };
  nr.append(nl, ni, nb);
  const ur = el("div", "row username-row");
  const ul = el("label", "dim", "Username @");
  ul.htmlFor = "uname";
  const ui = el("input");
  ui.id = "uname"; ui.value = me.username || ""; ui.maxLength = 20; ui.spellcheck = false; ui.autocomplete = "off";
  const ub = el("button", "btn small", "Save");
  const valid = (v) => /^[a-z0-9][a-z0-9_.]{2,19}$/.test(v.replace(/^@/, "").toLowerCase());
  ui.oninput = () => { ub.disabled = !valid(ui.value) || ui.value.replace(/^@/, "").toLowerCase() === me.username; };
  ui.oninput();
  ub.onclick = async () => {
    try {
      const r = await api("POST", "/me/username", { username: ui.value });
      me.username = r.username;
      handles[me.email] = r.username;
      toast(`You're @${r.username} now. People can add you with that.`);
      route();
    } catch (e) { toast(e.message, 5000); }
  };
  ur.append(ul, ui, ub);
  nm.append(nr, ur, el("div", "dim small", "Usernames: 3–20 letters, numbers, _ or ."));
  wrap.append(nm);

  // ---- blue check
  if (me.has_check) {
    const gold = golds.has(me.email) || me.gold_given;
    const ck = settingsSection("Your badges", me.owner ? "Owners always have a check and the wrench. Give people a check, close friend, VIP, donator or moderator badge on their profile." : "Given by the server owner. You can hide your badges if you'd rather not show them.");
    const cr = el("label", "row check");
    const cb = el("input");
    cb.type = "checkbox";
    cb.checked = !me.hide_check;
    cb.onchange = async () => {
      try { await api("POST", "/me/check", { hide: !cb.checked }); me.hide_check = !cb.checked; if (cb.checked) { checked.add(me.email); if (me.gold_given) golds.add(me.email); } else { checked.delete(me.email); golds.delete(me.email); delete badgeMap[me.email]; } toast(cb.checked ? "Your check shows again" : "Your check is hidden"); }
      catch (e) { toast(e.message); cb.checked = !cb.checked; }
    };
    cr.append(cb, document.createTextNode(" Show my badges"));
    ck.append(cr);
    // owners pick their own colour: normal or gold
    if (me.owner) {
      const gr = el("label", "row check");
      const gb = el("input");
      gb.type = "checkbox";
      gb.checked = !!me.gold_given;
      gb.onchange = async () => {
        try {
          await api("POST", `/people/${encodeURIComponent(me.email)}/verified`, { verified: true, gold: gb.checked });
          me.gold_given = gb.checked;
          if (gb.checked && !me.hide_check) golds.add(me.email); else golds.delete(me.email);
          delete badgeMap[me.email];
          toast(gb.checked ? "You show the close-friend diamond now" : "Back to your normal check");
          route();
        } catch (e) { toast(e.message); gb.checked = !gb.checked; }
      };
      gr.append(gb, document.createTextNode(" Show the close-friend diamond"));
      ck.append(gr);
    }
    wrap.append(ck);
  }

  // ---- Discord
  if (me.discord_on) {
    const dc = settingsSection("Discord", "Link your Discord account to sign in with Discord too.");
    const dr = el("div", "row");
    if (me.discord) {
      dr.append(el("span", "", `Linked: ${me.discord}`));
      const un = el("button", "btn small ghost", "Unlink");
      un.onclick = async () => {
        if (!confirm(`Unlink Discord ${me.discord}?`)) return;
        try { await api("DELETE", "/me/discord"); route(); } catch (e) { toast(e.message); }
      };
      dr.append(un);
    } else {
      const ln = el("button", "btn small discord", "Link Discord");
      ln.onclick = async () => {
        try { const r = await api("POST", "/me/discord"); location.href = r.url; } catch (e) { toast(e.message); }
      };
      dr.append(ln);
    }
    dc.append(dr);
    wrap.append(dc);
  }

  // ---- storage
  if (me.storage) {
    const { used, quota } = me.storage;
    const sg = settingsSection("Storage", "Projects you own: every version and stem in them, also what friends upload into them.");
    sg.append(el("div", "", quota ? `${fmtBytes(used || 0)} of ${fmtBytes(quota)} used` : `${fmtBytes(used || 0)} used · no limit`));
    if (quota) sg.append(meter(used, quota));
    if (quota && used / quota > 0.95) sg.append(el("div", "small warn-text", "Full: new uploads to your projects are paused. Ask the server owner for more space."));
    wrap.append(sg);
  }

  // ---- holiday look (this browser only)
  const hol = settingsSection("Holiday look", "From 1 December to 6 January Crate Collab dresses up for Christmas. This only changes how the site looks in this browser.");
  const hs = el("select");
  hs.id = "holiday";
  for (const [v, t] of [["auto", "Automatic (1 Dec – 6 Jan)"], ["on", "Always Christmas"], ["off", "Off"]]) {
    const o = el("option", "", t);
    o.value = v;
    hs.append(o);
  }
  hs.value = localStorage.getItem(HOLIDAY_KEY) || "auto";
  hs.onchange = () => { localStorage.setItem(HOLIDAY_KEY, hs.value); applyHoliday(); };
  hol.append(hs);
  wrap.append(hol);

  // ---- layout (only offered on touch screens)
  if (navigator.maxTouchPoints > 0) {
    const ly = settingsSection("Layout", "iPhone and iPad get the app layout with the tab bar at the bottom. Switch here if you prefer the full website.");
    const ls = el("select");
    ls.id = "uilayout";
    for (const [v, t] of [["", "Automatic"], ["ios", "App layout"], ["desktop", "Full website"]]) {
      const o = el("option", "", t);
      o.value = v;
      ls.append(o);
    }
    ls.value = localStorage.getItem("crate.collab.ui") || "";
    ls.onchange = () => {
      if (ls.value) localStorage.setItem("crate.collab.ui", ls.value);
      else localStorage.removeItem("crate.collab.ui");
      location.reload();
    };
    ly.append(ls);
    wrap.append(ly);
  }

  // ---- account
  const ac = settingsSection("Account");
  ac.append(el("div", "", me.email));
  if (me.since) ac.append(el("div", "dim small", `On Crate since ${when(me.since)}`));
  const so = el("button", "btn small ghost", "Sign out");
  so.style.marginTop = "10px";
  so.onclick = () => $("signout").click();
  ac.append(so);
  wrap.append(ac);
}

// ------------------------------------------------------------------ contact book
/** A short invite for someone who isn't on Crate yet (for mail). */
function plainInvite() {
  const base = location.origin;
  return `Hey! I'd like to make music together in Crate, the app I use to share FL Studio projects, versions and stems.

1. Sign in on the web: ${base}/collab/ (Google or Discord)
2. Windows app (optional): ${base}${DOWNLOAD_URL}
   (Windows says "unknown publisher" → More info → Run anyway.)

How it works: ${base}/collab/#/about`;
}

async function showPeople() {
  const app = $("app");
  app.innerHTML = '<div class="center dim">Loading…</div>';
  let j;
  try { j = await api("GET", "/contacts"); } catch (e) { app.innerHTML = ""; app.append(el("div", "center", e.message)); return; }
  for (const e of j.verified || []) checked.add(e);
  for (const e of j.gold || []) golds.add(e);
  Object.assign(badgeMap, j.badges || {});
  for (const c of j.contacts) if (c.avatar) avatars[c.email] = c.avatar;
  app.innerHTML = "";
  const back = el("a", "dim", "← My projects");
  back.href = "#/";
  app.append(back);
  const head = el("div", "pl-head");
  head.append(el("div", "eyebrow", "People"), el("h1", "", "Your contacts"));
  head.append(el("div", "dim", "Everyone you make music with, plus people you want to invite. Mail them, add them to a project or open their profile."));
  app.append(head);

  // add someone
  const add = el("div", "card admin-add");
  add.append(el("h3", "", "Add a contact"));
  const row = el("div", "row contact-add");
  const em = el("input"); em.type = "email"; em.placeholder = "Email (or @username)"; em.setAttribute("aria-label", "Email or @username");
  const nm = el("input"); nm.type = "text"; nm.placeholder = "Name"; nm.maxLength = 60; nm.setAttribute("aria-label", "Name");
  const nt = el("input"); nt.type = "text"; nt.placeholder = "Note, e.g. vocalist, mix client"; nt.maxLength = 200; nt.setAttribute("aria-label", "Note");
  const go = el("button", "btn accent small", "Save");
  go.onclick = async () => {
    if (!em.value.trim()) return toast("Fill in an email or @username");
    try { await api("POST", "/contacts", { email: em.value, name: nm.value, note: nt.value }); toast("Saved"); showPeople(); } catch (e) { toast(e.message, 5000); }
  };
  row.append(em, nm, nt, go);
  add.append(row);
  app.append(add);

  if (!j.contacts.length) {
    app.append(el("div", "center dim", "Nobody here yet. Add someone above, or start a project with them."));
    return;
  }
  const search = el("input");
  search.type = "search"; search.placeholder = `Search ${j.contacts.length} contact${j.contacts.length === 1 ? "" : "s"}…`; search.className = "contact-search";
  search.setAttribute("aria-label", "Search contacts");
  app.append(search);
  const list = el("div", "contact-list");
  app.append(list);

  const card = (c) => {
    const r = el("div", "card contact");
    r.dataset.find = [c.name, c.email, c.username, c.discord, c.note].join(" ").toLowerCase();
    const top = el("div", "contact-top");
    top.append(avatarOf(c.email, c.name || c.email, "av"));
    const t = el("div", "pt");
    const n = el("b", "", c.name || c.email.split("@")[0]);
    n.append(tick(c.email));
    t.append(n);
    const bits = [];
    if (c.username) bits.push("@" + c.username);
    bits.push(c.email);
    if (c.discord) bits.push("Discord " + c.discord);
    t.append(el("span", "vs", bits.join(" · ")));
    top.append(t);
    top.append(el("span", "tag" + (c.on_crate ? " on" : ""), c.on_crate ? (c.projects ? `${c.projects} project${c.projects > 1 ? "s" : ""} together` : "on Crate") : "not on Crate yet"));
    r.append(top);
    if (c.note) r.append(el("div", "note", c.note));

    const acts = el("div", "row contact-acts");
    const mail = el("a", "btn small", "Mail");
    const subject = c.on_crate ? "Crate" : "Make music together in Crate";
    mail.href = `mailto:${encodeURIComponent(c.email)}?subject=${encodeURIComponent(subject)}&body=${encodeURIComponent(c.on_crate ? `Hey ${c.name || ""},\n\n` : plainInvite())}`;
    acts.append(mail);
    // add them to one of your projects
    const free = (j.my_projects || []).filter((p) => !p.members.includes(c.email));
    if (free.length) {
      const sel = el("select");
      sel.setAttribute("aria-label", `Project to add ${c.name || c.email} to`);
      sel.append(new Option("Add to project…", ""));
      for (const p of free) sel.append(new Option(p.name, p.id));
      sel.onchange = async () => {
        if (!sel.value) return;
        const pname = sel.options[sel.selectedIndex].text;
        try { await api("POST", `/projects/${sel.value}/members`, { email: c.email }); toast(`${c.name || c.email} is in "${pname}" now`); showPeople(); }
        catch (e) { toast(e.message, 5000); sel.value = ""; }
      };
      acts.append(sel);
    }
    // owners: let someone in who isn't on Crate yet
    if (me.owner && !c.on_crate) {
      const lt = el("button", "btn small", "Let in");
      lt.title = "Allow this email to sign in (as a friend); then send them a mail";
      lt.onclick = async () => {
        try { await api("POST", "/admin/people", { email: c.email, status: "allowed", role: "friend" }); toast(`${c.email} can sign in now. Send them a mail!`); } catch (e) { toast(e.message, 5000); }
      };
      acts.append(lt);
    }
    if (c.projects) {
      const pr = el("a", "btn small ghost", "Profile");
      pr.href = `#/u/${encodeURIComponent(c.email)}`;
      acts.append(pr);
    }
    if (c.saved) {
      const ed = el("button", "btn small ghost", "Edit");
      ed.onclick = () => { em.value = c.email; nm.value = c.name || ""; nt.value = c.note || ""; em.focus(); toTop(); };
      const rm = el("button", "btn small ghost", "Remove");
      rm.onclick = async () => {
        if (!confirm(`Remove ${c.name || c.email} from your contacts?`)) return;
        try { await api("DELETE", `/contacts/${encodeURIComponent(c.email)}`); showPeople(); } catch (e) { toast(e.message); }
      };
      acts.append(ed, rm);
    } else {
      const sv = el("button", "btn small ghost", "Add note");
      sv.onclick = () => { em.value = c.email; nm.value = c.name || ""; nt.value = ""; nt.focus(); toTop(); };
      acts.append(sv);
    }
    r.append(acts);
    return r;
  };
  for (const c of j.contacts) list.append(card(c));
  search.oninput = () => {
    const q = search.value.trim().toLowerCase();
    for (const r of list.children) r.classList.toggle("hidden", !!q && !r.dataset.find.includes(q));
  };
}

// ------------------------------------------------------------------ someone's profile
async function showPerson(email) {
  const app = $("app");
  app.innerHTML = '<div class="center dim">Loading…</div>';
  let p;
  try { p = await api("GET", `/people/${encodeURIComponent(email)}`); }
  catch (e) { app.innerHTML = ""; app.append(el("div", "center", e.message)); return; }
  app.innerHTML = "";
  const prof = el("div", "profile");
  if (p.avatar) avatars[p.email] = p.avatar;
  prof.append(avatarOf(p.email, p.name));
  const info = el("div");
  const ph = el("h1", "", p.name);
  if (p.verified) checked.add(p.email); else checked.delete(p.email);
  if (p.gold) golds.add(p.email); else golds.delete(p.email);
  if (p.badges) badgeMap[p.email] = p.badges;
  ph.append(tick(p.email));
  info.append(ph);
  if (p.can_verify && !p.can_badge) {
    // moderators: only the plain check
    const vr = el("div", "row check-btns");
    const has = !!p.verified;
    const b = el("button", "btn small" + (has ? " ghost" : ""), has ? "Remove check" : "Give check");
    b.onclick = async () => {
      try { await api("POST", `/people/${encodeURIComponent(p.email)}/verified`, { verified: !has }); showPerson(email); }
      catch (e) { toast(e.message, 5000); }
    };
    vr.append(b);
    vr.style.marginTop = "10px";
    info.append(vr);
  }
  if (p.can_badge && p.can_verify) {
    // one diamond (none / check / close friend / VIP) + role badges
    const level = p.vip_given ? "vip" : p.gold_given ? "friend" : p.verified ? "verified" : "none";
    const vr = el("div", "row check-btns");
    const sel = el("select");
    for (const [v, t] of [["none", "No check"], ["verified", "Check"], ["friend", "Close friend"], ["vip", "VIP"]]) {
      const o = el("option", "", t);
      o.value = v;
      sel.append(o);
    }
    sel.value = level;
    const role = (label, on) => {
      const l = el("label", "row check");
      const cb = el("input");
      cb.type = "checkbox";
      cb.checked = on;
      l.append(cb, document.createTextNode(" " + label));
      return [l, cb];
    };
    const [dl, dcb] = role("Donator", !!p.donator);
    const [ml, mcb] = role("Moderator", !!p.moderator);
    const save = async () => {
      const v = sel.value;
      try {
        await api("POST", `/people/${encodeURIComponent(p.email)}/verified`, { verified: v !== "none", gold: v === "friend", vip: v === "vip", donator: dcb.checked, moderator: mcb.checked });
        showPerson(email);
      } catch (e) { toast(e.message); }
    };
    sel.onchange = save;
    dcb.onchange = save;
    mcb.onchange = save;
    vr.append(sel, dl, ml);
    vr.style.marginTop = "10px";
    info.append(vr);
  }
  info.append(el("div", "dim", `${p.username ? "@" + p.username + " · " : ""}${p.since ? "on Crate since " + when(p.since) : ""}${p.last_seen ? " · last seen " + when(p.last_seen) : ""}`));
  prof.append(info);
  app.append(prof);
  app.append(el("h2", "", `Projects you made together (${p.projects.length})`));
  const grid = el("div", "grid");
  for (const pr of p.projects) grid.append(projectCard(pr));
  app.append(grid);
}

// ------------------------------------------------------------------ project
/** What changed from one version's .flp to the next. */
function diffFlp(prev, cur) {
  const out = [];
  if (!prev || !cur) return out;
  if (prev.tempo && cur.tempo && Math.abs(prev.tempo - cur.tempo) > 0.001) out.push(["chg", `BPM ${+prev.tempo.toFixed(2)} → ${+cur.tempo.toFixed(2)}`]);
  const sd = (a = [], b = []) => {
    const A = new Set(a.map((x) => x.toLowerCase())), B = new Set(b.map((x) => x.toLowerCase()));
    return [b.filter((x) => !A.has(x.toLowerCase())), a.filter((x) => !B.has(x.toLowerCase()))];
  };
  const [pa, pr] = sd(prev.plugins, cur.plugins);
  pa.forEach((x) => out.push(["add", `+ ${x}`]));
  pr.forEach((x) => out.push(["del", `− ${x}`]));
  const [sa, sr] = sd(prev.samples, cur.samples);
  if (sa.length) out.push(["add", `+ ${sa.length} sample${sa.length > 1 ? "s" : ""}`]);
  if (sr.length) out.push(["del", `− ${sr.length} sample${sr.length > 1 ? "s" : ""}`]);
  return out;
}

const open = new Set();
let curHasDiscord = false; // the open project has a Discord channel

async function showProject(id) {
  const app = $("app");
  let j;
  try { j = await api("GET", `/projects/${id}`); }
  catch (e) { app.innerHTML = ""; app.append(el("div", "center", e.message)); return; }
  const p = j.project;
  names = { ...names, ...j.names };
  avatars = { ...avatars, ...(j.avatars || {}) };
  handles = { ...handles, ...(j.handles || {}) };
  for (const e of j.verified || []) checked.add(e);
  for (const e of j.gold || []) golds.add(e);
  Object.assign(badgeMap, j.badges || {});
  const isOwner = p.owner === j.me;
  curHasDiscord = !!j.has_discord;
  app.innerHTML = "";

  // ---- header
  const back = el("a", "dim", "← My projects");
  back.href = "#/";
  app.append(back);
  const head = el("div", "pl-head");
  const h = el("h1", "", p.name);
  const latestV = p.versions[p.versions.length - 1];
  const sub = [`${p.versions.length} version${p.versions.length === 1 ? "" : "s"}`, `${[p.owner, ...p.members].length} people`];
  if (latestV?.flp?.tempo) sub.unshift(`${+latestV.flp.tempo.toFixed(2)} BPM`);
  head.append(el("div", "eyebrow", "Project"), h, el("div", "meta", sub.join(" · ")));
  app.append(head);

  const layout = el("div", "pl");
  const left = el("aside", "pl-left");
  const mid = el("section", "pl-mid");
  const right = el("aside", "pl-right");
  layout.append(left, mid, right);
  app.append(layout);

  // ---- left: versions
  if (!(id in picked) || !p.versions.some((v) => v.n === picked[id])) picked[id] = latestV?.n;
  left.append(el("h3", "", `Versions`));
  if (!p.versions.length) left.append(el("div", "dim small", "No versions yet. Upload the first one."));
  const vl = el("div", "vlist");
  for (let i = p.versions.length - 1; i >= 0; i--) {
    const v = p.versions[i];
    const openReqs = p.requests.filter((r) => r.version === v.n && !r.done).length;
    const b = el("button", "vrow" + (v.n === picked[id] ? " on" : ""));
    const title = el("span", "vt");
    title.append(el("b", "", v.note || v.file.replace(/\.[^.]+$/, "")));
    const by = el("span", "vs", `${v.by === j.me ? "You" : nameOf(v.by)} · ${when(v.at)}`);
    title.append(by);
    b.append(el("span", "vn", `v${v.n}`), title);
    if (openReqs) b.append(el("span", "vc", String(openReqs)));
    b.title = openReqs ? `${openReqs} open stem request${openReqs > 1 ? "s" : ""}` : "";
    b.onclick = () => { picked[id] = v.n; showProject(id); };
    vl.append(b);
  }
  left.append(vl);

  // ---- middle: tabs (Versions | Release)
  const tab = projTab[id] || "versions";
  const tabs = el("div", "ptabs");
  for (const [k, label] of [["versions", "Versions"], ["release", "Release"]]) {
    const t = el("button", "ptab" + (k === tab ? " on" : ""), label);
    t.onclick = () => { projTab[id] = k; showProject(id); };
    tabs.append(t);
  }
  if (p.release?.date) {
    const st = releaseState(p.release.date, p.release.status);
    tabs.append(el("span", "rel-pill " + st.cls, st.label));
  }
  mid.append(tabs);
  if (tab === "release") {
    mid.append(releaseView(p, versionQueue(p), { editable: true, sharedUrl: p.share ? `${location.origin}/collab/#/s/${p.share}` : "" }));
  }
  // ---- the picked version, then upload a new one
  const idx = tab === "versions" ? p.versions.findIndex((v) => v.n === picked[id]) : -1;
  if (idx >= 0) {
    const v = p.versions[idx];
    open.add(`${p.id}#${v.n}`);
    const item = versionItem(p, v, p.versions[idx - 1], idx === p.versions.length - 1, j.me);
    item.classList.add("big");
    const hd = item.querySelector(".ver-head");
    if (hd) hd.onclick = null;
    mid.append(item);
  }
  const up = el("div", "card upcard");
  up.append(el("h3", "", "Upload a new version"));
  const drop = el("div", "drop", "Drop your .flp, or a .zip with the .flp and its samples (FL: File → Export → Zipped loop package), or click to pick it");
  const file = el("input");
  file.type = "file";
  file.accept = ".flp,.als,.rpp,.zip";
  file.className = "hidden";
  const note = el("input");
  note.type = "text";
  note.placeholder = "What did you change? (optional)";
  note.style.width = "100%";
  note.style.marginTop = "8px";
  const prog = el("progress");
  prog.max = 1;
  prog.value = 0;
  prog.className = "hidden";
  drop.onclick = () => file.click();
  drop.ondragover = (e) => { e.preventDefault(); drop.classList.add("over"); };
  drop.ondragleave = () => drop.classList.remove("over");
  const send = async (f) => {
    if (!f) return;
    prog.classList.remove("hidden");
    try {
      const q = new URLSearchParams({ file: f.name, note: note.value });
      const r = await upload(`/projects/${id}/versions?${q}`, f, (x) => (prog.value = x));
      toast(`Uploaded as v${r.version.n}`);
      picked[id] = r.version.n;
      showProject(id);
    } catch (e) { toast(e.message); prog.classList.add("hidden"); }
  };
  drop.ondrop = (e) => { e.preventDefault(); drop.classList.remove("over"); send(e.dataTransfer.files[0]); };
  file.onchange = () => send(file.files[0]);
  up.append(drop, file, note, prog);
  if (tab === "versions") mid.append(up);

  // ---- right: people, sending from the server, stem requests
  right.append(el("h3", "", "People"));
  const plist = el("div", "plist");
  for (const m of [p.owner, ...p.members]) {
    const row = el("div", "prow");
    row.append(avatarOf(m, nameOf(m), "av"));
    const t = el("span", "pt");
    const nm = el("b", "", nameOf(m));
    nm.append(tick(m));
    t.append(nm, el("span", "vs", [handleOf(m), m === p.owner ? "owner" : ""].filter(Boolean).join(" · ") || m));
    row.append(t);
    row.title = m;
    row.onclick = () => (location.hash = `#/u/${encodeURIComponent(m)}`);
    if (isOwner && m !== p.owner) {
      const x = el("button", "btn icon", "✕");
      x.title = `Remove ${nameOf(m)} from this project`;
      x.setAttribute("aria-label", x.title);
      x.onclick = async (e) => {
        e.stopPropagation();
        if (!confirm(`Remove ${nameOf(m)} from this project?`)) return;
        try { await api("DELETE", `/projects/${id}/members/${encodeURIComponent(m)}`); showProject(id); } catch (err) { toast(err.message); }
      };
      row.append(x);
    }
    plist.append(row);
  }
  right.append(plist);
  if (isOwner) {
    const em = el("input");
    em.type = "text";
    em.spellcheck = false;
    em.placeholder = "@username or Google email";
    em.setAttribute("aria-label", "Add someone");
    const b = el("button", "btn small", "Add");
    const addIt = async () => {
      try { await api("POST", `/projects/${id}/members`, { email: em.value }); showProject(id); } catch (e) { toast(e.message); }
    };
    b.onclick = addIt;
    em.onkeydown = (e) => { if (e.key === "Enter") addIt(); };
    const add = el("div", "row");
    add.append(em, b);
    const inv = el("button", "btn small wide", "Copy invite message");
    inv.title = "A ready-to-send message with the app download and web link";
    inv.onclick = async () => {
      const t = inviteText(p);
      try { await navigator.clipboard.writeText(t); toast("Invite copied — paste it in WhatsApp/Discord"); }
      catch { prompt("Copy this:", t); }
    };
    right.append(add, inv);
  } else {
    const leave = el("button", "btn small ghost", "Leave project");
    leave.onclick = async () => {
      if (!confirm(`Leave “${p.name}”? You won't see it anymore (the owner can add you again).`)) return;
      try { await api("DELETE", `/projects/${id}/members/${encodeURIComponent(j.me)}`); location.hash = "#/"; } catch (e) { toast(e.message); }
    };
    right.append(leave);
  }

  if (isOwner) right.append(publicCard(p));
  if (isOwner) right.append(discordCard(id, j.discord_channel));
  if (me && me.share) right.append(await shareCard(id));

  const reqs = [...p.requests].reverse();
  right.append(el("h3", "", `Stem requests${reqs.filter((r) => !r.done).length ? " · " + reqs.filter((r) => !r.done).length + " open" : ""}`));
  if (!reqs.length) right.append(el("div", "dim small", "None yet. Tick channels on a version to ask for stems."));
  for (const r of reqs) right.append(requestCard(p, r));
}

// ------------------------------------------------------------------ admin panel (owners)
const STATUS_LABEL = { pending: "Waiting", allowed: "Allowed", blocked: "Blocked", uplink: "Via user directory", owner: "Owner" };

async function showAdmin() {
  const app = $("app");
  app.innerHTML = '<div class="center dim">Loading…</div>';
  let j;
  let st = null;
  try {
    [j, st] = await Promise.all([api("GET", "/admin/people"), api("GET", "/admin/storage").catch(() => null)]);
  } catch (e) { app.innerHTML = ""; app.append(el("div", "center", e.message)); return; }
  app.innerHTML = "";
  const back = el("a", "dim", "← My projects");
  back.href = "#/";
  app.append(back);
  const head = el("div", "pl-head");
  head.append(el("div", "eyebrow", "Admin"), el("h1", "", "Who can use Crate"));
  head.append(el("div", "dim", "People who try to sign in without access wait here. Let them in as a friend, client, collaborator or team member, or block them."));
  app.append(head);
  if (st) app.append(storageCard(st));

  const set = async (email, body) => {
    try { await api("POST", "/admin/people", { email, ...body }); showAdmin(); } catch (e) { toast(e.message, 5000); }
  };
  const roleSelect = (cur, onchange) => {
    const sel = el("select");
    sel.setAttribute("aria-label", "Role");
    for (const r of j.roles) sel.append(new Option(r ? r[0].toUpperCase() + r.slice(1) : "No role", r));
    sel.value = cur || "";
    sel.onchange = () => onchange(sel.value);
    return sel;
  };

  // add someone up front
  const add = el("div", "card admin-add");
  add.append(el("h3", "", "Let someone in"));
  const row = el("div", "row");
  const em = el("input");
  em.type = "text";
  em.placeholder = "Their Google email (or @username)";
  em.setAttribute("aria-label", "Email or username");
  let role = "friend";
  const rs = roleSelect(role, (v) => (role = v));
  const go = el("button", "btn accent small", "Allow");
  go.onclick = () => em.value.trim() && set(em.value.trim(), { status: "allowed", role });
  row.append(em, rs, go);
  add.append(row, el("div", "dim small", "They can sign in right away with Google (or Discord with that email). Then add them to a project."));
  app.append(add);

  const groups = [
    ["pending", "Waiting for you"],
    ["allowed", "Allowed"],
    ["uplink", "Via user directory"],
    ["owner", "Owners"],
    ["blocked", "Blocked"],
  ];
  for (const [st, title] of groups) {
    const rows = j.people.filter((p) => p.status === st);
    if (!rows.length) continue;
    app.append(el("h2", "", `${title} (${rows.length})`));
    const list = el("div", "admin-list");
    for (const p of rows) {
      const r = el("div", "admin-row" + (st === "pending" ? " waiting" : ""));
      if (p.avatar) avatars[p.email] = p.avatar;
      r.append(avatarOf(p.email, p.name || p.email, "av"));
      const t = el("div", "pt");
      const nm = el("b", "", p.name || p.email.split("@")[0]);
      if (p.gold) golds.add(p.email);
      if (p.verified) checked.add(p.email);
      if (p.badges) badgeMap[p.email] = p.badges;
      if (p.verified || p.gold || (p.badges && p.badges.length)) nm.append(tick(p.email));
      t.append(nm);
      const bits = [p.email];
      if (p.username) bits.push("@" + p.username);
      if (p.discord) bits.push("Discord " + p.discord);
      if (st === "pending" && p.asked) bits.push(`asked ${when(p.asked)}${p.via ? " via " + p.via : ""}`);
      else if (p.last_seen) bits.push(`seen ${when(p.last_seen)}`);
      if (p.projects) bits.push(`${p.projects} project${p.projects > 1 ? "s" : ""}`);
      t.append(el("span", "vs", bits.join(" · ")));
      r.append(t);
      const acts = el("div", "admin-acts");
      if (st !== "owner") {
        acts.append(roleSelect(p.role, (v) => set(p.email, { role: v, status: st === "pending" || st === "uplink" ? undefined : st })));
        if (st === "pending") {
          const ok = el("button", "btn accent small", "Let in");
          ok.onclick = () => set(p.email, { status: "allowed" });
          const no = el("button", "btn small ghost", "Block");
          no.onclick = () => set(p.email, { status: "blocked" });
          acts.append(ok, no);
        } else if (st === "blocked") {
          const un = el("button", "btn small", "Unblock");
          un.onclick = () => set(p.email, { status: "allowed" });
          const fg = el("button", "btn small ghost", "Forget");
          fg.title = "Remove from this list; if they try again they'll be waiting again";
          fg.onclick = () => set(p.email, { status: "remove" });
          acts.append(un, fg);
        } else {
          const bl = el("button", "btn small ghost", "Block");
          bl.onclick = () => { if (confirm(`Block ${p.name || p.email}? They lose access right away.`)) set(p.email, { status: "blocked" }); };
          acts.append(bl);
        }
        const prof = el("a", "btn small ghost", "Profile");
        prof.href = `#/u/${encodeURIComponent(p.email)}`;
        acts.append(prof);
      }
      r.append(acts);
      list.append(r);
    }
    app.append(list);
  }
}

/** Admin: the server's disk, Crate's share of it, and everyone's storage. */
function storageCard(st) {
  const box = el("div", "card storage");
  box.append(el("h3", "", "Storage"));
  if (st.disk) {
    const used = st.disk.total - st.disk.free;
    const row = el("div", "st-row");
    row.append(el("span", "", `Disk: ${fmtBytes(used)} of ${fmtBytes(st.disk.total)}`), el("span", "dim", `${fmtBytes(st.disk.free)} free`));
    box.append(row, meter(used, st.disk.total));
    if (st.disk.free < st.disk.total * 0.15) {
      box.append(el("div", "small warn-text", `Getting full. Uploads stop when less than ${fmtBytes(st.reserve)} is left: add a bigger disk or volume, or lower people's storage.`));
    }
  }
  const sum = [`Crate files: ${fmtBytes(st.collab)}`, st.default_quota ? `everyone gets ${fmtBytes(st.default_quota)} unless you set more` : "no storage limit for anyone (set CRATE_QUOTA_GB)"];
  box.append(el("div", "dim small", sum.join(" · ")));
  if (st.orphans) {
    const row = el("div", "st-row");
    row.append(el("span", "dim small", `${st.orphans} unused file${st.orphans > 1 ? "s" : ""} on disk (${fmtBytes(st.orphan_bytes)}), left over from removed or failed uploads`));
    const clean = el("button", "btn small", "Clean up");
    clean.onclick = async () => {
      try { const r = await api("POST", "/admin/storage/cleanup"); toast(`Removed ${r.removed} file(s), ${fmtBytes(r.freed)} freed`); showAdmin(); } catch (e) { toast(e.message, 5000); }
    };
    row.append(clean);
    box.append(row);
  }
  const list = el("div", "st-people");
  for (const p of st.people.filter((p) => p.used > 0 || p.custom != null)) {
    const r = el("div", "st-person");
    const t = el("div", "st-who");
    t.append(el("b", "", p.name || p.email.split("@")[0]), el("span", "dim small", ` ${p.projects} project${p.projects === 1 ? "" : "s"}`));
    r.append(t);
    const use = el("div", "st-use");
    use.append(el("span", "small", p.quota ? `${fmtBytes(p.used)} of ${fmtBytes(p.quota)}` : `${fmtBytes(p.used)} · no limit`));
    if (p.quota) use.append(meter(p.used, p.quota));
    r.append(use);
    if (!p.owner) {
      const set = el("div", "st-set");
      const inp = el("input");
      inp.type = "number"; inp.min = "0"; inp.step = "1"; inp.inputMode = "decimal";
      inp.placeholder = st.default_quota ? String(+(st.default_quota / (1 << 30)).toFixed(2)) : "∞";
      inp.value = p.custom == null ? "" : String(+(p.custom / 1024).toFixed(3));
      inp.setAttribute("aria-label", `Storage for ${p.name || p.email} in GB (empty = default, 0 = no limit)`);
      const save = el("button", "btn small", "Set GB");
      save.onclick = async () => {
        const v = inp.value.trim();
        try { await api("POST", "/admin/storage/quota", { email: p.email, gb: v === "" ? null : Number(v) }); toast("Storage updated"); showAdmin(); } catch (e) { toast(e.message, 5000); }
      };
      set.append(inp, save);
      r.append(set);
    }
    list.append(r);
  }
  if (list.childElementCount) box.append(list);
  else box.append(el("div", "dim small", "Nobody has uploaded anything yet."));
  box.append(el("div", "dim small", "GB field: empty = default, 0 = no limit. What friends upload into someone's project counts for the project's owner."));
  return box;
}

/** Owner: a read-only public link (versions + bounces, no downloads) for teachers, fans, labels. */
// ------------------------------------------------------------------ release tab
// Everything about putting the track out: cover-style header, final master, the
// details (date, label, ISRC/UPC, mastering), store links, the music video and credits.
var projTab = {};

const STATUS = { "in progress": ["In progress", "wip"], mixing: ["Mixing", "mix"], mastered: ["Mastered", "mast"], released: ["Released", "out"] };
const todayStr = () => new Date().toISOString().slice(0, 10);
/** Library status of a project: a release date that has passed always counts as released. */
function projStatus(r) {
  if (r?.date && r.date <= todayStr()) return "released";
  return STATUS[r?.status] ? r.status : "in progress";
}
function releaseState(date, status) {
  const st = date && date > todayStr() && (!status || status === "in progress") ? null : projStatus({ date, status });
  if (!st) return { label: "UPCOMING", cls: "soon" };
  const [label, cls] = STATUS[st];
  return { label: label.toUpperCase(), cls };
}
const coverUrl = (hash) => (hash ? `/collab/api/covers/${hash}` : "");

function fmtDate(d) {
  if (!d) return "";
  const t = new Date(d + "T12:00:00");
  return isNaN(t) ? d : t.toLocaleDateString(undefined, { day: "numeric", month: "long", year: "numeric" });
}

/** Cover art square: the picture, or a placeholder; members can upload/replace it. */
function coverBox(p, editable, big) {
  const r = p.release || {};
  const c = el("div", "rel-cover" + (big ? " big" : "") + (r.cover ? " has" : ""));
  if (r.cover) {
    const img = el("img");
    img.src = coverUrl(r.cover);
    img.alt = `Cover of ${r.title || p.name}`;
    img.loading = "lazy";
    c.append(img);
  } else {
    c.append(el("span", "rel-cover-txt", editable ? "No cover yet" : (r.title || p.name).slice(0, 2).toUpperCase()));
  }
  if (!editable) return c;
  const pick = el("input");
  pick.type = "file";
  pick.accept = "image/jpeg,image/png,image/webp";
  pick.className = "hidden";
  const b = el("button", "rel-cover-btn", r.cover ? "Change cover" : "＋ Upload cover");
  b.title = "JPG, PNG or WebP, square (3000×3000 for stores), up to 15 MB";
  b.onclick = (e) => { e.stopPropagation(); pick.click(); };
  pick.onchange = async () => {
    const f = pick.files[0];
    if (!f) return;
    if (f.size > 15 * 1024 * 1024) return toast("That picture is over 15 MB");
    b.disabled = true;
    b.textContent = "Uploading…";
    try { await uploadOnce("PUT", `/projects/${p.id}/cover`, f); toast("Cover saved"); showProject(p.id); }
    catch (e) { toast(e.message, 5000); b.disabled = false; b.textContent = "Try again"; }
  };
  c.append(b, pick);
  if (r.cover) {
    const rm = el("button", "rel-cover-rm", "✕");
    rm.title = "Remove the cover";
    rm.onclick = async (e) => {
      e.stopPropagation();
      if (!confirmTwice(rm, "Sure?")) return;
      try { await api("DELETE", `/projects/${p.id}/cover`); showProject(p.id); } catch (err) { toast(err.message); }
    };
    c.append(rm);
  }
  return c;
}

/** The release page (project tab, Library and public link):
 * cover + facts + store links, then the music video and the versions (★ = the release). */
function releaseView(p, queue, opts = {}) {
  const r = p.release || {};
  const wrap = el("div", "rel2");
  if (opts.editing) { const f = el("div", "card rel"); wrap.append(releaseForm(p, f)); return wrap; }
  const st = releaseState(r.date, r.status);
  const latestTempo = [...(p.versions || [])].reverse().find((v) => v.flp?.tempo || v.tempo);
  const bpm = r.bpm || (latestTempo ? String(Math.round(latestTempo.flp?.tempo || latestTempo.tempo)) : "");

  const hero = el("div", "rel-hero");
  hero.append(coverBox(p, opts.editable, true));
  const info = el("div", "rel-info");
  info.append(el("span", "rel-pill " + st.cls, st.label), el("h2", "", r.title || p.name));
  const by = [r.artists, r.label].filter(Boolean).join(" · ");
  if (by) info.append(el("div", "rel-artists", by));
  const dl = el("dl", "rel-dl");
  const row = (k, v, mono) => { if (!v) return; dl.append(el("dt", "", k)); dl.append(el("dd", mono ? "mono" : "", v)); };
  row("Release date", fmtDate(r.date));
  row("ISRC · UPC", [r.isrc, r.upc].filter(Boolean).join(" · "), true);
  row("Genre · BPM · key", [r.genre, bpm, r.key].filter(Boolean).join(" · "));
  row("Mastered by", r.mastered_by);
  row("Credits", r.credits);
  if (dl.children.length) info.append(dl);
  const btns = el("div", "rel-btns");
  const mi = r.master ? queue.findIndex((x) => x.vn === r.master) : 0;
  if (queue.length) {
    const play = el("button", "btn accent", `▶ ${r.date && r.date <= todayStr() ? "Play the release" : "Final master"} (v${queue[Math.max(0, mi)].vn})`);
    play.onclick = () => playItem(queue, Math.max(0, mi));
    btns.append(play);
    if (opts.editable) {
      // the final master with title, artists, ISRC, cover… written into the file
      const dl = el("button", "rel-store", "⤓ Download with tags");
      dl.title = "The final master with the release info and cover art inside the file, ready for a distributor or your library";
      dl.onclick = async () => {
        dl.disabled = true;
        try {
          const j = await api("POST", `/projects/${p.id}/play`, { hash: queue[Math.max(0, mi)].hash, download: true, tagged: true });
          location.href = j.url;
        } catch (e) { toast(e.message, 5000); }
        setTimeout(() => (dl.disabled = false), 2000);
      };
      btns.append(dl);
    }
  }
  (r.links || []).forEach((l, i) => {
    const a = el("a", "rel-store" + (i === 0 && !queue.length ? " first" : ""), l.name || "Link");
    if (l.url) { a.href = l.url; a.target = "_blank"; a.rel = "noopener"; }
    btns.append(a);
  });
  if (opts.sharedUrl || (r.links || []).length) {
    const share = el("button", "rel-store", "Copy links");
    share.onclick = async () => {
      const text = [r.title || p.name, opts.sharedUrl, ...(r.links || []).map((l) => `${l.name}: ${l.url}`)].filter(Boolean).join("\n");
      try { await navigator.clipboard.writeText(text); toast("Links copied"); } catch { toast(text, 8000); }
    };
    btns.append(share);
  }
  if (opts.editable) {
    const ed = el("button", "rel-store", p.release ? "Edit release info" : "＋ Add release info");
    ed.onclick = () => wrap.replaceWith(releaseView(p, queue, { ...opts, editing: true }));
    btns.append(ed);
  }
  info.append(btns);
  hero.append(info);
  wrap.append(hero);

  const cards = el("div", "rel-cards");
  // music video: script/notes + the link (videos aren't stored in Crate)
  const mv = el("div", "rel-card");
  mv.append(el("h3", "", "Music video"));
  if (r.video_note) {
    const sc = el("div", "rel-script");
    sc.append(el("div", "rel-script-tag", "SCRIPT · NOTES"), el("div", "", r.video_note));
    mv.append(sc);
  }
  const vl = el(r.video ? "a" : "div", "rel-video");
  if (r.video) { vl.href = r.video; vl.target = "_blank"; vl.rel = "noopener"; }
  const th = el("span", "th");
  th.innerHTML = '<svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M7 4.5v15l13-7.5z"/></svg>';
  const t = el("span", "t");
  t.append(el("b", "", r.video ? "Watch the video" : "No video yet"), el("span", "small dim", r.video ? r.video.replace(/^https?:\/\//, "").slice(0, 48) : "Add a YouTube / Vimeo link: link only, not stored in Crate"));
  vl.append(th, t);
  mv.append(vl);
  cards.append(mv);

  // versions, newest first; the final master is marked
  const vc = el("div", "rel-card");
  vc.append(el("h3", "", "Versions"));
  const masterN = r.master || queue[0]?.vn;
  const vs = [...(p.versions || [])].reverse();
  for (const v of vs.slice(0, 8)) {
    const isM = v.n === masterN && v.audio;
    const line = el("div", "rel-ver" + (isM ? " master" : ""));
    if (v.audio) {
      const pb = el("button", "rel-ver-play", "▶");
      pb.title = `Play v${v.n}`;
      pb.onclick = () => playItem(queue, queue.findIndex((x) => x.vn === v.n));
      line.append(pb);
    }
    line.append(el("b", "", `v${v.n}`), el("span", "lbl", v.note || (v.file || "").replace(/\.[^.]+$/, "")));
    if (isM) line.append(el("span", "tag ok", "★ release"));
    else if ((v.stems || []).length) line.append(el("span", "tag", `${v.stems.length} stems`));
    vc.append(line);
  }
  if (vs.length > 8) vc.append(el("div", "small dim", `+ ${vs.length - 8} older`));
  if (!vs.length) vc.append(el("div", "small dim", "No versions yet."));
  cards.append(vc);
  wrap.append(cards);
  if (!p.release && opts.editable) wrap.append(el("div", "dim small", "Tip: fill in the release info and upload a cover; your public link shows it too."));
  return wrap;
}

// ------------------------------------------------------------------ library
var libFilter = "all";
async function showLibrary(sel) {
  const app = $("app");
  app.innerHTML = "";
  const list = [...(me.projects || [])].sort((a, b) => (b.last || 0) - (a.last || 0));
  const page = el("div", "lib");
  const left = el("section", "lib-left");
  left.append(el("h1", "", "Library"));
  const fil = el("div", "lib-filters");
  fil.setAttribute("role", "group");
  fil.setAttribute("aria-label", "Filter by status");
  for (const [k, label] of [["all", "All"], ["in progress", "In progress"], ["mixing", "Mixing"], ["mastered", "Mastered"], ["released", "Released"]]) {
    const n = k === "all" ? list.length : list.filter((p) => (p.status || "in progress") === k).length;
    const b = el("button", "lib-f" + (k === libFilter ? " on" : ""), `${label} ${n}`);
    b.onclick = () => { libFilter = k; showLibrary(sel); };
    fil.append(b);
  }
  left.append(fil);
  const grid = el("div", "lib-grid");
  const shown = list.filter((p) => libFilter === "all" || (p.status || "in progress") === libFilter);
  if (!sel && shown.length) sel = shown[0].id;
  for (const p of shown) {
    const a = el("a", "lib-card" + (p.id === sel ? " on" : ""));
    a.href = `#/library/${p.id}`;
    const cov = el("div", "lib-cover");
    if (p.cover) { const img = el("img"); img.src = coverUrl(p.cover); img.alt = ""; img.loading = "lazy"; cov.append(img); }
    else cov.append(el("span", "", "No cover yet"));
    const [label, cls] = STATUS[p.status] || STATUS["in progress"];
    const meta = el("div", "lib-meta");
    meta.append(el("span", "st " + cls, label), el("span", "dim", `${p.versions} version${p.versions === 1 ? "" : "s"}`));
    a.append(cov, el("b", "", p.title || p.name), meta);
    grid.append(a);
  }
  if (!shown.length) grid.append(el("div", "dim", list.length ? "Nothing with this status." : "No projects yet."));
  left.append(grid);
  const right = el("section", "lib-right");
  page.append(left, right);
  app.append(page);
  if (!sel) return;
  right.append(el("div", "dim", "Loading…"));
  try {
    const j = await api("GET", `/projects/${sel}`);
    names = { ...names, ...j.names };
    const p = j.project;
    right.innerHTML = "";
    const open = el("a", "dim small", `Open the project →`);
    open.href = `#/p/${p.id}`;
    right.append(releaseView(p, versionQueue(p), { editable: true, sharedUrl: p.share ? `${location.origin}/collab/#/s/${p.share}` : "" }), open);
  } catch (e) { right.innerHTML = ""; right.append(el("div", "dim", e.message)); }
}

/** A version's stems as a collapsible stack you can play together. */
function stemsSection(pid, v, title, editable) {
  const box = el("div", "stems-sec");
  if ((v.stems || []).length && window.stemStack) {
    box.append(stemStack({
      key: `${pid}#${v.n}`,
      title,
      stems: v.stems.map((s) => ({ name: s.name, peaks: s.peaks || [], duration: s.duration || 0, url: () => playUrl(pid, s.hash) })),
      onPlay: () => { try { player.audio.pause(); } catch (_) {} },
    }));
  }
  if (!editable) return box;
  const pick = el("input");
  pick.type = "file";
  pick.multiple = true;
  pick.accept = "audio/*,.mp3,.wav,.flac,.m4a,.ogg,.aif,.aiff";
  pick.className = "hidden";
  const b = el("button", "btn small", (v.stems || []).length ? "＋ Add / replace stems" : "🎚 Add stems");
  b.title = "FL: File → Export → WAV, tick “Split mixer tracks”. Pick all the files; same name = replaced.";
  const prog = el("progress");
  prog.max = 1;
  prog.className = "hidden";
  b.onclick = () => pick.click();
  pick.onchange = async () => {
    const files = [...pick.files];
    if (!files.length) return;
    b.disabled = true;
    prog.classList.remove("hidden");
    let i = 0;
    try {
      for (const f of files) {
        b.textContent = `Stem ${++i} / ${files.length}…`;
        const a = await analyse(f);
        await upload(`/projects/${pid}/versions/${v.n}/stems?${new URLSearchParams({ name: f.name, duration: a.duration, peaks: a.peaks })}`, f, (x) => (prog.value = (i - 1 + x) / files.length));
      }
      toast(`${files.length} stem${files.length > 1 ? "s" : ""} added to v${v.n}`);
      showProject(pid);
    } catch (e) { toast(e.message, 6000); b.disabled = false; b.textContent = "Try again"; prog.classList.add("hidden"); }
  };
  const row = el("div", "row");
  row.append(b, pick, prog);
  if ((v.stems || []).length) {
    const rm = el("button", "btn small ghost", "Remove stems");
    rm.onclick = async () => {
      if (!confirmTwice(rm, "Remove all? Tap again")) return;
      try { await api("DELETE", `/projects/${pid}/versions/${v.n}/stems`); showProject(pid); } catch (e) { toast(e.message); }
    };
    row.append(rm);
  }
  box.append(row);
  return box;
}

function releaseForm(p, box) {
  const r = p.release || {};
  box.classList.add("rel-form");
  box.append(el("h3", "", "Release info"));
  const f = {};
  const field = (k, label, ph, type = "text") => {
    const w = el("label", "rel-field");
    const i = el(type === "area" ? "textarea" : "input");
    if (type !== "area") i.type = type;
    i.value = r[k] ?? "";
    i.placeholder = ph || "";
    f[k] = i;
    w.append(el("span", "", label), i);
    return w;
  };
  const grid = el("div", "rel-grid");
  grid.append(
    field("title", "Title", p.name), field("artists", "Artists", "You & …"),
    field("genre", "Genre", "Hardstyle"), field("key", "Key", "F# minor"),
    field("bpm", "BPM", "150"), field("date", "Release date", "", "date"),
    field("label", "Label", "Your label"), field("mastered_by", "Mastered by", ""),
    field("isrc", "ISRC", "BE-XXX-26-00001"), field("upc", "UPC", ""),
  );
  box.append(grid);
  const ss = el("select");
  for (const [k, [label]] of Object.entries(STATUS)) ss.append(new Option(label, k));
  ss.value = STATUS[r.status] ? r.status : "in progress";
  const sw = el("label", "rel-field");
  sw.append(el("span", "", "Status (a release date that has passed counts as Released)"), ss);
  box.append(sw);
  // final master: a version with a bounce
  const withAudio = [...p.versions].reverse().filter((v) => v.audio);
  const ms = el("select");
  ms.append(new Option("Newest version with a bounce", ""));
  for (const v of withAudio) ms.append(new Option(`v${v.n} · ${v.audio.name}`, String(v.n)));
  ms.value = r.master ? String(r.master) : "";
  const mw = el("label", "rel-field");
  mw.append(el("span", "", "Final master"), ms);
  box.append(mw);
  // store links: one per line "Name https://…"
  const links = el("textarea");
  links.rows = 3;
  links.placeholder = "Spotify https://open.spotify.com/…\nBeatport https://www.beatport.com/…";
  links.value = (r.links || []).map((l) => `${l.name} ${l.url}`.trim()).join("\n");
  const lw = el("label", "rel-field");
  lw.append(el("span", "", "Store links (one per line: name, then the link)"), links);
  box.append(lw, field("video", "Music video link", "https://youtu.be/…", "url"), field("video_note", "Video script / notes", "0:00 Night city, slow push-in…", "area"), field("credits", "Credits", "Vocals: …\nArtwork: …", "area"));
  const row = el("div", "row");
  const save = el("button", "btn", "Save");
  const cancel = el("button", "btn ghost", "Cancel");
  cancel.onclick = () => showProject(p.id);
  save.onclick = async () => {
    const body = {};
    for (const [k, i] of Object.entries(f)) body[k] = i.value;
    body.master = ms.value ? +ms.value : null;
    body.status = ss.value;
    body.links = links.value.split("\n").map((l) => l.trim()).filter(Boolean).map((l) => {
      const m = l.match(/^(.*?)\s*(https?:\/\/\S+)\s*$/);
      return m ? { name: m[1].replace(/[:\-–]\s*$/, "").trim() || "Link", url: m[2] } : { name: l, url: "" };
    });
    save.disabled = true;
    try { await api("PUT", `/projects/${p.id}/release`, body); toast("Release info saved"); showProject(p.id); }
    catch (e) { toast(e.message, 6000); save.disabled = false; }
  };
  row.append(save, cancel);
  box.append(row);
  return box;
}

function publicCard(p) {
  const box = el("div", "card share-card");
  box.append(el("h3", "", "Public link"));
  const url = p.share ? `${location.origin}/collab/#/s/${p.share}` : "";
  if (!p.share) {
    box.append(el("div", "dim small", "Anyone with the link can see the versions, notes, plugins and samples, and listen to the bounces. No sign-in, no downloads."));
    const on = el("button", "btn small", "Make a public link");
    on.onclick = async () => {
      try { await api("POST", `/projects/${p.id}/public`, { on: true }); toast("Public link made"); showProject(p.id); }
      catch (e) { toast(e.message); }
    };
    box.append(on);
    return box;
  }
  const inp = el("input");
  inp.value = url;
  inp.readOnly = true;
  inp.onclick = () => inp.select();
  const row = el("div", "row");
  const copy = el("button", "btn small", "Copy link");
  copy.onclick = async () => { try { await navigator.clipboard.writeText(url); toast("Link copied"); } catch { inp.select(); } };
  const open = el("a", "btn small ghost", "Open");
  open.href = url;
  open.target = "_blank";
  const off = el("button", "btn small ghost", "Turn off");
  off.title = "The link stops working; making a new one gives a different link";
  off.onclick = async () => {
    if (!confirmTwice(off, "Sure? Tap again")) return;
    try { await api("POST", `/projects/${p.id}/public`, { on: false }); toast("Public link turned off"); showProject(p.id); }
    catch (e) { toast(e.message); }
  };
  row.append(copy, open, off);
  const o = p.share_opts || {};
  const bits = [o.locked ? "🔒 password" : "", o.downloads ? "downloads on" : "", o.newest ? "newest version only" : "", o.expires ? `until ${new Date(o.expires * 1000).toLocaleDateString()}` : ""].filter(Boolean);
  box.append(inp, row, el("div", "dim small", (bits.length ? bits.join(" · ") + ". " : "") + "Bounces play for anyone with this link. Add a bounce to each version you want them to hear."));
  if (p.owner === (me && me.email)) box.append(shareSettings(p));
  box.append(insightsBox(p));
  return box;
}

/** Owner: password, downloads and expiry for the public link. */
function shareSettings(p) {
  const o = p.share_opts || {};
  const det = el("details", "share-settings");
  det.append(el("summary", "small", "Link settings: password, downloads, expiry"));
  const pw = el("input");
  pw.type = "password";
  pw.autocomplete = "new-password";
  pw.placeholder = o.locked ? "New password (empty = keep)" : "Password (optional)";
  pw.setAttribute("aria-label", "Password for the link");
  const rmPw = el("label", "check small");
  const rmCb = el("input");
  rmCb.type = "checkbox";
  rmPw.append(rmCb, el("span", "", " Remove the password"));
  if (!o.locked) rmPw.classList.add("hidden");
  const dl = el("label", "check small");
  const dlCb = el("input");
  dlCb.type = "checkbox";
  dlCb.checked = !!o.downloads;
  dl.append(dlCb, el("span", "", " Listeners may download the bounces"));
  const nw = el("label", "check small");
  const nwCb = el("input");
  nwCb.type = "checkbox";
  nwCb.checked = !!o.newest;
  nw.append(nwCb, el("span", "", " Show only the newest version"));
  const exp = el("select");
  exp.setAttribute("aria-label", "Link stops working");
  const day = 86400, now = Math.floor(Date.now() / 1000);
  for (const [v, t] of [["keep", o.expires ? `Keeps working until ${new Date(o.expires * 1000).toLocaleDateString()}` : "Keeps working (no end date)"], ["0", "No end date"], [String(day), "Stops after 1 day"], [String(7 * day), "Stops after 7 days"], [String(30 * day), "Stops after 30 days"]]) {
    const op = el("option", "", t);
    op.value = v;
    exp.append(op);
  }
  const save = el("button", "btn small accent", "Save link settings");
  save.onclick = async () => {
    const body = { downloads: dlCb.checked, newest: nwCb.checked };
    if (rmCb.checked) body.password = "";
    else if (pw.value.trim()) body.password = pw.value;
    body.expires = exp.value === "keep" ? o.expires || null : exp.value === "0" ? null : now + Number(exp.value);
    save.disabled = true;
    try { await api("PUT", `/projects/${p.id}/public/settings`, body); toast("Link settings saved"); showProject(p.id); }
    catch (e) { toast(e.message, 6000); save.disabled = false; }
  };
  det.append(pw, rmPw, dl, nw, exp, save);
  return det;
}

const FLAG = (cc) => cc && cc.length === 2 ? String.fromCodePoint(...[...cc.toUpperCase()].map((c) => 127397 + c.charCodeAt(0))) : "";

/** Members: who listened through the public link. */
function insightsBox(p) {
  const box = el("div", "insights");
  box.append(el("div", "dim small", "Listens through this link…"));
  api("GET", `/projects/${p.id}/insights`).then((j) => {
    box.innerHTML = "";
    if (!j.plays && !j.downloads) { box.append(el("div", "dim small", "No one has listened through this link yet.")); return; }
    const stats = el("div", "ins-stats");
    for (const [n, t] of [[j.plays, "plays"], [j.listeners, j.listeners === 1 ? "listener" : "listeners"], [j.downloads, "downloads"]]) {
      const b = el("div", "ins-stat");
      b.append(el("b", "", String(n)), el("span", "dim small", t));
      stats.append(b);
    }
    box.append(stats);
    const per = Object.entries(j.by_version || {}).sort((a, b) => b[0] - a[0]).map(([n, c]) => `v${n}: ${c}`).join(" · ");
    if (per) box.append(el("div", "small", `Plays per version: ${per}`));
    const cs = Object.entries(j.countries || {}).sort((a, b) => b[1] - a[1]).slice(0, 8).map(([c, n]) => `${FLAG(c)} ${c} ${n}`).join("  ");
    if (cs) box.append(el("div", "small", cs));
    const det = el("details");
    det.append(el("summary", "small", "Recent"));
    const ul = el("ul", "plain small");
    for (const r of j.recent) ul.append(el("li", "", `${when(r.at)} · ${r.kind === "download" ? "⬇ downloaded" : "▶ played"} v${r.n}${r.country ? " · " + FLAG(r.country) + " " + r.country : ""}`));
    det.append(ul);
    box.append(det);
    box.append(el("div", "dim small", "Anonymous: Crate counts listeners per day, it never knows who they are."));
  }).catch(() => box.remove());
  return box;
}


/** Public, read-only project page: #/s/<link> — no sign-in needed. */
const shareKey = (link) => { try { return sessionStorage.getItem("crate.sharekey." + link) || ""; } catch { return ""; } };
const shareHeaders = (link) => ({ "Content-Type": "application/json", ...(shareKey(link) ? { "x-share-key": shareKey(link) } : {}) });

async function showShared(link) {
  const app = $("app");
  app.innerHTML = "";
  let j;
  try {
    const res = await fetch(`/collab/api/public/${encodeURIComponent(link)}`, { headers: shareHeaders(link) });
    j = await res.json();
    if (res.status === 401 && j.locked) return sharedPassword(link, j.name);
    if (!res.ok || j.ok === false) throw new Error(j.error || "This link doesn't work");
  } catch (e) { app.append(el("div", "center", e.message)); return; }
  document.title = `${j.name} · Crate`;
  if (j.demo) $("demobadge")?.classList.remove("hidden");
  const head = el("div", "page-head");
  head.append(
    el("div", "eyebrow", "Shared project"),
    el("h1", "", j.name),
    el("div", "meta", [`by ${j.owner}`, `${j.versions.length} version${j.versions.length === 1 ? "" : "s"}`, j.people.length > 1 ? `with ${j.people.slice(1).join(", ")}` : ""].filter(Boolean).join(" · "))
  );
  app.append(head);
  const pid = "s:" + link;
  const q = [...j.versions].reverse().filter((v) => v.audio).map((v) => ({
    pid, hash: v.audio.hash, vn: v.n, title: `${j.name} · v${v.n}`, sub: `${v.by} · ${v.audio.name}`, peaks: v.audio.peaks || [], duration: v.audio.duration || 0,
    lufs: v.audio.lufs ?? null, project: j.name, by: v.by,
  }));
  if (q.length) {
    const all = el("button", "btn", "▶ Play the newest version");
    all.onclick = () => playItem(q, 0);
    app.append(all);
  }
  if (j.kofi) setKofi(j.kofi);
  if (j.release) app.append(releaseView({ id: pid, name: j.name, versions: j.versions, release: j.release }, q, {}));
  const list = el("div", "shared-list");
  for (const v of [...j.versions].reverse()) {
    const c = el("div", "card shared-ver");
    const top = el("div", "ver-head");
    if (v.audio) {
      const pb = el("button", "vplay", "▶");
      pb.title = `Play v${v.n}`;
      pb.onclick = () => playItem(q, q.findIndex((x) => x.vn === v.n));
      top.append(pb);
    }
    top.append(el("span", "vnum", `v${v.n}`), el("b", "", v.by), el("span", "dim small", when(v.at)));
    c.append(top);
    if (v.note) c.append(el("div", "note", v.note));
    const meta = [v.tempo ? `${Math.round(v.tempo)} BPM` : "", v.fl_version ? `FL Studio ${v.fl_version}` : "", v.package ? `with samples (${v.package} files)` : ""].filter(Boolean);
    if (meta.length) c.append(el("div", "meta", meta.join(" · ")));
    if (!v.audio) c.append(el("div", "dim small", "No bounce to listen to for this version."));
    if (v.audio && j.downloads) {
      const dl = el("button", "btn small", `⬇ Download ${v.audio.name}`);
      dl.onclick = async () => {
        try {
          const res = await fetch(`/collab/api/public/${encodeURIComponent(link)}/download`, { method: "POST", headers: shareHeaders(link), body: JSON.stringify({ hash: v.audio.hash }) });
          const r = await res.json();
          if (!res.ok || r.ok === false) throw new Error(r.error || "Can't download");
          location.href = r.url;
        } catch (e) { toast(e.message); }
      };
      c.append(dl);
    }
    if ((v.stems || []).length) c.append(stemsSection(pid, v, j.name, false));
    if (v.plugins.length) {
      const chips = el("div", "chips");
      for (const pl of v.plugins) chips.append(el("span", "chip", pl));
      c.append(el("div", "small dim", "Plugins"), chips);
    }
    if (v.samples.length) {
      const det = el("details");
      det.append(el("summary", "small", `Samples (${v.samples.length})`));
      const ul = el("ul", "plain small");
      for (const sm of v.samples) ul.append(el("li", "", sm));
      det.append(ul);
      c.append(det);
    }
    list.append(c);
  }
  app.append(list);
  app.append(el("p", "dim small", `Shared with Crate Collab: versions of an FL Studio project, made by the people above.${j.downloads ? "" : " Listening only."}${j.expires ? ` This link works until ${new Date(j.expires * 1000).toLocaleDateString()}.` : ""}`));
}

/** A locked public link: ask for the password. */
function sharedPassword(link, name) {
  const app = $("app");
  app.innerHTML = "";
  const box = el("div", "card share-lock");
  box.append(el("div", "eyebrow", "Shared project"), el("h1", "", name || "Locked"), el("div", "dim", "🔒 This link needs a password. Ask the person who sent it."));
  const inp = el("input");
  inp.type = "password";
  inp.placeholder = "Password";
  inp.setAttribute("aria-label", "Password");
  const go = el("button", "btn accent", "Open");
  const tryIt = async () => {
    go.disabled = true;
    try {
      const res = await fetch(`/collab/api/public/${encodeURIComponent(link)}/unlock`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ password: inp.value }) });
      const r = await res.json();
      if (!res.ok || r.ok === false) throw new Error(r.error || "Wrong password");
      try { sessionStorage.setItem("crate.sharekey." + link, r.key); } catch {}
      showShared(link);
    } catch (e) { toast(e.message); go.disabled = false; inp.select(); }
  };
  go.onclick = tryIt;
  inp.onkeydown = (e) => { if (e.key === "Enter") tryIt(); };
  const row = el("div", "row");
  row.append(inp, go);
  box.append(row);
  app.append(box);
  inp.focus();
}


/** Owner: post this project's uploads, stem requests and delivered stems in a Discord channel. */
function discordCard(id, connected) {
  const box = el("div", "dcard");
  box.append(el("h3", "", "Discord channel"));
  if (connected) {
    box.append(el("div", "dim small", "Connected ✓ Uploads, stem requests and delivered stems are posted there."));
    const off = el("button", "btn small ghost", "Disconnect");
    off.onclick = async () => {
      try { await api("POST", `/projects/${id}/discord`, { url: "" }); showProject(id); } catch (e) { toast(e.message); }
    };
    box.append(off);
    return box;
  }
  box.append(el("div", "dim small", "In Discord: channel settings → Integrations → Webhooks → New Webhook → Copy Webhook URL, then paste it here."));
  const row = el("div", "row");
  const inp = el("input");
  inp.type = "url";
  inp.placeholder = "https://discord.com/api/webhooks/…";
  inp.setAttribute("aria-label", "Discord webhook URL");
  const b = el("button", "btn small discord", "Connect");
  b.onclick = async () => {
    try { await api("POST", `/projects/${id}/discord`, { url: inp.value }); toast("Connected: check your Discord channel"); showProject(id); }
    catch (e) { toast(e.message, 6000); }
  };
  row.append(inp, b);
  box.append(row);
  return box;
}


// ------------------------------------------------------------------ player
// Listen to bounces (one per version) and audio stems right in the browser.
// The <audio> tag can't send our sign-in header, so the server hands out a signed
// play link per file (12 h). Bar at the bottom: play/pause, waveform to scrub,
// previous/next version, and ⇄ to jump to the same moment in the other version.
const player = { queue: [], i: -1, audio: new Audio(), urls: {}, pid: null };
player.audio.preload = "auto"; // fetch the whole bounce so scrubbing is instant

async function playUrl(pid, hash) {
  const k = pid + ":" + hash;
  const hit = player.urls[k];
  if (hit && hit.expires - Date.now() / 1000 > 300) return hit.url;
  let j;
  if (String(pid).startsWith("s:")) {
    // public project link: no sign-in
    const res = await fetch(`/collab/api/public/${encodeURIComponent(pid.slice(2))}/play`, {
      method: "POST", headers: shareHeaders(pid.slice(2)), body: JSON.stringify({ hash }),
    });
    j = await res.json();
    if (!res.ok || j.ok === false) throw new Error(j.error || "Can't play this");
  } else {
    j = await api("POST", `/projects/${pid}/play`, { hash });
  }
  player.urls[k] = j;
  return j.url;
}

/** Items for every version with a bounce, newest first. */
function versionQueue(p) {
  return [...p.versions].reverse().filter((v) => v.audio).map((v) => ({
    pid: p.id, hash: v.audio.hash, vn: v.n,
    title: `${p.name} · v${v.n}`, sub: `${nameOf(v.by)} · ${v.audio.name}`,
    peaks: v.audio.peaks || [], duration: v.audio.duration || 0,
    project: p.name, by: nameOf(v.by), cover: (p.release && p.release.cover) || "",
    lufs: v.audio.lufs ?? null,
  }));
}

async function playItem(queue, i, keepTime) {
  const it = queue[i];
  if (!it) return;
  window.stemStackPause && window.stemStackPause();
  const t = keepTime ? player.audio.currentTime : 0;
  const wasSame = player.queue[player.i]?.hash === it.hash && player.queue[player.i]?.pid === it.pid;
  player.queue = queue;
  player.i = i;
  if (!wasSame) {
    try { player.audio.src = await playUrl(it.pid, it.hash); }
    catch (e) { return toast(e.message); }
    if (t) player.audio.addEventListener("loadedmetadata", () => { player.audio.currentTime = Math.min(t, player.audio.duration || t); }, { once: true });
  }
  try { await player.audio.play(); } catch {}
  renderPlayer();
  lockScreen(it);
}

/** Lock screen / Control Center / headphones: title, cover art, play state and a scrubber. */
function lockScreen(it) {
  if (!("mediaSession" in navigator) || !window.MediaMetadata || !it) return;
  const art = new URL(it.cover ? coverUrl(it.cover) : "/collab/img/icon-512.png", location.href).href;
  try {
    navigator.mediaSession.metadata = new MediaMetadata({
      title: it.vn ? `v${it.vn}${it.by ? " · " + it.by : ""}` : it.title,
      artist: it.project || it.sub || "",
      album: "Crate",
      artwork: [{ src: art, sizes: "512x512", type: it.cover ? "image/jpeg" : "image/png" }],
    });
  } catch {}
}
let lastPos = 0;
function lockPosition(force) {
  if (!("mediaSession" in navigator) || !navigator.mediaSession.setPositionState) return;
  const a = player.audio, d = a.duration;
  if (!d || !isFinite(d)) return;
  const now = Date.now();
  if (!force && now - lastPos < 1000) return;
  lastPos = now;
  try { navigator.mediaSession.setPositionState({ duration: d, position: Math.min(a.currentTime, d), playbackRate: a.playbackRate || 1 }); } catch {}
}

function togglePlay() {
  if (!player.audio.src) return;
  player.audio.paused ? player.audio.play().catch(() => {}) : player.audio.pause();
}

const fmtTime = (s) => (isFinite(s) && s >= 0 ? `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}` : "0:00");

/** Draws bars (or a plain line without peaks) into a canvas; `done` 0–1 = played part. */
/** How much of the current file the browser has: [[start, end] as 0..1], total 0..1. */
function bufferedInfo() {
  const a = player.audio, d = a.duration;
  if (!d || !isFinite(d)) return { ranges: [], total: 0 };
  const ranges = [];
  let total = 0;
  for (let i = 0; i < a.buffered.length; i++) {
    const s0 = a.buffered.start(i) / d, e0 = Math.min(1, a.buffered.end(i) / d);
    ranges.push([s0, e0]);
    total += e0 - s0;
  }
  return { ranges, total: Math.min(1, total) };
}

function drawWave(cv, peaks, done, buf) {
  const dpr = window.devicePixelRatio || 1;
  const w = cv.clientWidth, h = cv.clientHeight;
  if (!w || !h) return;
  if (cv.width !== Math.round(w * dpr)) { cv.width = Math.round(w * dpr); cv.height = Math.round(h * dpr); }
  const g = cv.getContext("2d");
  g.setTransform(dpr, 0, 0, dpr, 0, 0);
  g.clearRect(0, 0, w, h);
  const css = getComputedStyle(document.documentElement);
  const on = css.getPropertyValue("--accent").trim() || "#ff7a1a";
  const off = css.getPropertyValue("--line").trim() || "#2f333a";
  const got = css.getPropertyValue("--dim").trim() || "#8b9098";
  const ranges = buf?.ranges || [];
  const loaded = (x) => ranges.some(([a, b]) => x >= a && x <= b);
  // shimmer at the edge of what's loaded while the rest is still coming in
  const edge = buf && buf.total < 0.999 ? Math.max(0, ...ranges.map(([, b]) => b)) : -1;
  const pulse = (Math.sin(performance.now() / 180) + 1) / 2;
  // [colour, opacity] for a spot 0..1: played = accent, loaded = grey, loading edge = pulsing, rest = dark
  const paint = (x) => {
    if (x < done) return [on, 1];
    if (loaded(x)) return [got, 0.6];
    if (edge >= 0 && x > edge && x < edge + 0.04) return [got, 0.2 + 0.45 * pulse * (1 - (x - edge) / 0.04)];
    return [off, 1];
  };
  if (!peaks || !peaks.length) {
    for (let x = 0; x < w; x += 2) {
      const [c, o] = paint(x / w);
      g.fillStyle = c; g.globalAlpha = o;
      g.fillRect(x, h / 2 - 2, 2, 4);
    }
    g.globalAlpha = 1;
    return;
  }
  const n = Math.min(peaks.length, Math.floor(w / 3));
  const bw = w / n;
  for (let i = 0; i < n; i++) {
    const pk = peaks[Math.floor((i / n) * peaks.length)] / 255;
    const bh = Math.max(2, pk * (h - 2));
    const [c, o] = paint(i / n);
    g.fillStyle = c; g.globalAlpha = o;
    g.fillRect(i * bw + 0.5, (h - bh) / 2, Math.max(1, bw - 1.5), bh);
  }
  g.globalAlpha = 1;
}

function renderPlayer() {
  let bar = $("player");
  const it = player.queue[player.i];
  if (!it) { if (bar) bar.classList.add("hidden"); document.body.classList.remove("playing"); return; }
  if (!bar) {
    bar = el("div", "player");
    bar.id = "player";
    bar.setAttribute("role", "region");
    bar.setAttribute("aria-label", "Player");
    document.body.append(bar);
  }
  bar.classList.remove("hidden");
  document.body.classList.add("playing");
  bar.innerHTML = "";
  const prev = el("button", "pbtn", "⏮");
  prev.title = "Newer version";
  prev.disabled = player.i <= 0;
  prev.onclick = () => playItem(player.queue, player.i - 1);
  const pp = el("button", "pbtn big", player.audio.paused ? "▶" : "⏸");
  pp.title = "Play / pause (space)";
  pp.onclick = togglePlay;
  const next = el("button", "pbtn", "⏭");
  next.title = "Older version";
  next.disabled = player.i >= player.queue.length - 1;
  next.onclick = () => playItem(player.queue, player.i + 1);
  const info = el("div", "pinfo");
  const tt = el("div", "ptitle", it.title);
  tt.onclick = () => { location.hash = String(it.pid).startsWith("s:") ? `#/s/${it.pid.slice(2)}` : `#/p/${it.pid}`; };
  info.append(tt, el("div", "psub", it.sub));
  const wave = el("canvas", "pwave");
  wave.setAttribute("aria-label", "Seek");
  const seek = (e) => {
    const r = wave.getBoundingClientRect();
    const x = ((e.touches ? e.touches[0].clientX : e.clientX) - r.left) / r.width;
    if (player.audio.duration) player.audio.currentTime = Math.max(0, Math.min(1, x)) * player.audio.duration;
  };
  let drag = false;
  wave.onpointerdown = (e) => { drag = true; wave.setPointerCapture(e.pointerId); seek(e); };
  wave.onpointermove = (e) => { if (drag) seek(e); };
  wave.onpointerup = () => { drag = false; };
  const time = el("div", "ptime", "0:00");
  const cache = el("div", "pcache");
  cache.setAttribute("aria-live", "polite");
  const tcol = el("div", "ptcol");
  tcol.append(time, cache);
  const row = el("div", "pmain");
  row.append(wave, tcol);
  const mid = el("div", "pmid");
  mid.append(info, row);
  const ctrl = el("div", "pctrl");
  ctrl.append(prev, pp, next);
  if (it.vn && player.queue.filter((q) => q.vn && q.pid === it.pid).length > 1) {
    const ab = el("button", "pbtn ab", "A/B");
    ab.title = "Compare with another version at the same loudness";
    ab.setAttribute("aria-label", "Compare versions A/B");
    ab.onclick = () => {
      const q = player.queue.filter((x) => x.vn && x.pid === it.pid);
      const other = q[q.indexOf(it) + 1] || q.find((x) => x !== it);
      player.audio.pause();
      openAB(q, it, other, player.audio.currentTime || 0);
    };
    ctrl.append(ab);
  }
  const close = el("button", "pbtn pclose", "✕");
  close.title = "Close the player";
  close.setAttribute("aria-label", "Close the player");
  close.onclick = () => { player.audio.pause(); player.queue = []; player.i = -1; renderPlayer(); };
  bar.append(ctrl, mid, close);
  player.paint = () => {
    const a = player.audio;
    const d = a.duration || it.duration || 0;
    const buf = bufferedInfo();
    drawWave(wave, it.peaks, d ? a.currentTime / d : 0, buf);
    time.textContent = `${fmtTime(a.currentTime)} / ${fmtTime(d)}`;
    // spinner on the play button while the browser waits for data
    const waiting = !a.paused && (player.waiting || a.readyState < 3);
    pp.classList.toggle("loading", waiting);
    pp.textContent = waiting ? "" : a.paused ? "▶" : "⏸";
    const full = buf.total >= 0.999;
    cache.textContent = !a.src ? "" : full ? "✓ cached" : `caching ${Math.round(buf.total * 100)}%`;
    cache.classList.toggle("done", full);
    cache.title = full ? "The whole file is loaded: scrubbing is instant" : "Still loading: grey = ready to play, the rest streams in";
    // keep the shimmer moving until the whole file is in
    if (!full && a.src && a.networkState === 2 && !player.anim) {
      player.anim = requestAnimationFrame(() => { player.anim = 0; player.paint && player.paint(); });
    }
  };
  requestAnimationFrame(player.paint);
}
player.audio.addEventListener("timeupdate", () => { player.paint && player.paint(); lockPosition(); });
player.audio.addEventListener("play", () => { player.paint && player.paint(); if ("mediaSession" in navigator) navigator.mediaSession.playbackState = "playing"; });
player.audio.addEventListener("pause", () => { player.paint && player.paint(); if ("mediaSession" in navigator) navigator.mediaSession.playbackState = "paused"; });
player.audio.addEventListener("loadedmetadata", () => lockPosition(true));
player.audio.addEventListener("seeked", () => lockPosition(true));

// The connection can drop mid-song (Wi-Fi to 4G, a dead spot, the phone locked for a while).
// Like Uplink Radio: get a fresh link and carry on from the same spot instead of just stopping.
let stallT = 0, retries = 0;
async function recover(why) {
  const it = player.queue[player.i];
  if (!it || !player.audio.src || retries >= 3) return;
  retries++;
  const at = player.audio.currentTime || 0, wasPlaying = !player.audio.paused || why === "error";
  delete player.urls[it.pid + ":" + it.hash];
  try {
    player.audio.src = await playUrl(it.pid, it.hash);
    player.audio.addEventListener("loadedmetadata", () => { player.audio.currentTime = at; }, { once: true });
    if (wasPlaying) await player.audio.play().catch(() => {});
  } catch {}
}
player.audio.addEventListener("error", () => { if (player.audio.error && player.audio.error.code !== 1) recover("error"); });
player.audio.addEventListener("stalled", () => { clearTimeout(stallT); stallT = setTimeout(() => recover("stalled"), 10000); });
player.audio.addEventListener("playing", () => { clearTimeout(stallT); retries = 0; });
player.audio.addEventListener("waiting", () => { clearTimeout(stallT); stallT = setTimeout(() => { if (!player.audio.paused) recover("waiting"); }, 15000); });
window.addEventListener("online", () => { if (player.waiting && !player.audio.paused) recover("online"); });
player.audio.addEventListener("ended", () => { player.paint && player.paint(); });
for (const ev of ["progress", "loadedmetadata", "canplay", "canplaythrough", "playing", "seeking"]) {
  player.audio.addEventListener(ev, () => { if (ev === "playing" || ev === "canplay") player.waiting = false; player.paint && player.paint(); });
}
player.audio.addEventListener("waiting", () => { player.waiting = true; player.paint && player.paint(); });
player.audio.addEventListener("loadstart", () => { player.waiting = true; player.paint && player.paint(); });
window.addEventListener("resize", () => player.paint && player.paint());
document.addEventListener("keydown", (e) => {
  if (e.code === "Space" && player.audio.src && !/INPUT|TEXTAREA|SELECT|BUTTON/.test(document.activeElement?.tagName || "")) { e.preventDefault(); togglePlay(); }
});
if ("mediaSession" in navigator) {
  navigator.mediaSession.setActionHandler("play", () => player.audio.play());
  navigator.mediaSession.setActionHandler("pause", () => player.audio.pause());
  navigator.mediaSession.setActionHandler("previoustrack", () => playItem(player.queue, player.i - 1));
  navigator.mediaSession.setActionHandler("nexttrack", () => playItem(player.queue, player.i + 1));
  navigator.mediaSession.setActionHandler("seekto", (d) => { player.audio.currentTime = d.seekTime; lockPosition(true); });
}

/** Waveform + length of an audio file, in the browser (skipped for very big files). */
async function analyse(file) {
  const out = { duration: 0, peaks: "" };
  try {
    const AC = window.AudioContext || window.webkitAudioContext;
    if (!AC || file.size > 300 * 1024 * 1024) return out;
    const ac = new AC();
    const buf = await ac.decodeAudioData(await file.arrayBuffer());
    ac.close?.();
    out.duration = buf.duration;
    const N = 400, ch = buf.getChannelData(0), step = Math.max(1, Math.floor(ch.length / N));
    const vals = [];
    let max = 0;
    for (let i = 0; i < N; i++) {
      let m = 0;
      for (let j = i * step, e = Math.min(ch.length, j + step); j < e; j += 16) m = Math.max(m, Math.abs(ch[j]));
      vals.push(m); max = Math.max(max, m);
    }
    out.peaks = vals.map((v) => Math.round((v / (max || 1)) * 255).toString(16).padStart(2, "0")).join("");
  } catch {}
  return out;
}

/** First tap arms the button, second tap within 4 s confirms (no browser dialogs). */
function confirmTwice(btn, label) {
  if (btn.dataset.armed) return true;
  const old = btn.textContent;
  btn.dataset.armed = "1";
  btn.textContent = label;
  setTimeout(() => { delete btn.dataset.armed; btn.textContent = old; }, 4000);
  return false;
}

/** "+ Bounce" button: pick an audio file and attach it to a version. */
function bounceButton(p, v) {
  const pick = el("input");
  pick.type = "file";
  pick.accept = "audio/*,.mp3,.wav,.flac,.m4a,.ogg,.aif,.aiff";
  pick.className = "hidden";
  const b = el("button", "btn small", v.audio ? "Replace bounce" : "🎧 Add bounce");
  b.title = "Upload an mp3/wav of this version so everyone can listen in the browser";
  const prog = el("progress");
  prog.max = 1;
  prog.className = "hidden";
  b.onclick = () => pick.click();
  pick.onchange = async () => {
    const f = pick.files[0];
    if (!f) return;
    b.disabled = true;
    toast("Reading the waveform…");
    const a = await analyse(f);
    prog.classList.remove("hidden");
    try {
      await upload(`/projects/${p.id}/versions/${v.n}/audio?${new URLSearchParams({ name: f.name, duration: a.duration, peaks: a.peaks })}`, f, (x) => (prog.value = x));
      toast(`Bounce added to v${v.n}`);
      showProject(p.id);
    } catch (e) { toast(e.message, 5000); b.disabled = false; prog.classList.add("hidden"); }
  };
  const wrap = el("span", "row");
  wrap.append(b, pick, prog);
  return wrap;
}

/** Which version is picked per project on the project page. */
const picked = {};

function versionItem(p, v, prev, latest, myEmail) {
  const key = `${p.id}#${v.n}`;
  const li = el("li", "ver card" + (v.by === myEmail ? " mine" : "") + (latest ? " latest" : ""));
  const head = el("div", "ver-head");
  if (v.audio) {
    const pb = el("button", "vplay", "▶");
    const playingThis = player.queue[player.i]?.hash === v.audio.hash && !player.audio.paused;
    if (playingThis) pb.textContent = "⏸";
    pb.title = `Play v${v.n}`;
    pb.setAttribute("aria-label", `Play v${v.n}`);
    pb.onclick = (e) => {
      e.stopPropagation();
      if (player.queue[player.i]?.hash === v.audio.hash) { togglePlay(); return; }
      const q = versionQueue(p);
      playItem(q, q.findIndex((x) => x.vn === v.n));
    };
    head.append(pb);
  }
  head.append(el("span", "vnum", `v${v.n}`));
  const by = el("span", "by", nameOf(v.by));
  by.append(tick(v.by));
  head.append(by);
  head.append(el("span", "dim", when(v.at)));
  const bits = [v.file, fmtBytes(v.size)];
  if (v.flp?.tempo) bits.push(`${+v.flp.tempo.toFixed(2)} BPM`);
  if (v.flp?.plugins?.length) bits.push(`${v.flp.plugins.length} plugins`);
  if (v.package) bits.push(`📦 with samples (${v.package - 1} files)`);
  head.append(el("span", "meta", bits.join(" · ")));
  for (const [cls, t] of diffFlp(prev?.flp, v.flp)) head.append(el("span", "diff " + cls, t));
  if (prev && prev.hash === v.hash) head.append(el("span", "diff chg", `same as v${prev.n}`));
  head.onclick = () => { open.has(key) ? open.delete(key) : open.add(key); showProject(p.id); };
  li.append(head);
  if (v.note) li.append(el("div", "note", v.note));

  if (open.has(key)) {
    const d = el("div", "detail");
    const acts = el("div", "row");
    const dl = el("button", "btn accent small", "Download");
    const stem = v.file.replace(/\.[^.]+$/, "");
    const ext = (v.file.match(/\.[^.]+$/) || [".flp"])[0];
    dl.onclick = () => download(`/projects/${p.id}/versions/${v.n}/file`, `${stem} [v${v.n} ${nameOf(v.by)}]${ext}`, p.id, v.hash);
    acts.append(dl, bounceButton(p, v));
    const withAudio = p.versions.filter((x) => x.audio);
    if (v.audio && withAudio.length > 1) {
      const abB = el("button", "btn small", "A/B compare");
      abB.title = "Switch between this and another version while it plays, at the same loudness";
      abB.onclick = () => {
        const q = versionQueue(p);
        const a = q.find((x) => x.vn === v.n);
        const b = q.find((x) => x.vn < v.n) || q.find((x) => x.vn !== v.n);
        player.audio.pause();
        openAB(q, a, b, 0);
      };
      acts.append(abB);
    }

    if (v.audio && (v.audio.by === myEmail || v.by === myEmail || p.owner === myEmail)) {
      const rm = el("button", "btn small ghost", "Remove bounce");
      rm.onclick = async () => {
        if (!confirmTwice(rm, "Sure? Tap again")) return;
        try { await api("DELETE", `/projects/${p.id}/versions/${v.n}/audio`); showProject(p.id); }
        catch (e) { toast(e.message); }
      };
      acts.append(rm);
    }
    if (curHasDiscord) {
      const ds = el("button", "btn small discord", "Send to Discord");
      ds.title = "Post this version in the project's Discord channel";
      ds.onclick = () => {
        if (acts.querySelector(".share-msg")) return;
        const box = el("div", "row share-msg");
        const msg = el("input");
        msg.type = "text"; msg.maxLength = 500; msg.placeholder = "Message (optional), e.g. new drop, check 1:04";
        msg.setAttribute("aria-label", "Message for Discord");
        const send = el("button", "btn small accent", "Post");
        const cancel = el("button", "btn small ghost", "Cancel");
        cancel.onclick = () => box.remove();
        const doSend = async () => {
          send.disabled = true;
          try { await api("POST", `/projects/${p.id}/versions/${v.n}/discord`, { message: msg.value }); toast(`v${v.n} posted in Discord`); box.remove(); }
          catch (e) { toast(e.message, 5000); send.disabled = false; }
        };
        send.onclick = doSend;
        msg.onkeydown = (e) => { if (e.key === "Enter") doSend(); if (e.key === "Escape") box.remove(); };
        box.append(msg, send, cancel);
        d.insertBefore(box, acts.nextSibling);
        msg.focus();
      };
      acts.append(ds);
    }
    d.append(acts);
    d.append(stemsSection(p.id, v, p.name, true));

    const f = v.flp;
    if (!f) {
      d.append(el("p", "dim", "Crate can't look inside this file type, but it's stored."));
    } else {
      if (/^\d+(\.\d+)+$/.test(f.fl_version || "")) d.append(el("p", "dim", `Saved with FL Studio ${f.fl_version}`));
      const cols = el("div", "cols");
      // channels → stem request
      const left = el("div");
      left.append(el("h2", "", "Channels — tick the ones you need as stems"));
      const ul = el("ul", "list");
      const checks = [];
      for (const ch of f.channels || []) {
        const liC = el("li");
        const cb = el("input");
        cb.type = "checkbox";
        cb.checked = ch.external && v.by !== myEmail; // third-party plugins are the usual "I don't have this"
        checks.push([cb, ch]);
        liC.append(cb, el("span", "", ch.name));
        if (ch.external) liC.append(el("span", "ext", "VST"));
        liC.append(el("span", "p", ch.plugin));
        ul.append(liC);
      }
      if (!(f.channels || []).length) ul.append(el("li", "dim", "No channels found"));
      if (checks.length) {
        const all = el("button", "btn small", "Tick all (full stem set for Ableton / other DAW)");
        all.onclick = () => {
          const on = !checks.every(([cb]) => cb.checked);
          for (const [cb] of checks) cb.checked = on;
          if (on && !rnote.value) rnote.value = "Full stem set + MIDI for every channel, all starting at bar 1 (other DAW)";
        };
        left.append(all);
      }
      left.append(ul);
      const rnote = el("input");
      rnote.type = "text";
      rnote.placeholder = "Note for the stems (e.g. dry, 24-bit, from the drop)";
      rnote.style.width = "100%";
      rnote.style.marginTop = "8px";
      const ask = el("button", "btn small", "Request stems for ticked channels");
      ask.style.marginTop = "8px";
      ask.onclick = async () => {
        const channels = checks.filter(([cb]) => cb.checked).map(([, ch]) => ({ name: ch.name, plugin: ch.plugin }));
        try {
          await api("POST", `/projects/${p.id}/requests`, { version: v.n, channels, note: rnote.value });
          toast(`Stem request sent to ${nameOf(v.by)}`);
          showProject(p.id);
        } catch (e) { toast(e.message); }
      };
      left.append(rnote, ask);
      // samples
      const right = el("div");
      right.append(el("h2", "", `Samples (${f.samples.length})`));
      const sl = el("ul", "list");
      for (const s of f.samples) {
        const it = el("li", "", s.split(/[\\/]/).pop());
        it.title = s;
        sl.append(it);
      }
      right.append(sl);
      cols.append(left, right);
      d.append(cols);
    }
    li.append(d);
  }
  return li;
}

/** Owners: pick a project + version from the share's history and send it to this collab project. */
let shareCache = null;
async function shareCard(id) {
  const box = el("div", "card");
  box.append(el("h2", "", "Send from your projects"));
  try {
    if (!shareCache) shareCache = (await api("GET", "/share/projects")).projects;
  } catch (e) {
    box.append(el("div", "dim", e.message));
    return box;
  }
  if (!shareCache.length) {
    box.append(el("div", "dim", "No projects found on the share yet. Save an .flp in a project folder and it shows up here within a few minutes."));
    return box;
  }
  const proj = el("select");
  for (const p of shareCache) proj.append(new Option(`${p.name}${p.exists ? "" : " (file gone)"} · ${when(p.last)}`, p.path));
  const ver = el("select");
  const fill = () => {
    const p = shareCache.find((x) => x.path === proj.value);
    ver.innerHTML = "";
    for (const v of p.versions) {
      const bits = [`v${v.n}`, when(v.saved)];
      if (v.tempo) bits.push(`${+v.tempo.toFixed(2)} BPM`);
      if (v.starred) bits.unshift("★");
      if (v.note) bits.push(`“${v.note}”`);
      ver.append(new Option(bits.join(" · "), v.n));
    }
    const star = p.versions.find((v) => v.starred);
    if (star) ver.value = star.n; // default to the version you starred
  };
  proj.onchange = fill;
  fill();
  const note = el("input");
  note.type = "text";
  note.placeholder = "Message for your collaborators (optional)";
  const go = el("button", "btn accent", "Send");
  go.onclick = async () => {
    go.disabled = true;
    try {
      const r = await api("POST", `/projects/${id}/from-share`, { path: proj.value, n: +ver.value, note: note.value });
      toast(`Sent as v${r.version.n}`);
      showProject(id);
    } catch (e) { toast(e.message); go.disabled = false; }
  };
  const r1 = el("div", "row");
  r1.append(proj, ver);
  const r2 = el("div", "row");
  r2.style.marginTop = "8px";
  r2.append(note, go);
  box.append(r1, r2, el("div", "dim small", "A copy is stored with the collab, so saving over the .flp later doesn't change what you sent."));
  return box;
}

function requestCard(p, r) {
  const c = el("div", "card req" + (r.done ? " done" : ""));
  c.style.marginBottom = "8px";
  const head = el("div", "row");
  head.append(el("b", "", `${nameOf(r.by)} asks for ${r.channels.length} stem${r.channels.length > 1 ? "s" : ""} from v${r.version}`));
  head.append(el("span", "dim", when(r.at)));
  const sp = el("span", "spacer");
  sp.style.flex = "1";
  head.append(sp);
  const done = el("button", "btn small", r.done ? "Reopen" : "Mark done");
  done.onclick = async () => {
    try { await api("POST", `/projects/${p.id}/requests/${r.id}`, { done: !r.done }); showProject(p.id); } catch (e) { toast(e.message); }
  };
  head.append(done);
  c.append(head);
  if (r.note) c.append(el("div", "note", r.note));
  // long requests (a full stem set can be 60+ channels) fold away after the first few
  const chText = (list) => list.map((ch) => `${ch.name} (${ch.plugin})`).join(" · ");
  if (r.channels.length > 6) {
    const det = el("details", "req-ch");
    det.append(el("summary", "meta", `${chText(r.channels.slice(0, 4))} · +${r.channels.length - 4} more`));
    det.append(el("div", "meta", chText(r.channels)));
    c.append(det);
  } else c.append(el("div", "meta", chText(r.channels)));

  if (r.stems.length) {
    const ul = el("ul", "list");
    ul.style.marginTop = "8px";
    for (const s of r.stems) {
      const li = el("li");
      const a = el("a", "", s.name);
      a.href = "#";
      a.onclick = (e) => { e.preventDefault(); download(`/projects/${p.id}/requests/${r.id}/stems/${s.hash}`, s.name, p.id, s.hash); };
      if (/\.(mp3|wav|flac|m4a|aac|ogg|opus|aiff?)$/i.test(s.name)) {
        const pb = el("button", "vplay small", "▶");
        pb.title = `Play ${s.name}`;
        pb.onclick = () => {
          const q = r.stems.filter((x) => /\.(mp3|wav|flac|m4a|aac|ogg|opus|aiff?)$/i.test(x.name)).map((x) => ({ pid: p.id, hash: x.hash, title: x.name, sub: `Stem for v${r.version} · ${nameOf(x.by)}`, peaks: [], duration: 0 }));
          playItem(q, q.findIndex((x) => x.hash === s.hash));
        };
        li.append(pb);
      }
      li.append(a, el("span", "p", `${fmtBytes(s.size)} · ${nameOf(s.by)} · ${when(s.at)}`));
      ul.append(li);
    }
    c.append(ul);
  }

  if (!r.done) {
    const pick = el("input");
    pick.type = "file";
    pick.multiple = true;
    pick.accept = "audio/*,.wav,.flac,.aif,.aiff,.mp3,.zip";
    pick.className = "hidden";
    const b = el("button", "btn small accent", "Upload stems");
    b.style.marginTop = "8px";
    const prog = el("progress");
    prog.max = 1;
    prog.className = "hidden";
    b.onclick = () => pick.click();
    pick.onchange = async () => {
      prog.classList.remove("hidden");
      const files = [...pick.files];
      for (let i = 0; i < files.length; i++) {
        const f = files[i];
        try {
          await upload(`/projects/${p.id}/requests/${r.id}/stems?${new URLSearchParams({ name: f.name })}`, f, (x) => (prog.value = (i + x) / files.length));
        } catch (e) { toast(`${f.name}: ${e.message}`); }
      }
      toast(`${files.length} stem${files.length > 1 ? "s" : ""} uploaded`);
      showProject(p.id);
    };
    c.append(b, pick, prog);
  }
  return c;
}

// ------------------------------------------------------------------ A/B compare (loudness-matched)
/** Two versions play in sync; A/B switches instantly. Louder one is turned down to the quieter
 *  one's loudness (measured by the server, EBU R128), so you hear the mix, not the volume. */
let abState = null;
async function openAB(queue, a, b, startAt) {
  closeAB();
  if (!a || !b) return toast("Needs two versions with a bounce");
  const Ctx = window.AudioContext || window.webkitAudioContext;
  const st = { queue, a, b, side: "A", match: true, els: {}, gains: {}, ctx: Ctx ? new Ctx() : null, raf: 0, sync: 0 };
  abState = st;
  document.body.classList.add("ab-open");
  const box = el("div", "ab-panel");
  box.id = "ab-panel";
  box.setAttribute("role", "dialog");
  box.setAttribute("aria-label", "A/B compare");
  document.body.append(box);
  const load = async (key, it) => {
    const e = new Audio();
    e.crossOrigin = "anonymous";
    e.preload = "auto";
    e.playsInline = true;
    e.src = await playUrl(it.pid, it.hash);
    st.els[key] = e;
    if (st.ctx) {
      const g = st.ctx.createGain();
      st.ctx.createMediaElementSource(e).connect(g).connect(st.ctx.destination);
      st.gains[key] = g;
    }
    e.addEventListener("ended", () => paintAB());
  };
  try { await Promise.all([load("A", a), load("B", b)]); }
  catch (e) { closeAB(); return toast(e.message); }
  if (abState !== st) return;
  for (const e of Object.values(st.els)) e.currentTime = startAt || 0;
  applyAB();
  renderAB();
  // keep B on A's clock
  st.sync = setInterval(() => {
    const [x, y] = [st.els.A, st.els.B];
    if (!x || !y || x.paused) return;
    if (Math.abs(x.currentTime - y.currentTime) > 0.04 && y.currentTime < (y.duration || 1e9)) y.currentTime = x.currentTime;
  }, 500);
  const tick = () => { if (abState !== st) return; paintAB(); st.raf = requestAnimationFrame(tick); };
  st.raf = requestAnimationFrame(tick);
}

/** Gains: the side you listen to is on, the other silent; loudness matched down to the quieter one. */
function applyAB() {
  const st = abState;
  if (!st) return;
  const la = st.a.lufs, lb = st.b.lufs;
  const can = st.match && la != null && lb != null;
  const quiet = can ? Math.min(la, lb) : 0;
  const lin = (l) => (can ? Math.pow(10, (quiet - l) / 20) : 1);
  const vol = { A: lin(la), B: lin(lb) };
  for (const k of ["A", "B"]) {
    const on = st.side === k ? 1 : 0;
    if (st.gains[k]) {
      const g = st.gains[k].gain;
      g.cancelScheduledValues(st.ctx.currentTime);
      g.setTargetAtTime(on * vol[k], st.ctx.currentTime, 0.008); // no click
    } else if (st.els[k]) {
      st.els[k].muted = !on;
      try { st.els[k].volume = vol[k]; } catch {}
    }
  }
}

function abPlay() {
  const st = abState;
  if (!st) return;
  if (st.ctx && st.ctx.state === "suspended") st.ctx.resume();
  const [x, y] = [st.els.A, st.els.B];
  if (x.paused) { y.currentTime = x.currentTime; x.play().catch(() => {}); y.play().catch(() => {}); }
  else { x.pause(); y.pause(); }
  paintAB();
}

function abSwitch(side) {
  const st = abState;
  if (!st) return;
  st.side = side || (st.side === "A" ? "B" : "A");
  applyAB();
  paintAB();
}

function closeAB() {
  const st = abState;
  if (!st) return;
  abState = null;
  cancelAnimationFrame(st.raf);
  clearInterval(st.sync);
  for (const e of Object.values(st.els)) { e.pause(); e.removeAttribute("src"); e.load(); }
  if (st.ctx) st.ctx.close().catch(() => {});
  $("ab-panel")?.remove();
  document.body.classList.remove("ab-open");
}

function renderAB() {
  const st = abState, box = $("ab-panel");
  if (!st || !box) return;
  box.innerHTML = "";
  const head = el("div", "ab-head");
  head.append(el("b", "", "A/B compare"), el("span", "dim small", st.a.project || ""));
  const x = el("button", "pbtn", "✕");
  x.title = "Close";
  x.setAttribute("aria-label", "Close A/B compare");
  x.onclick = closeAB;
  head.append(x);
  const sides = el("div", "ab-sides");
  for (const k of ["A", "B"]) {
    const it = k === "A" ? st.a : st.b;
    const btn = el("button", "ab-side");
    btn.dataset.side = k;
    btn.append(el("span", "ab-letter", k));
    const pick = el("select", "ab-pick");
    pick.setAttribute("aria-label", `Version for ${k}`);
    for (const q of st.queue) {
      const o = el("option", "", `v${q.vn}`);
      o.value = q.vn;
      if (q.vn === it.vn) o.selected = true;
      pick.append(o);
    }
    pick.onclick = (e) => e.stopPropagation();
    pick.onchange = () => {
      const nq = st.queue.find((q) => String(q.vn) === pick.value);
      const t = st.els.A.currentTime;
      const ra = k === "A" ? nq : st.a, rb = k === "B" ? nq : st.b;
      openAB(st.queue, ra, rb, t);
    };
    btn.append(pick, el("span", "ab-lufs", it.lufs != null ? `${it.lufs.toFixed(1)} LUFS` : "loudness not measured yet"));
    btn.onclick = () => abSwitch(k);
    sides.append(btn);
  }
  const wave = el("canvas", "ab-wave");
  wave.onclick = (e) => {
    const r = wave.getBoundingClientRect();
    const d = st.els.A.duration || 0;
    const t = ((e.clientX - r.left) / r.width) * d;
    for (const a of Object.values(st.els)) a.currentTime = t;
  };
  const row = el("div", "ab-row");
  const play = el("button", "pbtn ab-play", "▶");
  play.setAttribute("aria-label", "Play or pause both");
  play.onclick = abPlay;
  const time = el("span", "ab-time", "0:00");
  const swap = el("button", "btn small accent", "Switch A/B");
  swap.title = "Or press Tab / A / B";
  swap.onclick = () => abSwitch();
  const m = el("label", "check small");
  const cb = el("input");
  cb.type = "checkbox";
  cb.checked = st.match;
  cb.onchange = () => { st.match = cb.checked; applyAB(); paintAB(); };
  m.append(cb, el("span", "", " Match loudness"));
  row.append(play, time, swap, m);
  const note = el("div", "ab-note dim small");
  box.append(head, sides, wave, row, note);
  paintAB();
}

function paintAB() {
  const st = abState, box = $("ab-panel");
  if (!st || !box) return;
  const cur = st.side === "A" ? st.a : st.b;
  const e = st.els.A;
  for (const b of box.querySelectorAll(".ab-side")) b.classList.toggle("on", b.dataset.side === st.side);
  const play = box.querySelector(".ab-play");
  if (play) play.textContent = e && !e.paused ? "❚❚" : "▶";
  const time = box.querySelector(".ab-time");
  if (time && e) time.textContent = `${fmtTime(e.currentTime)} / ${fmtTime(e.duration || cur.duration || 0)}`;
  const cv = box.querySelector(".ab-wave");
  if (cv && e) drawWave(cv, cur.peaks, e.duration ? e.currentTime / e.duration : 0, 0, []);
  const note = box.querySelector(".ab-note");
  if (note) {
    const la = st.a.lufs, lb = st.b.lufs;
    if (!st.match) note.textContent = "Loudness matching off: you hear both as they are.";
    else if (la == null || lb == null) note.textContent = "Loudness isn't measured for one of these yet (the server does it in the background), so they play as they are.";
    else {
      const diff = Math.abs(la - lb);
      const louder = la > lb ? `A (v${st.a.vn})` : `B (v${st.b.vn})`;
      note.textContent = diff < 0.2 ? "Both are equally loud." : `${louder} is ${diff.toFixed(1)} dB louder, so it's turned down while you compare.`;
    }
  }
}

document.addEventListener("keydown", (e) => {
  if (!abState || /input|textarea|select/i.test(e.target.tagName)) return;
  if (e.key === "Tab") { e.preventDefault(); abSwitch(); }
  else if (e.key === "a" || e.key === "A") abSwitch("A");
  else if (e.key === "b" || e.key === "B") abSwitch("B");
  else if (e.key === " ") { e.preventDefault(); e.stopPropagation(); abPlay(); }
  else if (e.key === "Escape") closeAB();
}, true);
window.addEventListener("hashchange", closeAB);


route();
