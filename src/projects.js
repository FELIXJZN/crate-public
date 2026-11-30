/* Crate — Projects: version history of DAW projects (desktop app).
 * Every save of a watched .flp is kept. Star the version you want to keep
 * working on, write notes, open an old version as a copy or make it current.
 * Uses globals from main.js: $, el, toast, TAURI, IS_DESKTOP, settings, saveSettings.
 */
"use strict";

const pj = {
  data: { folders: [], projects: [], settings: { keep_unstarred: 0, background: true }, storage_bytes: 0 },
  sel: null,          // selected project path
  open: new Set(),    // expanded versions "path#n"
  q: "",
  starredOnly: false,
  showMissing: true,
  sort: "recent",
};

const inv = (cmd, args) => TAURI.core.invoke(cmd, args);
const last = (p) => p.versions[p.versions.length - 1];
const fileName = (p) => p.split(/[\\/]/).pop();

function relTime(sec) {
  const d = Date.now() / 1000 - sec;
  if (d < 60) return "just now";
  if (d < 3600) return `${Math.floor(d / 60)} min ago`;
  const date = new Date(sec * 1000);
  const time = date.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  const today = new Date();
  const y = new Date(today); y.setDate(today.getDate() - 1);
  if (date.toDateString() === today.toDateString()) return `today ${time}`;
  if (date.toDateString() === y.toDateString()) return `yesterday ${time}`;
  const opts = { day: "numeric", month: "short" };
  if (date.getFullYear() !== today.getFullYear()) opts.year = "numeric";
  return `${date.toLocaleDateString([], opts)} ${time}`;
}
const fmtBytes = (b) => (b >= 1 << 30 ? (b / (1 << 30)).toFixed(1) + " GB" : b >= 1 << 20 ? (b / (1 << 20)).toFixed(1) + " MB" : Math.max(1, Math.round(b / 1024)) + " KB");

// ------------------------------------------------------------------ view
// Projects is the whole app now (sample browsing moved out of Crate).
function setView() {
  document.body.dataset.view = "projects";
  $("projects-view").classList.remove("hidden");
  loadProjects();
}

// ------------------------------------------------------------------ data
async function loadProjects(promise) {
  try {
    pj.data = await (promise || inv("projects_get"));
    renderProjects();
  } catch (e) {
    toast(String(e.message || e), 5000);
  }
}

function filteredProjects() {
  const terms = pj.q.toLowerCase().split(/\s+/).filter(Boolean);
  let list = pj.data.projects.filter((p) => {
    if (!pj.showMissing && !p.exists) return false;
    if (pj.starredOnly && !p.versions.some((v) => v.starred)) return false;
    if (terms.length) {
      const hay = `${p.name} ${p.daw} ${p.path} ${p.versions.map((v) => v.note).join(" ")}`.toLowerCase();
      for (const t of terms) if (!hay.includes(t)) return false;
    }
    return true;
  });
  const by = {
    recent: (a, b) => (last(b)?.saved || 0) - (last(a)?.saved || 0),
    name: (a, b) => a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: "base" }),
    versions: (a, b) => b.versions.length - a.versions.length,
  }[pj.sort];
  list.sort((a, b) => (b.pinned - a.pinned) || by(a, b));
  return list;
}

// ------------------------------------------------------------------ render
function renderProjects() {
  const d = pj.data;
  // folders
  const fu = $("pj-folders");
  fu.innerHTML = "";
  for (const f of d.folders) {
    const li = el("li", f.online ? "" : "missing");
    li.title = f.online ? f.path : `${f.path} — offline`;
    li.append(ltrInRtl(el("span", "root-name"), f.path));
    const n = d.projects.filter((p) => p.folder === f.path).length;
    li.append(el("span", "root-count", n));
    const x = el("button", "", "✕");
    x.title = "Stop watching (keeps the history unless you choose to delete it)";
    x.onclick = async () => {
      const forget = confirm(`Stop watching ${f.path}.\n\nAlso delete the saved version history of its ${n} project(s)?\nOK = delete history · Cancel = keep history`);
      loadProjects(inv("projects_remove_folder", { path: f.path, forget }));
    };
    li.append(x);
    fu.append(li);
  }
  $("pj-keep").value = String(d.settings.keep_unstarred);
  if (![...$("pj-keep").options].some((o) => o.value === String(d.settings.keep_unstarred))) {
    $("pj-keep").append(new Option(`Last ${d.settings.keep_unstarred}`, d.settings.keep_unstarred));
    $("pj-keep").value = String(d.settings.keep_unstarred);
  }
  $("pj-background").checked = d.settings.background;
  const versions = d.projects.reduce((n, p) => n + p.versions.length, 0);
  $("pj-storage").textContent = `${versions.toLocaleString()} versions · ${fmtBytes(d.storage_bytes)} stored`;
  $("pj-storage-dir").textContent = d.storage_dir || "";
  $("pj-storage-dir").title = d.storage_dir || "";

  // project list
  const list = filteredProjects();
  const ul = $("pj-list");
  ul.innerHTML = "";
  $("pj-count").textContent = `${list.length} project${list.length === 1 ? "" : "s"}`;
  $("pj-empty").classList.toggle("hidden", d.projects.length > 0);
  for (const p of list) {
    const lv = last(p);
    const star = [...p.versions].reverse().find((v) => v.starred);
    const li = el("li", "pj-item" + (p.path === pj.sel ? " sel" : "") + (p.exists ? "" : " gone"));
    const top = el("div", "pj-item-top");
    top.append(el("span", "pj-name", p.name));
    if (p.pinned) top.append(el("span", "pj-pin", "📌"));
    top.append(el("span", "pill", p.daw === "FL Studio" ? "FL" : p.daw));
    const meta = el("div", "pj-item-meta");
    meta.append(el("span", "", `v${lv?.n ?? "?"} · ${lv ? relTime(lv.saved) : "—"}`));
    meta.append(el("span", "", `${p.versions.length} version${p.versions.length === 1 ? "" : "s"}`));
    if (star) meta.append(el("span", "pj-star-badge", `★ v${star.n}`));
    if (!p.exists) meta.append(el("span", "pj-gone", "file gone"));
    li.append(top, meta);
    li.title = p.path;
    li.onclick = () => { pj.sel = p.path; renderProjects(); };
    ul.append(li);
  }
  // only rebuild the right side when the selected project really changed (a folder check
  // or a save of another project used to redraw it, restarting players and losing scroll)
  const selP = d.projects.find((x) => x.path === pj.sel);
  const sig = selP ? JSON.stringify([selP.path, selP.exists, selP.pinned, selP.versions.map((v) => [v.n, v.hash, v.starred, v.note, v.audio?.file])]) : "";
  if (sig && sig === pj.detailSig && $("pj-detail").childElementCount) return;
  pj.detailSig = sig;
  renderDetail();
}

