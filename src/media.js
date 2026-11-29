/* Crate desktop — renders, stems, release info and a small player.
 *
 * Renders: FL writes "<project>.wav" when you render (Ctrl+R). Assign one to a version and
 * Crate keeps its own copy (the next render overwrites the file), plays it, and can send it
 * to the shared version as the bounce.
 * Stems: "Export → Split mixer tracks" files next to the project (or in a "… stems" folder)
 * are found automatically, play stacked, and can upload to collab, by hand or automatically.
 * Release: the shared project's release info + cover art, same as Crate Collab on the web.
 * Uses globals from main.js / projects.js: $, el, toast, inv, pj, collab, cc, remoteProject,
 * loadProjects, renderDetail, relTime, fmtBytes.
 */
"use strict";

const loadJ = (k) => { try { return JSON.parse(localStorage.getItem(k) || "{}"); } catch { return {}; } };
const saveJ = (k, v) => { try { localStorage.setItem(k, JSON.stringify(v)); } catch {} };
const AUTO_KEY = "crate.autostems.v1";
const SENT_KEY = "crate.stemsent.v1";
const autoStems = loadJ(AUTO_KEY);
const stemSent = loadJ(SENT_KEY);
const MIME = { wav: "audio/wav", mp3: "audio/mpeg", flac: "audio/flac", ogg: "audio/ogg", m4a: "audio/mp4", aif: "audio/aiff", aiff: "audio/aiff" };
const mimeOf = (name) => MIME[(name.split(".").pop() || "").toLowerCase()] || "audio/wav";
const openUrl = (url) => inv("plugin:opener|open_url", { url }).catch((e) => toast(String(e)));
const serverBase = () => (collab.status?.server || "").replace(/\/$/, "");

// ------------------------------------------------------------------ helpers
const mediaCache = new Map(); // project path → { at, m }
async function mediaFor(p, force) {
  const c = mediaCache.get(p.path);
  if (c && !force && Date.now() - c.at < 15000) return c.m;
  const m = await inv("project_media", { path: p.path });
  mediaCache.set(p.path, { at: Date.now(), m });
  return m;
}

const blobUrls = new Map();
/** Play a file on this PC straight from disk (streamed, with seeking), instead of reading
 *  the whole file into memory: 34 WAV stems would otherwise take over 1 GB. */
function diskUrl(path) {
  return TAURI?.core?.convertFileSrc ? TAURI.core.convertFileSrc(path) : null;
}

async function bytesUrl(key, cmd, args, name) {
  if (blobUrls.has(key)) return blobUrls.get(key);
  const buf = await inv(cmd, args);
  const url = URL.createObjectURL(new Blob([buf], { type: mimeOf(name) }));
  blobUrls.set(key, url);
  return url;
}

