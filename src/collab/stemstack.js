/* Crate — stacked stem player (shared by Crate Collab on the web and the desktop app).
 *
 * stemStack({ key, title, stems, onPlay }) → element
 *   stems: [{ name, peaks?: number[] (0–255), duration?, url: () => Promise<string> }]
 *   onPlay: called when the stack starts, so other players can pause.
 *
 * Every stem gets its own <audio>; the first one that plays is the clock and the
 * others are nudged back in line when they drift. Mute (M) / solo (S) / volume per
 * stem, one waveform per row (played part in orange, loaded part grey), scrub on any
 * row, and the whole stack folds away (remembered per key).
 */
"use strict";

(function () {
  const FOLD_KEY = "crate.stemstack.open.v1";
  let openState = {};
  try { openState = JSON.parse(localStorage.getItem(FOLD_KEY) || "{}"); } catch (_) {}
  const saveOpen = () => { try { localStorage.setItem(FOLD_KEY, JSON.stringify(openState)); } catch (_) {} };

  const mk = (tag, cls, text) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text != null) e.textContent = text;
    return e;
  };
  const fmt = (s) => {
    if (!isFinite(s) || s < 0) s = 0;
    return `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;
  };
  // tidy "Project_Kick.wav" / "Project - 03 Kick.wav" → "Kick"
  const label = (name, title) => {
    let n = name.replace(/\.[^.]+$/, "");
    if (title) {
      const t = title.toLowerCase();
      if (n.toLowerCase().startsWith(t)) n = n.slice(title.length);
    }
    n = n.replace(/^[\s_\-–.]+/, "").replace(/^\d{1,3}[\s_\-.]+/, "");
    return n || name;
  };

  let current = null; // the stack that is playing (only one at a time)
  const live = new Map(); // key → { sig, api } so a redraw reuses the player instead of making a 2nd one

  function colours() {
    const css = getComputedStyle(document.documentElement);
    return {
      on: css.getPropertyValue("--accent").trim() || "#ff7a1a",
      got: "#8b9098",   // loaded, not played yet (neutral: themes can make --line red)
      off: "#3a3e46",   // not loaded yet
    };
  }

  /** frac = this stem's length / the longest stem (shorter stems end early instead of stretching). */
  function draw(cv, peaks, done, buf, frac, col) {
    const dpr = window.devicePixelRatio || 1;
    const w = cv.clientWidth, h = cv.clientHeight;
    if (!w || !h) return;
    if (cv.width !== Math.round(w * dpr)) { cv.width = Math.round(w * dpr); cv.height = Math.round(h * dpr); }
    const g = cv.getContext("2d");
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, w, h);
    const span = w * Math.max(0.02, Math.min(1, frac || 1));
    const n = Math.max(1, peaks && peaks.length ? Math.min(peaks.length, Math.floor(span / 3)) : Math.floor(span / 3));
    const bw = span / n;
    for (let i = 0; i < n; i++) {
      const x = (i / n) * (frac || 1); // position on the shared timeline
      const pk = peaks && peaks.length ? peaks[Math.floor((i / n) * peaks.length)] / 255 : 0.15;
      const bh = Math.max(2, pk * (h - 2));
      const loaded = buf.some(([a, b]) => i / n >= a && i / n <= b);
      g.fillStyle = x < done ? col.on : loaded ? col.got : col.off;
      g.globalAlpha = x < done ? 1 : loaded ? 0.75 : 1;
      g.fillRect(i * bw + 0.5, (h - bh) / 2, Math.max(1, bw - 1.5), bh);
    }
    g.globalAlpha = 1;
  }

  function buffered(a) {
    const d = a.duration;
    if (!d || !isFinite(d)) return { ranges: [], total: 0 };
    const ranges = [];
    let total = 0;
    for (let i = 0; i < a.buffered.length; i++) {
      const s = a.buffered.start(i) / d, e = Math.min(1, a.buffered.end(i) / d);
      ranges.push([s, e]);
      total += e - s;
    }
    return { ranges, total: Math.min(1, total) };
  }

  window.stemStack = function stemStack(opts) {
    const stems = (opts.stems || []).slice();
    const key = opts.key || opts.title || "stems";
    const sig = stems.map((s) => s.name).join("|");
    const had = live.get(key);
    if (had && had.sig === sig) return had.api.el; // reuse: keeps playing, keeps mute/solo
    if (had) had.api.pause();
    const box = mk("div", "stack");
    const head = mk("button", "stack-head");
    head.type = "button";
    const caret = mk("span", "stack-caret", "▸");
    head.append(caret, mk("b", "", `Stems (${stems.length})`));
    const sub = mk("span", "stack-sub", "play them together · M = mute · S = solo");
    head.append(sub);
    const body = mk("div", "stack-body");
    box.append(head, body);

    const st = {
      rows: [],
      playing: false,
      loaded: false,
      solo: new Set(),
      t: 0,
      dur: Math.max(0, ...stems.map((s) => s.duration || 0)),
      raf: 0,
    };

    // transport
    const bar = mk("div", "stack-bar");
    const pp = mk("button", "pbtn big stack-pp", "▶");
    pp.type = "button";
    pp.title = "Play all stems together";
    const back = mk("button", "pbtn", "⏮");
    back.type = "button";
    back.title = "Back to the start";
    const time = mk("span", "ptime", `0:00 / ${fmt(st.dur)}`);
    const cache = mk("span", "pcache", "");
    bar.append(back, pp, time, cache);
    body.append(bar);
    const rowsEl = mk("div", "stack-rows");
    body.append(rowsEl);

    const master = () => st.rows.find((r) => r.a.readyState > 0) || st.rows[0];
    const vol = (r) => (st.solo.size ? (st.solo.has(r) ? r.vol : 0) : r.muted ? 0 : r.vol);
    const applyVol = () => st.rows.forEach((r) => {
      r.a.volume = vol(r);
      r.el.classList.toggle("quiet", vol(r) === 0);
      r.m.classList.toggle("on", r.muted);
      r.s.classList.toggle("on", st.solo.has(r));
    });

    for (const s of stems) {
      const a = new Audio();
      a.preload = "auto";
      const row = mk("div", "stack-row");
      const name = mk("span", "stack-name", label(s.name, opts.title));
      name.title = s.name;
      const m = mk("button", "stack-ms", "M");
      m.type = "button";
      m.title = "Mute";
      const so = mk("button", "stack-ms", "S");
      so.type = "button";
      so.title = "Solo (only this one; click more to add)";
      const v = mk("input", "stack-vol");
      v.type = "range"; v.min = "0"; v.max = "1"; v.step = "0.01"; v.value = "1";
      v.title = "Volume";
      v.setAttribute("aria-label", `Volume ${label(s.name, opts.title)}`);
      const cv = mk("canvas", "stack-wave");
      cv.setAttribute("aria-label", `Seek (${label(s.name, opts.title)})`);
      const ctl = mk("span", "stack-ctl");
      ctl.append(m, so, v);
      row.append(name, ctl, cv);
      rowsEl.append(row);
      const r = { s, a, el: row, cv, m, s: so, vol: 1, muted: false };
      r.stem = s;
      m.onclick = () => { r.muted = !r.muted; applyVol(); };
      so.onclick = (e) => {
        if (!e.shiftKey && !e.ctrlKey && !e.metaKey && !st.solo.has(r) && st.solo.size) st.solo.clear();
        st.solo.has(r) ? st.solo.delete(r) : st.solo.add(r);
        applyVol();
      };
      v.oninput = () => { r.vol = +v.value; applyVol(); };
      let drag = false;
      const seek = (e) => {
        const b = cv.getBoundingClientRect();
        const x = Math.max(0, Math.min(1, (e.clientX - b.left) / b.width));
        seekTo(x * (st.dur || r.a.duration || 0));
      };
      cv.onpointerdown = (e) => { drag = true; cv.setPointerCapture(e.pointerId); seek(e); };
      cv.onpointermove = (e) => { if (drag) seek(e); };
      cv.onpointerup = () => { drag = false; };
      a.addEventListener("loadedmetadata", () => { if (isFinite(a.duration)) st.dur = Math.max(st.dur, a.duration); paint(); });
      a.addEventListener("progress", () => paint());
      a.addEventListener("ended", () => { if (r === master()) stop(true); });
      st.rows.push(r);
    }
    st.rows.forEach((r) => { r.s = r.el.querySelectorAll(".stack-ms")[1]; });

    // stems without a waveform yet (files on this PC): work it out once, then redraw
    // one file at a time, so 34 stems don't all load at once
    let peaking = false;
    async function loadPeaks() {
      if (peaking) return;
      peaking = true;
      for (const r of st.rows) {
        if ((r.stem.peaks && r.stem.peaks.length) || !r.stem.loadPeaks) continue;
        try {
          const res = await r.stem.loadPeaks();
          const pk = Array.isArray(res) ? res : res && res.peaks;
          if (res && res.duration) { r.stem.duration = res.duration; st.dur = Math.max(st.dur, res.duration); }
          if (pk && pk.length) { r.stem.peaks = pk; paint(); }
        } catch (_) {}
      }
      peaking = false;
    }

    async function load() {
      if (st.loaded) return;
      st.loaded = true;
      cache.textContent = "loading…";
      await Promise.all(st.rows.map(async (r) => {
        try { r.a.src = await r.stem.url(); } catch (e) { r.el.classList.add("err"); r.el.title = String(e.message || e); }
      }));
    }

    function seekTo(t) {
      st.t = Math.max(0, t);
      st.rows.forEach((r) => { if (r.a.readyState > 0) r.a.currentTime = Math.min(st.t, (r.a.duration || st.t)); });
      paint();
    }

    const ready = (r) => r.a.readyState >= 3 || r.el.classList.contains("err") || st.t >= (r.a.duration || Infinity);
    function waitReady(ms) {
      return new Promise((res) => {
        const t0 = performance.now();
        const check = () => (st.rows.every(ready) || performance.now() - t0 > ms ? res() : setTimeout(check, 50));
        check();
      });
    }

    async function play() {
      if (current && current !== api) current.pause();
      current = api;
      opts.onPlay && opts.onPlay();
      await load();
      applyVol();
      pp.classList.add("loading");
      pp.textContent = "";
      st.rows.forEach((r) => { r.a.pause(); try { if (r.a.readyState > 0) r.a.currentTime = Math.min(st.t, r.a.duration || st.t); } catch (_) {} });
      // start together only when every stem can play (max 10 s), so none starts late
      await waitReady(10000);
      st.playing = true;
      st.rows.forEach((r) => { r.fixed = performance.now(); if (st.t < (r.a.duration || Infinity)) r.a.play().catch(() => {}); });
      pp.classList.remove("loading");
      loop();
    }
    function stop(toStart) {
      st.playing = false;
      st.rows.forEach((r) => r.a.pause());
      if (toStart) seekTo(0);
      cancelAnimationFrame(st.raf);
      paint();
    }
    function loop() {
      cancelAnimationFrame(st.raf);
      let last = 0;
      const tick = (now) => {
        if (!st.playing) return;
        st.raf = requestAnimationFrame(tick);
        // ~20 fps is smooth enough for waveforms; ~8 fps in low-power mode
        if (now - last < (document.documentElement.classList.contains("lowpower") ? 120 : 50)) return;
        last = now;
        const mr = master();
        st.t = mr.a.currentTime;
        // keep everyone with the clock: only fix real drift, and not too often (each fix is a tiny skip)
        for (const r of st.rows) {
          if (r === mr || r.a.readyState < 2 || r.a.ended || st.t >= (r.a.duration || Infinity)) continue;
          if (r.a.paused && !mr.a.paused) { r.a.currentTime = st.t; r.a.play().catch(() => {}); continue; }
          if (Math.abs(r.a.currentTime - st.t) > 0.025 && now - (r.fixed || 0) > 2000) { r.a.currentTime = st.t + 0.005; r.fixed = now; }
        }
        const waiting = st.rows.some((r) => !r.a.ended && r.a.readyState < 3 && st.t < (r.a.duration || Infinity));
        pp.classList.toggle("loading", waiting);
        pp.textContent = waiting ? "" : "⏸";
        paint();
      };
      st.raf = requestAnimationFrame(tick);
    }
    function paint() {
      const d = st.dur || 0;
      const done = d ? st.t / d : 0;
      const col = colours();
      let tot = 0;
      const open = box.classList.contains("open");
      for (const r of st.rows) {
        const b = buffered(r.a);
        tot += b.total;
        const own = r.a.duration && isFinite(r.a.duration) ? r.a.duration : r.stem.duration || d;
        if (open) draw(r.cv, r.stem.peaks, done, b.ranges, d ? own / d : 1, col);
      }
      time.textContent = `${fmt(st.t)} / ${fmt(d)}`;
      if (!st.playing) { pp.classList.remove("loading"); pp.textContent = "▶"; }
      if (st.loaded) {
        const all = st.rows.length ? tot / st.rows.length : 0;
        cache.textContent = all >= 0.999 ? "✓ cached" : `caching ${Math.round(all * 100)}%`;
        cache.classList.toggle("done", all >= 0.999);
      }
    }

    pp.onclick = () => (st.playing ? stop(false) : play());
    back.onclick = () => seekTo(0);

    const setOpen = (on) => {
      box.classList.toggle("open", on);
      caret.textContent = on ? "▾" : "▸";
      head.setAttribute("aria-expanded", String(on));
      openState[key] = on;
      saveOpen();
      if (on) { requestAnimationFrame(paint); loadPeaks(); }
    };
    head.onclick = () => setOpen(!box.classList.contains("open"));
    setOpen(!!openState[key]);
    window.addEventListener("resize", () => box.isConnected && box.classList.contains("open") && paint());

    const api = { pause: () => stop(false), el: box };
    box.stemStack = api;
    live.set(key, { sig, api });
    return box;
  };

  /** Pause whatever stack is playing (e.g. when the normal player starts). */
  window.stemStackPause = () => { if (current) current.pause(); };
})();