/** What changed between two versions' FLP info. */
function diffInfo(prev, cur) {
  const out = [];
  if (!prev || !cur) return out;
  if (prev.tempo && cur.tempo && Math.abs(prev.tempo - cur.tempo) > 0.001) out.push(["chg", `BPM ${+prev.tempo.toFixed(3)} → ${+cur.tempo.toFixed(3)}`]);
  const setDiff = (a = [], b = []) => {
    const A = new Set(a.map((x) => x.toLowerCase()));
    const B = new Set(b.map((x) => x.toLowerCase()));
    return [b.filter((x) => !A.has(x.toLowerCase())), a.filter((x) => !B.has(x.toLowerCase()))];
  };
  const [pa, pr] = setDiff(prev.plugins, cur.plugins);
  for (const x of pa) out.push(["add", `+ ${x}`]);
  for (const x of pr) out.push(["del", `− ${x}`]);
  const [sa, sr] = setDiff(prev.samples, cur.samples);
  if (sa.length) out.push(["add", `+ ${sa.length} sample${sa.length > 1 ? "s" : ""}`]);
  if (sr.length) out.push(["del", `− ${sr.length} sample${sr.length > 1 ? "s" : ""}`]);
  return out;
}

function renderDetail() {
  const box = $("pj-detail");
  box.innerHTML = "";
  const p = pj.data.projects.find((x) => x.path === pj.sel);
  if (!p) {
    box.append(el("div", "pj-none", pj.data.projects.length ? "Select a project to see its version history." : ""));
    return;
  }
  // header
  const head = el("div", "pj-head");
  const title = el("div", "pj-title");
  title.append(el("h2", "", p.name));
  const pathLine = ltrInRtl(el("div", "pj-path"), p.path);
  title.append(pathLine);
  const acts = el("div", "pj-actions");
  const bOpen = el("button", "btn btn-accent", `Open in ${p.daw}`);
  bOpen.disabled = !p.exists;
  bOpen.onclick = () => inv("project_open", { path: p.path }).catch((e) => toast(String(e), 5000));
  const bShow = el("button", "btn", "⇱ Show");
  bShow.onclick = () => inv("reveal", { path: p.exists ? p.path : p.folder }).catch((e) => toast(String(e), 5000));
  const bPin = el("button", "btn", p.pinned ? "📌 Unpin" : "📌 Pin");
  bPin.onclick = async () => { await inv("project_pin", { path: p.path, on: !p.pinned }); loadProjects(); };
  const bForget = el("button", "btn", "Forget");
  bForget.title = "Delete Crate's saved history of this project (the project file is not touched)";
  bForget.onclick = () => {
    if (!confirm(`Delete all ${p.versions.length} saved versions of “${p.name}”?\nThe project file itself stays where it is.`)) return;
    pj.sel = null;
    loadProjects(inv("project_forget", { path: p.path }));
  };
  acts.append(bOpen, bShow, bPin, bForget);
  head.append(title, acts);
  box.append(head);

  if (!p.exists) {
    box.append(el("div", "pj-warn", "The project file was deleted or moved. Use “Make current” on a version to bring it back."));
  }
  box.append(collabPanel(p));
  box.append(stemsPanel(p));

  // timeline, newest first
  const tl = el("ol", "pj-timeline");
  const vs = p.versions;
  for (let i = vs.length - 1; i >= 0; i--) {
    const v = vs[i];
    const prev = vs[i - 1];
    const key = `${p.path}#${v.n}`;
    const isCurrent = i === vs.length - 1 && p.exists;
    const li = el("li", "pj-ver" + (v.starred ? " starred" : "") + (isCurrent ? " current" : ""));

    const row = el("div", "pj-ver-row");
    const star = el("button", "pj-star" + (v.starred ? " on" : ""), "★");
    star.title = v.starred ? "Unstar" : "Star: mark this as a version to keep / work on";
    star.onclick = async (e) => {
      e.stopPropagation();
      try { await inv("version_star", { path: p.path, n: v.n, on: !v.starred }); v.starred = !v.starred; renderProjects(); }
      catch (err) { toast(String(err)); }
    };
    const num = el("span", "pj-vnum", `v${v.n}`);
    const when = el("span", "pj-when", relTime(v.saved));
    when.title = new Date(v.saved * 1000).toLocaleString();
    const facts = el("span", "pj-facts");
    const f = v.flp;
    const bits = [fmtBytes(v.size)];
    if (f?.tempo) bits.push(`${+f.tempo.toFixed(3)} BPM`);
    if (f?.plugins?.length) bits.push(`${f.plugins.length} plugins`);
    if (f?.samples?.length) bits.push(`${f.samples.length} samples`);
    facts.textContent = bits.join(" · ");
    row.append(star, num, when, facts);
    if (isCurrent) row.append(el("span", "pill pj-cur", "current"));
    if (v.audio) row.append(el("span", "pj-chip", "🎧 render"));
    for (const [cls, txt] of diffInfo(prev?.flp, f)) row.append(el("span", "pj-chip " + cls, txt));
    if (prev && prev.hash === v.hash) row.append(el("span", "pj-chip chg", `same as v${prev.n}`));
    row.onclick = () => { pj.open.has(key) ? pj.open.delete(key) : pj.open.add(key); renderDetail(); };
    li.append(row);

    // note
    const note = el("input", "pj-note");
    note.placeholder = "Add a note… (Enter to save)";
    note.value = v.note || "";
    note.onkeydown = async (e) => {
      if (e.key !== "Enter") return;
      try { await inv("version_note", { path: p.path, n: v.n, note: note.value }); v.note = note.value.trim(); note.blur(); toast("Note saved"); }
      catch (err) { toast(String(err)); }
    };
    li.append(note);

    if (pj.open.has(key)) li.append(versionDetail(p, v, isCurrent));
    tl.append(li);
  }
  box.append(tl);
}

