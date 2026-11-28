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

  let info = null, P = null, V = null, listenB = true, exporting = false, shownError = null;
  let st = { pos_s: 0, playing: false, peak_l: 0, peak_r: 0, limiter_db: 0 };

  // In the order the audio goes through them. Rumble and Balance share one FFT pass, Level and Loudness one gain.
  const pct = (v) => Math.round(v * 100) + "%";
  const howlsOn = () => (V && V.howls ? V.howls.filter((h) => !h.off).length : 0);
  const MODS = [
    { id: "clk", title: "Clicks", on: "click_on", sub: () => (V ? count(V.click_count) + " clicks in the mix" : ""),
      knob: { key: "click_amount", min: 0, max: 1, def: 0.5, fmt: pct },
      extras: [
        { type: "toggle", key: "click_listen", label: "Listen", text: "REMOVED ONLY" },
        { type: "range", key: "click_max_ms", label: "Max width", min: 0.1, max: 4, step: 0.1, fmt: (v) => num(v) + " ms" },
      ] },
    { id: "fb", title: "Feedback", on: "howl_on", sub: () => { const n = howlsOn(); return n === 1 ? "1 howl in the mix" : n + " howls in the mix"; },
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
    { id: "lou", title: "Loudness", on: "loud_on", sub: () => (V ? "gain " + sign(V.static_gain_db) + " dB" : ""),
      knob: { key: "target_lufs", min: -20, max: -9, def: -14, step: 0.5, fmt: (v) => num(v) + " LUFS" },
      extras: [{ type: "range", key: "ceiling_db", label: "Ceiling", min: -3, max: -0.1, step: 0.1, fmt: (v) => num(v) + " dBTP" }] },
  ];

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
        else { x.inp.value = P[x.key]; x.out.textContent = x.fmt(P[x.key]); }
      });
    });
    $("match").checked = P.match_ab;
    trayEdges();
  }

  // ---------- settings to the engine ----------
  let pushing = false, dirty = false;
  function set(key, value) {
    if (!P) return;
    P[key] = value;
    renderMods();
    dirty = true;
    if (!pushing) push();
  }
  async function push() {
    pushing = true;
    while (dirty) {
      dirty = false;
      try { V = await invoke("set_params", { params: P }); } catch (e) { toast(String(e)); }
      staticLayer = null;
      renderMods();
      renderStats();
    }
    pushing = false;
  }

  // ---------- timeline ----------
  let staticLayer = null;
  function fit(c) {
    const dpr = window.devicePixelRatio || 1, w = c.clientWidth, h = c.clientHeight;
    if (c.width !== Math.round(w * dpr) || c.height !== Math.round(h * dpr)) { c.width = Math.round(w * dpr); c.height = Math.round(h * dpr); staticLayer = c.id === "tl" ? null : staticLayer; }
    const g = c.getContext("2d");
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    return [g, w, h];
  }
  function cols(arr, w, fn) {
    const n = arr.length, out = new Array(w);
    for (let x = 0; x < w; x++) {
      const a = Math.floor((x / w) * n), b = Math.max(a + 1, Math.floor(((x + 1) / w) * n));
      out[x] = fn(arr, a, Math.min(b, n));
    }
    return out;
  }
  const mean = (a, i, j) => { let s = 0; for (let k = i; k < j; k++) s += a[k]; return s / (j - i); };
  const maxAbs = (a, i, j) => { let s = 0; for (let k = i; k < j; k++) s = Math.max(s, Math.abs(a[k])); return s; };

  function drawStatic(w, h) {
    const c = document.createElement("canvas"), dpr = window.devicePixelRatio || 1;
    c.width = Math.round(w * dpr); c.height = Math.round(h * dpr);
    const g = c.getContext("2d");
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    const ink = css("--ink"), dim = css("--dim"), line = css("--line"), acc = css("--acc");
    const hL = h * 0.5, yB = h - 14, hB = h * 0.34;
    g.font = "9px " + css("--mono"); g.fillStyle = dim; g.strokeStyle = line; g.lineWidth = 1;
    for (let t = 0; t <= info.seconds; t += 600) {
      const x = Math.round((t / info.seconds) * w) + 0.5;
      g.beginPath(); g.moveTo(x, 0); g.lineTo(x, yB); g.stroke();
      g.fillText(clock(t).slice(0, 4), x + 3, h - 2);
    }
    const yL = (v) => 4 + (1 - clamp((v + 30) / 22, 0, 1)) * (hL - 8);
    if (P.loud_on) { g.strokeStyle = acc; g.setLineDash([2, 4]); g.beginPath(); g.moveTo(0, yL(P.target_lufs)); g.lineTo(w, yL(P.target_lufs)); g.stroke(); g.setLineDash([]); }
    const path = (arr, color, lw) => {
      const v = cols(arr, w, mean);
      g.strokeStyle = color; g.lineWidth = lw; g.beginPath();
      v.forEach((y, x) => (x ? g.lineTo(x + 0.5, yL(y)) : g.moveTo(0.5, yL(y))));
      g.stroke();
    };
    const bars = (arr, color) => {
      g.fillStyle = color;
      cols(arr, w, maxAbs).forEach((v, x) => { const bh = Math.max(1, Math.min(1, v / 20) * hB); g.fillRect(x, yB - bh, 1, bh); });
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
      const x0 = (x.start / info.seconds) * w, x1 = (x.end / info.seconds) * w;
      g.fillStyle = x.off ? line : acc;
      g.beginPath(); g.roundRect(x0, 1, Math.max(4, x1 - x0), 6, 3); g.fill();
    });
    return c;
  }
  function drawTL() {
    const c = $("tl");
    const [g, w, h] = fit(c);
    g.clearRect(0, 0, w, h);
    if (!V || !info) return;
    if (!staticLayer || staticLayer.width !== c.width) staticLayer = drawStatic(w, h);
    g.drawImage(staticLayer, 0, 0, w, h);
    const x = Math.round((st.pos_s / info.seconds) * w) + 0.5;
    g.strokeStyle = css("--ink"); g.lineWidth = 1.5;
    g.beginPath(); g.moveTo(x, 0); g.lineTo(x, h - 14); g.stroke();
    g.fillStyle = css("--ink"); g.beginPath(); g.moveTo(x - 4, 0); g.lineTo(x + 4, 0); g.lineTo(x, 6); g.fill();
  }
  const tl = $("tl");
  let scrub = false;
  const seekAt = (e) => { if (!info) return; const r = tl.getBoundingClientRect(); const s = clamp((e.clientX - r.left) / r.width, 0, 1) * info.seconds; st.pos_s = s; invoke("seek", { seconds: s }); };
  // A howl mark under the pointer, within a few pixels.
  const howlAt = (e) => {
    if (!info || !V || !V.howls || !P) return null;
    const r = tl.getBoundingClientRect(), y = e.clientY - r.top;
    if (y > 12) return null;
    const t = ((e.clientX - r.left) / r.width) * info.seconds, pad = (5 / r.width) * info.seconds;
    return V.howls.find((x) => t >= x.start - pad && t <= x.end + pad) || null;
  };
  tl.onpointerdown = (e) => {
    const x = howlAt(e);
    if (x) {
      const off = new Set(P.howl_off || []);
      off.has(x.id) ? off.delete(x.id) : off.add(x.id);
      set("howl_off", [...off]);
      return;
    }
    scrub = true; tl.setPointerCapture(e.pointerId); seekAt(e);
  };
  tl.addEventListener("pointermove", (e) => { if (!scrub) tl.style.cursor = howlAt(e) ? "pointer" : "crosshair"; });
  tl.onpointermove = (e) => { if (scrub) seekAt(e); };
  tl.onpointerup = tl.onpointercancel = () => { scrub = false; };

  // ---------- small displays showing what each module is doing right now ----------
  function drawViz() {
    if (!V || !P || !info) return;
    const ink = css("--ink"), dim = css("--dim"), line = css("--line"), acc = css("--acc"), mono = "10px " + css("--mono");
    const bi = clamp(Math.floor(st.pos_s / 5), 0, V.bass_before.length - 1);
    MODS.forEach((m) => {
      const [g, w, h] = fit(m.viz);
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
        g.fillStyle = acc; g.fillRect(2, y, x(V.predicted_lufs) - 2, bh + 1);
        g.fillStyle = ink; g.fillRect(x(V.original_lufs) - 1, y - 4, 2, bh + 9);
        g.fillStyle = dim; g.fillText("ORIGINAL " + num(V.original_lufs) + " LUFS", 2, 10);
        const lim = st.limiter_db < -0.05;
        g.fillStyle = lim ? acc : dim;
        g.fillText(lim ? "LIMITER " + num(st.limiter_db) + " dB" : "LIMITER IDLE", 2, h - 4);
      }
    });
  }

  // ---------- status, transport, A/B ----------
  function renderStats() {
    if (!info) { $("stats").textContent = ""; $("file").textContent = ""; return; }
    $("file").textContent = info.name;
    $("stats").innerHTML = `ORIGINAL <b>${num(info.integrated)} LUFS</b> · LRA ${num(info.lra)} · PEAK ${num(info.peak_db)} dBFS &nbsp;→&nbsp; AFTER <b>${num(V.predicted_lufs)} LUFS</b>`;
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
      drawTL(); drawViz();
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
    if (e.key === "Escape") popOpen(false);
    if (!info || e.metaKey || e.ctrlKey) return;
    if (e.code === "Space") { e.preventDefault(); play(!st.playing); }
    else if (e.key === "a" || e.key === "A") setListen(false);
    else if (e.key === "b" || e.key === "B") setListen(true);
    else if (e.key === "Tab") { e.preventDefault(); setListen(!listenB); }
    else if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
      const s = clamp(st.pos_s + (e.key === "ArrowLeft" ? -1 : 1) * (e.shiftKey ? 60 : 10), 0, info.seconds);
      st.pos_s = s; invoke("seek", { seconds: s });
    }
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
  function openPath(p) {
    info = null; V = null; P = null; shownError = null;
    app.classList.add("busy", "empty");
    $("dropText").textContent = "Reading audio"; $("dropSub").textContent = p.split("/").pop(); $("progBar").style.width = "0%";
    renderStats();
    invoke("open_file", { path: p }).catch((e) => fail(String(e)));
  }
  function fail(msg) {
    exporting = false;
    app.classList.remove("busy");
    if (!info) { app.classList.add("empty"); $("dropText").textContent = "Drop a recording here"; $("dropSub").textContent = "or press OPEN · wav, flac, mp3, m4a, aiff"; }
    toast(msg);
  }
  $("open").onclick = async () => {
    const p = await T.dialog.open({ multiple: false, filters: [{ name: "Audio", extensions: ["wav", "flac", "mp3", "m4a", "aif", "aiff"] }] });
    if (p) openPath(typeof p === "string" ? p : p.path);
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
  document.addEventListener("pointerdown", (e) => { if (!e.target.closest(".exp")) popOpen(false); });
  $("export").onclick = async () => {
    if (!info) return;
    popOpen(false);
    const f = fmtNow();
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
    info = e.payload; P = info.params; V = info.view; listenB = true; staticLayer = null;
    st = { pos_s: 0, playing: false, peak_l: 0, peak_r: 0, limiter_db: 0 };
    app.classList.remove("busy", "empty");
    $("abA").classList.remove("on"); $("abB").classList.add("on");
    renderMods(); renderStats();
    toast(info.restored ? "Settings from your last session are restored" : "The analysis is a starting point. Adjust until it sounds right.");
  });
  listen("failed", (e) => fail(String(e.payload)));
  listen("notice", (e) => toast(e.payload.text, e.payload.sticky));
  listen("exported", (e) => {
    const r = e.payload;
    exporting = false; app.classList.remove("busy");
    toast(`Exported · ${num(r.lufs)} LUFS · peak ${num(r.true_peak_db)} dBTP · LRA ${num(r.lra)} · ${Math.round(r.seconds)} s`);
  });
  if (T) {
    T.webview.getCurrentWebview().onDragDropEvent((ev) => {
      const t = ev.payload.type;
      app.classList.toggle("over", t === "enter" || t === "over");
      if (t === "drop" && ev.payload.paths && ev.payload.paths.length) openPath(ev.payload.paths[0]);
    });
  }
  invoke("initial_file").then((p) => { if (p) openPath(p); }).catch(() => {});
  tick();
})();
