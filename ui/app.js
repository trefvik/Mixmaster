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
  // The selected part, by id. Parts belong to the night, whichever set is selected.
  let selPart = null;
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
  const where = () => (selSet() ? "set" : N && N.sets.length ? "recording" : "mix");

  // ---------- parts ----------
  function partsByTime() { return N ? [...(N.parts || [])].sort((a, b) => a.start - b.start) : []; }
  function curPart() { return N && selPart != null ? (N.parts || []).find((x) => x.id === selPart) || null : null; }
  function partNo(x) { return partsByTime().indexOf(x) + 1; }
  function mmss(v) { v = Math.round(v); return Math.floor(v / 60) + ":" + String(v % 60).padStart(2, "0"); }
  // Other parts that play at the same time as `x`.
  function overlaps(x) { return partsByTime().filter((o) => o !== x && o.start < x.end && o.end > x.start); }
  function partSub() {
    const x = curPart();
    if (!x) return N && (N.parts || []).length ? "none selected" : "no parts";
    const o = overlaps(x);
    return clock(x.start) + " – " + clock(x.end) + (o.length ? ", overlaps " + o.map(partNo).join(", ") : "");
  }
  function partSet(changes) {
    const x = curPart();
    if (!x) return;
    Object.assign(x, changes);
    staticLayer = null;
    renderMods(); renderFull();
    queue();
  }
  // A ramp cannot be longer than what the other ramp leaves of the part.
  function partRamp(k, v) {
    const x = curPart();
    if (!x) return;
    const other = k === "rise" ? x.fall : x.rise;
    partSet({ [k]: clamp(v, 0, Math.max(0, x.end - x.start - other)) });
  }
  function selectPart(id) {
    selPart = id;
    staticLayer = null;
    renderMods();
    if (fullMode === "part") { if (curPart()) { loadSpectra(); renderFull(); } else closeFull(); }
  }
  function stepPart(d) {
    const ps = partsByTime();
    if (!ps.length) return;
    const i = ps.indexOf(curPart());
    const x = ps[clamp(i < 0 ? (d > 0 ? 0 : ps.length - 1) : i + d, 0, ps.length - 1)];
    selectPart(x.id);
    if (x.start < tv.t0 || x.end > tv.t1) setView(x.start - (x.end - x.start) * 0.25, x.end + (x.end - x.start) * 0.25);
  }
  function removePart() {
    const x = curPart();
    if (!x) return;
    N.parts = N.parts.filter((o) => o !== x);
    selectPart(null);
    queue();
  }

  // In the order the audio goes through them. Normalize, Parts and Loudness share one gain.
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
    { id: "bal", title: "Balance", on: "balance_on", sub: () => "level and phase per period",
      knob: { key: "balance_amount", min: 0, max: 1, def: 1, fmt: pct },
      extras: [
        { type: "toggle", key: "phase_on", label: "Phase" },
        { type: "range", key: "smooth_s", label: "Smoothing", min: 15, max: 120, step: 5, fmt: (v) => v + " s" },
        { type: "range", key: "max_db", label: "Max", min: 3, max: 24, step: 1, fmt: (v) => v + " dB" },
      ] },
    { id: "eq", title: "EQ", on: "eq_on", sub: () => { const n = (P.eq || []).filter((b) => b.on).length; return "of the curve, " + (n === 1 ? "1 band" : n + " bands"); },
      knob: { key: "eq_amount", min: 0, max: 1.5, def: 1, fmt: pct }, open: () => openFull("set"),
      extras: [{ type: "button", label: "", text: "FULL VIEW", fn: () => openFull("set") }] },
    { id: "lev", title: "Normalize", on: "normalize_on", sub: () => "evens out between tracks",
      knob: { key: "normalize_amount", min: 0, max: 1, def: 0.5, fmt: pct },
      extras: [
        { type: "range", key: "normalize_window_s", label: "Window", min: 10, max: 120, step: 5, fmt: (v) => v + " s" },
        { type: "range", key: "normalize_max_db", label: "Max", min: 1, max: 12, step: 0.5, fmt: (v) => "±" + num(v) + " dB" },
      ] },
    { id: "parts", title: "Parts", on: "parts_on", sub: partSub, nav: true, open: () => curPart() && openFull("part"),
      knob: { min: -12, max: 12, def: 0, step: 0.1, bipolar: true, get: () => (curPart() ? curPart().db : null), put: (v) => partSet({ db: v }), fmt: (v) => (v == null ? "—" : sign(v) + " dB") },
      extras: [
        { type: "range", label: "Rise", min: 0, max: 120, step: 0.5, get: () => (curPart() ? curPart().rise : 0), put: (v) => partRamp("rise", v), fmt: mmss },
        { type: "range", label: "Fall", min: 0, max: 120, step: 0.5, get: () => (curPart() ? curPart().fall : 0), put: (v) => partRamp("fall", v), fmt: mmss },
        { type: "button", label: "EQ", text: "FULL VIEW", fn: () => curPart() && openFull("part") },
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
      `<div class="head"><span class="ttl"><span class="led"></span>${m.title}</span>` +
      (m.nav ? `<span class="pnav"><button class="nb" data-d="-1" aria-label="Previous part">‹</button><span class="pn"></span><button class="nb" data-d="1" aria-label="Next part">›</button><button class="x" title="Remove the part (⌫)" aria-label="Remove the part">×</button></span>` : "") +
      `<button class="sw" aria-label="${m.title} on/off"></button></div>` +
      `<canvas class="viz"></canvas>` +
      `<div class="knobrow"><svg class="knob" viewBox="0 0 64 64"><circle class="body" cx="32" cy="32" r="25"/><path class="arc"/><line class="ptr" x1="32" y1="20" x2="32" y2="10"/></svg>` +
      `<div><div class="val"></div><div class="sub"></div></div></div><div class="extras"></div>`;
    grid.appendChild(d);
    m.viz = d.querySelector(".viz"); m.val = d.querySelector(".val"); m.subEl = d.querySelector(".sub");
    m.arc = d.querySelector(".arc"); m.ptr = d.querySelector(".ptr");
    d.querySelector(".sw").onclick = () => set(m.on, !P[m.on]);
    if (m.nav) {
      m.pn = d.querySelector(".pn");
      d.querySelectorAll(".nb").forEach((b) => (b.onclick = () => stepPart(+b.dataset.d)));
      d.querySelector(".pnav .x").onclick = () => removePart();
    }
    if (m.open) { m.viz.classList.add("opens"); m.viz.onclick = m.open; }
    const k = d.querySelector(".knob"), kn = m.knob;
    kn.read = () => (kn.get ? kn.get() : P[kn.key]);
    kn.write = (v) => (kn.put ? kn.put(v) : set(kn.key, v));
    let y0 = null, v0 = 0;
    k.onpointerdown = (e) => { if (kn.read() == null) return; y0 = e.clientY; v0 = kn.read(); k.setPointerCapture(e.pointerId); };
    k.onpointermove = (e) => {
      if (y0 == null) return;
      let v = v0 + ((y0 - e.clientY) / (e.shiftKey ? 600 : 150)) * (kn.max - kn.min);
      if (kn.step) v = Math.round(v / kn.step) * kn.step;
      kn.write(clamp(v, kn.min, kn.max));
    };
    k.onpointerup = k.onpointercancel = () => { y0 = null; };
    k.ondblclick = () => { if (kn.read() != null) kn.write(kn.def); };
    k.onwheel = (e) => { e.preventDefault(); if (kn.read() == null) return; kn.write(clamp(kn.read() - Math.sign(e.deltaY) * (kn.step || (kn.max - kn.min) / 100), kn.min, kn.max)); };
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
      } else if (x.type === "button") {
        row.innerHTML = `<span class="lab">${x.label}</span><button class="pill">${x.text}</button>`;
        x.btn = row.querySelector("button");
        x.btn.onclick = x.fn;
      } else {
        row.innerHTML = `<span class="lab">${x.label}</span><input type="range" min="${x.min}" max="${x.max}" step="${x.step}"><output></output>`;
        x.inp = row.querySelector("input"); x.out = row.querySelector("output");
        x.read = () => (x.get ? x.get() : P[x.key]);
        x.inp.oninput = () => (x.put ? x.put(parseFloat(x.inp.value)) : set(x.key, parseFloat(x.inp.value)));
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

  // What the analysis found that a module could act on. A module that is off with something to suggest breathes
  // its lamp. Balance suggests when the bass leans more than 1 dB to one side somewhere, Loudness when the mix is
  // more than half a dB from the target.
  function suggests(id) {
    if (!V) return false;
    const s = selSet(), sg = s ? curSeg() : segOf(0) || {};
    if (id === "clk") return (s ? sg.found_clicks : V.found_clicks) > 0;
    if (id === "fb") return (s ? sg.found_howls : V.found_howls) > 0;
    if (id === "bal") {
      const b = V.bass_before || [], i0 = s ? Math.floor(s.start / 5) : 0, i1 = s ? Math.ceil(s.end / 5) : b.length;
      return b.slice(i0, i1).some((v) => Math.abs(v) > 1);
    }
    if (id === "eq") return (P.eq || []).some((b) => b.on);
    if (id === "parts") return (N.parts || []).length > 0;
    if (id === "lou") return Math.abs(P.target_lufs - (sg.original_lufs ?? info.integrated)) > 0.5;
    return false;
  }

  // The tray keeps one height whichever modules are on, so the timeline does not jump when one is switched.
  // It is the height of the tallest module unfolded at the narrowest it can be, measured with nothing animating.
  function trayHeight() {
    grid.style.height = "";
    grid.classList.add("measure");
    const offs = MODS.filter((m) => m.el.classList.contains("off"));
    offs.forEach((m) => m.el.classList.remove("off"));
    const h = Math.max(...[...grid.children].map((el) => el.offsetHeight));
    offs.forEach((m) => m.el.classList.add("off"));
    void grid.offsetHeight;
    grid.classList.remove("measure");
    grid.style.height = h + parseFloat(getComputedStyle(grid).paddingBottom) + "px";
  }

  function renderMods() {
    if (!P) return;
    MODS.forEach((m) => {
      m.el.classList.toggle("off", !P[m.on]);
      m.el.classList.toggle("has", !P[m.on] && suggests(m.id));
      const kn = m.knob, kv = kn.read(), f = ((kv ?? kn.def) - kn.min) / (kn.max - kn.min), ang = -135 + f * 270, r = 29;
      const pt = (a) => [32 + r * Math.sin((a * Math.PI) / 180), 32 - r * Math.cos((a * Math.PI) / 180)];
      // A bipolar knob draws its arc from the top, where it does nothing.
      const a0 = kn.bipolar ? 0 : -135, lo = Math.min(a0, ang), hi = Math.max(a0, ang);
      const [x0, y0] = pt(lo), [x1, y1] = pt(hi);
      m.arc.setAttribute("d", hi - lo < 1.1 || kv == null ? "" : `M${x0} ${y0} A${r} ${r} 0 ${hi - lo > 180 ? 1 : 0} 1 ${x1} ${y1}`);
      m.ptr.setAttribute("transform", `rotate(${ang} 32 32)`);
      m.el.classList.toggle("empty", kv == null);
      m.val.textContent = kn.fmt(kv);
      m.subEl.textContent = m.sub();
      if (m.pn) { const ps = partsByTime(), i = ps.indexOf(curPart()); m.pn.textContent = ps.length ? (i < 0 ? "–" : i + 1) + "/" + ps.length : "0"; }
      m.extras.forEach((x) => {
        if (x.type === "toggle") { x.btn.textContent = x.text || (P[x.key] ? "ON" : "OFF"); x.btn.classList.toggle("on", P[x.key]); }
        else if (x.type === "presets") {
          // The platform picked last while it still fits, otherwise the first that does.
          const fits = PLATFORMS.filter(platOn), shown = fits.includes(platLast) ? platLast : fits[0];
          x.btn.textContent = (shown ? shown.name.toUpperCase() : "—") + " ▾";
          platBtns.forEach(({ b, pl }) => { b.classList.toggle("on", pl === shown); b.classList.toggle("fits", pl !== shown && platOn(pl)); });
        }
        else if (x.type === "button") { /* nothing to show */ }
        else { const v = x.read(); x.inp.value = v; x.out.textContent = x.fmt(v); x.inp.disabled = !!x.get && !curPart(); }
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
    renderMods(); renderSets(); renderCard(); renderFull();
    queue();
  }
  function queue() {
    dirty = true;
    if (!undoing) noteChange();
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
    if (fullMode === "set") { eqSel = -1; loadSpectra(); }
    queue();
  }

  // ---------- undo and redo ----------
  // Each step is the night as it was, and the set and part that were selected when it changed. A drag is one
  // step from press to release, and typing or a run of keys is one step once it pauses. How you listen is not a
  // step.
  let undos = [], redos = [], base = null, pending = false, stepTimer = null, pressed = false, undoing = false, shownHist = "";
  const snapshot = () => JSON.stringify(N, (k, v) => (MONITOR.includes(k) ? undefined : v));
  function resetHistory() {
    undos = []; redos = []; pending = false; clearTimeout(stepTimer);
    base = N ? snapshot() : null;
    showHistory();
  }
  function noteChange() {
    pending = true;
    clearTimeout(stepTimer);
    stepTimer = setTimeout(() => { if (!pressed) commit(); }, 400);
    showHistory();
  }
  function commit() {
    clearTimeout(stepTimer);
    pending = false;
    const now = N && base != null ? snapshot() : base;
    if (now !== base) {
      undos.push({ n: base, sel, part: selPart });
      if (undos.length > 200) undos.shift();
      redos = []; base = now;
    }
    showHistory();
  }
  window.addEventListener("pointerdown", () => { pressed = true; }, true);
  const release = () => { pressed = false; if (pending) commit(); };
  window.addEventListener("pointerup", release, true);
  window.addEventListener("pointercancel", release, true);
  function step(from, to) {
    if (!N || exporting) return;
    // A field being typed in is finished first, so what was typed is the step undone.
    const a = document.activeElement;
    if (a && a.matches && a.matches("input")) a.blur();
    commit();
    const s = from.pop();
    if (!s) return;
    to.push({ n: base, sel: s.sel, part: s.part });
    const mon = {};
    MONITOR.forEach((k) => (mon[k] = N.params[k]));
    N = JSON.parse(s.n);
    Object.assign(N.params, mon);
    N.parts = N.parts || [];
    base = s.n;
    const moved = sel !== s.sel || selPart !== s.part;
    sel = N.sets.some((x) => x.id === s.sel) ? s.sel : null;
    selPart = N.parts.some((x) => x.id === s.part) ? s.part : null;
    P = ctxParams();
    staticLayer = null;
    if (fullMode) {
      if (fullMode === "part" && !curPart()) closeFull();
      else { if (eqSel >= bandsNow().length) eqSel = -1; if (moved) loadSpectra(); else renderFull(); }
    }
    renderMods(); renderSets(); renderCard(); renderStats();
    undoing = true; queue(); undoing = false;
    showHistory();
  }
  const undo = () => step(undos, redos);
  const redo = () => step(redos, undos);
  // The Edit menu's items are greyed out when there is nothing to undo or redo. A change not yet made a step
  // counts, so Cmd-Z right after it reaches the page.
  function showHistory() {
    const u = !!(undos.length || pending), r = !!redos.length, h = u + "," + r;
    if (h === shownHist) return;
    shownHist = h;
    invoke("history", { undo: u, redo: r }).catch(() => {});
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
  // One value per pixel column of a series with one value per `per` seconds, for the part in view. Where a column
  // covers several values, `fn` sums them up. Zoomed in closer than that, the values are joined by straight lines
  // between their centres, the way the audio chain glides between them.
  function cols(arr, per, w, fn) {
    const n = arr.length, out = new Array(w), sp = span(), fine = sp / w < per;
    for (let x = 0; x < w; x++) {
      if (fine) {
        const i = clamp((tv.t0 + ((x + 0.5) / w) * sp) / per - 0.5, 0, n - 1), a = Math.floor(i), b = Math.min(a + 1, n - 1);
        if (n === 0 || (tv.t0 + (x / w) * sp) / per >= n) { out[x] = null; continue; }
        const va = fn(arr, a, a + 1), vb = fn(arr, b, b + 1);
        out[x] = va + (vb - va) * (i - a);
        continue;
      }
      const a = Math.floor((tv.t0 + (x / w) * sp) / per), b = Math.max(a + 1, Math.floor((tv.t0 + ((x + 1) / w) * sp) / per));
      out[x] = a >= n ? null : fn(arr, Math.max(0, a), Math.min(b, n));
    }
    return out;
  }
  const maxAbs = (a, i, j) => { let s = 0; for (let k = i; k < j; k++) s = Math.max(s, Math.abs(a[k])); return s; };
  const maxOf = (a, i, j) => { let s = -1e9; for (let k = i; k < j; k++) s = Math.max(s, a[k]); return s; };
  // Loudness in LUFS averaged as power, so a column over many seconds reads like a meter over that stretch.
  const meanLufs = (a, i, j) => { let s = 0; for (let k = i; k < j; k++) s += 10 ** (a[k] / 10); return 10 * Math.log10(s / (j - i)); };
  // Howls along the very top, set tabs below them, then the curves, the parts strip and the time.
  const TOP = 30, TAB0 = 10, TAB1 = 26, PH = 18;
  // The parts strip: top and bottom, and the bottom of the curves above it.
  const strip = (h) => { const b = h - 16; return { s0: b - PH, s1: b, yB: b - PH - 4 }; };
  const X = (t, w) => ((t - tv.t0) / span()) * w;
  const TICKS = [5, 10, 30, 60, 120, 300, 600, 1200, 1800, 3600, 7200];

  function drawStatic(w, h) {
    const c = document.createElement("canvas"), dpr = window.devicePixelRatio || 1;
    c.width = Math.round(w * dpr); c.height = Math.round(h * dpr);
    const g = c.getContext("2d");
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    const ink = css("--ink"), dim = css("--dim"), dimText = css("--dim-text"), line = css("--line"), acc = css("--acc"), panel = css("--panel"), mono = css("--mono");
    const { s0, s1, yB } = strip(h), gh = yB - TOP, lBot = TOP + gh * 0.58, hB = gh * 0.34;
    const yL = (v) => TOP + 2 + (1 - clamp((v + 30) / 22, 0, 1)) * (lBot - TOP - 4);
    g.font = "10px " + mono; g.fillStyle = dimText; g.strokeStyle = line; g.lineWidth = 1;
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
      const v = cols(arr, 1, w, meanLufs);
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
      if (b - a < 2) return;
      g.fillStyle = on ? ink : line;
      g.beginPath(); g.roundRect(a, TAB0, Math.max(2, b - a), TAB1 - TAB0, 4); g.fill();
      g.save(); g.beginPath(); g.rect(a + 6, TAB0, Math.max(0, b - a - 12), TAB1 - TAB0); g.clip();
      g.fillStyle = on ? panel : ink;
      g.fillText(setNo(s) + " " + (s.artist || ""), a + 6, TAB1 - 4.5);
      g.restore();
    });
    // The parts: a strip of ramps. The selected one is lit in ink, like every other selection, with handles on its
    // corners and its full stretch shaded above. Where two parts play at once, the strip is hatched.
    g.fillStyle = css("--bg"); g.beginPath(); g.roundRect(0, s0, w, PH, 4); g.fill();
    const ps = partsByTime(), cur = curPart();
    const corners = (x) => {
      const r = Math.min(x.rise, Math.max(0, x.end - x.start - x.fall)), f = Math.min(x.fall, x.end - x.start);
      return [[X(x.start, w), s1 - 1], [X(x.start + r, w), s0 + 1], [X(x.end - f, w), s0 + 1], [X(x.end, w), s1 - 1]];
    };
    const trap = (x) => { const c = corners(x); g.beginPath(); g.moveTo(...c[0]); c.slice(1).forEach((q) => g.lineTo(...q)); g.closePath(); };
    if (cur) {
      const c = corners(cur);
      g.fillStyle = ink; g.globalAlpha = 0.08;
      g.fillRect(c[1][0], TOP, Math.max(1, c[2][0] - c[1][0]), yB - TOP);
      g.globalAlpha = 1;
    }
    ps.forEach((x) => {
      if (X(x.end, w) < 0 || X(x.start, w) > w) return;
      trap(x);
      g.fillStyle = x === cur ? ink : line; g.fill();
      if (x !== cur) { g.strokeStyle = dim; g.lineWidth = 0.75; g.stroke(); }
    });
    if (!hatch) {
      const hc = document.createElement("canvas"); hc.width = hc.height = 6;
      const hg = hc.getContext("2d"); hg.strokeStyle = ink; hg.lineWidth = 1.4;
      hg.beginPath(); hg.moveTo(-1, 7); hg.lineTo(7, -1); hg.moveTo(5, 7); hg.lineTo(7, 5); hg.moveTo(-1, 1); hg.lineTo(1, -1); hg.stroke();
      hatch = g.createPattern(hc, "repeat");
    }
    ps.forEach((x, i) => ps.slice(i + 1).forEach((y) => {
      if (y.start >= x.end || y.end <= x.start) return;
      g.save(); trap(x); g.clip(); trap(y); g.fillStyle = hatch; g.fill(); g.restore();
    }));
    g.font = "10px " + mono;
    ps.forEach((x, i) => {
      const c = corners(x), a = Math.max(c[1][0], 0) + 5, b = Math.min(c[2][0], w) - 5;
      if (b - a < 12) return;
      const label = (i + 1) + " · " + sign(x.db) + " dB" + ((x.eq || []).some((e) => e.on) ? " · EQ" : "");
      g.save(); g.beginPath(); g.rect(a, s0, b - a, PH); g.clip();
      g.fillStyle = x === cur ? panel : ink; g.fillText(label, a, s1 - 5);
      g.restore();
    });
    if (cur) corners(cur).forEach(([x, y]) => { g.fillStyle = panel; g.strokeStyle = ink; g.lineWidth = 1.2; g.fillRect(x - 3, y - 3, 6, 6); g.strokeRect(x - 3, y - 3, 6, 6); });
    // Where the view is in the night, when zoomed in.
    if (span() < info.seconds - 0.5) {
      g.fillStyle = dim;
      g.fillRect((tv.t0 / info.seconds) * w, h - 1.5, Math.max(3, (span() / info.seconds) * w), 1.5);
    }
    return c;
  }
  let hatch = null;
  function drawTL() {
    const c = $("tl");
    const [g, w, h] = fit(c);
    g.clearRect(0, 0, w, h);
    placeHint(w, h);
    if (!V || !info) return;
    if (!staticLayer || staticLayer.width !== c.width) staticLayer = drawStatic(w, h);
    g.drawImage(staticLayer, 0, 0, w, h);
    const x = Math.round(X(st.pos_s, w)) + 0.5;
    if (x < -4 || x > w + 4) return;
    g.strokeStyle = css("--ink"); g.lineWidth = 1.5;
    g.beginPath(); g.moveTo(x, TOP - 2); g.lineTo(x, strip(h).s1); g.stroke();
    g.fillStyle = css("--ink"); g.beginPath(); g.moveTo(x - 4, TOP - 3); g.lineTo(x + 4, TOP - 3); g.lineTo(x, TOP + 3); g.fill();
  }
  // The words in the parts strip stay until the first part exists. After that they show only while the pointer is
  // over an empty stretch of the strip that is wide enough for them.
  let stripX = null;
  function placeHint(w, h) {
    const el = $("tlHint");
    let show = false, cx = w / 2;
    if (V && info && !drag) {
      const ps = partsByTime();
      if (!ps.length) show = true;
      else if (stripX != null) {
        const t = tv.t0 + (stripX / w) * span();
        let a = 0, b = info.seconds;
        ps.forEach((p) => { if (p.end <= t) a = Math.max(a, p.end); if (p.start >= t) b = Math.min(b, p.start); });
        const xa = Math.max(0, X(a, w)), xb = Math.min(w, X(b, w)), tw = el.offsetWidth;
        if (xb - xa > tw + 24) { show = true; cx = clamp(stripX, xa + tw / 2 + 12, xb - tw / 2 - 12); }
      }
    }
    el.classList.toggle("on", show);
    if (show) { el.style.left = $("tl").offsetLeft + cx + "px"; el.style.top = $("tl").offsetTop + strip(h).s0 + "px"; }
  }
  const tl = $("tl");
  tl.addEventListener("pointerleave", () => { stripX = null; });
  const seekTo = (s) => { s = clamp(s, 0, info.seconds); st.pos_s = s; invoke("seek", { seconds: s }); };
  const tAt = (e) => { const r = tl.getBoundingClientRect(); return tv.t0 + ((e.clientX - r.left) / r.width) * span(); };
  const pxT = (px) => (px / tl.getBoundingClientRect().width) * span();
  // The selected set first, so its edges win where two sets meet.
  const setsByPrio = () => [...N.sets].sort((a, b) => (b.id === sel) - (a.id === sel));
  // What is under the pointer: a howl mark, the edge of a set, a set tab, or the timeline itself.
  function hit(e) {
    if (!info || !V || !N) return { kind: "none" };
    const r = tl.getBoundingClientRect(), y = e.clientY - r.top, t = tAt(e), pad = pxT(5);
    const { s0, s1, yB } = strip(r.height);
    if (y >= s0 - 2 && y <= s1 + 2) {
      // The selected part's corners first: the top ones are the ends of its ramps, the bottom ones its ends.
      const x = curPart();
      if (x) {
        const top = y < (s0 + s1) / 2;
        const rEnd = x.start + Math.min(x.rise, x.end - x.start), fStart = x.end - Math.min(x.fall, x.end - x.start);
        const cands = top ? [["rise", rEnd], ["fall", fStart]] : [["pstart", x.start], ["pend", x.end]];
        const near = cands.map(([k, v]) => [k, Math.abs(t - v)]).filter(([, d]) => d <= pad).sort((a, b) => a[1] - b[1])[0];
        if (near) return { kind: "phandle", part: x, side: near[0] };
      }
      const on = [x, ...partsByTime()].filter(Boolean).find((p) => t >= p.start && t <= p.end);
      if (on) return { kind: "part", part: on };
      return { kind: "strip" };
    }
    if (y > yB && y < s0 - 2) return { kind: "scrub" };
    if (y < 9) {
      const hw = (V.howls || []).find((x) => t >= x.start - pad && t <= x.end + pad);
      if (hw) return { kind: "howl", howl: hw };
    }
    if (y >= TAB0 - 1 && y <= yB) {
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
    (N.parts || []).forEach((p) => { if (p !== self) c.push(p.start, p.end); });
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
  // A part's corners: its ends move with the ramps kept, the ramps' ends change how long they are.
  function movePart(x, side, t) {
    const len = x.end - x.start;
    if (side === "pstart") x.start = clamp(t, 0, x.end - x.rise - x.fall - 1);
    else if (side === "pend") x.end = clamp(t, x.start + x.rise + x.fall + 1, info.seconds);
    else if (side === "rise") x.rise = clamp(t - x.start, 0, Math.max(0, len - x.fall));
    else if (side === "fall") x.fall = clamp(x.end - t, 0, Math.max(0, len - x.rise));
    staticLayer = null;
    renderMods();
    queue();
  }
  tl.onpointerdown = (e) => {
    const hh = hit(e);
    if (hh.kind === "none") return;
    if (hh.kind === "howl") return toggleHowl(hh.howl);
    if (hh.kind === "tab") return select(hh.set.id);
    tl.setPointerCapture(e.pointerId);
    if (hh.kind === "phandle") { drag = hh; return; }
    if (hh.kind === "part") {
      if (selPart !== hh.part.id) selectPart(hh.part.id);
      drag = { kind: "pmove", part: hh.part, t0: tAt(e), start: hh.part.start, end: hh.part.end };
      return;
    }
    if (hh.kind === "strip") { drag = { kind: "pnew", t0: snap(tAt(e), null), part: null }; return; }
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
      stripX = k === "strip" ? e.clientX - tl.getBoundingClientRect().left : null;
      tl.style.cursor = k === "edge" || k === "phandle" ? "ew-resize" : k === "howl" || k === "tab" ? "pointer" : k === "part" ? "grab" : "crosshair";
      return;
    }
    const t = tAt(e);
    if (drag.kind === "scrub") seekTo(t);
    else if (drag.kind === "phandle") movePart(drag.part, drag.side, e.altKey ? t : snap(t, drag.part));
    else if (drag.kind === "pmove") {
      const len = drag.end - drag.start;
      let s0 = clamp(drag.start + t - drag.t0, 0, info.seconds - len);
      // The edge nearer a snap point snaps, the other follows.
      if (!e.altKey) { const a = snap(s0, drag.part), b = snap(s0 + len, drag.part); if (a !== s0) s0 = a; else if (b !== s0 + len) s0 = b - len; }
      drag.part.start = s0; drag.part.end = s0 + len;
      staticLayer = null; renderMods(); queue();
    } else if (drag.kind === "pnew") {
      const t1 = e.altKey ? t : snap(t, drag.part);
      if (!drag.part && Math.abs(t - drag.t0) < pxT(4)) return;
      const a = clamp(Math.min(drag.t0, t1), 0, info.seconds), b = clamp(Math.max(drag.t0, t1), 0, info.seconds);
      if (!drag.part) {
        N.parts = N.parts || [];
        const id = N.parts.reduce((m, x) => Math.max(m, x.id), 0) + 1;
        drag.part = { id, start: a, end: b, rise: 0, fall: 0, db: 0, eq: [] };
        N.parts.push(drag.part);
        selPart = id;
        // A part is heard as soon as it is drawn. Turning Parts on does not give a selected set its own settings.
        if (!P.parts_on) { const ss = selSet(); (ss && ss.params ? ss.params : N.params).parts_on = true; P = ctxParams(); }
      }
      const r = Math.min(10, (b - a) / 4);
      Object.assign(drag.part, { start: a, end: b, rise: r, fall: r });
      staticLayer = null; renderMods(); queue();
    }
    else moveEdge(drag.set, drag.side, e.altKey ? t : snap(t, drag.set));
  };
  tl.onpointerup = tl.onpointercancel = () => {
    // A click in the empty strip, without dragging out a part, leaves the part selection.
    if (drag && drag.kind === "pnew" && !drag.part) selectPart(null);
    drag = null;
  };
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
    chip("FULL RECORDING", sel == null, info.files.length > 1 ? info.files.join(" · ") : info.files[0], () => select(null), "night");
    [...N.sets].sort((a, b) => a.start - b.start).forEach((s) => {
      const name = esc(s.artist || "");
      chip(`<b>${setNo(s)}</b>${name}${s.params ? '<i class="own"></i>' : ""}`, s.id === sel, clock(s.start) + " – " + clock(s.end), () => select(s.id));
    });
    // Before there are sets the key splits the recording; after, each new set starts where the last one ends.
    if (N.sets.length) chip("+ NEXT SET", false, "A new set from where the last one ends", addSet, "add");
    else chip("SPLIT INTO SETS", false, "Make the first set, then drag its edges on the timeline", addSet, "add");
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
        `<div class="row"><span class="lab">Settings</span><div class="mini"><button id="fFollow">FOLLOW FULL</button><button id="fOwn">OWN</button></div></div>` +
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
      const ok = T ? await T.dialog.confirm(`Drop the own settings of set ${setNo(s)} and follow the full recording?`, { title: "Mixmaster", kind: "warning" }) : true;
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
      card.cardTtl.textContent = "Full recording";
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
    const ink = css("--ink"), dim = css("--dim"), dimText = css("--dim-text"), line = css("--line"), acc = css("--acc"), mono = "10px " + css("--mono");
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
        g.fillStyle = dimText; [100, 200, 500, 1000].forEach((f) => g.fillText(f < 1000 ? String(f) : "1k", clamp(fx(f) - 8, 0, w - 16), h - 1));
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
        g.fillRect(xr, h - 4 - hh(after), bw, hh(after));
        g.fillStyle = css("--panel"); g.fillText("L", xl + 10, h - 8); g.fillText("R", xr + 10, h - 8);
        g.fillStyle = dimText;
        g.fillText("BASS L−R HERE", xr + bw + 14, 14);
        g.fillStyle = ink; g.font = "12px " + css("--mono");
        g.fillText(sign(before) + " → " + sign(after) + " dB", xr + bw + 14, 34);
      } else if (m.id === "lev") {
        const span = 60, mx = P.normalize_max_db, mid = h / 2;
        g.strokeStyle = line; g.beginPath(); g.moveTo(0, mid + 0.5); g.lineTo(w, mid + 0.5); g.stroke();
        g.strokeStyle = acc; g.lineWidth = 1.5; g.beginPath();
        for (let i = -span; i <= span; i++) {
          const v = V.normalize_gain[clamp(bi + i, 0, V.normalize_gain.length - 1)] || 0;
          const x = ((i + span) / (2 * span)) * w, y = mid - (v / mx) * (mid - 4);
          i === -span ? g.moveTo(x, y) : g.lineTo(x, y);
        }
        g.stroke();
        g.strokeStyle = ink; g.lineWidth = 1; g.beginPath(); g.moveTo(w / 2 + 0.5, 2); g.lineTo(w / 2 + 0.5, h - 2); g.stroke();
        g.fillStyle = dimText; g.fillText("±5 MIN", 2, 10);
        g.fillStyle = ink; g.fillText(sign(V.normalize_gain[bi] || 0) + " dB NOW", w / 2 + 6, 10);
      } else if (m.id === "eq") {
        miniCurve(g, w, h, (P.eq || []).map((b) => EQ.scaled(b, P.eq_amount)), P.eq || []);
      } else if (m.id === "parts") {
        const x = curPart();
        miniCurve(g, w, h, x ? x.eq || [] : [], x ? x.eq || [] : []);
        // How far the part has faded in where the playhead is.
        if (x) {
          const e = EQ.envAt(x, st.pos_s);
          g.fillStyle = e > 0 ? acc : line; g.fillRect(0, h - 3, w * e, 3);
        }
      } else if (m.id === "lou") {
        const x = (v) => clamp((v + 24) / 16, 0, 1) * (w - 4) + 2, y = 14, bh = 14;
        g.strokeStyle = line; g.strokeRect(2.5, y + 0.5, w - 5, bh);
        const sg = curSeg(), pred = sg.predicted_lufs ?? -70, orig = sg.original_lufs ?? -70;
        g.fillStyle = acc; g.fillRect(2, y, x(pred) - 2, bh + 1);
        g.fillStyle = ink; g.fillRect(x(orig) - 1, y - 4, 2, bh + 9);
        g.fillStyle = dimText; g.fillText("ORIGINAL " + num(orig) + " LUFS", 2, 10);
        const lim = st.limiter_db < -0.05;
        g.fillStyle = lim ? acc : dimText;
        g.fillText(lim ? "LIMITER " + num(st.limiter_db) + " dB" : "LIMITER IDLE", 2, h - 4);
      }
    });
  }

  // ---------- EQ: the curve, and the full view to edit it ----------
  // The same analog shapes as core/src/eq.rs, which the filters are matched to. A cut's dB is its slope's.
  const EQ = {
    mag2: (c, w) => { const re = c[2] - c[0] * w * w, im = c[1] * w; return re * re + im * im; },
    proto(b) {
      const q = clamp(b.q || 0.71, 0.05, 40), a = Math.pow(10, (b.db || 0) / 40), sa = Math.sqrt(a);
      if (b.shape === "bell") return [[[1, a / q, 1], [1, 1 / (a * q), 1]]];
      if (b.shape === "lowshelf") return [[[a, (a * sa) / q, a * a], [a, sa / q, 1]]];
      if (b.shape === "highshelf") return [[[a * a, (a * sa) / q, a], [1, sa / q, a]]];
      const n = Math.max(1, Math.floor(clamp(b.slope || 24, 6, 48) / 6)), hp = b.shape === "lowcut", out = [];
      for (let k = 0; k < Math.floor(n / 2); k++) {
        const qk = 1 / (2 * Math.sin(((2 * k + 1) * Math.PI) / (2 * n)));
        out.push([hp ? [1, 0, 0] : [0, 0, 1], [1, 1 / qk, 1]]);
      }
      if (n % 2) out.push([hp ? [0, 1, 0] : [0, 0, 1], [0, 1, 1]]);
      return out;
    },
    db(b, f) {
      if (!b.on) return 0;
      const w = f / b.hz;
      return EQ.proto(b).reduce((s, [n, d]) => s + 10 * Math.log10(Math.max(1e-30, EQ.mag2(n, w) / EQ.mag2(d, w))), 0);
    },
    total: (bands, f) => bands.reduce((s, b) => s + EQ.db(b, f), 0),
    // A band at strength e: gain scaled, a cut moved in from the edge of the spectrum.
    scaled(b, e) {
      e = Math.max(0, e);
      if (b.shape === "lowcut") return { ...b, hz: Math.exp(Math.log(10) + Math.min(1, e) * (Math.log(Math.max(10, b.hz)) - Math.log(10))) };
      if (b.shape === "highcut") return { ...b, hz: Math.exp(Math.log(30000) + Math.min(1, e) * (Math.log(Math.min(30000, b.hz)) - Math.log(30000))) };
      return { ...b, db: (b.db || 0) * e };
    },
    // How far a part has faded in at t seconds.
    envAt(x, t) {
      const len = Math.max(0, x.end - x.start);
      let r = Math.max(0, x.rise), f = Math.max(0, x.fall);
      if (r + f > len && r + f > 0) { r *= len / (r + f); f *= len / (r + f); }
      if (t <= x.start || t >= x.end) return 0;
      const s = (v) => 0.5 - 0.5 * Math.cos(Math.PI * clamp(v, 0, 1));
      return Math.min(r > 0 ? s((t - x.start) / r) : 1, f > 0 ? s((x.end - t) / f) : 1);
    },
    nodeDb: (b) => (b.shape === "bell" ? b.db : b.shape.endsWith("shelf") ? b.db / 2 : 0),
  };
  const FREQS = Array.from({ length: 241 }, (_, k) => 20 * Math.pow(2, k / 24));
  const lf = (f) => Math.log10(f / 20) / 3;

  // The small curve in the EQ and Parts modules. It opens the full view.
  function miniCurve(g, w, h, applied, nodes) {
    const ink = css("--ink"), line = css("--line"), acc = css("--acc"), panel = css("--panel");
    const x = (f) => 3 + (w - 6) * lf(f), y = (d) => h / 2 - (d / 12) * (h / 2 - 4);
    g.strokeStyle = line; g.lineWidth = 1; g.setLineDash([2, 2]);
    g.beginPath(); g.moveTo(0, h / 2 + 0.5); g.lineTo(w, h / 2 + 0.5); g.stroke(); g.setLineDash([]);
    g.strokeStyle = acc; g.lineWidth = 1.8; g.beginPath();
    FREQS.forEach((f, i) => { const yy = clamp(y(EQ.total(applied, f)), 1, h - 1); i ? g.lineTo(x(f), yy) : g.moveTo(x(f), yy); });
    g.stroke();
    nodes.forEach((b) => {
      g.globalAlpha = b.on ? 1 : 0.35;
      g.fillStyle = panel; g.strokeStyle = ink; g.lineWidth = 1.2;
      g.beginPath(); g.arc(x(b.hz), clamp(y(EQ.nodeDb(b)), 3, h - 3), 3, 0, 7); g.fill(); g.stroke();
    });
    g.globalAlpha = 1;
  }

  // The full view covers the timeline and the tray, and leaves the transport free, so you can listen while you
  // edit. It edits the EQ of the settings being edited ("set"), or the selected part's ("part").
  let fullMode = null, eqSel = -1, eqDrag = null, eqPending = null, eqGhost = null, spec = null, specRef = null;
  const full = document.createElement("div");
  full.className = "full";
  full.innerHTML =
    `<div class="fhead"><span class="ttl"><span class="led"></span><span id="fTtl"></span></span>` +
    `<span class="pnav" id="fNav"><button class="nb" data-d="-1" aria-label="Previous part">‹</button><span class="pn" id="fPn"></span><button class="nb" data-d="1" aria-label="Next part">›</button></span>` +
    `<span class="finfo" id="fInfo"></span><span class="ovl" id="fOvl"></span><span class="fsp"></span>` +
    `<button class="key" id="fClose" title="Back to the mix (Esc)">DONE</button></div>` +
    `<div class="fbody" id="fBody"><svg id="eqsvg"></svg></div><div class="bp" id="bp"></div>`;
  $("work").appendChild(full);
  const eqsvg = $("eqsvg"), bp = $("bp"), fBody = $("fBody");
  $("fClose").onclick = () => closeFull();
  full.querySelectorAll("#fNav .nb").forEach((b) => (b.onclick = () => stepPart(+b.dataset.d)));

  function openFull(mode) {
    if (!info) return;
    fullMode = mode; eqSel = -1; eqGhost = null;
    app.classList.add("fullon");
    loadSpectra();
    renderFull();
  }
  function closeFull() { fullMode = null; app.classList.remove("fullon"); }
  // The set or night the bands play in, for the reference spectrum.
  function around(t) { const s = setAt(t); return s ? [s.start, s.end] : [0, info.seconds]; }
  async function loadSpectra() {
    if (!fullMode) return;
    const x = curPart(), s = selSet();
    const [a, b] = fullMode === "part" && x ? [x.start, x.end] : s ? [s.start, s.end] : [0, info.seconds];
    const ref = fullMode === "part" && x ? around((x.start + x.end) / 2) : null;
    try {
      spec = await invoke("spectrum", { start: a, end: b });
      specRef = ref ? await invoke("spectrum", { start: ref[0], end: ref[1] }) : null;
    } catch (e) { spec = specRef = null; }
    renderFull();
  }
  const bandsNow = () => (fullMode === "part" ? (curPart() ? curPart().eq || [] : []) : P ? P.eq || [] : []);
  // Every change makes a new list, so a set gets its own settings the first time its EQ changes.
  function writeBands(list) {
    if (fullMode === "part") partSet({ eq: list });
    else set("eq", list);
    renderFull();
  }
  const edit = (fn) => { const list = bandsNow().map((b) => ({ ...b })); fn(list); writeBands(list); };

  // Geometry of the editor, from its size on screen.
  let G = null;
  function geom() {
    const r = eqsvg.getBoundingClientRect(), W = Math.max(200, r.width), H = Math.max(120, r.height);
    const X0 = 44, X1 = W - 16, Y0 = 14, Y1 = H - 24, R = 12;
    return {
      W, H, X0, X1, Y0, Y1, YM: (Y0 + Y1) / 2,
      fx: (f) => X0 + (X1 - X0) * lf(f),
      xf: (x) => 20 * Math.pow(1000, clamp((x - X0) / (X1 - X0), 0, 1)),
      dy: (d) => (Y0 + Y1) / 2 - (d * (Y1 - Y0)) / (2 * R),
      yd: (y) => (((Y0 + Y1) / 2 - y) * 2 * R) / (Y1 - Y0),
      R,
    };
  }
  const LOW = 40, HIGH = 15000;
  const shapeAt = (f) => (f < LOW ? "lowshelf" : f > HIGH ? "highshelf" : "bell");
  const clampDb = (v) => clamp(v, -12, 12);

  function renderFull() {
    if (!fullMode) return;
    const x = curPart();
    if (fullMode === "part" && !x) { closeFull(); return; }
    $("fTtl").textContent = fullMode === "part" ? "Part" : selSet() ? "EQ · Set " + setNo(selSet()) : "EQ";
    $("fNav").style.display = fullMode === "part" ? "" : "none";
    if (fullMode === "part") {
      const ps = partsByTime(), o = overlaps(x);
      $("fPn").textContent = ps.indexOf(x) + 1 + "/" + ps.length;
      $("fInfo").textContent = clock(x.start) + " – " + clock(x.end) + " · " + sign(x.db) + " dB";
      $("fOvl").innerHTML = o.length ? `<span>OVERLAPS ${o.map(partNo).join(", ")}</span>` : "";
    } else {
      $("fInfo").textContent = P.eq_amount !== 1 ? "at " + pct(P.eq_amount) : "";
      $("fOvl").innerHTML = "";
    }
    G = geom();
    const { W, H, X0, X1, Y0, Y1, YM, fx, dy } = G, list = bandsNow();
    eqsvg.setAttribute("viewBox", `0 0 ${W} ${H}`);
    let s = "";
    for (const f of [20, 30, 40, 50, 60, 70, 80, 90, 100, 200, 300, 400, 500, 600, 700, 800, 900, 1000, 2000, 3000, 4000, 5000, 6000, 7000, 8000, 9000, 10000, 20000]) {
      const major = [20, 50, 100, 200, 500, 1000, 2000, 5000, 10000, 20000].includes(f);
      s += `<line class="${major ? "gM" : "gm"}" x1="${fx(f)}" y1="${Y0}" x2="${fx(f)}" y2="${Y1}"/>`;
      if (major) s += `<text class="gl" x="${fx(f)}" y="${Y1 + 15}" text-anchor="middle">${f >= 1000 ? f / 1000 + "k" : f}</text>`;
    }
    for (const d of [-12, -6, 0, 6, 12]) {
      s += `<line class="${d ? "gm" : "g0"}" x1="${X0}" y1="${dy(d)}" x2="${X1}" y2="${dy(d)}"/>`;
      s += `<text class="gl" x="${X0 - 8}" y="${dy(d) + 3}" text-anchor="end">${d > 0 ? "+" + d : d}</text>`;
    }
    // The spectrum: what is in the part or set. For a part, the set around it is the dashed line.
    if (spec) {
      const sm = (a) => a.map((_, i) => { let p = 0, n = 0; for (let k = Math.max(0, i - 2); k <= Math.min(a.length - 1, i + 2); k++) { p += Math.pow(10, a[k] / 10); n++; } return 10 * Math.log10(p / n); });
      const a = sm(spec), r = specRef ? sm(specRef) : null, top = Math.max(...a, ...(r || [-200]));
      const sy = (v) => Y0 + (Y1 - Y0) * 0.12 + clamp((top - v) / 66, 0, 1) * (Y1 - Y0) * 0.88;
      s += `<path class="spec" d="M${fx(20)} ${Y1}` + a.map((v, i) => `L${fx(FREQS[i]).toFixed(1)} ${sy(v).toFixed(1)}`).join("") + `L${fx(20000)} ${Y1}Z"/>`;
      if (r) s += `<path class="sref" d="` + r.map((v, i) => `${i ? "L" : "M"}${fx(FREQS[i]).toFixed(1)} ${sy(v).toFixed(1)}`).join("") + `"/>`;
    }
    const path = (fn) => FREQS.map((f, i) => `${i ? "L" : "M"}${fx(f).toFixed(1)} ${clamp(dy(fn(f)), Y0 - 4, Y1 + 4).toFixed(1)}`).join("");
    const selB = list[eqSel];
    if (selB) s += `<path class="bfill" d="${path((f) => EQ.db(selB, f))}L${fx(20000)} ${YM}L${fx(20)} ${YM}Z"/>`;
    if (eqGhost) s += `<path class="ghost" d="${path((f) => EQ.total([...list, eqGhost], f))}"/>`;
    if (fullMode === "set" && P.eq_amount !== 1 && P.eq_on) s += `<path class="applied" d="${path((f) => EQ.total(list.map((b) => EQ.scaled(b, P.eq_amount)), f))}"/>`;
    s += `<path class="curve" d="${path((f) => EQ.total(list, f))}"/>`;
    list.forEach((b, i) => {
      const on = i === eqSel, cx = fx(b.hz), cy = dy(EQ.nodeDb(b));
      s += `<g class="node${on ? " on" : ""}${b.on ? "" : " byp"}"><circle cx="${cx}" cy="${cy}" r="${on ? 9 : 8}"/><text x="${cx}" y="${cy + 3.5}" text-anchor="middle">${i + 1}</text></g>`;
    });
    if (eqGhost) s += `<circle class="gnode" cx="${fx(eqGhost.hz)}" cy="${dy(EQ.nodeDb(eqGhost))}" r="7"/>`;
    eqsvg.innerHTML = s;
    bandPanel();
  }

  // The bands, fixed below the graph: a number for each, the selected one black, and the selected band's shape and
  // values. It stays while a node is dragged, so the values can be read as they change.
  function bandPanel() {
    const list = bandsNow(), b = list[eqSel];
    const nums = list.map((x, i) => `<button class="num${i === eqSel ? " on" : ""}${x.on ? "" : " byp"}" data-i="${i}" aria-label="Band ${i + 1}">${i + 1}</button>`).join("") +
      `<button class="num add" data-act="add" title="Add a band" aria-label="Add a band">+</button>`;
    let vals = "";
    if (b) {
      const kind = b.shape.endsWith("cut") ? "cut" : b.shape.endsWith("shelf") ? "shelf" : "bell";
      const fq = (f) => (f >= 1000 ? num(f / 1000, f >= 10000 ? 1 : 2) + " kHz" : Math.round(f) + " Hz");
      vals =
        `<div class="mini">${["cut", "shelf", "bell"].map((k) => `<button data-k="${k}" class="${k === kind ? "on" : ""}">${k.toUpperCase()}</button>`).join("")}</div>` +
        `<span class="v drag" data-act="hz" title="Drag up or down"><small>FREQ</small>${fq(b.hz)}</span>` +
        (kind === "cut" ? `<span class="v"><small>GAIN</small>—</span>`
          : `<span class="v drag" data-act="db" title="Drag up or down, double-click for 0"><small>GAIN</small>${sign(b.db)} dB</span>`) +
        `<span class="v drag" data-act="q" title="Drag up or down, or scroll">` +
        `<small>${kind === "cut" ? "SLOPE" : "Q"}</small>${kind === "cut" ? b.slope + " dB/oct" : num(b.q, 2)}</span>` +
        `<span class="fsp"></span>` +
        `<button class="pill${b.on ? " on" : ""}" data-act="byp" title="Alt-click the node">${b.on ? "ON" : "OFF"}</button>` +
        `<button class="x" data-act="del" title="Delete (⌫)" aria-label="Delete the band">×</button>`;
    }
    bp.innerHTML = `<div class="nums">${nums}</div>${vals}`;
    bp.querySelectorAll("[data-i]").forEach((el) => (el.onclick = () => { eqSel = +el.dataset.i; renderFull(); }));
    bp.querySelector('[data-act="add"]').onclick = () => {
      const l = bandsNow().map((x) => ({ ...x }));
      l.push({ shape: "bell", hz: 1000, db: 0, q: 1, slope: 24, on: true });
      eqSel = l.length - 1;
      writeBands(l);
    };
    if (!b) return;
    const low = b.hz < 1000;
    bp.querySelectorAll("[data-k]").forEach((el) => (el.onclick = () => edit((l) => {
      const c = l[eqSel], k = el.dataset.k;
      c.shape = k === "bell" ? "bell" : (low ? "low" : "high") + k;
      if (k === "shelf" && !c.db) c.db = low ? -3 : 2;
      if (k === "bell" && !c.q) c.q = 1;
    })));
    bp.querySelector('[data-act="byp"]').onclick = () => edit((l) => { l[eqSel].on = !l[eqSel].on; });
    bp.querySelector('[data-act="del"]').onclick = delBand;
  }
  function delBand() {
    if (!bandsNow()[eqSel]) return;
    const i = eqSel;
    eqSel = -1;
    edit((l) => l.splice(i, 1));
  }

  const toLocal = (e) => { const r = eqsvg.getBoundingClientRect(); return { x: e.clientX - r.left, y: e.clientY - r.top }; };
  const hitBand = (p) => { const { fx, dy } = G; return bandsNow().findIndex((b) => Math.hypot(fx(b.hz) - p.x, dy(EQ.nodeDb(b)) - p.y) < 12); };
  function newBand(p, shape) {
    const f = G.xf(p.x), sh = shape || shapeAt(f), d = clampDb(G.yd(p.y));
    return { shape: sh, hz: f, db: sh === "bell" ? d : sh.endsWith("shelf") ? clampDb(d * 2) : 0, q: sh === "bell" ? 1 : 0.71, slope: 24, on: true };
  }
  eqsvg.addEventListener("pointerdown", (e) => {
    if (!G) return;
    const p = toLocal(e), i = hitBand(p);
    if (i >= 0) {
      if (e.altKey) { eqSel = i; edit((l) => { l[i].on = !l[i].on; }); return; }
      const b = bandsNow()[i];
      eqSel = i; eqGhost = null;
      eqDrag = { px: p.x, py: p.y, x0: G.fx(b.hz), y0: G.dy(EQ.nodeDb(b)) };
    } else eqPending = p;
    eqsvg.setPointerCapture(e.pointerId);
    renderFull();
  });
  eqsvg.addEventListener("pointermove", (e) => {
    if (!G) return;
    const p = toLocal(e);
    // Dragging on an empty spot makes a band there and goes on dragging it.
    if (eqPending && Math.hypot(p.x - eqPending.x, p.y - eqPending.y) > 3) {
      const nb = newBand(eqPending);
      eqDrag = { px: eqPending.x, py: eqPending.y, x0: G.fx(nb.hz), y0: G.dy(EQ.nodeDb(nb)) };
      eqPending = null; eqGhost = null;
      const list = bandsNow().map((b) => ({ ...b }));
      list.push(nb); eqSel = list.length - 1;
      writeBands(list);
    }
    if (eqDrag) {
      const k = e.shiftKey ? 0.2 : 1, nx = eqDrag.x0 + (p.x - eqDrag.px) * k, ny = eqDrag.y0 + (p.y - eqDrag.py) * k;
      edit((l) => {
        const b = l[eqSel];
        b.hz = clamp(G.xf(nx), 20, 20000);
        if (b.shape === "bell") b.db = clampDb(G.yd(ny));
        else if (b.shape.endsWith("shelf")) b.db = clampDb(G.yd(ny) * 2);
      });
      return;
    }
    if (eqPending) return;
    // Hovering an empty spot shows what a click and drag there would make.
    eqGhost = hitBand(p) >= 0 || p.x < G.X0 || p.x > G.X1 ? null : newBand(p);
    renderFull();
  });
  eqsvg.addEventListener("pointerup", () => {
    if (eqPending) { eqSel = -1; eqPending = null; }
    eqDrag = null;
    renderFull();
  });
  eqsvg.addEventListener("pointerleave", () => { if (!eqDrag) { eqGhost = null; renderFull(); } });
  eqsvg.addEventListener("dblclick", (e) => {
    if (!G) return;
    const p = toLocal(e), i = hitBand(p);
    if (i >= 0) {
      // On a shelf or cut: swap one for the other. On a bell: back to 0 dB.
      const swap = { lowshelf: "lowcut", lowcut: "lowshelf", highshelf: "highcut", highcut: "highshelf" };
      eqSel = i;
      edit((l) => {
        const b = l[i];
        if (swap[b.shape]) { b.shape = swap[b.shape]; if (b.shape.endsWith("shelf") && !b.db) b.db = b.shape === "lowshelf" ? -3 : 2; }
        else b.db = 0;
      });
    } else {
      // Below 40 Hz and above 15 kHz a double-click makes a cut, elsewhere a bell at 0 dB.
      const f = G.xf(p.x), nb = newBand(p, f < LOW ? "lowcut" : f > HIGH ? "highcut" : "bell");
      if (nb.shape === "bell") nb.db = 0;
      const list = bandsNow().map((b) => ({ ...b }));
      list.push(nb); eqSel = list.length - 1; eqGhost = null;
      writeBands(list);
    }
  });
  // The width of the selected band: Q for bells and shelves, the slope for cuts. The wheel over the editor or the
  // panel steps it, and the value in the panel drags up and down like a knob.
  const SLOPES = [6, 12, 18, 24, 36, 48];
  function bandWheel(e) {
    const b = bandsNow()[eqSel];
    if (!b) return;
    e.preventDefault();
    const up = e.deltaY < 0;
    edit((l) => {
      const c = l[eqSel];
      if (c.shape.endsWith("cut")) {
        const i = Math.max(0, SLOPES.indexOf(c.slope));
        c.slope = SLOPES[clamp(i + (up ? 1 : -1), 0, SLOPES.length - 1)];
      } else {
        const k = e.shiftKey ? 1.02 : 1.1;
        c.q = clamp((c.q || 1) * (up ? k : 1 / k), 0.1, 18);
      }
    });
  }
  eqsvg.addEventListener("wheel", bandWheel, { passive: false });
  bp.addEventListener("wheel", (e) => { if (e.target.closest('[data-act="q"]')) bandWheel(e); }, { passive: false });
  // The panel is drawn again on every change, so the drag follows the panel, not the value under the pointer.
  // Each value drags like a knob: 100 px is two octaves of frequency, 10 dB of gain or a doubling of Q. Shift is finer.
  let vDrag = null;
  bp.addEventListener("pointerdown", (e) => {
    const b = bandsNow()[eqSel], el = e.target.closest(".drag");
    if (!b || !el) return;
    vDrag = { act: el.dataset.act, y0: e.clientY, b0: { ...b }, i0: Math.max(0, SLOPES.indexOf(b.slope)) };
    bp.setPointerCapture(e.pointerId);
  });
  bp.addEventListener("pointermove", (e) => {
    if (!vDrag) return;
    const dy = (vDrag.y0 - e.clientY) / (e.shiftKey ? 4 : 1), b0 = vDrag.b0;
    edit((l) => {
      const c = l[eqSel];
      if (vDrag.act === "hz") c.hz = clamp(b0.hz * Math.pow(2, dy / 50), 20, 20000);
      else if (vDrag.act === "db") c.db = Math.round(clampDb(b0.db + dy / 10) * 10) / 10;
      else if (c.shape.endsWith("cut")) c.slope = SLOPES[clamp(vDrag.i0 + Math.round(dy / 16), 0, SLOPES.length - 1)];
      else c.q = clamp((b0.q || 1) * Math.pow(2, dy / 100), 0.1, 18);
    });
  });
  const vEnd = () => { vDrag = null; };
  bp.addEventListener("pointerup", vEnd);
  bp.addEventListener("pointercancel", vEnd);
  bp.addEventListener("dblclick", (e) => {
    const el = e.target.closest(".drag");
    if (!el || !bandsNow()[eqSel]) return;
    edit((l) => {
      const c = l[eqSel];
      if (el.dataset.act === "db") c.db = 0;
      else if (el.dataset.act === "q") { if (c.shape.endsWith("cut")) c.slope = 24; else c.q = c.shape === "bell" ? 1 : 0.71; }
    });
  });
  window.addEventListener("resize", () => renderFull());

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
    if (e.key === "Escape") { popOpen(false); platOpen(false); closeFull(); }
    if (!info || e.metaKey || e.ctrlKey) return;
    if (e.key === "Backspace" || e.key === "Delete") {
      if (e.target.closest && e.target.closest("input")) return;
      e.preventDefault();
      if (fullMode) delBand(); else removePart();
      return;
    }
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
  $("zOut").onclick = () => zoomBy(2);
  $("zAll").onclick = () => info && setView(0, info.seconds);
  $("zIn").onclick = () => zoomBy(0.5);

  // ---------- open, export, messages ----------
  let toastTimer = null;
  function toast(msg, sticky) {
    const t = $("toast");
    t.textContent = msg; t.classList.add("show");
    clearTimeout(toastTimer);
    if (!sticky) toastTimer = setTimeout(() => t.classList.remove("show"), 5000);
  }
  function openPaths(paths) {
    closeFull();
    info = null; V = null; P = null; N = null; NV = null; sel = null; selPart = null; shownError = null;
    resetHistory();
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
    info = e.payload; N = info.night; NV = info.nview; V = NV.view; env = info.env || []; sel = null; selPart = null; P = ctxParams();
    N.parts = N.parts || [];
    listenB = true; staticLayer = null; tv = { t0: 0, t1: info.seconds };
    st = { pos_s: 0, playing: false, peak_l: 0, peak_r: 0, limiter_db: 0 };
    app.classList.remove("busy", "empty");
    $("abA").classList.remove("on"); $("abB").classList.add("on");
    resetHistory();
    renderMods(); renderStats(); renderSets(); renderCard();
    trayHeight();
    const r = info.resumed;
    if (r) resume(r.view || {});
    toast(r ? `Updated to Mixmaster ${r.version}` : info.restored ? "Settings from your last session are restored" : "The analysis is a starting point. Adjust until it sounds right.");
  });
  // An update restarts the app. It asks first how the session is being looked at, and the page is put back that way.
  listen("keep", () => {
    if (info) invoke("keep_view", { view: { pos: st.pos_s, t0: tv.t0, t1: tv.t1, sel, part: selPart, b: listenB } }).catch(() => {});
  });
  function resume(v) {
    if (Number.isFinite(v.t0) && Number.isFinite(v.t1)) setView(v.t0, v.t1);
    if (Number.isFinite(v.pos)) seekTo(v.pos);
    if (v.b === false) setListen(false);
    if (N.parts.some((x) => x.id === v.part)) selectPart(v.part);
    if (N.sets.some((x) => x.id === v.sel)) { undoing = true; select(v.sel); undoing = false; }
  }
  listen("failed", (e) => fail(String(e.payload)));
  // Undo and Redo in the Edit menu, and their shortcuts.
  listen("undo", () => info && undo());
  listen("redo", () => info && redo());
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
  listen("open", (e) => { if (e.payload.length) openPaths(e.payload); });
  invoke("initial_files").then((p) => { if (p && p.length) openPaths(p); }).catch(() => {});
  tick();
})();