function versionDetail(p, v, isCurrent) {
  const box = el("div", "pj-ver-detail");
  const acts = el("div", "pj-ver-actions");
  const bCopy = el("button", "btn btn-accent", "Open as copy");
  bCopy.title = `Saves “${p.name} [v${v.n}]” next to the project and opens it`;
  bCopy.onclick = async () => {
    try { const t = await inv("version_open_copy", { path: p.path, n: v.n, open: true }); toast(`Opened ${fileName(t)}`, 4000); }
    catch (e) { toast(String(e), 5000); }
  };
  const bSave = el("button", "btn", "Save copy only");
  bSave.onclick = async () => {
    try { const t = await inv("version_open_copy", { path: p.path, n: v.n, open: false }); toast(`Saved ${fileName(t)}`, 4000); }
    catch (e) { toast(String(e), 5000); }
  };
  const bCur = el("button", "btn", "Make current");
  bCur.disabled = isCurrent;
  bCur.title = "Replace the project file with this version. The current file is kept as a version first.";
  bCur.onclick = async () => {
    if (!confirm(`Replace “${fileName(p.path)}” with v${v.n}?\n\nClose the project in ${p.daw} first. The current file is kept in the history, so you can always go back.`)) return;
    loadProjects(inv("version_make_current", { path: p.path, n: v.n })).then(() => toast(`v${v.n} is now the current version`));
  };
  const bDel = el("button", "btn", "Delete version");
  bDel.disabled = v.starred;
  bDel.title = v.starred ? "Unstar it first" : "Remove this version from the history";
  bDel.onclick = () => {
    if (!confirm(`Delete v${v.n} of “${p.name}” from the history?`)) return;
    loadProjects(inv("version_delete", { path: p.path, n: v.n }));
  };
  acts.append(bCopy, bSave, bCur, bDel);
  const shared = collab.status?.links?.[p.path];
  if (shared && collab.status.signed_in) {
    const bPush = el("button", "btn", "⇪ Send to collab");
    bPush.title = "Upload this version to the shared project";
    bPush.onclick = async () => {
      const note = prompt(`Note for your collaborators (v${v.n}):`, v.note || "");
      if (note === null) return;
      bPush.disabled = true;
      try { await inv("collab_push_version", { project: shared, local: p.path, n: v.n, note }); toast("Sent to collab"); collab.remote.delete(shared); renderDetail(); }
      catch (e) { toast(String(e), 6000); }
      finally { bPush.disabled = false; }
    };
    acts.append(bPush);
    const bPkg = el("button", "btn", "⇪ Send with samples");
    bPkg.title = "Upload this version plus every sample it uses (zipped), so they can open it straight away";
    bPkg.onclick = async () => {
      const note = prompt(`Note for your collaborators (v${v.n}, with samples):`, v.note || "");
      if (note === null) return;
      bPkg.disabled = true;
      const was = bPkg.textContent;
      bPkg.textContent = "Packing samples…";
      try {
        const r = await inv("collab_push_package", { project: shared, local: p.path, n: v.n, note });
        const miss = r.missing?.length ? ` · ${r.missing.length} not found on this PC` : "";
        toast(`Sent with ${r.files - 1} sample file(s)${miss}`, 6000);
        collab.remote.delete(shared);
        renderDetail();
      } catch (e) { toast(String(e), 6000); }
      finally { bPkg.disabled = false; bPkg.textContent = was; }
    };
    acts.append(bPkg);
  }
  box.append(acts);
  box.append(renderSection(p, v));

  const f = v.flp;
  if (!f) {
    box.append(el("div", "hint", p.ext === "flp" ? "Couldn't read this project file." : `Crate can't look inside ${p.daw} projects (yet), but the version is saved.`));
    return box;
  }
  const info = [];
  if (/^\d+(\.\d+)+$/.test(f.fl_version || "")) info.push(`FL Studio ${f.fl_version}`);
  if (f.title) info.push(`title “${f.title}”`);
  info.push(`saved ${new Date(v.saved * 1000).toLocaleString()}`);
  box.append(el("div", "hint", info.join(" · ")));

  const cols = el("div", "pj-cols");
  const pl = el("div", "pj-col");
  pl.append(el("h4", "", `Plugins (${f.plugins?.length || 0})`));
  const pul = el("ul", "pj-plugins");
  for (const x of f.plugins || []) pul.append(el("li", "", x));
  pl.append(pul);

  const sc = el("div", "pj-col");
  sc.append(spliceCheck(f.samples || []));
  cols.append(pl, sc);
  box.append(cols);
  return box;
}

// ------------------------------------------------------------------ Splice license check
// Which samples a project uses, where each comes from, and a quick way to find/license
// them on Splice. Splice has no public API for adding sounds to a collection, so this
// makes a checklist with search links instead; ticks are remembered on this PC.
const LIC_KEY = "crate.licensed.v1";
let licensed = {};
try { licensed = JSON.parse(localStorage.getItem(LIC_KEY) || "{}"); } catch {}
const saveLicensed = () => { try { localStorage.setItem(LIC_KEY, JSON.stringify(licensed)); } catch {} };
const spliceSearch = (q) => `https://splice.com/sounds/search/samples?q=${encodeURIComponent(q)}`;