/** Length + waveform (400 bars, hex) of audio bytes; skipped for very big files. */
async function analyseBytes(buf) {
  const out = { duration: 0, peaks: "" };
  try {
    if (buf.byteLength > 200 * 1024 * 1024) return out;
    const ac = new (window.AudioContext || window.webkitAudioContext)();
    const b = await ac.decodeAudioData(buf.slice(0));
    ac.close?.();
    out.duration = b.duration;
    const N = 400, ch = b.getChannelData(0), step = Math.max(1, Math.floor(ch.length / N));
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
const hexPeaks = (h) => (h ? h.match(/../g).map((x) => parseInt(x, 16)) : []);

/** Waveform of a local file, worked out once per file (kept for this session). */
const peakCache = new Map();
function peaksOf(key, getBytes, size) {
  if (peakCache.has(key)) return peakCache.get(key);
  const pr = (size && size > 200 * 1024 * 1024 ? Promise.resolve({ peaks: "" }) : getBytes().then(analyseBytes)).then((a) => hexPeaks(a.peaks));
  peakCache.set(key, pr);
  return pr;
}

/** Waveform + length of a file on this PC: WAV is read in Rust (light), others decoded here. */
// waveforms of files on this PC survive restarts (keyed by path + size + date)
const PEAK_KEY = "crate.peaks.v1";
let peakStore = loadJ(PEAK_KEY);
function peakSave(key, v) {
  peakStore[key] = [Date.now(), v.duration || 0, (v.peaks || []).map((x) => x.toString(16).padStart(2, "0")).join("")];
  const keys = Object.keys(peakStore);
  if (keys.length > 3000) keys.sort((a, b) => peakStore[a][0] - peakStore[b][0]).slice(0, keys.length - 2500).forEach((k) => delete peakStore[k]);
  saveJ(PEAK_KEY, peakStore);
}
function filePeaks(s) {
  const key = `fp:${s.path}:${s.size}:${s.modified}`;
  if (peakCache.has(key)) return peakCache.get(key);
  const hit = peakStore[key];
  if (hit && hit[2]) {
    const v = Promise.resolve({ duration: hit[1], peaks: hexPeaks(hit[2]) });
    peakCache.set(key, v);
    return v;
  }
  const pr = inv("audio_peaks", { path: s.path })
    .then(([duration, peaks]) => ({ duration, peaks }))
    .catch(() => (s.size > 60 * 1024 * 1024 ? { duration: 0, peaks: [] } : inv("audio_file", { path: s.path }).then(analyseBytes).then((a) => ({ duration: a.duration, peaks: hexPeaks(a.peaks) }))))
    .then((v) => { if (v.peaks && v.peaks.length) peakSave(key, v); return v; });
  peakCache.set(key, pr);
  return pr;
}

function drawPeaks(cv, peaks, done) {
  const dpr = window.devicePixelRatio || 1;
  const w = cv.clientWidth, h = cv.clientHeight;
  if (!w || !h) return;
  if (cv.width !== Math.round(w * dpr)) { cv.width = Math.round(w * dpr); cv.height = Math.round(h * dpr); }
  const g = cv.getContext("2d");
  g.setTransform(dpr, 0, 0, dpr, 0, 0);
  g.clearRect(0, 0, w, h);
  const css = getComputedStyle(document.documentElement);
  const on = css.getPropertyValue("--accent").trim() || "#ff7a1a";
  const off = css.getPropertyValue("--wave").trim() || "#6b717a";
  const n = peaks.length ? Math.min(peaks.length, Math.floor(w / 3)) : Math.floor(w / 3);
  const bw = w / n;
  for (let i = 0; i < n; i++) {
    const pk = peaks.length ? peaks[Math.floor((i / n) * peaks.length)] / 255 : 0.12;
    const bh = Math.max(2, pk * (h - 2));
    g.fillStyle = i / n < done ? on : off;
    g.fillRect(i * bw + 0.5, (h - bh) / 2, Math.max(1, bw - 1.5), bh);
  }
}

/** The shared version that holds the same .flp as this local version (same hash). */
function sharedTwin(rp, v) {
  return rp?.versions.find((x) => x.hash === v.hash);
}

async function signedPlay(pid, hash) {
  const j = await cc("POST", `/projects/${pid}/play`, { hash });
  return serverBase() + j.url;
}

// ------------------------------------------------------------------ audio cache
// Bounces and stems from Collab are kept on disk by hash (LRU, ~4 GB): the second play is
// instant and works offline. First play streams right away and fills the cache meanwhile.
const CACHE_GB = 4;
const cacheUrls = new Map();
async function cachedPlay(pid, hash, name) {
  if (cacheUrls.has(hash)) return cacheUrls.get(hash);
  try {
    const buf = await inv("audio_cache_get", { hash });
    const url = URL.createObjectURL(new Blob([buf], { type: mimeOf(name || "") }));
    cacheUrls.set(hash, url);
    return url;
  } catch {}
  const url = await signedPlay(pid, hash);
  inv("audio_cache_fill", { hash, url, limitGb: CACHE_GB }).catch((e) => console.warn("cache", e));
  return url;
}

async function cacheInfo() {
  const el2 = $("set-cache");
  if (!el2) return;
  try {
    const [bytes, n] = await inv("audio_cache_info");
    el2.textContent = `${fmtBytes(bytes)} in ${n} file${n === 1 ? "" : "s"} (max ${CACHE_GB} GB, least recently played goes first)`;
  } catch (e) { el2.textContent = String(e); }
}
setInterval(() => { if (!document.hidden && !$("settings")?.classList.contains("hidden")) cacheInfo(); }, 3000);
document.addEventListener("click", async (e) => {
  if (e.target?.id !== "set-cache-clear") return;
  const n = await inv("audio_cache_clear").catch(() => 0);
  for (const u of cacheUrls.values()) URL.revokeObjectURL(u);
  cacheUrls.clear();
  toast(`Cache cleared (${n} files)`);
  cacheInfo();
});

// ------------------------------------------------------------------ small player
const ap = { audio: new Audio(), title: "", sub: "" };
ap.audio.preload = "auto";
function apPlay(url, title, sub, peaks) {
  window.stemStackPause && window.stemStackPause();
  if (ap.audio.src !== url) ap.audio.src = url;
  ap.title = title;
  ap.sub = sub || "";
  ap.peaks = [];
  // peaks: an array, or a promise of one (worked out from the file)
  Promise.resolve(peaks).then((pk) => { if (ap.audio.src === url && pk && pk.length) { ap.peaks = pk; ap.paint && ap.paint(); } }).catch(() => {});
  ap.audio.play().catch((e) => toast(String(e)));
  apRender();
}
function apRender() {
  const bar = $("app-player");
  if (!bar) return;
  if (!ap.audio.src) { bar.classList.add("hidden"); return; }
  bar.classList.remove("hidden");
  bar.innerHTML = "";
  const pp = el("button", "btn btn-accent ap-pp", ap.audio.paused ? "▶" : "⏸");
  pp.title = "Play / pause";
  pp.onclick = () => (ap.audio.paused ? ap.audio.play() : ap.audio.pause());
  const t = el("div", "ap-t");
  t.append(el("b", "", ap.title), el("span", "hint", ap.sub));
  const seek = el("canvas", "ap-wave");
  seek.setAttribute("aria-label", "Seek");
  let drag = false;
  const go = (e) => {
    const b = seek.getBoundingClientRect();
    if (ap.audio.duration) ap.audio.currentTime = Math.max(0, Math.min(1, (e.clientX - b.left) / b.width)) * ap.audio.duration;
  };
  seek.onpointerdown = (e) => { drag = true; seek.setPointerCapture(e.pointerId); go(e); };
  seek.onpointermove = (e) => { if (drag) go(e); };
  seek.onpointerup = () => { drag = false; };
  const time = el("span", "hint ap-time", "0:00");
  const x = el("button", "btn", "✕");
  x.title = "Close the player";
  x.onclick = () => { ap.audio.pause(); ap.audio.removeAttribute("src"); ap.audio.load(); apRender(); };
  bar.append(pp, t, seek, time, x);
  ap.paint = () => {
    const d = ap.audio.duration || 0;
    const f = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;
    drawPeaks(seek, ap.peaks || [], d ? ap.audio.currentTime / d : 0);
    time.textContent = `${f(ap.audio.currentTime)} / ${f(d)}`;
    pp.textContent = ap.audio.paused ? "▶" : "⏸";
  };
  ap.paint();
  requestAnimationFrame(() => ap.paint && ap.paint());
}
window.addEventListener("resize", () => ap.paint && ap.paint());
for (const ev of ["timeupdate", "play", "pause", "loadedmetadata", "ended"]) ap.audio.addEventListener(ev, () => ap.paint && ap.paint());
document.addEventListener("keydown", (e) => {
  if (e.code === "Space" && ap.audio.src && !/INPUT|TEXTAREA|SELECT|BUTTON/.test(document.activeElement?.tagName || "")) {
    e.preventDefault();
    ap.audio.paused ? ap.audio.play() : ap.audio.pause();
  }
});

// ------------------------------------------------------------------ render on a version
/** Inside an opened version: play / assign / send its render. */
function renderSection(p, v) {
  const box = el("div", "pj-render");
  const shared = collab.status?.signed_in && collab.status.links?.[p.path];
  if (v.audio) {
    const play = el("button", "btn btn-accent", `▶ ${v.audio.name}`);
    play.title = `Play the render kept with v${v.n}`;
    play.onclick = async () => {
      try {
        const key = `v:${p.path}#${v.n}:${v.audio.file}`;
        const stored = await inv("version_audio_path", { path: p.path, n: v.n });
        apPlay(diskUrl(stored) || (await bytesUrl(key, "version_audio", { path: p.path, n: v.n }, v.audio.name)), `${p.name} · v${v.n}`, v.audio.name,
          peaksOf(key, () => inv("version_audio", { path: p.path, n: v.n }), v.audio.size));
      }
      catch (e) { toast(String(e), 5000); }
    };
    box.append(el("span", "hint", "🎧 Render"), play);
    // the render's waveform right in the version; click it to play from there
    const key = `v:${p.path}#${v.n}:${v.audio.file}`;
    const mini = el("canvas", "pj-mini-wave");
    mini.title = "Click to play from here";
    mini.onclick = async (e) => {
      const x = (e.clientX - mini.getBoundingClientRect().left) / mini.clientWidth;
      await play.onclick();
      const seekTo = () => { if (ap.audio.duration) ap.audio.currentTime = x * ap.audio.duration; };
      ap.audio.readyState > 0 ? seekTo() : ap.audio.addEventListener("loadedmetadata", seekTo, { once: true });
    };
    box.append(mini);
    peaksOf(key, () => inv("version_audio", { path: p.path, n: v.n }), v.audio.size).then((pk) => drawPeaks(mini, pk, 0)).catch(() => {});
    requestAnimationFrame(() => drawPeaks(mini, [], 0));
    if (shared) {
      const send = el("button", "btn", "⇪ Send render to collab");
      send.title = "Make it the bounce of the matching shared version, so everyone can listen";
      send.onclick = async () => {
        send.disabled = true;
        try {
          const r = await remoteProject(shared, true);
          const twin = sharedTwin(r.project, v);
          if (!twin) { toast(`Send v${v.n} to collab first (⇪ Send to collab), then its render`, 6000); send.disabled = false; return; }
          send.textContent = "Reading the waveform…";
          const buf = await inv("version_audio", { path: p.path, n: v.n });
          const a = await analyseBytes(buf);
          send.textContent = "Uploading…";
          const path = await inv("version_audio_path", { path: p.path, n: v.n });
          await inv("collab_push_audio", { project: shared, n: twin.n, file: { path, duration: a.duration, peaks: a.peaks }, name: v.audio.name });
          toast(`Render is now the bounce of shared v${twin.n}`);
          collab.remote.delete(shared);
          renderDetail();
        } catch (e) { toast(String(e), 6000); send.disabled = false; send.textContent = "⇪ Send render to collab"; }
      };
      box.append(send);
    }
    const rm = el("button", "btn", "Remove");
    rm.onclick = () => { if (confirm(`Remove the render from v${v.n}?`)) loadProjects(inv("version_clear_audio", { path: p.path, n: v.n })); };
    box.append(rm);
    return box;
  }
  box.append(el("span", "hint", "🎧 No render on this version."));
  const assign = (file) => loadProjects(inv("version_set_audio", { path: p.path, n: v.n, file })).then(() => toast(`Render kept with v${v.n}`));
  mediaFor(p).then((m) => {
    for (const b of m.bounces.slice(0, 3)) {
      const btn = el("button", "btn", `Use ${b.name}`);
      btn.title = `${fmtBytes(b.size)} · rendered ${relTime(b.modified)} — Crate keeps its own copy`;
      btn.onclick = () => assign(b.path);
      box.insertBefore(btn, pick);
    }
  }).catch(() => {});
  const pick = el("button", "btn", "Pick a file…");
  pick.onclick = async () => { const [f] = await inv("pick_audio", { multiple: false }); if (f) assign(f); };
  box.append(pick);
  return box;
}

// ------------------------------------------------------------------ stems next to the project
function stemSig(m) {
  return m.stems.map((s) => `${s.name}:${s.size}:${s.modified}`).join("|");
}

async function uploadStems(p, m, btn) {
  const id = collab.status?.links?.[p.path];
  if (!id) return;
  const r = await remoteProject(id, true);
  const mine = p.versions[p.versions.length - 1];
  const twin = (mine && sharedTwin(r.project, mine)) || r.project.versions[r.project.versions.length - 1];
  if (!twin) { toast("Send a version to collab first; stems go onto a shared version", 6000); return false; }
  let i = 0;
  for (const s of m.stems) {
    i++;
    if (btn) btn.textContent = `Stem ${i} / ${m.stems.length}…`;
    let meta = { path: s.path, duration: 0, peaks: "" };
    if (s.size < 150 * 1024 * 1024) {
      try { const buf = await inv("audio_file", { path: s.path }); Object.assign(meta, await analyseBytes(buf)); } catch {}
    }
    await inv("collab_push_version_stems", { project: id, n: twin.n, files: [meta] });
  }
  stemSent[p.path] = stemSig(m);
  saveJ(SENT_KEY, stemSent);
  collab.remote.delete(id);
  toast(`${m.stems.length} stems on shared v${twin.n}`, 5000);
  return true;
}

/** Stems panel in a project's detail: play the stems found next to it, send them to collab. */
function stemsPanel(p) {
  const box = el("div", "pj-stems");
  mediaFor(p).then((m) => {
    if (!m.stems.length) {
      box.append(el("div", "hint", "🎚 No stems found. In FL: File → Export → WAV with “Split mixer tracks”, next to the project (or into a “stems” folder) and they show up here."));
      return;
    }
    const newest = Math.max(...m.stems.map((s) => s.modified));
    const head = el("div", "pj-stems-head");
    head.append(el("b", "", `🎚 ${m.stems.length} stems`), el("span", "hint", ` exported ${relTime(newest)} · ${m.stems_dir}`));
    const show = el("button", "btn btn-small", "⇱ Folder");
    show.onclick = () => inv("reveal", { path: m.stems[0].path }).catch(() => {});
    head.append(show);
    box.append(head);
    box.append(stemStack({
      key: `local:${p.path}`,
      title: p.name,
      stems: m.stems.map((s) => ({
        name: s.name,
        url: async () => diskUrl(s.path) || bytesUrl(`f:${s.path}:${s.modified}`, "audio_file", { path: s.path }, s.name),
        loadPeaks: () => filePeaks(s),
      })),
      onPlay: () => ap.audio.pause(),
    }));
    const id = collab.status?.signed_in && collab.status.links?.[p.path];
    if (!id) return;
    const row = el("div", "pj-ver-actions");
    const sent = stemSent[p.path] === stemSig(m);
    const up = el("button", "btn" + (sent ? "" : " btn-accent"), sent ? "✓ Uploaded to collab" : "⇪ Upload stems to collab");
    up.onclick = async () => {
      up.disabled = true;
      try { await uploadStems(p, m, up); renderDetail(); } catch (e) { toast(String(e), 6000); up.disabled = false; up.textContent = "Try again"; }
    };
    const auto = el("label", "check");
    const cb = el("input");
    cb.type = "checkbox";
    cb.checked = !!autoStems[p.path];
    cb.onchange = () => { autoStems[p.path] = cb.checked; saveJ(AUTO_KEY, autoStems); if (cb.checked) autoCheck(p); };
    auto.append(cb, document.createTextNode(" Upload new stems automatically"));
    auto.title = "When you export a new set of stems for this project, Crate uploads them to the matching shared version";
    row.append(up, auto);
    box.append(row);
  }).catch((e) => box.append(el("div", "hint", String(e))));
  return box;
}

const autoBusy = new Set();
async function autoCheck(p) {
  if (!autoStems[p.path] || autoBusy.has(p.path) || !collab.status?.links?.[p.path]) return;
  try {
    const m = await mediaFor(p, true);
    if (!m.stems.length || stemSent[p.path] === stemSig(m)) return;
    // wait until the export is finished: nothing written in the last 30 s
    if (Date.now() / 1000 - Math.max(...m.stems.map((s) => s.modified)) < 30) return;
    autoBusy.add(p.path);
    toast(`Uploading new stems of ${p.name}…`, 4000);
    await uploadStems(p, m);
  } catch (e) { console.warn(e); }
  finally { autoBusy.delete(p.path); }
}
setInterval(() => {
  if (!collab.status?.signed_in) return;
  for (const p of pj.data.projects) if (autoStems[p.path]) autoCheck(p);
}, 90 * 1000);

// ------------------------------------------------------------------ shared versions: bounce + stems
function remoteMedia(id, rp, v) {
  const box = el("div", "pj-remote-media");
  if (v.audio) {
    const b = el("button", "btn btn-small", `▶ ${v.audio.name}`);
    b.onclick = async () => { try { apPlay(await cachedPlay(id, v.audio.hash, v.audio.name), `${rp.name} · v${v.n}`, v.audio.name, v.audio.peaks || []); } catch (e) { toast(String(e)); } };
    box.append(b);
  }
  if ((v.stems || []).length) {
    box.append(stemStack({
      key: `${id}#${v.n}`,
      title: rp.name,
      stems: v.stems.map((s) => ({ name: s.name, peaks: s.peaks || [], duration: s.duration || 0, url: () => cachedPlay(id, s.hash, s.name) })),
      onPlay: () => ap.audio.pause(),
    }));
  }
  return box;
}

// ------------------------------------------------------------------ release (shared project)
const REL_STATUS = { "in progress": "In progress", mixing: "Mixing", mastered: "Mastered", released: "Released" };
function relStatus(r) {
  if (r?.date && r.date <= new Date().toISOString().slice(0, 10)) return "released";
  return REL_STATUS[r?.status] ? r.status : "in progress";
}

function releasePanel(id, rp, editing) {
  const r = rp.release || {};
  const box = el("div", "pj-release");
  if (editing) return releaseFormApp(id, rp, box);
  const hero = el("div", "pj-rel-hero");
  const cover = el("div", "pj-rel-cover" + (r.cover ? " has" : ""));
  if (r.cover) {
    const img = el("img");
    img.src = `${serverBase()}/collab/api/covers/${r.cover}`;
    img.alt = "Cover";
    cover.append(img);
  } else cover.append(el("span", "hint", "No cover yet"));
  const cb = el("button", "btn btn-small pj-rel-cover-btn", r.cover ? "Change cover" : "＋ Cover");
  cb.title = "JPG, PNG or WebP, square (3000×3000 for stores), up to 15 MB";
  cb.onclick = async () => {
    const f = await inv("pick_image");
    if (!f) return;
    cb.disabled = true;
    try { await inv("collab_set_cover", { project: id, path: f }); toast("Cover saved"); collab.remote.delete(id); renderDetail(); }
    catch (e) { toast(String(e), 6000); cb.disabled = false; }
  };
  cover.append(cb);
  const info = el("div", "pj-rel-info");
  const st = relStatus(r);
  info.append(el("span", "pj-rel-pill s-" + st.replace(" ", "-"), REL_STATUS[st].toUpperCase()), el("h3", "", r.title || rp.name));
  const by = [r.artists, r.label].filter(Boolean).join(" · ");
  if (by) info.append(el("div", "hint", by));
  const dl = el("dl", "pj-rel-dl");
  const row = (k, val) => { if (val) dl.append(el("dt", "", k), el("dd", "", val)); };
  row("Release date", r.date);
  row("ISRC · UPC", [r.isrc, r.upc].filter(Boolean).join(" · "));
  row("Genre · BPM · key", [r.genre, r.bpm, r.key].filter(Boolean).join(" · "));
  row("Mastered by", r.mastered_by);
  row("Credits", r.credits);
  if (dl.children.length) info.append(dl);
  const btns = el("div", "pj-ver-actions");
  const withAudio = [...rp.versions].reverse().filter((v) => v.audio);
  const master = withAudio.find((v) => v.n === r.master) || withAudio[0];
  if (master) {
    const pl = el("button", "btn btn-accent", `▶ Final master (v${master.n})`);
    pl.onclick = async () => { try { apPlay(await cachedPlay(id, master.audio.hash, master.audio.name), `${r.title || rp.name} · final master`, master.audio.name, master.audio.peaks || []); } catch (e) { toast(String(e)); } };
    btns.append(pl);
    const dl = el("button", "btn", "⤓ Download with tags");
    dl.title = "The final master with title, artists, ISRC, cover… written into the file";
    dl.onclick = async () => {
      try {
        const j = await cc("POST", `/projects/${id}/play`, { hash: master.audio.hash, download: true, tagged: true });
        openUrl(serverBase() + j.url);
      } catch (e) { toast(String(e), 5000); }
    };
    btns.append(dl);
  }
  for (const l of r.links || []) {
    const b = el("button", "btn", l.name || "Link");
    b.onclick = () => l.url && openUrl(l.url);
    btns.append(b);
  }
  if (r.video) {
    const b = el("button", "btn", "▶ Music video");
    b.onclick = () => openUrl(r.video);
    btns.append(b);
  }
  const ed = el("button", "btn", rp.release ? "Edit release info" : "＋ Add release info");
  ed.onclick = () => box.replaceWith(releasePanel(id, rp, true));
  btns.append(ed);
  info.append(btns);
  hero.append(cover, info);
  box.append(hero);
  if (r.video_note) {
    const sc = el("div", "pj-rel-script");
    sc.append(el("div", "lbl", "Music video script / notes"), el("div", "", r.video_note));
    box.append(sc);
  }
  return box;
}

function releaseFormApp(id, rp, box) {
  const r = rp.release || {};
  box.classList.add("form");
  const f = {};
  const grid = el("div", "pj-rel-grid");
  const field = (k, label, ph, type = "text") => {
    const w = el("label", "field");
    const i = el(type === "area" ? "textarea" : "input");
    if (type !== "area") i.type = type;
    i.value = r[k] ?? "";
    i.placeholder = ph || "";
    f[k] = i;
    w.append(el("span", "lbl", label), i);
    grid.append(w);
  };
  field("title", "Title", rp.name); field("artists", "Artists", "You & …");
  field("genre", "Genre", "Hardstyle"); field("key", "Key", "F# minor");
  field("bpm", "BPM", "150"); field("date", "Release date", "", "date");
  field("label", "Label", "Your label"); field("mastered_by", "Mastered by", "");
  field("isrc", "ISRC", "BE-XXX-26-00001"); field("upc", "UPC", "");
  const sw = el("label", "field");
  const ss = el("select");
  for (const [k, v] of Object.entries(REL_STATUS)) ss.append(new Option(v, k));
  ss.value = REL_STATUS[r.status] ? r.status : "in progress";
  sw.append(el("span", "lbl", "Status"), ss);
  const mw = el("label", "field");
  const ms = el("select");
  ms.append(new Option("Newest version with a bounce", ""));
  for (const v of [...rp.versions].reverse().filter((v) => v.audio)) ms.append(new Option(`v${v.n} · ${v.audio.name}`, String(v.n)));
  ms.value = r.master ? String(r.master) : "";
  mw.append(el("span", "lbl", "Final master"), ms);
  grid.append(sw, mw);
  box.append(el("h3", "", "Release info"), grid);
  const links = el("textarea");
  links.rows = 3;
  links.placeholder = "Spotify https://open.spotify.com/…\nBeatport https://www.beatport.com/…";
  links.value = (r.links || []).map((l) => `${l.name} ${l.url}`.trim()).join("\n");
  const lw = el("label", "field");
  lw.append(el("span", "lbl", "Store links (one per line: name, then the link)"), links);
  box.append(lw);
  const g2 = el("div", "pj-rel-grid");
  const keep = grid;
  // video + credits go in their own block
  const vfield = (k, label, ph, type) => { const w = el("label", "field"); const i = el(type === "area" ? "textarea" : "input"); if (type !== "area") i.type = type || "text"; i.value = r[k] ?? ""; i.placeholder = ph; f[k] = i; w.append(el("span", "lbl", label), i); g2.append(w); };
  vfield("video", "Music video link", "https://youtu.be/…", "url");
  vfield("video_note", "Video script / notes", "0:00 Night city…", "area");
  vfield("credits", "Credits", "Vocals: …", "area");
  box.append(g2);
  void keep;
  const row = el("div", "pj-ver-actions");
  const save = el("button", "btn btn-accent", "Save");
  const cancel = el("button", "btn", "Cancel");
  cancel.onclick = () => renderDetail();
  save.onclick = async () => {
    const body = {};
    for (const [k, i] of Object.entries(f)) body[k] = i.value;
    body.status = ss.value;
    body.master = ms.value ? +ms.value : null;
    body.links = links.value.split("\n").map((l) => l.trim()).filter(Boolean).map((l) => {
      const m = l.match(/^(.*?)\s*(https?:\/\/\S+)\s*$/);
      return m ? { name: m[1].replace(/[:\-–]\s*$/, "").trim() || "Link", url: m[2] } : { name: l, url: "" };
    });
    save.disabled = true;
    try { await cc("PUT", `/projects/${id}/release`, body); toast("Release info saved"); collab.remote.delete(id); renderDetail(); }
    catch (e) { toast(String(e), 6000); save.disabled = false; }
  };
  row.append(save, cancel);
  box.append(row);
  return box;
}

// ------------------------------------------------------------------ Ko-fi + credits
async function kofiSetup() {
  for (const a of document.querySelectorAll(".ext-link")) a.onclick = (e) => { e.preventDefault(); openUrl(a.dataset.url); };
  try {
    const j = await cc("GET", "/health");
    if (!j?.kofi) return;
    const url = `https://ko-fi.com/${encodeURIComponent(j.kofi)}`;
    const b = $("set-kofi");
    if (b) { b.classList.remove("hidden"); b.onclick = () => openUrl(url); }
    const f = $("foot-kofi");
    if (f) { f.classList.remove("hidden"); f.onclick = (e) => { e.preventDefault(); openUrl(url); }; }
  } catch {}
}
if (typeof IS_DESKTOP !== "undefined" && IS_DESKTOP) setTimeout(kofiSetup, 3000);

// ------------------------------------------------------------------ error log
// Errors in the screens go to crate.log too (Settings → Open the log folder).
if (typeof IS_DESKTOP !== "undefined" && IS_DESKTOP) {
  const send = (m) => inv("app_log", { msg: String(m).slice(0, 2000) }).catch(() => {});
  window.addEventListener("error", (e) => send(`${e.message} @ ${e.filename}:${e.lineno}`));
  window.addEventListener("unhandledrejection", (e) => send(`unhandled: ${e.reason?.stack || e.reason}`));
  document.addEventListener("click", async (e) => {
    if (e.target?.id !== "set-logs") return;
    const p = await inv("app_log_path").catch(() => null);
    if (p) inv("reveal", { path: p }).catch((err) => toast(String(err)));
  });
}
