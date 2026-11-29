(() => {
  const T = window.__TAURI__;
  const invoke = T ? T.core.invoke : async () => { throw new Error("no backend"); };
  const listen = T ? T.event.listen : () => {};
  const $ = (id) => document.getElementById(id);
  const app = $("app");
  const css = (n) => getComputedStyle(document.documentElement).getPropertyValue(n).trim();
  const num = (x, d = 1) => { const t = x.toFixed(d); return (parseFloat(t) === 0 ? t.replace("-", "") : t).replace("-", "−"); };
  const sign = (x, d = 1) => (x >= 0 ? "+" : "") + num(x, d);
  const clock = (s) => {
    s = Math.max(0, Math.floor(s));
    return Math.floor(s / 3600) + ":" + String(Math.floor(s / 60) % 60).padStart(2, "0") + ":" + String(s % 60).padStart(2, "0");
  };
  const clamp = (v, a, b) => Math.max(a, Math.min(b, v));
  const count = (n) => String(n).replace(/\B(?=(\d{3})+(?!\d))/g, "\u2009");
  // First index in a sorted array whose value is at least v.
  const lower = (arr, v) => { let a = 0, b = arr.length; while (a < b) { const m = (a + b) >> 1; if (arr[m] < v) a = m + 1; else b = m; } return a; };

  // N is the night as saved: settings, details and sets. P is the settings being edited, the night's or the
  // selected set's. V is the night's view, each part as the set heard there processes it.
  let info = null, N = null, NV = null, P = null, V = null, sel = null, env = [], listenB = true, exporting = false, shownError = null;
  let st = { pos_s: 0, playing: false, peak_l: 0, peak_r: 0, limiter_db: 0 };
  let tv = { t0: 0, t1: 1 };

  // How you listen is the same for the whole night, whichever set is selected.
  const MONITOR = ["click_listen", "howl_listen", "match_ab"];
  const selSet = () => (N && sel != null ? N.sets.find((s) => s.id === sel) || null : null);
  const ctxParams = () => {
    const s = selSet();
    if (!s || !s.params) return N.params;
    const p = { ...s.params };
    MONITOR.forEach((k) => (p[k] = N.params[k]));
    return p;
  };
  // The set heard at time t: the selected one where it is, otherwise the earliest that covers t.
  const setAt = (t) => {
    if (!N) return null;
    const inside = (s) => s.end > s.start && t >= s.start && t < s.end, s = selSet();
    if (s && inside(s)) return s;
    return N.sets.filter(inside).sort((a, b) => a.start - b.start)[0] || null;
  };
  const segOf = (id) => (NV ? NV.segs.find((g) => g.id === id) : null);
  const curSeg = () => { const s = selSet() || setAt(st.pos_s); return segOf(s ? s.id : 0) || segOf(0) || {}; };
  const setNo = (s) => N.sets.indexOf(s) + 1;
  const where = () => (selSet() ? "set" : N && N.sets.length ? "night" : "mix");

  // In the order the audio goes through them. Rumble and Balance share one FFT pass, Level and Loudness one gain.
  const pct = (v) => Math.round(v * 100) + "%";
  const howlsOn = () => (selSet() ? curSeg().howl_count || 0 : V && V.howls ? V.howls.filter((h) => !h.off).length : 0);
  const clicksIn = () => (selSet() ? curSeg().click_count || 0 : V ? V.click_count : 0);
  const MODS = [
    { id: "clk", title: "Clicks", on: "click_on", sub: () => (V ? count(clicksIn()) + " clicks in the " + where() : ""),
      knob: { key: "click_amount", min: 0, max: 1, def: 0.5, fmt: pct },
      extras: [
        { type: "toggle", key: "click_listen", label: "Listen", text: "REMOVED ONLY" },
        { type: "range", key: "click_max_ms", label: "Max width", min: 0.1, max: 4, step: 0.1, fmt: (v) => num(v) + " ms" },
      ] },
    { id: "fb", title: "Feedback", on: "howl_on", sub: () => { const n = howlsOn(); return (n === 1 ? "1 howl" : n + " howls") + " in the " + where(); },
      knob: { key: "howl_amount", min: 0, max: 1, def: 1, fmt: pct },
      extras: [
        { type: "toggle", key: "howl_listen", label: "Listen", text: "REMOVED ONLY" },
        { type: "range", key: "howl_sensitivity", label: "Sensitivity", min: 0, max: 1, step: 0.05, fmt: pct },
      ] },
    { id: "rum", title: "Rumble", on: "rumble_on", sub: () => "cuts below",
      knob: { key: "rumble_hz", min: 10, max: 60, def: 20, step: 1, fmt: (v) => Math.round(v) + " Hz" }, extras: [] },
    { id: "bal", title: "Balance", on: "balance_on", sub: () => "level and phase per period",
      knob: { key: "balance_amount", min: 0, max: 1, def: 1, fmt: pct },
      extras: [
        { type: "toggle", key: "phase_on", label: "Phase" },
        { type: "range", key: "smooth_s", label: "Smoothing", min: 15, max: 120, step: 5, fmt: (v) => v + " s" },
        { type: "range", key: "max_db", label: "Max", min: 3, max: 24, step: 1, fmt: (v) => v + " dB" },
      ] },
    { id: "lev", title: "Level", on: "level_on", sub: () => "evens out between tracks",
      knob: { key: "level_amount", min: 0, max: 1, def: 0.5, fmt: pct },
      extras: [
        { type: "range", key: "level_window_s", label: "Window", min: 10, max: 120, step: 5, fmt: (v) => v + " s" },
        { type: "range", key: "level_max_db", label: "Max", min: 1, max: 12, step: 0.5, fmt: (v) => "±" + num(v) + " dB" },
      ] },
    { id: "lou", title: "Loudness", on: "loud_on", sub: () => (V ? "gain " + sign(curSeg().static_gain_db || 0) + " dB" : ""),
      knob: { key: "target_lufs", min: -20, max: -9, def: -14, step: 0.5, fmt: (v) => num(v) + " LUFS" },
      extras: [
        { type: "presets", label: "For" },
        { type: "range", key: "ceiling_db", label: "Ceiling", min: -3, max: -0.1, step: 0.1, fmt: (v) => num(v) + " dBTP" },
      ] },
  ];
  // Where the mix is going. Spotify publishes −14 LUFS and −1 dBTP. Apple Music, Tidal, Amazon and Deezer publish no
  // number; theirs are the levels mastering guides measure. SoundCloud and Mixcloud publish nothing either, and −14
  // is safe whether they turn mixes down or not. Every platform the current target and ceiling suit lights up.
  const PLATFORMS = [
    ["SoundCloud", -14], ["Mixcloud", -14], ["YouTube", -14], ["Spotify", -14],
    ["Apple Music", -16], ["Tidal", -14], ["Amazon", -14], ["Deezer", -15],
  ].map(([name, lufs]) => ({ name, lufs, ceiling: -1 }));
  let platLast = null;
  const platOn = (pl) => P && Math.abs(P.target_lufs - pl.lufs) < 0.01 && Math.abs(P.ceiling_db - pl.ceiling) < 0.01;
  // The list opens above its pill. It lives outside the tray, which would clip it.
  const platPop = document.createElement("div");
  platPop.className = "pop plat";
  const platBtns = PLATFORMS.map((pl) => {
    const b = document.createElement("button");
    b.innerHTML = `<span>${pl.name.toUpperCase()}</span><b>${num(pl.lufs, 0)} LUFS</b>`;
    b.onclick = () => { platLast = pl; set("target_lufs", pl.lufs); set("ceiling_db", pl.ceiling); platOpen(false); };
    platPop.appendChild(b);
    return { b, pl };
  });
  document.getElementById("app").appendChild(platPop);
  function platOpen(on, anchor) {
    if (on && anchor) {
      const r = anchor.getBoundingClientRect();
      platPop.style.left = Math.min(r.left, window.innerWidth - 230) + "px";
      platPop.style.bottom = window.innerHeight - r.top + 8 + "px";
    }
    platPop.classList.toggle("open", on);
  }

  // ---------- modules ----------
  const grid = $("grid");
  MODS.forEach((m) => {
    const d = document.createElement("div");
    d.className = "mod";
    m.el = d;
    d.innerHTML =
      `<div class="head"><span class="ttl"><span class="led"></span>${m.title}</span><button class="sw" aria-label="${m.title} on/off"></button></div>` +
      `<canvas class="viz"></canvas>` +
      `<div class="knobrow"><svg class="knob" viewBox="0 0 64 64"><circle class="body" cx="32" cy="32" r="25"/><path class="arc"/><line class="ptr" x1="32" y1="20" x2="32" y2="10"/></svg>` +
      `<div><div class="val"></div><div class="sub"></div></div></div><div class="extras"></div>`;
    grid.appendChild(d);
    m.viz = d.querySelector(".viz"); m.val = d.querySelector(".val"); m.subEl = d.querySelector(".sub");
    m.arc = d.querySelector(".arc"); m.ptr = d.querySelector(".ptr");
    d.querySelector(".sw").onclick = () => set(m.on, !P[m.on]);
    const k = d.querySelector(".knob"), kn = m.knob;
    let y0 = null, v0 = 0;
    k.onpointerdown = (e) => { y0 = e.clientY; v0 = P[kn.key]; k.setPointerCapture(e.pointerId); };
    k.onpointermove = (e) => {
      if (y0 == null) return;
      let v = v0 + ((y0 - e.clientY) / (e.shiftKey ? 600 : 150)) * (kn.max - kn.min);
      if (kn.step) v = Math.round(v / kn.step) * kn.step;
      set(kn.key, clamp(v, kn.min, kn.max));
    };
    k.onpointerup = k.onpointercancel = () => { y0 = null; };
    k.ondblclick = () => set(kn.key, kn.def);
    k.onwheel = (e) => { e.preventDefault(); set(kn.key, clamp(P[kn.key] - Math.sign(e.deltaY) * (kn.step || (kn.max - kn.min) / 100), kn.min, kn.max)); };
    const ex = d.querySelector(".extras");
    m.extras.forEach((x) => {
      const row = document.createElement("div");
      row.className = "row";
      if (x.type === "toggle") {
        row.innerHTML = `<span class="lab">${x.label}</span><button class="pill"></button>`;
        x.btn = row.querySelector("button");
        x.btn.onclick = () => set(x.key, !P[x.key]);
      } else if (x.type === "presets") {
        row.innerHTML = `<span class="lab">${x.label}</span><button class="pill plat" aria-haspopup="true"></button>`;
        x.btn = row.querySelector("button");
        x.btn.onclick = () => platOpen(!platPop.classList.contains("open"), x.btn);
      } else {
        row.innerHTML = `<span class="lab">${x.label}</span><input type="range" min="${x.min}" max="${x.max}" step="${x.step}"><output></output>`;
        x.inp = row.querySelector("input"); x.out = row.querySelector("output");
        x.inp.oninput = () => set(x.key, parseFloat(x.inp.value));
      }
      ex.appendChild(row);
    });
  });

  // Fade the edge of the tray where there are more modules beyond it.
  function trayEdges() {
    const max = grid.scrollWidth - grid.clientWidth;
    grid.classList.toggle("more-left", grid.scrollLeft > 2);
    grid.classList.toggle("more-right", grid.scrollLeft < max - 2);
  }
  grid.addEventListener("scroll", trayEdges);
  window.addEventListener("resize", trayEdges);
  // Folding and unfolding a module animates its width, so look again when that is done.
  grid.addEventListener("transitionend", trayEdges);

  function renderMods() {
    if (!P) return;
    MODS.forEach((m) => {
      m.el.classList.toggle("off", !P[m.on]);
      const kn = m.knob, f = (P[kn.key] - kn.min) / (kn.max - kn.min), ang = -135 + f * 270, r = 29;
      const pt = (a) => [32 + r * Math.sin((a * Math.PI) / 180), 32 - r * Math.cos((a * Math.PI) / 180)];
      const [x0, y0] = pt(-135), [x1, y1] = pt(ang);
      m.arc.setAttribute("d", f < 0.004 ? "" : `M${x0} ${y0} A${r} ${r} 0 ${f > 2 / 3 ? 1 : 0} 1 ${x1} ${y1}`);
      m.ptr.setAttribute("transform", `rotate(${ang} 32 32)`);
      m.val.textContent = kn.fmt(P[kn.key]);
      m.subEl.textContent = m.sub();
      m.extras.forEach((x) => {
        if (x.type === "toggle") { x.btn.textContent = x.text || (P[x.key] ? "ON" : "OFF"); x.btn.classList.toggle("on", P[x.key]); }
        else if (x.type === "presets") {
          // The platform picked last while it still fits, otherwise the first that does.
          const fits = PLATFORMS.filter(platOn), shown = fits.includes(platLast) ? platLast : fits[0];
          x.btn.textContent = (shown ? shown.name.toUpperCase() : "—") + " ▾";
          platBtns.forEach(({ b, pl }) => { b.classList.toggle("on", pl === shown); b.classList.toggle("fits", pl !== shown && platOn(pl)); });
        }
        else { x.inp.value = P[x.key]; x.out.textContent = x.fmt(P[x.key]); }
      });
    });
    $("match").checked = P.match_ab;
    trayEdges();
  }

  // ---------- settings to the engine ----------
  // A change while a set is selected gives the set its own settings, starting from the night's.
  let pushing = false, dirty = false;
  function set(key, value) {
    if (!N) return;
    const s = selSet();
    if (s && !MONITOR.includes(key)) {
      if (!s.params) s.params = JSON.parse(JSON.stringify(N.params));
      s.params[key] = value;
    } else N.params[key] = value;
    P = ctxParams();
    renderMods(); renderSets(); renderCard();
    queue();
  }
  function queue() {
    dirty = true;
    if (!pushing) push();
  }
  async function push() {
    pushing = true;
    while (dirty) {
      dirty = false;
      try { NV = await invoke("set_night", { night: N, selected: sel }); V = NV.view; } catch (e) { toast(String(e)); }
      staticLayer = null;
      renderMods();
      renderStats();
    }
    pushing = false;
  }
  function select(id) {
    sel = id;
    P = ctxParams();
    staticLayer = null;
    renderMods(); renderSets(); renderCard(); renderStats();
    queue();
  }

  // ---------- timeline ----------
  // It shows the night from tv.t0 to tv.t1. Scrolling or pinching zooms around the pointer, sideways scrolling pans.
  let staticLayer = null;
  const span = () => tv.t1 - tv.t0;
  function setView(t0, t1) {
    if (!info) return;
    const total = info.seconds, sp = clamp(t1 - t0, Math.min(20, total), total);
    t0 = clamp(t0, 0, total - sp);
    tv = { t0, t1: t0 + sp };
    staticLayer = null;
  }
  function fit(c) {
    const dpr = window.devicePixelRatio || 1, w = c.clientWidth, h = c.clientHeight;
    if (c.width !== Math.round(w * dpr) || c.height !== Math.round(h * dpr)) { c.width = Math.round(w * dpr); c.height = Math.round(h * dpr); staticLayer = c.id === "tl" ? null : staticLayer; }
    const g = c.getContext("2d");
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    return [g, w, h];
  }
  // One value per pixel column of a series with one value per `per` seconds, for the part in view.
  function cols(arr, per, w, fn) {
    const n = arr.length, out = new Array(w), sp = span();
    for (let x = 0; x < w; x++) {
      const a = Math.floor((tv.t0 + (x / w) * sp) / per), b = Math.max(a + 1, Math.floor((tv.t0 + ((x + 1) / w) * sp) / per));
      out[x] = a >= n ? null : fn(arr, Math.max(0, a), Math.min(b, n));
    }
    return out;
  }
  const mean = (a, i, j) => { let s = 0; for (let k = i; k < j; k++) s += a[k]; return s / (j - i); };
  const maxAbs = (a, i, j) => { let s = 0; for (let k = i; k < j; k++) s = Math.max(s, Math.abs(a[k])); return s; };
  const maxOf = (a, i, j) => { let s = -1e9; for (let k = i; k < j; k++) s = Math.max(s, a[k]); return s; };
  // Howls along the very top, set tabs below them, then the curves.
  const TOP = 30, TAB0 = 10, TAB1 = 26;
  const X = (t, w) => ((t - tv.t0) / span()) * w;
  const TICKS = [5, 10, 30, 60, 120, 300, 600, 1200, 1800, 3600, 7200];

  function drawStatic(w, h) {
    const c = document.createElement("canvas"), dpr = window.devicePixelRatio || 1;
    c.width = Math.round(w * dpr); c.height = Math.round(h * dpr);
    const g = c.getContext("2d");
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    const ink = css("--ink"), dim = css("--dim"), line = css("--line"), acc = css("--acc"), panel = css("--panel"), mono = css("--mono");
    const yB = h - 14, gh = yB - TOP, lBot = TOP + gh * 0.58, hB = gh * 0.34;
    const yL = (v) => TOP + 2 + (1 - clamp((v + 30) / 22, 0, 1)) * (lBot - TOP - 4);
    g.font = "9px " + mono; g.fillStyle = dim; g.strokeStyle = line; g.lineWidth = 1;
    const step = TICKS.find((s) => (s / span()) * w >= 64) || 7200;
    for (let t = Math.ceil(tv.t0 / step) * step; t <= tv.t1; t += step) {
      const x = Math.round(X(t, w)) + 0.5;
      g.beginPath(); g.moveTo(x, TOP); g.lineTo(x, yB); g.stroke();
      g.fillText(step < 60 ? clock(t) : clock(t).slice(0, -3), x + 3, h - 2);
    }
    // Where one file of the recording ends and the next begins.
    g.setLineDash([2, 3]); g.strokeStyle = dim;
    (info.starts || []).forEach((t, i) => {
      if (i === 0 || t < tv.t0 || t > tv.t1) return;
      const x = Math.round(X(t, w)) + 0.5;
      g.beginPath(); g.moveTo(x, TOP); g.lineTo(x, yB); g.stroke();
      g.fillText(String(i + 1), x + 3, TOP + 9);
    });
    g.setLineDash([]);
    // The sets, behind the curves, with their fades drawn as ramps.
    N.sets.forEach((s) => {
      const x0 = X(s.start, w), x1 = X(s.end, w), on = s.id === sel;
      if (x1 < 0 || x0 > w) return;
      g.fillStyle = acc; g.globalAlpha = on ? 0.13 : 0.06;
      g.fillRect(x0, TOP, x1 - x0, yB - TOP);
      g.globalAlpha = 1; g.strokeStyle = acc; g.lineWidth = 1;
      const fi = X(s.start + s.fade_in, w), fo = X(s.end - s.fade_out, w);
      if (fi - x0 > 1) { g.beginPath(); g.moveTo(x0, yB); g.lineTo(fi, TOP); g.stroke(); }
      if (x1 - fo > 1) { g.beginPath(); g.moveTo(fo, TOP); g.lineTo(x1, yB); g.stroke(); }
    });
    // Loudness every 100 ms as a silhouette, so the music can be seen close up.
    const ev = cols(env, 0.1, w, maxOf);
    g.fillStyle = line; g.globalAlpha = 0.55;
    ev.forEach((v, x) => { if (v == null) return; const y = yL(v / 2); g.fillRect(x, y, 1, lBot - y); });
    g.globalAlpha = 1;
    if (P.loud_on) { g.strokeStyle = acc; g.setLineDash([2, 4]); g.beginPath(); g.moveTo(0, yL(P.target_lufs)); g.lineTo(w, yL(P.target_lufs)); g.stroke(); g.setLineDash([]); }
    const path = (arr, color, lw) => {
      const v = cols(arr, 5, w, mean);
      g.strokeStyle = color; g.lineWidth = lw; g.beginPath();
      let pen = false;
      v.forEach((y, x) => { if (y == null) { pen = false; return; } pen ? g.lineTo(x + 0.5, yL(y)) : g.moveTo(x + 0.5, yL(y)); pen = true; });
      g.stroke();
    };
    const bars = (arr, color) => {
      g.fillStyle = color;
      cols(arr, 5, w, maxAbs).forEach((v, x) => { if (v == null) return; const bh = Math.max(1, Math.min(1, v / 20) * hB); g.fillRect(x, yB - bh, 1, bh); });
    };
    // The curve you are hearing is the prominent one. The colours match A and B.
    if (listenB) {
      path(V.loud_before, dim, 1);
      path(V.loud_after, ink, 1.3);
      bars(V.bass_before, line);
      bars(V.bass_after, acc);
    } else {
      g.globalAlpha = 0.3;
      path(V.loud_after, ink, 1);
      g.globalAlpha = 1;
      path(V.loud_before, dim, 1.5);
      bars(V.bass_before, dim);
      g.globalAlpha = 0.45;
      bars(V.bass_after, acc);
      g.globalAlpha = 1;
    }
    // Howls along the top. Click one to switch its cut off or on.
    (V.howls || []).forEach((x) => {
      const x0 = X(x.start, w), x1 = X(x.end, w);
      if (x1 < -4 || x0 > w) return;
      g.fillStyle = x.off ? line : acc;
      g.beginPath(); g.roundRect(x0, 1, Math.max(4, x1 - x0), 6, 3); g.fill();
    });
    // Set tabs with number and artist, and the edges that can be dragged.
    g.font = "600 10px " + mono;
    N.sets.forEach((s) => {
      const x0 = X(s.start, w), x1 = X(s.end, w), on = s.id === sel;
      if (x1 < 0 || x0 > w) return;
      g.strokeStyle = on ? ink : dim; g.lineWidth = on ? 1.5 : 1;
      [x0, x1].forEach((x) => { g.beginPath(); g.moveTo(Math.round(x) + 0.5, TAB0); g.lineTo(Math.round(x) + 0.5, yB); g.stroke(); });
      const a = Math.max(x0, 0), b = Math.min(x1, w);
      g.fillStyle = on ? ink : line;
      g.beginPath(); g.roundRect(a, TAB0, Math.max(2, b - a), TAB1 - TAB0, 4); g.fill();
      g.save(); g.beginPath(); g.rect(a + 6, TAB0, Math.max(0, b - a - 12), TAB1 - TAB0); g.clip();
      g.fillStyle = on ? panel : ink;
      g.fillText((setNo(s) + " " + (s.artist || "")).toUpperCase(), a + 6, TAB1 - 4.5);
      g.restore();
    });
    // Where the view is in the night, when zoomed in.
    if (span() < info.seconds - 0.5) {
      g.fillStyle = dim;
      g.fillRect((tv.t0 / info.seconds) * w, h - 1.5, Math.max(3, (span() / info.seconds) * w), 1.5);
    }
    return c;
  }
  function drawTL() {
    const c = $("tl");
    const [g, w, h] = fit(c);
    g.clearRect(0, 0, w, h);
    if (!V || !info) return;
    if (!staticLayer || staticLayer.width !== c.width) staticLayer = drawStatic(w, h);
    g.drawImage(staticLayer, 0, 0, w, h);
    const x = Math.round(X(st.pos_s, w)) + 0.5;
    if (x < -4 || x > w + 4) return;
    g.strokeStyle = css("--ink"); g.lineWidth = 1.5;
    g.beginPath(); g.moveTo(x, TOP - 2); g.lineTo(x, h - 14); g.stroke();
    g.fillStyle = css("--ink"); g.beginPath(); g.moveTo(x - 4, TOP - 3); g.lineTo(x + 4, TOP - 3); g.lineTo(x, TOP + 3); g.fill();
  }
  const tl = $("tl");
  const seekTo = (s) => { s = clamp(s, 0, info.seconds); st.pos_s = s; invoke("seek", { seconds: s }); };
  const tAt = (e) => { const r = tl.getBoundingClientRect(); return tv.t0 + ((e.clientX - r.left) / r.width) * span(); };
  const pxT = (px) => (px / tl.getBoundingClientRect().width) * span();
  // The selected set first, so its edges win where two sets meet.
  const setsByPrio = () => [...N.sets].sort((a, b) => (b.id === sel) - (a.id === sel));
  // What is under the pointer: a howl mark, the edge of a set, a set tab, or the timeline itself.
  function hit(e) {
    if (!info || !V || !N) return { kind: "none" };
    const r = tl.getBoundingClientRect(), y = e.clientY - r.top, t = tAt(e), pad = pxT(5);
    if (y < 9) {
      const hw = (V.howls || []).find((x) => t >= x.start - pad && t <= x.end + pad);
      if (hw) return { kind: "howl", howl: hw };
    }
    if (y >= TAB0 - 1 && y <= r.height - 14) {
      for (const s of setsByPrio()) {
        if (Math.abs(t - s.start) <= pad) return { kind: "edge", set: s, side: "start" };
        if (Math.abs(t - s.end) <= pad) return { kind: "edge", set: s, side: "end" };
      }
    }
    if (y >= TAB0 - 1 && y <= TAB1 + 1) {
      const s = setsByPrio().find((x) => t >= x.start && t < x.end);
      if (s) return { kind: "tab", set: s };
    }
    return { kind: "scrub" };
  }
  // Edges snap to the playhead, the other sets' edges and the ends of the night. Alt drags freely.
  function snap(t, self) {
    const c = [st.pos_s, 0, info.seconds];
    N.sets.forEach((s) => { if (s !== self) c.push(s.start, s.end); });
    let best = t, bd = pxT(6);
    c.forEach((v) => { const d = Math.abs(v - t); if (d < bd) { bd = d; best = v; } });
    return best;
  }
  function moveEdge(s, side, t) {
    if (side === "start") s.start = clamp(t, 0, s.end - 5);
    else s.end = clamp(t, s.start + 5, info.seconds);
    staticLayer = null;
    renderSets(); renderCard();
    queue();
  }
  // The howl's cut is switched in the settings of the part of the night it plays in.
  function toggleHowl(x) {
    const s = setAt(x.start), p = s && s.params ? s.params : N.params;
    const off = new Set(p.howl_off || []);
    off.has(x.id) ? off.delete(x.id) : off.add(x.id);
    p.howl_off = [...off];
    P = ctxParams();
    queue();
  }
  let drag = null;
  tl.onpointerdown = (e) => {
    const hh = hit(e);
    if (hh.kind === "none") return;
    if (hh.kind === "howl") return toggleHowl(hh.howl);
    if (hh.kind === "tab") return select(hh.set.id);
    tl.setPointerCapture(e.pointerId);
    if (hh.kind === "edge") {
      if (sel !== hh.set.id) select(hh.set.id);
      drag = hh;
    } else {
      drag = { kind: "scrub" };
      seekTo(tAt(e));
    }
  };
  tl.onpointermove = (e) => {
    if (!drag) {
      const k = hit(e).kind;
      tl.style.cursor = k === "edge" ? "ew-resize" : k === "howl" || k === "tab" ? "pointer" : "crosshair";
      return;
    }
    if (drag.kind === "scrub") seekTo(tAt(e));
    else moveEdge(drag.set, drag.side, e.altKey ? tAt(e) : snap(tAt(e), drag.set));
  };
  tl.onpointerup = tl.onpointercancel = () => { drag = null; };
  tl.addEventListener("wheel", (e) => {
    if (!info) return;
    e.preventDefault();
    const r = tl.getBoundingClientRect();
    if (Math.abs(e.deltaX) > Math.abs(e.deltaY) && !e.ctrlKey) {
      setView(tv.t0 + (e.deltaX / r.width) * span(), tv.t1 + (e.deltaX / r.width) * span());
    } else {
      const f = Math.exp(e.deltaY * (e.ctrlKey ? 0.01 : 0.003)), t = tAt(e), sp = clamp(span() * f, 20, info.seconds);
      const a = (t - tv.t0) / span();
      setView(t - a * sp, t - a * sp + sp);
    }
  }, { passive: false });
  const zoomBy = (f) => { if (!info) return; const sp = span() * f; setView(st.pos_s - sp / 2, st.pos_s + sp / 2); };

  // ---------- the night and its sets ----------
  const setsEl = $("sets");
  function renderSets() {
    if (!N) { setsEl.textContent = ""; return; }
    setsEl.textContent = "";
    const chip = (html, on, title, fn, cls = "") => {
      const b = document.createElement("button");
      b.className = "chip " + cls + (on ? " on" : "");
      b.innerHTML = html; b.title = title; b.onclick = fn;
      setsEl.appendChild(b);
      return b;
    };
    chip("NIGHT", sel == null, info.files.length > 1 ? info.files.join(" · ") : info.files[0], () => select(null), "night");
    [...N.sets].sort((a, b) => a.start - b.start).forEach((s) => {
      const name = esc(s.artist || "").toUpperCase();
      chip(`<b>${setNo(s)}</b>${name}${s.params ? '<i class="own"></i>' : ""}`, s.id === sel, clock(s.start) + " – " + clock(s.end), () => select(s.id));
    });
    chip("+ SET", false, "Add a set after the last one", addSet, "add");
  }
  const esc = (t) => t.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
  // A new set starts where the last one ends and runs to the end of the night. With no room left, it starts at
  // the playhead.
  function addSet() {
    if (!N) return;
    const last = N.sets.reduce((m, s) => Math.max(m, s.end), 0);
    let start = N.sets.length ? last : 0;
    if (start > info.seconds - 10) start = clamp(st.pos_s, 0, info.seconds - 10);
    const id = N.sets.reduce((m, s) => Math.max(m, s.id), 0) + 1;
    N.sets.push({ id, start, end: info.seconds, artist: "", fade_in: 2, fade_out: 2, params: null });
    N.sets.sort((a, b) => a.start - b.start);
    select(id);
    setTimeout(() => card.artist.focus(), 0);
  }
  async function removeSet(s) {
    const ok = T ? await T.dialog.confirm(`Remove set ${setNo(s)}${s.artist ? " · " + s.artist : ""}?`, { title: "Mixmaster", kind: "warning" }) : true;
    if (!ok) return;
    N.sets = N.sets.filter((x) => x !== s);
    select(null);
  }

  // The label card first in the tray: the night's details, or the selected set's artist, fades and settings.
  const card = {};
  (() => {
    const d = document.createElement("div");
    d.className = "mod label";
    d.innerHTML =
      `<div class="head"><span class="ttl" id="cardTtl"></span><button class="x" id="cardDel" title="Remove the set" aria-label="Remove the set">×</button></div>` +
      `<div class="sub" id="cardSub"></div>` +
      `<div class="extras" id="cardNight">` +
        `<div class="row"><span class="lab">Date</span><input class="txt" type="date" id="fDate"></div>` +
        `<div class="row"><span class="lab">Promoter</span><input class="txt" id="fProm" spellcheck="false"></div>` +
        `<div class="row"><span class="lab">Location</span><input class="txt" id="fLoc" spellcheck="false"></div>` +
      `</div>` +
      `<div class="extras" id="cardSet">` +
        `<div class="row"><span class="lab">Artist</span><input class="txt" id="fArt" spellcheck="false"></div>` +
        `<div class="row"><span class="lab">Fade in</span><input type="range" min="0" max="30" step="0.5" id="fIn"><output id="oIn"></output></div>` +
        `<div class="row"><span class="lab">Fade out</span><input type="range" min="0" max="30" step="0.5" id="fOut"><output id="oOut"></output></div>` +
        `<div class="row"><span class="lab">Settings</span><div class="mini"><button id="fFollow">NIGHT</button><button id="fOwn">OWN</button></div></div>` +
      `</div>`;
    grid.insertBefore(d, grid.firstChild);
    ["cardTtl", "cardSub", "cardDel", "cardNight", "cardSet", "fDate", "fProm", "fLoc", "fArt", "fIn", "oIn", "fOut", "oOut", "fFollow", "fOwn"].forEach((k) => (card[k] = $(k)));
    card.artist = card.fArt;
    const meta = (k, el) => { el.oninput = () => { if (!N) return; N.meta[k] = el.value; queue(); }; };
    meta("date", card.fDate); meta("promoter", card.fProm); meta("location", card.fLoc);
    card.fArt.oninput = () => { const s = selSet(); if (!s) return; s.artist = card.fArt.value; staticLayer = null; renderSets(); queue(); };
    const fade = (k, el) => { el.oninput = () => { const s = selSet(); if (!s) return; s[k] = parseFloat(el.value); staticLayer = null; renderCard(); queue(); }; };
    fade("fade_in", card.fIn); fade("fade_out", card.fOut);
    card.cardDel.onclick = () => { const s = selSet(); if (s) removeSet(s); };
    card.fOwn.onclick = () => { const s = selSet(); if (!s || s.params) return; s.params = JSON.parse(JSON.stringify(N.params)); P = ctxParams(); renderSets(); renderCard(); queue(); };
    card.fFollow.onclick = async () => {
      const s = selSet();
      if (!s || !s.params) return;
      const ok = T ? await T.dialog.confirm(`Drop the own settings of set ${setNo(s)} and follow the night?`, { title: "Mixmaster", kind: "warning" }) : true;
      if (!ok) return;
      s.params = null; P = ctxParams(); staticLayer = null; renderMods(); renderSets(); renderCard(); queue();
    };
    // Typing in a field must not reach the keyboard shortcuts.
    d.querySelectorAll("input").forEach((el) => el.addEventListener("keydown", (e) => { e.stopPropagation(); if (e.key === "Enter" || e.key === "Escape") el.blur(); }));
  })();
  function renderCard() {
    if (!N) return;
    const s = selSet(), val = (el, v) => { if (document.activeElement !== el) el.value = v; };
    card.cardNight.style.display = s ? "none" : "";
    card.cardSet.style.display = s ? "" : "none";
    card.cardDel.style.display = s ? "" : "none";
    if (!s) {
      card.cardTtl.textContent = "Night";
      card.cardSub.textContent = (info.files.length > 1 ? info.files.length + " files · " : "") + clock(info.seconds) +
        (N.sets.length ? " · " + N.sets.length + (N.sets.length === 1 ? " set" : " sets") : "");
      val(card.fDate, N.meta.date || ""); val(card.fProm, N.meta.promoter || ""); val(card.fLoc, N.meta.location || "");
    } else {
      card.cardTtl.textContent = "Set " + setNo(s);
      card.cardSub.textContent = clock(s.start) + " → " + clock(s.end) + " · " + clock(s.end - s.start);
      val(card.fArt, s.artist || "");
      card.fIn.value = s.fade_in; card.oIn.textContent = num(s.fade_in) + " s";
      card.fOut.value = s.fade_out; card.oOut.textContent = num(s.fade_out) + " s";
      card.fFollow.classList.toggle("on", !s.params); card.fOwn.classList.toggle("on", !!s.params);
    }
  }

  // ---------- small displays showing what each module is doing right now ----------
  function drawViz() {
    if (!V || !P || !info) return;
    const ink = css("--ink"), dim = css("--dim"), line = css("--line"), acc = css("--acc"), mono = "10px " + css("--mono");
    const bi = clamp(Math.floor(st.pos_s / 5), 0, V.bass_before.length - 1);
    MODS.forEach((m) => {
      // A module that is off hides its display, and drawing at zero size would ask for circles of negative radius.
      if (!P[m.on]) return;
      const [g, w, h] = fit(m.viz);
      if (w < 8 || h < 8) return;
      g.clearRect(0, 0, w, h);
      g.font = mono;
      if (m.id === "clk") {
        // The record turns at 33⅓ with the stylus at the top. Each repaired click is marked where the stylus was
        // when it happened, left channel on the outer ring and right on the inner, and fades over 20 s. Damage
        // that repeats every revolution builds up at one angle. To the right, the last 10 s.
        const REV = 1.8, R = h / 2 - 1, cx = R + 1, cy = h / 2, t = st.pos_s, rot = (t / REV) * Math.PI * 2;
        g.fillStyle = ink; g.beginPath(); g.arc(cx, cy, R, 0, 7); g.fill();
        g.strokeStyle = "#333"; g.lineWidth = 0.6;
        for (let r = R * 0.4; r < R; r += 3) { g.beginPath(); g.arc(cx, cy, r, 0, 7); g.stroke(); }
        g.fillStyle = acc; g.beginPath(); g.arc(cx, cy, R * 0.26, 0, 7); g.fill();
        const T = V.click_times, C = V.click_ch;
        for (let i = lower(T, t - 60), n = lower(T, t + 0.001); i < n; i++) {
          const age = t - T[i], ang = (T[i] / REV) * Math.PI * 2 - rot - Math.PI / 2, r = C[i] ? R * 0.58 : R * 0.84, fresh = age < 0.15;
          g.globalAlpha = fresh ? 1 : Math.max(0.12, 0.6 * Math.exp(-age / 20));
          g.fillStyle = fresh ? "#fff" : acc;
          g.beginPath(); g.arc(cx + r * Math.cos(ang), cy + r * Math.sin(ang), fresh ? 2.4 : 1.3, 0, 7); g.fill();
        }
        g.globalAlpha = 1;
        g.strokeStyle = css("--panel"); g.lineWidth = 2; g.beginPath(); g.moveTo(cx, 0); g.lineTo(cx, 6); g.stroke();
        const x0 = 2 * R + 12, sw = w - x0, mid = h / 2;
        g.strokeStyle = line; g.lineWidth = 1; g.beginPath(); g.moveTo(x0, mid + 0.5); g.lineTo(w, mid + 0.5); g.stroke();
        g.strokeStyle = acc;
        for (let i = lower(T, t - 10), n = lower(T, t + 0.001); i < n; i++) {
          const x = Math.round(x0 + sw - ((t - T[i]) / 10) * sw) + 0.5;
          g.beginPath(); g.moveTo(x, C[i] ? mid + 1 : mid - 9); g.lineTo(x, C[i] ? mid + 10 : mid); g.stroke();
        }
      } else if (m.id === "fb") {
        // A strip from 100 Hz to 1 kHz with a mark at the pitch of each howl found. The one sounding now lights up
        // and is named; switched-off howls stay faint.
        const fx = (f) => 4 + (Math.log(f / 100) / Math.log(10)) * (w - 8), base = h - 14;
        g.strokeStyle = line; g.lineWidth = 1; g.beginPath(); g.moveTo(0, base + 0.5); g.lineTo(w, base + 0.5); g.stroke();
        g.fillStyle = dim; [100, 200, 500, 1000].forEach((f) => g.fillText(f < 1000 ? String(f) : "1k", clamp(fx(f) - 8, 0, w - 16), h - 1));
        const hs = V.howls || [], now = hs.find((x) => !x.off && st.pos_s >= x.start - 0.3 && st.pos_s <= x.end + 0.3);
        hs.forEach((x) => {
          const xx = Math.round(fx(clamp(x.hz, 100, 1000))) + 0.5;
          g.strokeStyle = x.off ? line : dim; g.lineWidth = 2;
          g.beginPath(); g.moveTo(xx, base - 10); g.lineTo(xx, base); g.stroke();
        });
        if (now) {
          const xx = Math.round(fx(clamp(now.hz, 100, 1000))) + 0.5;
          g.save(); g.shadowColor = acc; g.shadowBlur = 10; g.strokeStyle = acc; g.lineWidth = 3;
          g.beginPath(); g.moveTo(xx, 6); g.lineTo(xx, base); g.stroke(); g.restore();
          g.fillStyle = ink; g.fillText(Math.round(now.hz) + " HZ · " + (now.ch ? "R" : "L"), clamp(xx + 6, 0, w - 70), 12);
        }
      } else if (m.id === "bal") {
        const before = V.bass_before[bi], after = V.bass_after[bi], H0 = h - 8, bw = 26, xl = 6, xr = xl + bw + 10;
        const hh = (d) => H0 * Math.pow(10, -Math.max(0, d) / 20);
        g.strokeStyle = line; g.lineWidth = 1;
        g.strokeRect(xl + 0.5, h - 4 - hh(-before) + 0.5, bw, hh(-before));
        g.strokeRect(xr + 0.5, h - 4 - hh(before) + 0.5, bw, hh(before));
        g.fillStyle = ink; g.fillRect(xl, h - 4 - hh(-after), bw, hh(-after));
        g.fillStyle = acc; g.fillRect(xr, h - 4 - hh(after), bw, hh(after));
        g.fillStyle = css("--panel"); g.fillText("L", xl + 10, h - 8); g.fillText("R", xr + 10, h - 8);
        g.fillStyle = dim;
        g.fillText("BASS L−R HERE", xr + bw + 14, 14);
        g.fillStyle = ink; g.font = "12px " + css("--mono");
        g.fillText(sign(before) + " → " + sign(after) + " dB", xr + bw + 14, 34);
      } else if (m.id === "lev") {
        const span = 60, mx = P.level_max_db, mid = h / 2;
        g.strokeStyle = line; g.beginPath(); g.moveTo(0, mid + 0.5); g.lineTo(w, mid + 0.5); g.stroke();
        g.strokeStyle = acc; g.lineWidth = 1.5; g.beginPath();
        for (let i = -span; i <= span; i++) {
          const v = V.level_gain[clamp(bi + i, 0, V.level_gain.length - 1)] || 0;
          const x = ((i + span) / (2 * span)) * w, y = mid - (v / mx) * (mid - 4);
          i === -span ? g.moveTo(x, y) : g.lineTo(x, y);
        }
        g.stroke();
        g.strokeStyle = ink; g.lineWidth = 1; g.beginPath(); g.moveTo(w / 2 + 0.5, 2); g.lineTo(w / 2 + 0.5, h - 2); g.stroke();
        g.fillStyle = dim; g.fillText("±5 MIN", 2, 10);
        g.fillStyle = ink; g.fillText(sign(V.level_gain[bi] || 0) + " dB NOW", w / 2 + 6, 10);
      } else if (m.id === "rum") {
        const fx = (f) => (Math.log(f / 5) / Math.log(200 / 5)) * w;
        g.strokeStyle = line; g.beginPath(); g.moveTo(0, 8.5); g.lineTo(w, 8.5); g.stroke();
        g.strokeStyle = acc; g.lineWidth = 1.5; g.beginPath();
        for (let x = 0; x <= w; x += 2) {
          const f = 5 * Math.pow(40, x / w), dB = -10 * Math.log10(1 + Math.pow(P.rumble_hz / f, 8));
          const y = 8 + (clamp(-dB, 0, 36) / 36) * (h - 12);
          x ? g.lineTo(x, y) : g.moveTo(x, y);
        }
        g.stroke();
        g.fillStyle = dim; [10, 20, 50, 100].forEach((f) => g.fillText(String(f), fx(f) - 6, h - 1));
      } else if (m.id === "lou") {
        const x = (v) => clamp((v + 24) / 16, 0, 1) * (w - 4) + 2, y = 14, bh = 14;
        g.strokeStyle = line; g.strokeRect(2.5, y + 0.5, w - 5, bh);
        const sg = curSeg(), pred = sg.predicted_lufs ?? -70, orig = sg.original_lufs ?? -70;
        g.fillStyle = acc; g.fillRect(2, y, x(pred) - 2, bh + 1);
        g.fillStyle = ink; g.fillRect(x(orig) - 1, y - 4, 2, bh + 9);
        g.fillStyle = dim; g.fillText("ORIGINAL " + num(orig) + " LUFS", 2, 10);
        const lim = st.limiter_db < -0.05;
        g.fillStyle = lim ? acc : dim;
        g.fillText(lim ? "LIMITER " + num(st.limiter_db) + " dB" : "LIMITER IDLE", 2, h - 4);
      }
    });
  }

  // ---------- status, transport, A/B ----------
  // The numbers are for the part being heard: the selected set, the set under the playhead, or the night.
  let statsHtml = "";
  function renderStats() {
    if (!info) { $("stats").textContent = ""; $("file").textContent = ""; statsHtml = ""; return; }
    $("file").textContent = info.name;
    const s = selSet() || setAt(st.pos_s), sg = curSeg();
    const html = s
      ? `SET ${setNo(s)} · ORIGINAL <b>${num(sg.original_lufs ?? -70)} LUFS</b> &nbsp;→&nbsp; AFTER <b>${num(sg.predicted_lufs ?? -70)} LUFS</b>`
      : `ORIGINAL <b>${num(sg.original_lufs ?? info.integrated)} LUFS</b> · LRA ${num(info.lra)} · PEAK ${num(info.peak_db)} dBFS &nbsp;→&nbsp; AFTER <b>${num(sg.predicted_lufs ?? -70)} LUFS</b>`;
    if (html !== statsHtml) { statsHtml = html; $("stats").innerHTML = html; }
  }
  async function tick() {
    if (info && !exporting) {
      try { st = await invoke("status"); } catch (e) { /* waiting */ }
      if (st.error && st.error !== shownError) { shownError = st.error; toast(st.error); }
      app.classList.toggle("playing", st.playing);
      $("time").textContent = clock(st.pos_s) + " / " + clock(info.seconds);
      const mw = (v) => clamp((20 * Math.log10(Math.max(v, 1e-6)) + 48) / 48, 0, 1) * 100 + "%";
      $("mL").style.width = mw(st.peak_l); $("mR").style.width = mw(st.peak_r);
      $("mG").style.width = clamp(-st.limiter_db / 12, 0, 1) * 100 + "%";
      // While playing, the view follows the playhead when it runs off the edge.
      if (st.playing && !drag && (st.pos_s > tv.t1 || st.pos_s < tv.t0)) setView(st.pos_s - span() * 0.05, st.pos_s + span() * 0.95);
      // A drawing error must not stop the loop, or the whole screen freezes while the buttons still respond.
      try { renderStats(); drawTL(); drawViz(); } catch (e) { console.error(e); }
    }
    setTimeout(tick, 50);
  }
  const play = (on) => info && invoke("transport", { play: on });
  $("play").onclick = () => play(!st.playing);
  function setListen(b) {
    if (!info) return;
    listenB = b; staticLayer = null;
    $("abA").classList.toggle("on", !b); $("abB").classList.toggle("on", b);
    invoke("set_listen", { processed: b });
  }
  $("abA").onclick = () => setListen(false);
  $("abB").onclick = () => setListen(true);
  $("match").onchange = () => set("match_ab", $("match").checked);
  window.addEventListener("keydown", (e) => {
    if (e.key === "Escape") { popOpen(false); platOpen(false); }
    if (!info || e.metaKey || e.ctrlKey) return;
    if (e.code === "Space") { e.preventDefault(); play(!st.playing); }
    else if (e.key === "a" || e.key === "A") setListen(false);
    else if (e.key === "b" || e.key === "B") setListen(true);
    else if (e.key === "Tab") { e.preventDefault(); setListen(!listenB); }
    else if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
      seekTo(st.pos_s + (e.key === "ArrowLeft" ? -1 : 1) * (e.shiftKey ? 60 : 10));
    }
    else if (e.key === "=" || e.key === "+") zoomBy(0.5);
    else if (e.key === "-") zoomBy(2);
    else if (e.key === "0") setView(0, info.seconds);
    else if ((e.key === "i" || e.key === "I") && selSet()) moveEdge(selSet(), "start", st.pos_s);
    else if ((e.key === "o" || e.key === "O") && selSet()) moveEdge(selSet(), "end", st.pos_s);
    else if (e.key === "[" && selSet()) seekTo(selSet().start);
    else if (e.key === "]" && selSet()) seekTo(Math.max(selSet().start, selSet().end - 10));
  });
  window.addEventListener("resize", () => { staticLayer = null; });

  // ---------- open, export, messages ----------
  let toastTimer = null;
  function toast(msg, sticky) {
    const t = $("toast");
    t.textContent = msg; t.classList.add("show");
    clearTimeout(toastTimer);
    if (!sticky) toastTimer = setTimeout(() => t.classList.remove("show"), 5000);
  }
  function openPaths(paths) {
    info = null; V = null; P = null; N = null; NV = null; sel = null; shownError = null;
    app.classList.add("busy", "empty");
    $("dropText").textContent = "Reading audio";
    $("dropSub").textContent = paths.length > 1 ? paths.length + " files" : paths[0].split("/").pop();
    $("progBar").style.width = "0%";
    renderStats(); renderSets();
    invoke("open_files", { paths }).catch((e) => fail(String(e)));
  }
  function fail(msg) {
    exporting = false;
    app.classList.remove("busy");
    if (!info) { app.classList.add("empty"); $("dropText").textContent = "Drop a recording here"; $("dropSub").textContent = "one file or all its parts · wav, flac, mp3, m4a, aiff"; }
    toast(msg);
  }
  $("open").onclick = async () => {
    const p = await T.dialog.open({ multiple: true, filters: [{ name: "Audio", extensions: ["wav", "flac", "mp3", "m4a", "aif", "aiff"] }] });
    const list = (Array.isArray(p) ? p : p ? [p] : []).map((x) => (typeof x === "string" ? x : x.path));
    if (list.length) openPaths(list);
  };
  // Export format and quality. The choice belongs to the app, not to the individual file.
  const FORMATS = [
    { id: "wav", name: "WAV", ext: "wav", key: "bits", unit: "BIT", opts: [16, 24] },
    { id: "aiff", name: "AIFF", ext: "aiff", key: "bits", unit: "BIT", opts: [16, 24] },
    { id: "flac", name: "FLAC", ext: "flac", key: "bits", unit: "BIT", opts: [16, 24] },
    { id: "mp3", name: "MP3", ext: "mp3", key: "kbps", unit: "KBPS", opts: [192, 256, 320] },
    { id: "aac", name: "AAC", ext: "m4a", key: "kbps", unit: "KBPS", opts: [192, 256, 320] },
  ];
  let out = { format: "wav", bits: 24, kbps: 320 };
  try {
    const o = JSON.parse(localStorage.getItem("export") || "{}");
    if (FORMATS.some((f) => f.id === o.format)) out.format = o.format;
    if ([16, 24].includes(o.bits)) out.bits = o.bits;
    if ([192, 256, 320].includes(o.kbps)) out.kbps = o.kbps;
  } catch (e) { /* the default is used */ }
  const fmtNow = () => FORMATS.find((f) => f.id === out.format);
  function popOpen(on) {
    $("fmtPop").classList.toggle("open", on);
    $("fmt").setAttribute("aria-expanded", on);
  }
  function renderFmt() {
    const f = fmtNow();
    $("fmt").textContent = `${f.name} · ${out[f.key]} ${f.unit}`;
    const fill = (el, items, isOn, pick) => {
      el.textContent = "";
      items.forEach((it) => {
        const b = document.createElement("button");
        b.textContent = it.label; b.classList.toggle("on", isOn(it));
        b.onclick = () => { pick(it); try { localStorage.setItem("export", JSON.stringify(out)); } catch (e) { /* not remembered for next time */ } renderFmt(); };
        el.appendChild(b);
      });
    };
    fill($("fmtSeg"), FORMATS.map((x) => ({ label: x.name, id: x.id })), (it) => it.id === f.id, (it) => { out.format = it.id; });
    fill($("qSeg"), f.opts.map((v) => ({ label: `${v} ${f.unit}`, v })), (it) => it.v === out[f.key], (it) => { out[f.key] = it.v; });
  }
  renderFmt();
  $("fmt").onclick = () => popOpen(!$("fmtPop").classList.contains("open"));
  document.addEventListener("pointerdown", (e) => {
    if (!e.target.closest(".exp")) popOpen(false);
    if (!e.target.closest(".plat")) platOpen(false);
  });
  $("export").onclick = async () => {
    if (!info) return;
    popOpen(false);
    const f = fmtNow();
    if (N.sets.length) {
      // One file per set, in a folder.
      const dir = await T.dialog.open({ directory: true, defaultPath: info.path.replace(/\/[^/]*$/, ""), title: "Export the sets to" });
      if (!dir) return;
      const plan = await invoke("export_plan", { dir, output: out }).catch((e) => { toast(String(e)); return null; });
      if (!plan) return;
      const there = plan.filter((x) => x.exists);
      if (there.length) {
        const ok = await T.dialog.confirm(`Replace ${there.length === 1 ? there[0].name : there.length + " files that are already there"}?`, { title: "Mixmaster", kind: "warning" });
        if (!ok) return;
      }
      exporting = true; app.classList.add("busy"); app.classList.remove("playing");
      toast("Exporting 0%", true);
      invoke("export_sets", { dir, output: out }).catch((e) => fail(String(e)));
      return;
    }
    const path = await T.dialog.save({ defaultPath: info.path.replace(/\.[^./]+$/, "") + " – master." + f.ext, filters: [{ name: f.name, extensions: [f.ext] }] });
    if (!path) return;
    exporting = true; app.classList.add("busy"); app.classList.remove("playing");
    toast("Exporting 0%", true);
    invoke("export_file", { path, output: out }).catch((e) => fail(String(e)));
  };
  listen("progress", (e) => {
    const { stage, frac } = e.payload;
    if (exporting) toast(stage + " " + Math.round(frac * 100) + "%", true);
    else { $("dropText").textContent = stage; $("progBar").style.width = frac * 100 + "%"; }
  });
  listen("ready", (e) => {
    info = e.payload; N = info.night; NV = info.nview; V = NV.view; env = info.env || []; sel = null; P = ctxParams();
    listenB = true; staticLayer = null; tv = { t0: 0, t1: info.seconds };
    st = { pos_s: 0, playing: false, peak_l: 0, peak_r: 0, limiter_db: 0 };
    app.classList.remove("busy", "empty");
    $("abA").classList.remove("on"); $("abB").classList.add("on");
    renderMods(); renderStats(); renderSets(); renderCard();
    toast(info.restored ? "Settings from your last session are restored" : "The analysis is a starting point. Adjust until it sounds right.");
  });
  listen("failed", (e) => fail(String(e.payload)));
  listen("notice", (e) => toast(e.payload.text, e.payload.sticky));
  listen("exported_sets", (e) => {
    const r = e.payload;
    exporting = false; app.classList.remove("busy");
    toast(`Exported ${r.length} ${r.length === 1 ? "set" : "sets"} · ` + r.map((x) => num(x.lufs)).join(" · ") + " LUFS");
  });
  listen("exported", (e) => {
    const r = e.payload;
    exporting = false; app.classList.remove("busy");
    toast(`Exported · ${num(r.lufs)} LUFS · peak ${num(r.true_peak_db)} dBTP · LRA ${num(r.lra)} · ${Math.round(r.seconds)} s`);
  });
  if (T) {
    T.webview.getCurrentWebview().onDragDropEvent((ev) => {
      const t = ev.payload.type;
      app.classList.toggle("over", t === "enter" || t === "over");
      if (t === "drop" && ev.payload.paths && ev.payload.paths.length) openPaths(ev.payload.paths);
    });
  }
  invoke("initial_file").then((p) => { if (p) openPaths([p]); }).catch(() => {});
  tick();
})();