/** splice (from a Splice library folder) | fl (FL Studio's own sounds, no license needed) | other */
function sampleSource(path) {
  const p = path.replace(/\//g, "\\");
  if (/\\splice\\/i.test(p) || /^[a-z]:\\splice/i.test(p)) {
    const m = p.match(/\\packs\\([^\\]+)/i);
    return { kind: "splice", pack: m ? m[1] : "" };
  }
  if (/%FLStudio|Image-Line|\\FL Studio[^\\]*\\Data\\/i.test(p)) return { kind: "fl", pack: "FL Studio" };
  return { kind: "other", pack: "" };
}

function spliceCheck(samples) {
  const box = el("div", "lic");
  const rows = samples.map((s) => {
    const name = fileName(s);
    const stem = name.replace(/\.[^.]+$/, "");
    return { path: s, name, stem, ...sampleSource(s) };
  });
  const need = rows.filter((r) => r.kind !== "fl");
  const done = () => need.filter((r) => licensed[r.name.toLowerCase()]).length;

  const head = el("div", "lic-head");
  head.append(el("h4", "", `Samples & licenses (${samples.length})`));
  const sum = el("span", "lic-sum");
  head.append(sum);
  box.append(head);
  box.append(el("div", "hint", "Only samples FL keeps in the project (Sampler channels, audio clips) are listed; sounds inside plugins like Serum, Kontakt or FPC aren't."));

  const ul = el("ul", "lic-list");
  const paint = () => { sum.textContent = need.length ? `${done()} / ${need.length} licensed` : "nothing to license"; };
  for (const r of rows) {
    const li = el("li", "lic-row " + r.kind);
    const key = r.name.toLowerCase();
    const cb = el("input");
    cb.type = "checkbox";
    cb.title = "I licensed this one";
    cb.setAttribute("aria-label", `Licensed: ${r.name}`);
    cb.checked = r.kind === "fl" || !!licensed[key];
    cb.disabled = r.kind === "fl";
    cb.onchange = () => { if (cb.checked) licensed[key] = Date.now(); else delete licensed[key]; saveLicensed(); li.classList.toggle("ok", cb.checked); paint(); };
    li.classList.toggle("ok", cb.checked);
    const t = el("span", "lic-name");
    t.append(el("b", "", r.name));
    t.append(el("span", "lic-src", r.kind === "splice" ? `Splice${r.pack ? " · " + r.pack : ""}` : r.kind === "fl" ? "FL Studio sound · no license needed" : "Not from Splice folder"));
    t.title = r.path;
    li.append(cb, t);
    if (r.kind !== "fl") {
      const go = el("button", "btn btn-small", "Find on Splice ↗");
      go.title = `Search Splice for “${r.stem}”`;
      go.onclick = () => inv("plugin:opener|open_url", { url: spliceSearch(r.stem) }).catch((e) => toast(String(e)));
      li.append(go);
    }
    ul.append(li);
  }
  if (!rows.length) ul.append(el("li", "hint", "No samples in this version."));
  box.append(ul);

  if (need.length) {
    const acts = el("div", "lic-acts");
    const copy = el("button", "btn", "Copy list");
    copy.title = "Names (and Splice pack) of the samples you haven't ticked yet, one per line";
    copy.onclick = async () => {
      const left = need.filter((r) => !licensed[r.name.toLowerCase()]);
      const txt = (left.length ? left : need).map((r) => r.stem + (r.pack ? `  [${r.pack}]` : "")).join("\n");
      try { await navigator.clipboard.writeText(txt); toast(`Copied ${left.length || need.length} sample names`); } catch (e) { toast(String(e)); }
    };
    const openAll = el("button", "btn", "Open unticked on Splice");
    openAll.title = "Opens a Splice search for each sample you haven't ticked (max 10 at a time)";
    openAll.onclick = async () => {
      const left = need.filter((r) => !licensed[r.name.toLowerCase()]).slice(0, 10);
      if (!left.length) return toast("Everything is ticked ✓");
      for (const r of left) await inv("plugin:opener|open_url", { url: spliceSearch(r.stem) }).catch(() => {});
    };
    acts.append(copy, openAll);
    box.append(acts);
  }
  paint();
  return box;
}

// ------------------------------------------------------------------ controls
async function pjAddFolder() {
  const path = await inv("pick_folder");
  if (!path) return;
  try { await loadProjects(inv("projects_add_folder", { path })); toast("Watching — existing projects are being logged now"); }
  catch (e) { toast(String(e), 5000); }
}

function pjSaveSettings() {
  loadProjects(inv("projects_settings", { keepUnstarred: +$("pj-keep").value, background: $("pj-background").checked }));
}

if (IS_DESKTOP) {
  $("pj-add-folder").onclick = pjAddFolder;
  $("pj-empty-add").onclick = pjAddFolder;
  let t;
  $("pj-search").oninput = (e) => { clearTimeout(t); t = setTimeout(() => { pj.q = e.target.value; renderProjects(); }, 100); };
  $("pj-starred-only").onchange = (e) => { pj.starredOnly = e.target.checked; renderProjects(); };
  $("pj-show-missing").onchange = (e) => { pj.showMissing = e.target.checked; renderProjects(); };
  $("pj-sort").onchange = (e) => { pj.sort = e.target.value; renderProjects(); };
  $("pj-keep").onchange = () => {
    const n = +$("pj-keep").value;
    if (n && !confirm(`Remove older unstarred versions so each project keeps at most ${n}? Starred versions stay.`)) {
      $("pj-keep").value = String(pj.data.settings.keep_unstarred);
      return;
    }
    pjSaveSettings();
  };
  $("pj-background").onchange = pjSaveSettings;
  inv("get_autostart").then((on) => ($("pj-autostart").checked = on)).catch(() => {});
  $("pj-autostart").onchange = async (e) => {
    try { e.target.checked = await inv("set_autostart", { on: e.target.checked }); }
    catch (err) { toast(String(err)); e.target.checked = !e.target.checked; }
  };
  $("pj-move").onclick = async () => {
    const dest = await inv("pick_folder");
    if (!dest) return;
    const target = /[\\/](history|crate)$/i.test(dest) ? dest : dest.replace(/[\\/]+$/, "") + (dest.includes("\\") ? "\\" : "/") + "Crate history";
    if (!confirm(`Move all ${fmtBytes(pj.data.storage_bytes)} of project history to\n${target}?\n\nEverything is copied first; the old copy is removed only when all files arrived.`)) return;
    $("pj-move").disabled = true;
    try {
      await loadProjects(inv("projects_move_storage", { dest: target }));
      toast(`History now lives in ${target}`, 5000);
    } catch (e) { toast(String(e), 6000); }
    finally { $("pj-move").disabled = false; }
  };
  TAURI.event.listen("projects-compacting", (ev) => {
    $("pj-storage").textContent = `Compressing history… ${ev.payload[0]} / ${ev.payload[1]}`;
  });
  TAURI.event.listen("projects-compacted", (ev) => {
    toast(`History compressed: ${fmtBytes(ev.payload[1])} freed`, 6000);
    loadProjects();
  });
  TAURI.event.listen("projects-moving", (ev) => {
    $("pj-storage").textContent = `Moving… ${ev.payload[0]} / ${ev.payload[1]} files`;
  });

  $("pj-rescan").onclick = async () => {
    $("pj-rescan").disabled = true;
    try { const n = await inv("projects_rescan"); toast(n ? `${n} new version${n > 1 ? "s" : ""} logged` : "Everything is up to date"); loadProjects(); }
    catch (e) { toast(String(e)); }
    finally { $("pj-rescan").disabled = false; }
  };

  TAURI.event.listen("project-captured", (ev) => {
    if (document.body.dataset.view === "projects") loadProjects();
    toast(`Saved ${ev.payload.name} · v${ev.payload.n}`);
  });
  TAURI.event.listen("projects-changed", () => { if (document.body.dataset.view === "projects") loadProjects(); });
  TAURI.event.listen("projects-scan", (ev) => { $("pj-storage").textContent = `Checking projects… ${ev.payload[0]} / ${ev.payload[1]}`; });

  document.addEventListener("keydown", (e) => {
    if (document.body.dataset.view !== "projects") return;
    if (["INPUT", "SELECT", "TEXTAREA"].includes(document.activeElement.tagName)) return;
    const list = filteredProjects();
    const i = list.findIndex((p) => p.path === pj.sel);
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const j = Math.max(0, Math.min(list.length - 1, i + (e.key === "ArrowDown" ? 1 : -1)));
      if (list[j]) { pj.sel = list[j].path; renderProjects(); document.querySelector(".pj-item.sel")?.scrollIntoView({ block: "nearest" }); }
    } else if (e.key === "/") {
      e.preventDefault();
      $("pj-search").focus();
    }
  });

  setView();
}

// ================================================================== collab (shared projects)
// Talks to crate-server's /collab API through the Rust side (token stays there).
const collab = {
  status: null,      // { signed_in, email, name, server, links: {localPath: projectId} }
  me: null,          // /me: projects, together, names
  names: {},
  remote: new Map(), // projectId -> { project, names, me, at }
  missing: new Map(),// "pid#n" -> [plugin names not installed here]
};
const cc = (method, path, body) => inv("collab_call", { method, path, body: body ?? null });
const dirOf = (p) => p.replace(/[\\/][^\\/]*$/, "");
const sep = (p) => (p.includes("\\") ? "\\" : "/");
const nameOf = (email) => collab.names[email] || (email || "").split("@")[0];
collab.checked = new Set();
collab.golds = new Set(); // the owner's close friends: gold check
collab.badgeMap = {}; // email → badges, from servers that send them
// Crate's own badges (same as Crate Collab): diamond = check level, square = role.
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
/** Blue check after a name, or nothing. */
/** Someone's badges: one diamond (check / close friend / VIP) + role squares (mod, donator). */
function tick(email) {
  let list = collab.badgeMap[email];
  if (!list) {
    // older server: only the check sets
    if (collab.golds.has(email)) list = ["friend"];
    else if (collab.checked.has(email)) list = ["verified"];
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

async function collabRefresh() {
  try {
    collab.status = await inv("collab_status");
    if (collab.status.signed_in) {
      collab.me = await cc("GET", "/me");
      collab.names = { ...collab.names, ...collab.me.names };
      for (const e of collab.me.verified || []) collab.checked.add(e);
      for (const e of collab.me.gold || []) collab.golds.add(e);
      Object.assign(collab.badgeMap, collab.me.badges || {});
    }
  } catch (e) {
    console.warn(e);
    if (String(e).includes("expired")) collab.status = await inv("collab_status");
  }
  renderCollabSidebar();
  renderSettingsAccount();
}

/** Your Collab profile picture (from the server), or your first letter. */
function collabAvatar(st) {
  const url = collab.me?.avatar;
  if (url && st?.server) {
    const img = el("img", "avatar-sm pic");
    img.src = st.server.replace(/\/$/, "") + url;
    img.alt = "";
    img.onerror = () => img.replaceWith(el("div", "avatar-sm", (st.name || st.email || "?").trim()[0].toUpperCase()));
    return img;
  }
  return el("div", "avatar-sm", (st.name || st.email || "?").trim()[0].toUpperCase());
}

/** Settings → Account: who you are, your @username, sign out. */
function renderSettingsAccount() {
  const b = $("set-account");
  if (!b) return;
  b.innerHTML = "";
  const st = collab.status;
  if (!st?.signed_in) {
    b.append(el("div", "hint", "Not signed in. Sign in from the Collab card to share projects."));
    return;
  }
  const head = el("div", "set-who");
  head.append(collabAvatar(st));
  const txt = el("div");
  txt.append(el("div", "set-name", st.name || st.email), el("div", "hint", st.email));
  head.append(txt);
  b.append(head);

  const f = el("div", "field");
  const lab = el("label", "lbl", "Username");
  lab.htmlFor = "set-username";
  const row = el("div", "set-row");
  const at = el("span", "at-prefix", "@");
  const inp = el("input");
  inp.id = "set-username";
  inp.value = collab.me?.username || "";
  inp.maxLength = 20;
  inp.spellcheck = false;
  inp.autocomplete = "off";
  const save = el("button", "btn", "Save");
  const msg = el("div", "hint", "Others can add you to a project with @username instead of your email. 3–20 letters, numbers, _ or .");
  const ok = (v) => /^[a-z0-9][a-z0-9_.]{2,19}$/.test(v.replace(/^@/, "").toLowerCase());
  inp.oninput = () => { save.disabled = !ok(inp.value) || inp.value.replace(/^@/, "").toLowerCase() === (collab.me?.username || ""); };
  inp.oninput();
  save.onclick = async () => {
    save.disabled = true;
    try {
      const r = await cc("POST", "/me/username", { username: inp.value });
      collab.me = { ...collab.me, username: r.username };
      inp.value = r.username;
      toast(`You're @${r.username} now`);
      renderCollabSidebar();
    } catch (e) { msg.textContent = String(e); msg.classList.add("err"); }
    inp.oninput();
  };
  inp.onkeydown = (e) => { if (e.key === "Enter" && !save.disabled) save.click(); };
  row.append(at, inp, save);
  f.append(lab, row, msg);
  b.append(f);

  // display name
  const nf = el("div", "field");
  const nlab = el("label", "lbl", "Display name");
  nlab.htmlFor = "set-dname";
  const nrow = el("div", "set-row");
  const ninp = el("input");
  ninp.id = "set-dname"; ninp.maxLength = 40; ninp.value = collab.me?.display || ""; ninp.placeholder = st.name || "";
  const nsave = el("button", "btn", "Save");
  ninp.oninput = () => { nsave.disabled = ninp.value.trim() === (collab.me?.display || ""); };
  ninp.oninput();
  nsave.onclick = async () => {
    try {
      const r = await cc("POST", "/me/name", { name: ninp.value });
      collab.me = { ...collab.me, display: ninp.value.trim(), name: r.name };
      collab.names[st.email] = r.name;
      toast(`People now see you as ${r.name}`);
      renderCollabSidebar();
    } catch (e) { toast(String(e)); }
    ninp.oninput();
  };
  nrow.append(ninp, nsave);
  nf.append(nlab, nrow, el("div", "hint", "What everyone sees instead of your Google name. Empty = your normal name."));
  b.append(nf);

  const out = el("button", "btn", "Sign out");
  out.onclick = async () => { await inv("collab_logout"); await collabRefresh(); renderDetail(); };
  b.append(out);
}

async function collabSignIn(btn) {
  btn.disabled = true;
  btn.textContent = "Waiting for the browser…";
  try {
    const nonce = await inv("collab_login_start");
    for (let i = 0; i < 150; i++) {               // ~5 minutes
      await new Promise((r) => setTimeout(r, 2000));
      const st = await inv("collab_login_poll", { nonce });
      if (st) { toast(`Signed in as ${st.name || st.email}`); await collabRefresh(); renderDetail(); return; }
    }
    toast("Sign-in timed out. Try again.");
  } catch (e) { toast(String(e), 6000); }
  btn.disabled = false;
  btn.textContent = "Sign in (Google or Discord)";
}

function renderCollabSidebar() {
  const b = $("pj-collab-body");
  if (!b) return;
  b.innerHTML = "";
  const st = collab.status;
  if (!st?.signed_in) {
    b.append(el("div", "hint", "Sign in to Crate Collab to share projects, send versions and listen together."));
    const btn = el("button", "btn btn-accent wide", "Sign in (Google or Discord)");
    btn.onclick = () => collabSignIn(btn);
    b.append(btn);
    return;
  }
  const who = el("div", "pj-collab-who");
  who.append(collabAvatar(st));
  const wt = el("div", "pj-collab-wt");
  const nm = el("div", "pj-collab-name", collab.me?.name || st.name || st.email);
  nm.append(tick(st.email));
  wt.append(nm);
  if (collab.me?.username) wt.append(el("div", "pj-collab-handle", "@" + collab.me.username));
  who.append(wt);
  const web = el("button", "btn btn-small", "Web ↗");
  web.title = "Open Crate Collab in your browser";
  web.onclick = () => inv("plugin:opener|open_url", { url: `${st.server}/collab/` }).catch((e) => toast(String(e)));
  who.append(web);
  b.append(who);
  const linked = new Set(Object.values(st.links || {}));
  const others = (collab.me?.projects || []).filter((rp) => !linked.has(rp.id));
  if (others.length) {
    b.append(el("div", "lbl", "Shared with you — not on this PC yet"));
    const ul = el("ul", "roots");
    for (const rp of others) {
      const li = el("li");
      li.append(el("span", "root-name", rp.name), el("span", "root-count", `v${rp.versions}`));
      li.title = `From ${nameOf(rp.owner)} · click to download the newest version`;
      li.style.cursor = "pointer";
      li.onclick = () => collabGetProject(rp);
      ul.append(li);
    }
    b.append(ul);
  }
}

/** A collaborator's project that isn't on this PC: download newest version into a folder and link it. */
async function collabGetProject(rp) {
  try {
    const j = await cc("GET", `/projects/${rp.id}`);
    const last = j.project.versions[j.project.versions.length - 1];
    if (!last) return toast("That project has no versions yet");
    const folder = await inv("pick_folder");
    if (!folder) return;
    const local = await inv("collab_pull_version", { project: rp.id, n: last.n, fileName: last.file, folder, open: false });
    await inv("collab_link", { local, project: rp.id });
    const watched = pj.data.folders.some((f) => local.toLowerCase().startsWith(f.path.toLowerCase()));
    if (!watched && confirm(`Saved as ${local}.\n\nAlso watch ${folder} so your saves of it are logged?`)) {
      await inv("projects_add_folder", { path: folder }).catch(() => {});
    }
    await inv("projects_rescan").catch(() => {});
    await collabRefresh();
    await loadProjects();
    pj.sel = local;
    renderProjects();
    toast(`${rp.name} is on this PC now`);
  } catch (e) { toast(String(e), 6000); }
}

async function remoteProject(id, force) {
  const c = collab.remote.get(id);
  if (c && !force && Date.now() - c.at < 20000) return c;
  const j = await cc("GET", `/projects/${id}`);
  const r = { ...j, at: Date.now() };
  collab.names = { ...collab.names, ...j.names };
  for (const e of j.verified || []) collab.checked.add(e);
  for (const e of j.gold || []) collab.golds.add(e);
  Object.assign(collab.badgeMap, j.badges || {});
  collab.remote.set(id, r);
  return r;
}

async function missingFor(pid, v) {
  const key = `${pid}#${v.n}`;
  if (collab.missing.has(key)) return collab.missing.get(key);
  const ext = [...new Set((v.flp?.channels || []).filter((c) => c.external).map((c) => c.plugin))];
  const miss = ext.length ? await inv("collab_missing_plugins", { names: ext }) : [];
  collab.missing.set(key, miss);
  return miss;
}

/** The collab box in a project's detail view. Filled asynchronously. */
function collabPanel(p) {
  const box = el("div", "pj-collab-panel");
  const st = collab.status;
  if (!st?.signed_in) {
    box.append(el("span", "hint", "Collab: sign in (sidebar) to share this project."));
    return box;
  }
  const id = st.links?.[p.path];
  if (!id) {
    const share = el("button", "btn", "⇄ Share this project…");
    share.onclick = async () => {
      const name = prompt("Name of the shared project:", p.name);
      if (!name) return;
      const who = prompt("Collaborators' Google emails (comma separated, can be empty):", "") ?? "";
      try {
        const { project } = await cc("POST", "/projects", { name, members: who.split(",").map((x) => x.trim()).filter(Boolean) });
        await inv("collab_link", { local: p.path, project: project.id });
        const last = p.versions[p.versions.length - 1];
        if (last) await inv("collab_push_version", { project: project.id, local: p.path, n: last.n, note: last.note || "first version" });
        toast("Shared — your newest version is uploaded");
        await collabRefresh();
        renderDetail();
      } catch (e) { toast(String(e), 6000); }
    };
    const linkSel = el("select");
    linkSel.append(new Option("…or link to a shared project", ""));
    for (const rp of collab.me?.projects || []) linkSel.append(new Option(rp.name, rp.id));
    linkSel.onchange = async () => {
      if (!linkSel.value) return;
      await inv("collab_link", { local: p.path, project: linkSel.value });
      await collabRefresh();
      renderDetail();
    };
    box.append(share, linkSel);
    return box;
  }

  box.append(el("span", "hint", "Loading shared versions…"));
  remoteProject(id).then(async (r) => {
    box.innerHTML = "";
    const rp = r.project;
    const head = el("div", "row-between");
    const title = el("div");
    title.append(el("b", "", `⇄ Shared: ${rp.name}`));
    const chips = el("span", "pj-members");
    chips.textContent = " · " + [rp.owner, ...rp.members].map(nameOf).join(", ");
    title.append(chips);
    const acts = el("div", "pj-actions");
    const refresh = el("button", "btn", "↻");
    refresh.title = "Refresh";
    refresh.onclick = () => { collab.remote.delete(id); renderDetail(); };
    const web = el("button", "btn", "Open web");
    web.onclick = () => inv("plugin:opener|open_url", { url: `${collab.status.server}/collab/#/p/${id}` });
    const unlink = el("button", "btn", "Unlink");
    unlink.title = "Stop linking this local project to the shared one (nothing is deleted)";
    unlink.onclick = async () => { await inv("collab_link", { local: p.path, project: null }); await collabRefresh(); renderDetail(); };
    const invite = el("button", "btn", "Invite…");
    invite.title = "Copy a ready-to-send invite (sign-in, app download, web link)";
    invite.onclick = async () => {
      const email = rp.owner === r.me ? prompt("Add someone to this project? Their Google email (or leave empty):", "") : "";
      if (email === null) return;
      try {
        if (email.trim()) { await cc("POST", `/projects/${id}/members`, { email: email.trim() }); collab.remote.delete(id); }
        const base = collab.status.server;
        const text = `Hey! I'd like to make music together in Crate 🎛️

1. Ask me to let you in (I add your Google email on the server).
2. Download the Crate app for Windows: ${base}/updates/windows
   (Windows says "unknown publisher" → More info → Run anyway.)
3. In Crate → Projects → Collab → Sign in with Google (same account).
   Our project "${rp.name}" shows up under "Shared with you".

No Windows? Use the web version: ${base}/collab/`;
        await navigator.clipboard.writeText(text);
        toast(email.trim() ? `${email.trim()} added — invite copied, paste it in WhatsApp/Discord` : "Invite copied — paste it in WhatsApp/Discord", 5000);
        if (email.trim()) renderDetail();
      } catch (e) { toast(String(e), 6000); }
    };
    const relBtn = el("button", "btn" + (pj.relOpen?.has(id) ? " btn-accent" : ""), "Release");
    relBtn.title = "Release info, cover art, store links and the music video";
    relBtn.onclick = () => { pj.relOpen = pj.relOpen || new Set(); pj.relOpen.has(id) ? pj.relOpen.delete(id) : pj.relOpen.add(id); renderDetail(); };
    acts.append(relBtn, invite, refresh, web, unlink);
    head.append(title, acts);
    box.append(head);
    if (pj.relOpen?.has(id)) box.append(releasePanel(id, rp));

    const mine = p.versions[p.versions.length - 1];
    const folder = dirOf(p.path);
    const me = r.me;

    // stem requests
    const reqs = [...rp.requests].reverse().filter((q) => !q.done || q.stems.length);
    for (const q of reqs) {
      const v = rp.versions.find((x) => x.n === q.version);
      const askedOfMe = v && v.by === me && q.by !== me;
      const line = el("div", "pj-req" + (q.done ? " done" : ""));
      line.append(el("b", "", askedOfMe ? `${nameOf(q.by)} asks you for stems` : q.by === me ? "Your stem request" : `${nameOf(q.by)} asked for stems`));
      const chText = (l) => l.map((c) => `${c.name} (${c.plugin})`).join(", ");
      if (q.channels.length > 6) {
        const det = el("details", "pj-fold");
        det.append(el("summary", "hint", ` from v${q.version}: ${chText(q.channels.slice(0, 4))} … +${q.channels.length - 4} more`), el("div", "hint", chText(q.channels)));
        line.append(det);
      } else line.append(el("span", "hint", ` from v${q.version}: ${chText(q.channels)}`));
      if (q.note) line.append(el("div", "note", q.note));
      // many delivered stems: fold the download buttons away
      let stemBox = line;
      if (q.stems.length > 6) {
        const det = el("details", "pj-fold");
        det.append(el("summary", "btn btn-small", `⤓ ${q.stems.length} stems delivered: show`));
        const all = el("button", "btn btn-small btn-accent", `⤓ Download all ${q.stems.length}`);
        all.onclick = async () => {
          all.disabled = true;
          const target = `${folder}${sep(folder)}${p.name} stems`;
          let n = 0;
          for (const s of q.stems) {
            all.textContent = `⤓ ${++n} / ${q.stems.length}…`;
            try { await inv("collab_pull_stem", { project: id, request: q.id, hash: s.hash, name: s.name, folder: target }); }
            catch (e) { toast(String(e), 6000); }
          }
          all.textContent = "✓ Downloaded";
          inv("reveal", { path: target }).catch(() => {});
        };
        const wrap = el("div", "pj-fold-body");
        det.append(wrap);
        line.append(all, det);
        stemBox = wrap;
      }
      for (const s of q.stems) {
        const sb = el("button", "btn", `⤓ ${s.name}`);
        sb.onclick = async () => {
          try {
            const target = `${folder}${sep(folder)}${p.name} stems`;
            const path = await inv("collab_pull_stem", { project: id, request: q.id, hash: s.hash, name: s.name, folder: target });
            toast(`Saved ${path}`, 5000);
            inv("reveal", { path }).catch(() => {});
          } catch (e) { toast(String(e), 6000); }
        };
        stemBox.append(sb);
      }
      if (askedOfMe && !q.done) {
        const send = el("button", "btn btn-accent", "Send stems…");
        send.onclick = async () => {
          const files = await inv("collab_pick_files");
          if (!files.length) return;
          send.disabled = true;
          send.textContent = `Uploading ${files.length}…`;
          try {
            await inv("collab_push_stems", { project: id, request: q.id, files });
            await cc("POST", `/projects/${id}/requests/${q.id}`, { done: true });
            toast("Stems sent");
            collab.remote.delete(id);
            renderDetail();
          } catch (e) { toast(String(e), 6000); send.disabled = false; send.textContent = "Send stems…"; }
        };
        line.append(send);
      }
      box.append(line);
    }

    // their versions (and mine as uploaded), newest first
    const list = el("ol", "pj-remote");
    for (const v of [...rp.versions].reverse()) {
      const li = el("li");
      const top = el("div", "pj-ver-row");
      top.append(el("span", "pj-vnum", `v${v.n}`), (() => { const w = el("span", "pj-when", v.by === me ? "you" : nameOf(v.by)); w.append(tick(v.by)); return w; })(), el("span", "pj-facts", relTime(v.at)));
      if (v.by !== me) for (const [cls, txt] of diffInfo(mine?.flp, v.flp)) top.append(el("span", "pj-chip " + cls, txt));
      li.append(top);
      if (v.note) li.append(el("div", "note", v.note));
      if (v.audio || (v.stems || []).length) li.append(remoteMedia(id, rp, v));
      if (v.by !== me) {
        const row = el("div", "pj-ver-actions");
        const open = el("button", "btn", "Open their version");
        open.onclick = async () => {
          try {
            const stem = v.file.replace(/\.[^.]+$/, "");
            const ext = (v.file.match(/\.[^.]+$/) || [".flp"])[0];
            await inv("collab_pull_version", { project: id, n: v.n, fileName: `${stem} [v${v.n} ${nameOf(v.by)}]${ext}`, folder, open: true });
          } catch (e) { toast(String(e), 6000); }
        };
        row.append(open);
        const missEl = el("span", "hint", "checking plugins…");
        row.append(missEl);
        const allCh = v.flp?.channels || [];
        if (v.by !== me && allCh.length) {
          const all = el("button", "btn", "All stems");
          all.title = "Ask for every channel as a stem (+ MIDI), e.g. to continue in Ableton or another DAW";
          all.onclick = async () => {
            const note = prompt(`Ask ${nameOf(v.by)} for all ${allCh.length} channels as stems?\n\nNote (optional):`, "Full stem set + MIDI, all starting at bar 1 (other DAW)");
            if (note === null) return;
            try {
              await cc("POST", `/projects/${id}/requests`, { version: v.n, channels: allCh.map((c) => ({ name: c.name, plugin: c.plugin })), note });
              toast(`Stem request sent to ${nameOf(v.by)}`);
              collab.remote.delete(id);
              renderDetail();
            } catch (e) { toast(String(e), 6000); }
          };
          row.append(all);
        }
        li.append(row);
        missingFor(id, v).then((miss) => {
          missEl.textContent = "";
          if (!miss.length) { missEl.textContent = "✓ you have all their plugins"; return; }
          missEl.append(el("span", "pj-chip del", `missing: ${miss.join(", ")}`));
          const chans = (v.flp?.channels || []).filter((c) => miss.includes(c.plugin));
          const already = rp.requests.some((q) => q.version === v.n && q.by === me);
          const ask = el("button", "btn btn-accent", already ? "Stems requested" : `Request ${chans.length} stem${chans.length > 1 ? "s" : ""}`);
          ask.disabled = already || !chans.length;
          ask.onclick = async () => {
            const note = prompt(`Ask ${nameOf(v.by)} for stems of: ${chans.map((c) => c.name).join(", ")}\n\nNote (optional):`, "dry, 24-bit please");
            if (note === null) return;
            try {
              await cc("POST", `/projects/${id}/requests`, { version: v.n, channels: chans.map((c) => ({ name: c.name, plugin: c.plugin })), note });
              toast(`Stem request sent to ${nameOf(v.by)}`);
              collab.remote.delete(id);
              renderDetail();
            } catch (e) { toast(String(e), 6000); }
          };
          row.append(ask);
        }).catch(() => { missEl.textContent = ""; });
      }
      list.append(li);
    }
    if (!rp.versions.length) list.append(el("li", "hint", "No shared versions yet. Use “⇪ Send to collab” on one of your versions."));
    box.append(list);
  }).catch((e) => {
    box.innerHTML = "";
    box.append(el("span", "hint", `Collab: ${e}`));
  });
  return box;
}

if (IS_DESKTOP) {
  collabRefresh();
  setInterval(() => { if (!document.hidden && document.body.dataset.view === "projects" && collab.status?.signed_in) collabRefresh(); }, 5 * 60 * 1000);
}
