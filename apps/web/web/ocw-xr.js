// WebXR for the browser app (spec §14 Phase 14, 14I W1): the immersive VR
// session in the headset's browser (the Meta Quest Browser on the Quest 1),
// only in the WebXR build (`?xr=1`: the module ocw_web_webxr.js, ocw-web's
// features `webgl2,webxr`).
//
//   ocwXr.install()        before the module starts: the app's WebGL 2
//                          context is made XR-compatible, and the page's
//                          requestAnimationFrame is wrapped (see below)
//   ocwXr.offer(ocw)       after it started: asks the browser
//                          (isSessionSupported('immersive-vr')) and shows the
//                          Enter VR button, or a note why there is none
//   ocwXr.enter() / exit() the session (enter must run in a user gesture:
//                          the button's click)
//   ocwXr.state()          {state, space, frames, copy, error, …} (tests)
//   ocwXr.readback(w)      the test copy's pixels (copy=fbo, below)
//   ocwXr.pair(code)       the sensor bridge (14I Q7 (b), 10D.2): the code the
//                          desktop app shows, typed into the page's panel
//                          ("Pair trainer" beside Enter VR opens it)
//                          before Enter VR (or ?bridge=CODE in the link)
//   ocwXr.report(reason)   the beacon (14I W3 / W4): the session's numbers to
//                          the desktop over the bridge (every 10 s in VR and
//                          at the end; the desktop keeps them in
//                          <data dir>/ocw/reports/xr.jsonl)
//   ocwXr.shot()           a left-eye picture of the headset's view over the
//                          bridge at the next frame (14I W3, `vr.shot`'s
//                          counterpart: a small JPEG ≤ 16 KB, also every
//                          60 s of a session; the desktop keeps them in
//                          <data dir>/ocw/reports/xr-shots/); lastShot()
//                          the last one (tests)
//
// The controllers (14I W2): each frame's WebXR gamepads (oculus-touch-v2:
// the buttons and the thumbstick's axes 2 / 3), grips and aim poses (the
// laser pointer, 14I stage 2) go to the app
// before the frame (window.ocw.xrPads); the app maps them like the desktop
// VR mode's Touch controllers. The layer's render scale and foveation come
// from the app's quality level for this headset (window.ocw.xrLayer: the
// `quest1` level on a Quest 1, 14I W3; the `headset` level on the other
// standalone headsets, with 72 Hz asked for); ?xrscale= / ?xrfoveation= /
// ?xrrate= win. Enter VR waits for the app's warm-up ("Preparing the
// headset view …", gate(); ?xrwarm=0 skips it).
//
// The reference space (14I Q8 (a)): local-floor, so the real floor is the
// road; `local` when the browser has no floor (the app puts the head at the
// start at the rider's seated eye point). The headset's own recentring (the
// space's reset event) recentres, both grips held do (the app), and a squeeze
// where the app has no controllers to read.
//
// How the app is stepped: Bevy's loop (winit) draws in the window's
// requestAnimationFrame, but a session's frames – the only ones whose
// pictures reach the headset, and on a standalone headset the only frames
// the page gets at all while immersive – come from the session's own
// requestAnimationFrame with the eyes' poses. So while a session runs, the
// window's requestAnimationFrame callbacks (winit's redraw: Bevy's update
// and rendering) are kept and run inside each XR frame, after the frame's
// poses were handed to the app (window.ocw.xrFrame). Bevy then draws both
// eyes side by side into the canvas (WebGL 2 through wgpu), and this file
// copies the canvas into the layer's framebuffer (an opaque framebuffer
// that wgpu cannot draw into) on the same context – the canvas's parts are
// the layer's viewports, so one scaled copy puts each eye in place. When the
// layer's framebuffer is null (the emulator: the canvas is the layer) there
// is nothing to copy; `?xrcopy=fbo` copies into a framebuffer of our own
// instead, to test the copy (readback()), and `?xrcopy=msaa` into one like
// a headset's: multisampled, RGB, larger than the canvas.
//
// The copy DRAWS into the layer (the black headset of 2026-12-09, 14I):
// the canvas is first copied at its own size into a texture of ours (a blit
// between two single-sampled RGBA framebuffers of one size – always
// allowed), then a full-screen triangle samples it into the layer's
// framebuffer. Until then the canvas was blitted straight into the layer,
// and blitFramebuffer is refused (INVALID_OPERATION, nothing drawn: a black
// headset with the ride's sound) when the destination is multisampled or
// of another format – which a headset's opaque framebuffer may be (the
// browser may use multisampled-render-to-texture and an RGB buffer for
// alpha: false); drawing into it is what every WebXR engine does.
// `?xrdraw=blit` brings the old straight blit back (tests, comparisons).
//
// Two ways into the headset (14I, the Quest 3 of 2026-12-09): a WebXR
// Layers *projection layer* where the browser has one (XRWebGLBinding: the
// browser hands out a colour texture per eye each frame and we attach it to
// a framebuffer of our own), else the classic XRWebGLLayer with the
// browser's opaque framebuffer. The Quest 3's opaque framebuffer had no
// colour attachment inside the XR frames (checkFramebufferStatus 0x8CD7,
// the draw into it refused with 0x506: a black headset). Whichever way is
// in use, when nothing arrives in its target the other one is tried
// (`?xrlayer=webgl` / `projection` chooses the first).
//
// The start never waits for an answer the headset may leave open (14I *A
// start that hung*, the Quest 3 of 2026-12-26: updateTargetFrameRate() was
// waited for before the first frame was asked for, never settled, and no
// frame was ever asked for). Once the session is granted, in this order and
// without a pause: the listeners (end, visibilitychange), the way into the
// headset, the page's frames taken over, the first XR frame asked for. Only
// then the reference space (limited: SPACE_MS; frames until it is there
// carry no pose) and, after the first frame came, the frame rate (nobody
// waits for it). Each step is a line "ocw-xr: start: …" in the page log,
// and a failed start names the last one. Every new await in enter() goes
// through settle(), never bare.
//
// A silent black view is never left (14I, 2026-12-09): the session checks
// itself – no XR frame within NO_FRAME_MS in which the session was visible
// (a system dialog in front hides it: that time does not count, but a
// session hidden for HIDDEN_MS before its first frame ends too), nothing
// arriving in the
// headset's target (its status or the draw failing) on any way for
// BLACK_MS, or the target all black through the first BLACK_MS – and then
// ends with the reason: in the console (the page log, ?log=1, "Show log"),
// in the beacon to the desktop, and on the page as a note once the headset
// is off (state().health has the numbers). What is checked is the
// headset's target itself, never only our copy of the app's picture, and a
// status line goes to the console every STATUS_MS.
//
// The Immersive Web Emulation Runtime (iwer, the test's emulator) calls
// window.requestAnimationFrame for its own device frames; the test gives it
// the display's clock (window.ocwDisplayRaf), as a headset's compositor runs
// on its own clock and never on the page's.
(function (root) {
  "use strict";
  const doc = root.document;
  const realRaf = root.requestAnimationFrame.bind(root);
  const realCaf = root.cancelAnimationFrame.bind(root);
  // Frame data layout (apps/web/src/xr.rs: FRAME_LAYOUT, HEADER_LEN, VIEW_LEN).
  const LAYOUT = 1, HEADER = 13, VIEW = 28;
  // Controller data (apps/web/src/xr.rs: PADS_LAYOUT_AIM, PAD_LEN_AIM,
  // MAX_PADS): with each hand's aim pose (targetRaySpace) for the laser
  // pointer (14I stage 2).
  const PADS_LAYOUT = 2, PAD = 28, MAX_PADS = 4;
  const query = new URLSearchParams(root.location.search);
  const st = {
    installed: false, app: null, state: "unknown", why: "",
    session: null, gl: null, layer: null, space: null, spaceType: "",
    // Window rAF callbacks waiting for a real frame (id → callback) and,
    // during a session, for the next XR frame.
    pending: new Map(), queued: new Map(), nextId: 1,
    t0: 0, lastWork: 0, frames: 0, copy: "", copies: 0, insidePresents: 0, outsidePresents: 0, error: "",
    testFbo: null, workMs: [],
    beacon: {sent: 0, last: "", error: "", timer: null}, pairTimer: null, pairClose: 0, pairedCode: null, placeTimer: null,
    level: null, pads: 0,
    shots: {sent: 0, error: "", bytes: 0, next: 0, now: false, last: null},
    // The copy's GL objects (the canvas's texture, the triangle's program)
    // and the session's self-check (see the top).
    draw: null, failed: "",
    // The way into the headset in use (see the top): {kind, layer,
    // binding, fbos}; the ways tried; the size the app draws.
    out: null, tried: [], size: null, statusTimer: null,
    health: newHealth(),
    // "Preparing the headset view …" (see gate()): its timer, whether it
    // holds the button, and how long it held it (s).
    gateTimer: null, preparing: false, preparedS: null,
    // The start (see the top): the attempt's number, when the button was
    // pressed, the last step reached and all of them [{step, ms}], whether
    // the rider asked for the end, what became of the frame rate, and
    // whether a frame came at all.
    attempt: 0, pressed: 0, step: "", steps: [], leaving: false, watch: null, rate: null, seen: false,
  };

  function newHealth() {
    return {checks: 0, black: 0, lit: null, appLit: null, glErrors: 0, glErrorRun: 0, lastGlError: "", picture: "",
      delivered: 0, notDelivered: 0, failRun: 0, failSince: 0, switches: 0, layerChanges: 0,
      fbAtStart: {}, fbAtCopy: {}, errAtStart: "", errInApp: "", appMs: 0, statusFrames: 0, statusAt: 0};
  }
  // The self-check: the first XR frame must come within NO_FRAME_MS of
  // visible session time – and a session that stays hidden is waited for
  // HIDDEN_MS, not for ever (a dialog takes a moment; a headset whose start
  // is stuck also says "hidden"). The headset's target is probed in the first
  // FIRST_PROBES frames, then every PROBE_FRAMES, and in every frame while
  // it fails. COPY_FAILS probes in a row that did not arrive switch to the
  // other way into the headset; with none left the session ends after
  // BLACK_MS of it. If every sample of the first BLACK_MS (at least
  // BLACK_SAMPLES) is black the session ends too. A pixel counts as lit
  // above LIT_LEVEL (of 255). A status line every STATUS_MS.
  const NO_FRAME_MS = 6000, HIDDEN_MS = 60000, COPY_FAILS = 3, FIRST_PROBES = 10, PROBE_FRAMES = 20, BLACK_MS = 8000,
    BLACK_SAMPLES = 5, LIT_LEVEL = 8, STATUS_MS = 5000;
  // The limits of the start's questions to the browser (ms): the session
  // itself (the browser may ask the rider first: a reminder in the log
  // after SESSION_SLOW_MS), makeXRCompatible, each reference space and the
  // frame rate (visible session time), and the session's end.
  const SESSION_MS = 60000, SESSION_SLOW_MS = 10000, COMPATIBLE_MS = 5000, SPACE_MS = 5000, RATE_MS = 10000,
    END_MS = 5000;
  // How often a limit looks at the clock; one look counts at most
  // TICK_MAX_MS, so a page that stood still (a long compile, the headset
  // laid down) does not use the limit up in one go.
  const TICK_MS = 250, TICK_MAX_MS = 1000;
  // How often the beacon reports during a session (ms).
  const BEACON_MS = 10000;
  // How long the bridge's panel says "paired" before it closes, and how
  // often the buttons' place is looked at (ms).
  const PAIRED_MS = 2000, PLACE_MS = 250;
  const PAIR_HELP = "Desktop: Settings → Devices → Trainer → Share with a browser shows the code.";
  // The left-eye pictures over the bridge: the first after FIRST_SHOT_MS,
  // then every SHOT_MS; at most SHOT_B64 characters of base64 (the
  // bridge's report is at most 16 KB with its JSON).
  const FIRST_SHOT_MS = 15000, SHOT_MS = 60000, SHOT_B64 = 15000;

  // The page's requestAnimationFrame, wrapped from the start so that the
  // callback winit is waiting for can be taken over when a session starts.
  function wrapRaf() {
    root.requestAnimationFrame = (cb) => {
      const id = st.nextId++;
      if (st.session) {
        st.queued.set(id, cb);
        return id;
      }
      const real = realRaf((t) => { st.pending.delete(id); cb(t); });
      st.pending.set(id, {cb, real});
      return id;
    };
    root.cancelAnimationFrame = (id) => {
      const p = st.pending.get(id);
      if (p) { realCaf(p.real); st.pending.delete(id); }
      st.queued.delete(id);
    };
  }

  // Session start: the window's waiting callbacks move to the XR frames.
  function takeOverFrames() {
    for (const [id, p] of st.pending) { realCaf(p.real); st.queued.set(id, p.cb); }
    st.pending.clear();
  }

  // Session end: whatever waits goes back to the window's frames.
  function giveBackFrames() {
    const q = st.queued;
    st.queued = new Map();
    for (const [id, cb] of q) {
      const real = realRaf((t) => { st.pending.delete(id); cb(t); });
      st.pending.set(id, {cb, real});
    }
  }

  function install() {
    if (st.installed) return;
    st.installed = true;
    // The app's context must be XR-compatible for an XRWebGLLayer; asking
    // when it is created avoids makeXRCompatible() (which may lose the
    // context on a machine with two GPUs).
    const proto = root.HTMLCanvasElement && root.HTMLCanvasElement.prototype;
    if (proto && proto.getContext) {
      const get = proto.getContext;
      proto.getContext = function (type, attrs) {
        if (type === "webgl2" || type === "webgl") attrs = Object.assign({}, attrs || {}, {xrCompatible: true});
        return get.call(this, type, attrs);
      };
    }
    wrapRaf();
  }

  function event(name, detail) {
    st.state = name === "enter" ? "entering" : name === "started" ? "running"
      : name === "ended" ? "ended" : name === "failed" ? "offered"
      : name === "supported" ? (detail === "true" ? "offered" : "unsupported") : st.state;
    try { if (st.app && st.app.xrEvent) st.app.xrEvent(name, detail || ""); } catch (e) { console.error("ocw-xr: " + e); }
  }

  function ui() {
    let b = doc.getElementById("ocw-xr-enter");
    if (!b) {
      b = doc.createElement("button");
      b.id = "ocw-xr-enter";
      b.hidden = true;
      b.textContent = "Enter VR";
      b.onclick = () => (st.session ? exit() : enter());
      doc.body.appendChild(b);
    }
    let n = doc.getElementById("ocw-xr-note");
    if (!n) {
      n = doc.createElement("div");
      n.id = "ocw-xr-note";
      n.hidden = true;
      doc.body.appendChild(n);
    }
    return {button: b, note: n, pair: pairPanel(), show: pairButton()};
  }

  // Where the two buttons, the bridge's panel and a note stand: the page
  // knows the HUD (index.html, ocwScreen.placeVr) – never on the junction
  // choice, so ocw-junction.js never has to hide Enter VR.
  function place() {
    const screen = root.ocwScreen;
    if (!screen || !screen.placeVr) return;
    const {button, note: n, pair: panel, show} = ui();
    screen.placeVr(button, show, panel);
    if (n.hidden) return;
    n.style.bottom = "auto";
    n.style.transform = "none";
    // On the narrowest phones the note fits between the chevrons if it wraps.
    if (screen.placeNote(n) || screen.placeNote(n, null, 176)) return;
    for (const k of ["left", "top", "bottom", "transform", "maxWidth"]) n.style[k] = "";
  }

  // The sensor bridge's button beside Enter VR: opens and closes the panel,
  // and says when the desktop's trainer drives the ride.
  function pairButton() {
    let b = doc.getElementById("ocw-xr-pair-show");
    if (b) return b;
    b = doc.createElement("button");
    b.id = "ocw-xr-pair-show";
    b.type = "button";
    b.hidden = true;
    b.textContent = "Pair trainer";
    b.title = "Trainer from the desktop app";
    b.setAttribute("aria-controls", "ocw-xr-pair");
    b.setAttribute("aria-expanded", "false");
    b.onclick = () => openPair(pairPanel().hidden);
    doc.body.appendChild(b);
    return b;
  }

  function setPairOpen(on) {
    pairPanel().hidden = !on;
    st.pairClose = 0;
    pairButton().setAttribute("aria-expanded", String(on));
  }

  function openPair(on) {
    setPairOpen(on);
    place();
    if (on && pairPanel().style.visibility === "hidden") return setPairOpen(false);
    const to = doc.getElementById(on ? "ocw-xr-code" : "ocw-canvas");
    if (to && to.focus) to.focus();
  }

  // The sensor bridge's panel (14I Q7 (b)): pair with the desktop app before
  // entering VR – in the headset the page cannot be reached.
  function pairPanel() {
    let p = doc.getElementById("ocw-xr-pair");
    if (p) return p;
    p = doc.createElement("form");
    p.id = "ocw-xr-pair";
    p.hidden = true;
    p.innerHTML =
      '<header><label for="ocw-xr-code">Trainer from the desktop app</label>' +
      '<button type="button" id="ocw-xr-pair-hide" aria-label="Close">×</button></header>' +
      '<div class="row"><input id="ocw-xr-code" aria-describedby="ocw-xr-pair-state" autocomplete="off" autocapitalize="characters" spellcheck="false"' +
      ' placeholder="code, e.g. 7K2M-Q9XP-4DA" maxlength="20"><button type="submit">Pair</button></div>' +
      '<div id="ocw-xr-pair-state">' + PAIR_HELP + '</div>';
    p.onsubmit = (e) => { e.preventDefault(); pair(doc.getElementById("ocw-xr-code").value); };
    p.onkeydown = (e) => {
      if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); openPair(false); }
    };
    doc.body.appendChild(p);
    const x = doc.getElementById("ocw-xr-pair-hide");
    if (x) x.onclick = () => openPair(false);
    return p;
  }

  function bridgeInfo() {
    try { return JSON.parse((st.app && st.app.devices && st.app.devices()) || "null"); } catch (e) { return null; }
  }

  // The panel's line: the bridge's state and the power that drives the ride.
  function pairState() {
    const j = bridgeInfo();
    const b = j && j.bridge;
    const line = doc.getElementById("ocw-xr-pair-state");
    if (!line || !b) return b;
    const show = pairButton(), supported = b.supported !== false;
    const paired = supported && b.code && b.paired ? b.code : null;
    const watts = paired && j.rider_power_w != null ? `${Math.round(j.rider_power_w)} W` : "";
    const detail = !supported ? "This browser has no WebTransport: the sensor bridge cannot work here (virtual power instead)."
      : b.code ? `Bridge ${b.code}: ${b.state || "…"}` + (watts ? " · " + watts : "") : PAIR_HELP;
    const label = paired ? "Trainer ●" + (watts ? " " + watts : "") : supported && b.code ? "Pairing …" : "Pair trainer";
    if (line.textContent !== detail) line.textContent = detail;
    line.className = !supported ? "error" : paired ? "ok" : "";
    if (show.textContent !== label) {
      show.textContent = label;
      if (!st.session) place();
    }
    show.classList.toggle("ok", !!paired);
    // Close only for a new connection made while the panel was open.
    // A disconnect cancels the timer. Looking at a saved trainer leaves it open.
    if (paired !== st.pairedCode) {
      st.pairedCode = paired;
      st.pairClose = paired && !pairPanel().hidden ? performance.now() + PAIRED_MS : 0;
    }
    if (st.pairClose && performance.now() >= st.pairClose) openPair(false);
    return b;
  }

  function pair(code) {
    code = String(code || "").trim();
    if (!code || !st.app) return false;
    st.app.console("bridge.pair " + code);
    console.log("ocw-xr: pairing with the desktop app");
    pairState();
    return true;
  }

  // The beacon: what the headset measured, to the desktop over the bridge.
  function report(reason) {
    if (!st.app || !st.app.xrReport) return "no app";
    let xr = null;
    try { xr = JSON.parse(st.app.xr() || "null"); } catch (e) { xr = null; }
    const b = bridgeInfo();
    const data = {
      reason, page_s: Math.round(performance.now() / 100) / 10,
      xr, page: state(),
      bridge: b && b.bridge ? {state: b.bridge.state, rtt_ms: b.bridge.rtt_ms, readings: b.bridge.readings,
        dropped: b.bridge.dropped} : null,
      power_w: b ? b.rider_power_w : null, distance_m: b ? b.distance_m : null,
    };
    const why = st.app.xrReport(JSON.stringify(data));
    st.beacon.last = reason;
    if (why) st.beacon.error = why; else st.beacon.sent++;
    return why;
  }

  function note(text, error) {
    const {note: n} = ui();
    n.textContent = text;
    n.className = error ? "error" : "";
    n.hidden = !text;
    place();
  }

  // Why this browser cannot enter VR (null: it can be asked).
  function blocker() {
    if (!root.isSecureContext) return "VR needs a secure page (HTTPS or localhost) – this one is not, so the browser hides WebXR.";
    if (!root.navigator.xr) return "This browser has no WebXR: riding in the flat view. VR works in a headset's browser (Meta Quest Browser) or a browser with a VR headset attached.";
    if (!root.XRWebGLLayer) return "This browser's WebXR has no WebGL layer (XRWebGLLayer): riding in the flat view.";
    return null;
  }

  async function offer(app) {
    st.app = app;
    const {button, note: n} = ui();
    const why = blocker();
    let ok = false;
    if (!why) {
      try { ok = await root.navigator.xr.isSessionSupported("immersive-vr"); } catch (e) { st.why = String(e); }
    }
    st.why = why || (ok ? "" : st.why || "No VR headset found by this browser (immersive-vr not supported): riding in the flat view.");
    event("supported", ok ? "true" : "false");
    button.hidden = !ok;
    if (ok) gate();
    // The bridge's button: with a headset (and in the test's emulator).
    pairButton().hidden = !ok;
    setPairOpen(false);
    if (!st.pairTimer) st.pairTimer = setInterval(pairState, 1000);
    pairState();
    note(ok ? "" : st.why, false);
    if (!st.placeTimer && root.ocwScreen) {
      st.placeTimer = setInterval(() => { if (!st.session && (!button.hidden || !n.hidden)) place(); }, PLACE_MS);
      root.addEventListener("ocw-junction", place);
      root.addEventListener("resize", place);
    }
    if (!ok) setTimeout(() => note("", false), 15000);
    console.log(`ocw-xr: immersive-vr ${ok ? "supported" : "not supported"}${ok ? "" : " – " + st.why}`);
    return ok;
  }

  // Enter VR waits until the app has prepared what the eyes draw (spec 14I
  // *The headset level*): the warm-up eye turned once around with nothing
  // left to compile or to build (`warm_ready` of window.ocw.xr()). On the
  // Quest 3 a pipeline compiles in about a second, and the 2026-12-11 ride
  // compiled some 45 inside the headset: 30 s at 0.2 – 1 fps. Meanwhile
  // the button says "Preparing the headset view …" with what is left.
  // ?xrwarm=0 skips it; after GATE_MAX_MS it offers VR anyway.
  const GATE_MAX_MS = 180000;
  function gate() {
    if (st.gateTimer || st.preparedS !== null) return;
    const {button} = ui();
    if (query.get("xrwarm") === "0") { st.preparedS = 0; return; }
    const t0 = performance.now();
    const tick = () => {
      if (st.session) return;
      let x = {};
      try { x = JSON.parse((st.app && st.app.xr && st.app.xr()) || "{}") || {}; } catch (e) { x = {}; }
      const secs = (performance.now() - t0) / 1000;
      if (x.warm_ready || secs * 1000 > GATE_MAX_MS) {
        clearInterval(st.gateTimer);
        st.gateTimer = null;
        st.preparing = false;
        st.preparedS = Math.round(secs * 10) / 10;
        button.disabled = false;
        button.textContent = "Enter VR";
        if (x.warm_ready) console.log(`ocw-xr: the headset view is prepared after ${st.preparedS} s`);
        else console.warn(`ocw-xr: the headset view is not prepared after ${st.preparedS} s – Enter VR anyway (${x.pipelines_pending || 0} pipelines, ${x.tiles_in_flight || 0} tiles left)`);
        return;
      }
      st.preparing = true;
      button.disabled = true;
      const left = (x.pipelines_pending || 0) + (x.tiles_in_flight || 0);
      button.textContent = "Preparing the headset view …" + (left ? ` (${left})` : "");
    };
    st.gateTimer = setInterval(tick, 500);
    tick();
  }

  // A step of the start, for the page log and the failure's text.
  function step(name, session) {
    const ms = Math.round(performance.now() - st.pressed);
    st.step = name;
    st.steps.push({step: name, ms});
    console.log(`ocw-xr: start: ${name} (+${ms} ms${session ? `, the session is ${visibility(session)}` : ""})`);
  }

  function visibility(session) { return (session && session.visibilityState) || "visible"; }

  // Where the start stands: the last step and the session's visibility.
  function where(session) {
    return `last step: ${st.step || "none"}; the session is ${visibility(session)}`;
  }

  // Calls look(visible ms, hidden ms) every TICK_MS until it returns true:
  // the time in which the session was visible (all of it without a session)
  // and the time in which it was not. A limit of the visible time needs one
  // of the hidden time beside it (HIDDEN_MS), or a session that is never
  // shown is waited for for ever. Returns a function that stops it.
  function visibleClock(session, look) {
    let counted = 0, hidden = 0, last = performance.now();
    const timer = setInterval(() => {
      const now = performance.now();
      const passed = Math.min(TICK_MAX_MS, now - last);
      if (!session || visibility(session) === "visible") counted += passed; else hidden += passed;
      last = now;
      if (look(counted, hidden)) clearInterval(timer);
    }, TICK_MS);
    return () => clearInterval(timer);
  }

  // The answer of `ask()` (a promise of the browser's), but never waited for
  // longer than `ms` (or HIDDEN_MS with the session hidden): then it is
  // refused with the question's name. `over()`:
  // the answer is not wanted any more (the session is gone).
  function settle(name, ask, ms, session, over) {
    return new Promise((resolve, reject) => {
      let open = true;
      const stop = visibleClock(session, (counted, hidden) => {
        if (!open) return true;
        if (over && over()) { open = false; reject(new Error(`${name}: the session ended first`)); return true; }
        if (counted < ms && hidden < HIDDEN_MS) return false;
        open = false;
        reject(new Error(`${name}: no answer in ${counted < ms ? `${HIDDEN_MS / 1000} s with the session hidden` : `${ms / 1000} s`}`));
        return true;
      });
      const answer = (how, done) => (v) => {
        if (!open) {
          if (!(over && over())) console.log(`ocw-xr: ${name}: ${how} after all, ${Math.round(performance.now() - st.pressed)} ms after the button`);
          return;
        }
        open = false;
        stop();
        done(v);
      };
      let p;
      try { p = ask(); } catch (e) { p = Promise.reject(e); }
      Promise.resolve(p).then(answer("answered", resolve), answer("refused", (e) => reject(new Error(`${name}: ${e}`))));
    });
  }

  // The session, while the click's user activation lasts. A session that
  // comes after the limit is ended: nobody waits for it any more.
  async function grantedSession() {
    let late = false;
    const slow = setTimeout(() => console.log("ocw-xr: start: still waiting for the headset to grant the session " +
      "(the browser may be asking the rider)"), SESSION_SLOW_MS);
    try {
      return await settle("requestSession", () => {
        const p = root.navigator.xr.requestSession("immersive-vr", {optionalFeatures: ["local-floor", "layers"]});
        p.then((s) => { if (late) { console.warn("ocw-xr: the session came too late: ended"); s.end().catch(() => {}); } }, () => {});
        return p;
      }, SESSION_MS);
    } catch (e) {
      late = true;
      throw e;
    } finally {
      clearTimeout(slow);
    }
  }

  // The first way into the headset that can be made.
  function firstOutput(session, gl) {
    const ways = query.get("xrlayer") === "webgl" ? ["webgl", "projection"] : ["projection", "webgl"];
    let failure = null;
    st.tried = [];
    for (const kind of ways) {
      try {
        const out = makeOutput(kind, session, gl);
        if (out) return {out};
      } catch (e) {
        failure = e;
        st.tried.push(kind);
        console.warn(`ocw-xr: the ${kind} way into the headset failed: ${e}`);
      }
    }
    return {failure};
  }

  // The output. The app's context is made XR-compatible when it is created
  // (install()), so makeXRCompatible() is asked for only where the context
  // says it is not, or where no output can be made without it.
  async function outputFor(session, gl, over) {
    const attrs = (gl.getContextAttributes && gl.getContextAttributes()) || {};
    let r = attrs.xrCompatible === false ? {} : firstOutput(session, gl);
    if (!r.out && gl.makeXRCompatible) {
      try {
        await settle("makeXRCompatible", () => gl.makeXRCompatible(), COMPATIBLE_MS, session, over);
      } catch (e) {
        console.warn("ocw-xr: " + e.message);
      }
      if (over()) return null;
      r = firstOutput(session, gl);
    }
    if (!r.out) throw r.failure || new Error("no way into the headset (neither XRWebGLLayer nor a projection layer)");
    return r.out;
  }

  // The session's next frame; one that comes after its end is left alone.
  function askFrame(session) {
    session.requestAnimationFrame((t, xrFrame) => { if (st.session === session) frame(t, xrFrame); });
  }

  // No frame at all: the session ends with the reason (never a black headset
  // that only plays the sound). The limit counts while the session is
  // visible: behind a system dialog the browser gives no frames, and it goes
  // on afterwards. But a headset that never shows the session says "hidden"
  // too, so that has a limit of its own, a generous one.
  function watchFirstFrame(session) {
    let waits = false;
    st.watch = visibleClock(session, (counted, hidden) => {
      if (st.session !== session || st.frames > 0) return true;
      const v = visibility(session);
      if ((v !== "visible") !== waits) {
        waits = v !== "visible";
        console.log(waits
          ? `ocw-xr: no frame yet, but the session is ${v} (a system dialog is in front, or the headset does not show it yet): ` +
            `the ${NO_FRAME_MS / 1000} s limit waits, for ${HIDDEN_MS / 1000} s at most`
          : `ocw-xr: the session is visible: the ${NO_FRAME_MS / 1000} s limit for the first frame runs`);
      }
      if (hidden >= HIDDEN_MS) {
        fail(`the headset did not show the session: hidden for ${HIDDEN_MS / 1000} s, ` +
          `${st.seen ? "and no frame could be drawn" : "without a first frame"} (${where(session)})`);
        return true;
      }
      if (counted < NO_FRAME_MS) return false;
      fail(`${st.seen ? "the headset's frames could not be drawn" : `no frame from the headset in ${NO_FRAME_MS / 1000} s`} (${where(session)})`);
      return true;
    });
  }

  // The frame rate the level asks for (the standalone levels: 72 Hz, the
  // cheapest the Quests offer; the Quest 3 offers 72 / 80 / 90 / 120);
  // ?xrrate= wins. Only a rate the headset lists. Asked for once frames
  // come, and nobody waits for it: the answer may never come.
  async function askRate(session) {
    const rate = Number(query.get("xrrate")) || (st.level && st.level.frame_rate) || 0;
    const rates = session.supportedFrameRates ? Array.from(session.supportedFrameRates) : [];
    if (!rate || !session.updateTargetFrameRate || !rates.includes(rate) || session.frameRate === rate) return;
    const r = st.rate = {asked: rate, answer: "none yet"};
    const over = () => st.session !== session;
    step(`frame rate asked (${rate} Hz)`, session);
    try {
      await settle(`updateTargetFrameRate(${rate})`, () => session.updateTargetFrameRate(rate), RATE_MS, session, over);
      r.answer = "taken";
      if (!over()) step(`frame rate answered (${session.frameRate || rate} Hz)`, session);
    } catch (e) {
      r.answer = String(e);
      if (!over()) console.warn(`ocw-xr: ${e.message} – the ride goes on at ${session.frameRate ? session.frameRate + " Hz" : "the headset's own rate"}`);
    }
  }

  // The reference space: the floor, else without one.
  async function askSpace(session, over) {
    try {
      return [await settle("the reference space local-floor", () => session.requestReferenceSpace("local-floor"), SPACE_MS, session, over),
        "local-floor"];
    } catch (e) {
      if (over()) throw e;
      console.warn(`ocw-xr: ${e.message} – trying local`);
    }
    return [await settle("the reference space local", () => session.requestReferenceSpace("local"), SPACE_MS, session, over), "local"];
  }

  async function enter() {
    if (st.session || st.state === "entering") return false;
    // The headset (14I W3: the Quest 1 gets the quest1 level).
    event("device", root.navigator.userAgent);
    event("enter", "");
    const {button} = ui();
    button.disabled = true;
    const attempt = ++st.attempt;
    Object.assign(st, {failed: "", error: "", step: "", steps: [], pressed: performance.now(), leaving: false, rate: null,
      seen: false, frames: 0, copies: 0, insidePresents: 0, outsidePresents: 0, workMs: [], space: null, spaceType: "", device: null});
    note("", false);
    // gone: the headset ended the session; running: the page's frames come
    // from it.
    let session = null, gone = false, running = false;
    const over = () => gone || (running && st.session !== session);
    try {
      step("session asked");
      session = await grantedSession();
      // First the listeners: whatever happens from here on is seen.
      session.addEventListener("end", () => { gone = true; if (st.session === session) ended(); });
      session.addEventListener("visibilitychange", () => {
        console.log(`ocw-xr: the session is ${session.visibilityState} (frame ${st.frames})`);
        event("visibility", session.visibilityState);
      });
      session.addEventListener("frameratechange", () => console.log(`ocw-xr: the headset runs at ${session.frameRate} Hz`));
      // Recentre (14I Q8): the headset's own recentring (the reference
      // space is reset, below), or a squeeze – the app takes it only
      // without controllers it reads (one grip is the bike computer's next
      // screen).
      session.addEventListener("squeeze", () => event("recentre", "squeeze"));
      step("session granted", session);
      const canvas = doc.getElementById("ocw-canvas");
      const gl = canvas.getContext("webgl2");
      if (!gl) throw new Error("the app's canvas has no WebGL 2 context");
      let level = {};
      try { level = JSON.parse((st.app.xrLayer && st.app.xrLayer(root.navigator.userAgent)) || "{}"); } catch (e) { level = {}; }
      const scale = Number(query.get("xrscale")) || level.scale || 1.0;
      const foveation = query.has("xrfoveation") ? Number(query.get("xrfoveation")) : level.foveation;
      st.level = Object.assign({}, level, {scale, foveation: foveation == null ? null : foveation});
      st.health = newHealth();
      st.size = null;
      const out = await outputFor(session, gl, over);
      if (gone) throw new Error("the headset ended the session");
      const layer = out.layer;
      step(`output made (${out.kind})`, session);
      // The page's frames come from the session now, and the first is asked
      // for: from here on nothing the headset leaves open stops the ride.
      Object.assign(st, {session, gl, layer, out, t0: performance.now()});
      running = true;
      st.shots.next = FIRST_SHOT_MS;
      watchPresents(gl);
      takeOverFrames();
      askFrame(session);
      step("first frame asked", session);
      watchFirstFrame(session);
      setPairOpen(false);
      st.beacon.timer = setInterval(() => report("periodic"), BEACON_MS);
      st.health.statusAt = performance.now();
      st.statusTimer = setInterval(statusLine, STATUS_MS);
      button.textContent = "Exit VR";
      button.disabled = false;
      // The facts W4 logs in the headset (spec 14A, W0's open points).
      facts(session, out);
      const [space, type] = await askSpace(session, over);
      if (over()) throw new Error("the headset ended the session");
      st.space = space;
      st.spaceType = type;
      // (Frames without a space showed nothing: the session's clock, which
      // the self-check judges by, starts here.)
      st.t0 = performance.now();
      if (space.addEventListener) space.addEventListener("reset", () => event("recentre", "reset"));
      step(`reference space (${type})`, session);
      event("started", type);
      // A session that starts behind a dialog: the app hears it too.
      if (visibility(session) !== "visible") event("visibility", visibility(session));
      console.log(`ocw-xr: session running (${type}, framebuffer ${layerSize(layer).join("×")}, ` +
        `${out.kind === "projection" ? "projection layer: copied" : layer.framebuffer ? "opaque framebuffer: copied" : "the canvas is the layer"}` +
        `${session.frameRate ? `, ${session.frameRate} Hz` : ""})`);
      return true;
    } catch (e) {
      // Ended while it was set up: ended() has cleaned up and said so.
      if (running && st.session !== session) return false;
      if (running) {
        fail(`${e && e.message || e} (${where(session)})`);
        return false;
      }
      const why = `${e && e.message || e}${session ? ` (${where(session)})` : ""}`;
      st.error = why;
      console.error("ocw-xr: entering VR failed: " + why);
      event("failed", why);
      // A session that was granted but could not be set up shows nothing:
      // end it, or the headset stays black.
      if (session && !gone) session.end().catch(() => {});
      note("Entering VR failed: " + why, true);
      offerLog("entering VR failed: " + why);
      return false;
    } finally {
      if (attempt === st.attempt) button.disabled = false;
    }
  }

  function facts(session, out) {
    const exts = st.gl.getSupportedExtensions() || [];
    const layer = out.layer;
    try {
      st.device = {
        userAgent: root.navigator.userAgent,
        nativeScale: root.XRWebGLLayer.getNativeFramebufferScaleFactor ? root.XRWebGLLayer.getNativeFramebufferScaleFactor(session) : null,
        output: out.kind,
        framebuffer: layerSize(layer),
        enabledFeatures: session.enabledFeatures ? Array.from(session.enabledFeatures) : null,
        projectionLayers: hasProjectionLayers(),
        frameRate: session.frameRate || null,
        supportedFrameRates: session.supportedFrameRates ? Array.from(session.supportedFrameRates) : null,
        multiview: exts.filter((e) => /multiview/i.test(e)),
        foveation: "fixedFoveation" in layer ? layer.fixedFoveation : null,
      };
      console.log("ocw-xr: device " + JSON.stringify(st.device));
    } catch (e) {
      console.warn("ocw-xr: the device's facts: " + e);
    }
  }

  async function exit() {
    st.leaving = true;
    if (st.session) await endSession(st.session);
  }

  // Ends the session. The browser says so with the end event; if that does
  // not come, the flat view goes on all the same.
  async function endSession(session) {
    setTimeout(() => {
      if (st.session !== session) return;
      console.warn(`ocw-xr: the headset did not confirm the session's end in ${END_MS / 1000} s`);
      ended();
    }, END_MS);
    try { await session.end(); } catch (e) { console.warn("ocw-xr: end: " + e); }
  }

  function ended() {
    // Over before the ride was seen, and neither the rider nor the page
    // asked for it: said like a failure.
    if (st.session && !st.frames && !st.failed && !st.leaving) {
      st.failed = `the headset ended the session before its first frame (${where(st.session)})`;
      st.error = st.error || st.failed;
      console.error("ocw-xr: " + st.failed);
    }
    if (st.watch) { st.watch(); st.watch = null; }
    if (st.beacon.timer) { clearInterval(st.beacon.timer); st.beacon.timer = null; }
    if (st.statusTimer) { clearInterval(st.statusTimer); st.statusTimer = null; }
    statusLine();
    report("end");
    st.session = null;
    st.layer = null;
    st.space = null;
    dropOutput();
    giveBackFrames();
    event("ended", "");
    // The app sized the canvas to the layer during the session (its style
    // in px) and puts the page's size back; then the page's own layout
    // (width and height 100 %) again, so the canvas follows the window.
    setTimeout(() => {
      const c = doc.getElementById("ocw-canvas");
      if (c && !st.session) { c.style.width = "100%"; c.style.height = "100%"; }
    }, 1500);
    const {button} = ui();
    button.textContent = "Enter VR";
    button.hidden = false;
    button.disabled = false;
    console.log(`ocw-xr: session ended after ${st.frames} frames; the flat view again` +
      ` (the app presented ${st.insidePresents} times inside the XR frames, ${st.outsidePresents} outside)`);
    if (st.failed) {
      note("VR stopped: " + st.failed + ". The page log (Show log) has the details.", true);
      offerLog("VR stopped: " + st.failed);
    }
  }

  // The session cannot show the ride: say why everywhere and end it, so the
  // headset goes back to the browser with the message instead of staying
  // black (14I, 2026-12-09).
  function fail(why) {
    if (st.failed || !st.session) return;
    st.failed = why;
    st.error = st.error || why;
    console.error("ocw-xr: VR stopped: " + why + " " + JSON.stringify(st.health));
    try { report("failed: " + why); } catch (e) { /* the bridge may be off */ }
    endSession(st.session);
  }

  function offerLog(why) {
    try { if (root.ocwLog && root.ocwLog.offer) root.ocwLog.offer(why); } catch (e) { /* no page log */ }
  }

  // The ways into the headset (see the top).
  function hasProjectionLayers() {
    return !!(root.XRWebGLBinding && root.XRWebGLBinding.prototype && root.XRWebGLBinding.prototype.createProjectionLayer);
  }

  // Makes the way `kind` and gives its layer to the session (from the next
  // frame on); null when the browser has no such way.
  function makeOutput(kind, session, gl) {
    const {scale, foveation} = st.level;
    let layer, binding = null;
    if (kind === "projection") {
      if (!hasProjectionLayers()) return null;
      binding = new root.XRWebGLBinding(session, gl);
      // No depth: the app draws with its own, the layer only receives the
      // copied picture.
      layer = binding.createProjectionLayer({textureType: "texture", colorFormat: gl.RGBA8, depthFormat: 0, scaleFactor: scale});
      if ("fixedFoveation" in layer && foveation != null) layer.fixedFoveation = foveation;
      session.updateRenderState({layers: [layer], depthNear: 0.05, depthFar: 20000});
    } else {
      // No MSAA and no depth (14I W3 sets the scale and the foveation).
      layer = new root.XRWebGLLayer(session, gl, {antialias: false, depth: false, stencil: false, alpha: true, framebufferScaleFactor: scale});
      if ("fixedFoveation" in layer && foveation != null) layer.fixedFoveation = foveation;
      session.updateRenderState({baseLayer: layer, depthNear: 0.05, depthFar: 20000});
    }
    st.tried.push(kind);
    return {kind, layer, binding, fbos: []};
  }

  function dropOutput() {
    if (st.out && st.gl) for (const f of st.out.fbos) st.gl.deleteFramebuffer(f);
    st.out = null;
  }

  // A layer's size (a projection layer's: one eye's texture).
  function layerSize(layer) {
    return [layer.framebufferWidth || layer.textureWidth || 0, layer.framebufferHeight || layer.textureHeight || 0];
  }

  // This frame's target: the size the app draws (the canvas), each view's
  // rect in it, and the parts to copy – a framebuffer, the viewport in it
  // and the part of the canvas (x, y, width, height in 0..1) that goes
  // there.
  function frameTarget(session, views) {
    const out = st.out, gl = st.gl;
    if (out.kind === "webgl") {
      // The layer the session uses now (a change takes one frame).
      const base = session.renderState.baseLayer;
      const layer = base || out.layer;
      if (base && base !== out.layer) st.health.layerChanges++;
      const w = layer.framebufferWidth, h = layer.framebufferHeight;
      let fb = layer.framebuffer, vw = w, vh = h;
      const mode = query.get("xrcopy");
      st.copy = fb ? "layer" : "direct";
      if (!fb && (mode === "fbo" || mode === "msaa")) {
        const t = testFbo(w, h, mode === "msaa");
        fb = t.fb; vw = t.w; vh = t.h;
        st.copy = mode;
      }
      return {w, h, rects: views.map((v) => layer.getViewport(v)),
        parts: [{fb, vp: [0, 0, vw, vh], src: [0, 0, 1, 1]}]};
    }
    // A projection layer: each view's sub image of this frame, side by side
    // in the canvas.
    st.copy = "projection";
    const subs = views.map((v) => out.binding.getViewSubImage(out.layer, v));
    let w = 0, h = 0;
    const rects = subs.map((s) => {
      const r = {x: w, y: 0, width: s.viewport.width, height: s.viewport.height};
      w += r.width;
      h = Math.max(h, r.height);
      return r;
    });
    const before = gl.getParameter(gl.DRAW_FRAMEBUFFER_BINDING);
    const parts = subs.map((s, i) => {
      const fb = out.fbos[i] || (out.fbos[i] = gl.createFramebuffer());
      gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, fb);
      gl.framebufferTexture2D(gl.DRAW_FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, s.colorTexture, 0);
      const r = rects[i], vp = s.viewport;
      return {fb, vp: [vp.x, vp.y, vp.width, vp.height], src: [r.x / w, 0, r.width / w, r.height / h]};
    });
    gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, before);
    return {w, h, rects, parts};
  }

  // The completeness of the target's framebuffers: "complete", else the
  // first other status (hex); "canvas" where there is nothing to copy.
  function targetStatus(target) {
    const gl = st.gl;
    if (!target.parts[0] || !target.parts[0].fb) return "canvas";
    const before = gl.getParameter(gl.DRAW_FRAMEBUFFER_BINDING);
    let result = "complete";
    for (const p of target.parts) {
      gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, p.fb);
      const s = gl.checkFramebufferStatus(gl.DRAW_FRAMEBUFFER);
      if (s !== gl.FRAMEBUFFER_COMPLETE) { result = "0x" + s.toString(16); break; }
    }
    gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, before);
    return result;
  }

  // The first pending GL error as hex ("" none); the rest drained.
  function drainErrors() {
    let first = 0;
    for (let i = 0; i < 8; i++) { const e = st.gl.getError(); if (!e) break; first = first || e; }
    return first ? "0x" + first.toString(16) : "";
  }

  // One XR frame: the poses to the app, the app's waiting frame callbacks
  // (Bevy's update and rendering), the copy into the headset's target –
  // all in this callback: the browser's framebuffer and textures are
  // usable only here.
  function frame(t, xrFrame) {
    const session = st.session;
    if (!session) return;
    askFrame(session);
    const w0 = performance.now();
    const first = !st.seen;
    // The session's clock starts with its first frame: before it the
    // headset may have shown a dialog for any time.
    if (first) { st.seen = true; st.t0 = Math.min(w0, t); step("first frame", session); }
    const h = st.health;
    // (No reference space yet: a frame without a pose.)
    const pose = st.space ? xrFrame.getViewerPose(st.space) : null;
    const views = pose ? pose.views : [];
    const probing = st.frames < FIRST_PROBES || st.frames % PROBE_FRAMES === 0 || h.failRun > 0;
    // The target first: its state before the app does anything.
    let target = null, targetError = "", atStart = "";
    if (probing) { const e = drainErrors(); if (e) h.errAtStart = e; }
    // The profile's render scale (ocw-profile.js; 14I *Profiling*): asked
    // for before a view's viewport is read (frameTarget: getViewSubImage or
    // getViewport).
    const prof = root.ocwProfile;
    if (prof && prof.viewportScale) {
      for (const v of views) if (v.requestViewportScale) v.requestViewportScale(prof.viewportScale);
    }
    try {
      if (views.length) target = frameTarget(session, views);
    } catch (e) {
      targetError = String(e);
    }
    if (probing && target) {
      atStart = targetStatus(target);
      h.fbAtStart[atStart] = (h.fbAtStart[atStart] || 0) + 1;
      const e = drainErrors();
      if (e) h.errAtStart = e;
    }
    if (target) st.size = [target.w, target.h];
    const size = st.size || layerSize(st.out.layer);
    const n = target ? views.length : 0;
    const d = new Float32Array(HEADER + VIEW * n);
    d[0] = LAYOUT;
    d[1] = n;
    d[2] = size[0];
    d[3] = size[1];
    d[4] = t - st.t0;
    d[5] = st.lastWork;
    const put = (o, tr) => putPose(d, o, tr);
    if (pose) put(6, pose.transform); else d[12] = 1;
    for (let i = 0; i < n; i++) {
      const v = views[i], o = HEADER + VIEW * i;
      d[o] = v.eye === "left" ? 1 : v.eye === "right" ? 2 : 0;
      const vp = target.rects[i];
      d[o + 1] = vp.x; d[o + 2] = vp.y; d[o + 3] = vp.width; d[o + 4] = vp.height;
      d.set(v.projectionMatrix, o + 5);
      put(o + 21, v.transform);
    }
    try { if (st.app.xrPads && st.space) st.app.xrPads(padData(session, xrFrame)); } catch (e) { st.error = "xrPads: " + e; }
    try { st.app.xrFrame(d); } catch (e) { st.error = "xrFrame: " + e; }
    // Only a present inside this XR frame counts: one from another task
    // (a redraw outside the XR frames) was composited and cleared since.
    st.presented = false;
    st.inFrame = true;
    const q = st.queued;
    st.queued = new Map();
    for (const cb of q.values()) {
      try { cb(t); } catch (e) {
        if (!String(e).includes("Using exceptions for control flow")) { st.error = String(e); console.error("ocw-xr: " + e); }
      }
    }
    st.inFrame = false;
    // GL errors of the app's part drained before the copy.
    let before = "";
    if (probing) { before = drainErrors(); if (before) h.errInApp = before; }
    h.appMs = performance.now() - w0;
    let steps = null;
    if (st.presented) st.insidePresents++;
    st.presented = false;
    if (target) {
      if (prof) prof.copy(true);
      try { steps = copy(target, probing); } catch (e) {
        if (!st.error) st.error = "copy: " + e;
        console.error("ocw-xr: the copy failed: " + e);
        targetError = String(e);
      }
      if (prof) prof.copy(false);
    }
    // A frame without a pose has no target: nothing to judge.
    if (probing && st.session && (target || targetError)) check(target, atStart, targetError, before, steps);
    if (target && (st.shots.now || t - st.t0 >= st.shots.next)) {
      st.shots.now = false;
      st.shots.next = t - st.t0 + SHOT_MS;
      leftEyeShot(target, views, t);
    }
    st.frames++;
    if (first) askRate(session);
    st.lastWork = performance.now() - w0;
    st.workMs.push(st.lastWork);
    if (st.workMs.length > 600) st.workMs.shift();
  }

  // Every STATUS_MS (and at the end), so that a page log from the headset
  // says what happened without anyone ending the session.
  function statusLine() {
    const h = st.health;
    if (!st.out) return;
    const now = performance.now();
    const fps = Math.round((st.frames - h.statusFrames) / Math.max(0.001, (now - h.statusAt) / 1000) * 10) / 10;
    h.statusFrames = st.frames;
    h.statusAt = now;
    console.log("ocw-xr: status " + JSON.stringify({
      s: Math.round((now - st.t0) / 100) / 10, frames: st.frames, fps,
      visibility: st.session ? st.session.visibilityState : "ended",
      output: st.out.kind, tried: st.tried, switches: h.switches, size: st.size, layerChanges: h.layerChanges,
      headset: h.picture || "not checked", lit: h.lit, appLit: h.appLit,
      delivered: h.delivered, notDelivered: h.notDelivered, fbAtStart: h.fbAtStart, fbAtCopy: h.fbAtCopy,
      glErrors: {copy: h.glErrors, last: h.lastGlError, atFrameStart: h.errAtStart, inApp: h.errInApp},
      presents: {inside: st.insidePresents, outside: st.outsidePresents}, appMs: Math.round(h.appMs),
    }));
  }

  // Where the app presents (a diagnostic for the page log): wgpu presents
  // by a blit or a draw into the default framebuffer (null), seen through
  // the context's own bindFramebuffer / blitFramebuffer / drawArrays –
  // inside the XR frames (driven by them) or outside (redraws the XR
  // frames do not drive; their picture may be gone by the copy). In the
  // emulator most presents came outside (2026-12-10); the headset's
  // numbers are in the session's last log line.
  function watchPresents(gl) {
    if (gl.ocwWatched) return;
    gl.ocwWatched = true;
    // (wasm-bindgen passes undefined for no framebuffer.)
    let drawFb = null;
    const bind = gl.bindFramebuffer, blit = gl.blitFramebuffer, draw = gl.drawArrays;
    gl.bindFramebuffer = function (target, fb) {
      if (target === gl.FRAMEBUFFER || target === gl.DRAW_FRAMEBUFFER) drawFb = fb;
      return bind.call(this, target, fb);
    };
    gl.blitFramebuffer = function () {
      if (drawFb == null && !st.copying) { if (st.inFrame) st.presented = true; else st.outsidePresents++; }
      return blit.apply(this, arguments);
    };
    gl.drawArrays = function () {
      if (drawFb == null && !st.copying) { if (st.inFrame) st.presented = true; else st.outsidePresents++; }
      return draw.apply(this, arguments);
    };
  }

  function putPose(d, o, tr) {
    d[o] = tr.position.x; d[o + 1] = tr.position.y; d[o + 2] = tr.position.z;
    d[o + 3] = tr.orientation.x; d[o + 4] = tr.orientation.y; d[o + 5] = tr.orientation.z; d[o + 6] = tr.orientation.w;
  }

  // The controllers of this frame: per hand the grip's pose, the buttons'
  // values, the axes (xr-standard; oculus-touch-v2 on the Quest) and the
  // aim pose (targetRaySpace: the laser pointer's ray along its -Z).
  function padData(session, xrFrame) {
    const sources = [];
    for (const s of session.inputSources || []) {
      if (s.gamepad && (s.handedness === "left" || s.handedness === "right") && sources.length < MAX_PADS) sources.push(s);
    }
    const d = new Float32Array(2 + PAD * sources.length);
    d[0] = PADS_LAYOUT;
    d[1] = sources.length;
    sources.forEach((s, i) => {
      const o = 2 + PAD * i;
      d[o] = s.handedness === "left" ? 1 : 2;
      let grip = null;
      try { grip = s.gripSpace ? xrFrame.getPose(s.gripSpace, st.space) : null; } catch (e) { grip = null; }
      if (grip) { d[o + 1] = 1; putPose(d, o + 2, grip.transform); } else d[o + 8] = 1;
      const b = s.gamepad.buttons || [], a = s.gamepad.axes || [];
      for (let k = 0; k < 7; k++) d[o + 9 + k] = b[k] ? b[k].value : 0;
      for (let k = 0; k < 4; k++) d[o + 16 + k] = a[k] || 0;
      let aim = null;
      try { aim = s.targetRaySpace ? xrFrame.getPose(s.targetRaySpace, st.space) : null; } catch (e) { aim = null; }
      if (aim) { d[o + 20] = 1; putPose(d, o + 21, aim.transform); } else d[o + 27] = 1;
    });
    st.pads = sources.length;
    return d;
  }

  // A left-eye picture of this frame (the canvas still holds it): a small
  // JPEG to the desktop over the bridge (14I W3).
  function leftEyeShot(target, views, t) {
    const canvas = doc.getElementById("ocw-canvas");
    const vp = target.rects[Math.max(0, views.findIndex((v) => v.eye === "left"))];
    if (!canvas || !vp) return;
    try {
      const fw = target.w, fh = target.h;
      const cw = canvas.width, ch = canvas.height;
      const sx = vp.x / fw * cw, sw = vp.width / fw * cw;
      const sy = (1 - (vp.y + vp.height) / fh) * ch, sh = vp.height / fh * ch;
      let data = null, w = 0, h = 0, q = 0;
      for (const [width, quality] of [[320, 0.55], [320, 0.35], [224, 0.35]]) {
        w = width; h = Math.max(8, Math.round(width * sh / Math.max(1, sw))); q = quality;
        const c = doc.createElement("canvas");
        c.width = w; c.height = h;
        c.getContext("2d").drawImage(canvas, sx, sy, sw, sh, 0, 0, w, h);
        const url = c.toDataURL("image/jpeg", quality);
        data = url.slice(url.indexOf(",") + 1);
        if (data.length <= SHOT_B64) break;
      }
      st.shots.bytes = Math.round(data.length * 3 / 4);
      st.shots.last = {jpeg_base64: data, w, h, quality: q};
      if (data.length > SHOT_B64) { st.shots.error = `too large (${st.shots.bytes} bytes)`; return; }
      const why = st.app.xrShot ? st.app.xrShot(JSON.stringify({jpeg_base64: data, w, h, quality: q,
        page_s: Math.round(performance.now() / 100) / 10, session_s: Math.round((t - st.t0) / 100) / 10})) : "no app";
      if (why) st.shots.error = why; else { st.shots.sent++; st.shots.error = ""; }
    } catch (e) {
      st.shots.error = String(e);
    }
  }

  function shot() { st.shots.now = true; return !!st.session; }

  function lastShot() {
    const l = st.shots.last;
    return l ? {w: l.w, h: l.h, quality: l.quality, bytes: st.shots.bytes, jpeg_base64: l.jpeg_base64} : null;
  }

  // The canvas (both eyes) into the headset's target, scaled: drawn (see
  // the top), or with ?xrdraw=blit blitted straight as before.
  function copy(target, probing) {
    const gl = st.gl;
    // On probe frames the GL error of each step and the completeness of
    // the framebuffers involved: where an error comes from (the canvas, our
    // texture, the headset's framebuffer).
    const steps = probing ? {} : null;
    const mark = (name) => {
      if (!steps) return;
      const e = gl.getError();
      if (!e) return;
      steps[name] = "0x" + e.toString(16);
      try {
        const where = name === "blit" ? gl.READ_FRAMEBUFFER : gl.DRAW_FRAMEBUFFER;
        const status = gl.checkFramebufferStatus(where);
        if (status !== gl.FRAMEBUFFER_COMPLETE) steps[name + "Status"] = "0x" + status.toString(16);
      } catch (x) { /* only the numbers */ }
      gl.getError();
    };
    // Nothing to copy: the canvas is the layer.
    if (!target.parts[0].fb) return steps;
    const sw = gl.drawingBufferWidth, sh = gl.drawingBufferHeight;
    const saved = saveState(gl);
    gl.disable(gl.SCISSOR_TEST);
    gl.disable(gl.BLEND);
    gl.disable(gl.DEPTH_TEST);
    gl.disable(gl.STENCIL_TEST);
    gl.disable(gl.CULL_FACE);
    gl.disable(gl.RASTERIZER_DISCARD);
    gl.colorMask(true, true, true, true);
    try {
      if (query.get("xrdraw") === "blit" && st.out.kind === "webgl") {
        const [x, y, w, h] = target.parts[0].vp;
        gl.bindFramebuffer(gl.READ_FRAMEBUFFER, null);
        gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, target.parts[0].fb);
        gl.blitFramebuffer(0, 0, sw, sh, x, y, x + w, y + h, gl.COLOR_BUFFER_BIT, gl.LINEAR);
        mark("blitLayer");
      } else {
        const k = drawKit(gl, sw, sh);
        // 1. The canvas at its own size into our texture.
        gl.bindFramebuffer(gl.READ_FRAMEBUFFER, null);
        gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, k.fb);
        gl.blitFramebuffer(0, 0, sw, sh, 0, 0, sw, sh, gl.COLOR_BUFFER_BIT, gl.NEAREST);
        mark("blit");
        // 2. A triangle over each part samples it into the target.
        gl.useProgram(k.program);
        gl.bindVertexArray(k.vao);
        gl.activeTexture(gl.TEXTURE0);
        gl.bindTexture(gl.TEXTURE_2D, k.tex);
        gl.bindSampler(0, null);
        for (const p of target.parts) {
          gl.bindFramebuffer(gl.FRAMEBUFFER, p.fb);
          if (steps) {
            const s = gl.checkFramebufferStatus(gl.FRAMEBUFFER);
            const name = s === gl.FRAMEBUFFER_COMPLETE ? "complete" : "0x" + s.toString(16);
            st.health.fbAtCopy[name] = (st.health.fbAtCopy[name] || 0) + 1;
          }
          gl.viewport(p.vp[0], p.vp[1], p.vp[2], p.vp[3]);
          gl.uniform4f(k.part, p.src[0], p.src[1], p.src[2], p.src[3]);
          gl.drawArrays(gl.TRIANGLES, 0, 3);
          mark("draw");
        }
        // The test's stand-in for GL errors in a picture that arrives.
        if (steps && query.get("xrfault") === "draw" && !steps.draw) steps.draw = "0x506";
      }
    } finally {
      restoreState(gl, saved);
    }
    st.copies++;
    return steps;
  }

  // The GL state the copy changes, kept for wgpu (its vertex array is
  // bound once for good; the rest it sets per pass, but nothing is left
  // changed behind its back).
  function saveState(gl) {
    const caps = [gl.SCISSOR_TEST, gl.BLEND, gl.DEPTH_TEST, gl.STENCIL_TEST, gl.CULL_FACE, gl.RASTERIZER_DISCARD];
    const active = gl.getParameter(gl.ACTIVE_TEXTURE);
    gl.activeTexture(gl.TEXTURE0);
    return {
      caps: caps.map((c) => [c, gl.isEnabled(c)]),
      read: gl.getParameter(gl.READ_FRAMEBUFFER_BINDING), draw: gl.getParameter(gl.DRAW_FRAMEBUFFER_BINDING),
      program: gl.getParameter(gl.CURRENT_PROGRAM), vao: gl.getParameter(gl.VERTEX_ARRAY_BINDING),
      active, tex: gl.getParameter(gl.TEXTURE_BINDING_2D),
      sampler: gl.getParameter(gl.SAMPLER_BINDING), viewport: gl.getParameter(gl.VIEWPORT),
      mask: gl.getParameter(gl.COLOR_WRITEMASK), rb: gl.getParameter(gl.RENDERBUFFER_BINDING),
    };
  }

  function restoreState(gl, s) {
    for (const [c, on] of s.caps) { if (on) gl.enable(c); else gl.disable(c); }
    gl.bindFramebuffer(gl.READ_FRAMEBUFFER, s.read);
    gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, s.draw);
    gl.bindRenderbuffer(gl.RENDERBUFFER, s.rb);
    gl.useProgram(s.program);
    gl.bindVertexArray(s.vao);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, s.tex);
    gl.bindSampler(0, s.sampler);
    gl.activeTexture(s.active);
    gl.viewport(s.viewport[0], s.viewport[1], s.viewport[2], s.viewport[3]);
    gl.colorMask(s.mask[0], s.mask[1], s.mask[2], s.mask[3]);
  }

  // The copy's texture (the canvas's size), its framebuffer and the
  // full-screen triangle's program (no vertex buffers: gl_VertexID).
  function drawKit(gl, w, h) {
    let k = st.draw;
    if (!k || k.gl !== gl) {
      const shader = (type, src) => {
        const sh = gl.createShader(type);
        gl.shaderSource(sh, src);
        gl.compileShader(sh);
        if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) throw new Error("copy shader: " + gl.getShaderInfoLog(sh));
        return sh;
      };
      const program = gl.createProgram();
      gl.attachShader(program, shader(gl.VERTEX_SHADER, "#version 300 es\nuniform vec4 part;\nout vec2 uv;\nvoid main() {\n" +
        "  vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));\n" +
        "  uv = part.xy + p * part.zw;\n  gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);\n}\n"));
      gl.attachShader(program, shader(gl.FRAGMENT_SHADER, "#version 300 es\nprecision mediump float;\n" +
        "in vec2 uv;\nuniform sampler2D picture;\nout vec4 colour;\n" +
        "void main() { colour = vec4(texture(picture, uv).rgb, 1.0); }\n"));
      gl.linkProgram(program);
      if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error("copy program: " + gl.getProgramInfoLog(program));
      k = st.draw = {gl, program, part: gl.getUniformLocation(program, "part"), vao: gl.createVertexArray(), tex: null,
        fb: gl.createFramebuffer(), w: 0, h: 0};
    }
    if (k.w !== w || k.h !== h) {
      if (k.tex) gl.deleteTexture(k.tex);
      k.tex = gl.createTexture();
      gl.bindTexture(gl.TEXTURE_2D, k.tex);
      gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, Math.max(1, w), Math.max(1, h));
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, k.fb);
      gl.framebufferTexture2D(gl.DRAW_FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, k.tex, 0);
      k.w = w; k.h = h;
    }
    return k;
  }

  // A framebuffer of our own standing in for the headset's: xrcopy=fbo an
  // RGBA8 one of the layer's size; xrcopy=msaa one like a headset's opaque
  // framebuffer may be – multisampled, RGB (alpha: false) and larger than
  // the canvas (a straight blitFramebuffer into it is refused).
  function testFbo(w, h, msaa) {
    const gl = st.gl;
    if (msaa) { w = Math.round(w * 1.25); h = Math.round(h * 1.25); }
    const f = st.testFbo;
    if (f && f.w === w && f.h === h && f.msaa === !!msaa) return f;
    const rbBefore = gl.getParameter(gl.RENDERBUFFER_BINDING);
    const fbBefore = gl.getParameter(gl.DRAW_FRAMEBUFFER_BINDING);
    const target = (format, samples) => {
      const fb = gl.createFramebuffer();
      const rb = gl.createRenderbuffer();
      gl.bindRenderbuffer(gl.RENDERBUFFER, rb);
      if (samples) gl.renderbufferStorageMultisample(gl.RENDERBUFFER, samples, format, w, h);
      else gl.renderbufferStorage(gl.RENDERBUFFER, format, w, h);
      gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, fb);
      gl.framebufferRenderbuffer(gl.DRAW_FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.RENDERBUFFER, rb);
      return {fb, rb};
    };
    const samples = msaa ? Math.min(4, gl.getParameter(gl.MAX_SAMPLES) || 4) : 0;
    const main = target(msaa ? gl.RGB8 : gl.RGBA8, samples);
    // The multisampled one is read through a resolved copy of its format.
    const resolve = msaa ? target(gl.RGB8, 0) : null;
    gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, fbBefore);
    gl.bindRenderbuffer(gl.RENDERBUFFER, rbBefore);
    st.testFbo = {fb: main.fb, rb: main.rb, w, h, msaa: !!msaa, samples, resolve};
    return st.testFbo;
  }

  // Pixels of the rect [x, y, sw, sh] of a framebuffer (null: the canvas),
  // scaled to w × h (RGBA, rows bottom-up). A multisampled test
  // framebuffer is resolved first.
  function pixels(src, [x, y, sw, sh], w, h) {
    const gl = st.gl;
    const saved = saveState(gl);
    gl.disable(gl.SCISSOR_TEST);
    gl.disable(gl.RASTERIZER_DISCARD);
    gl.colorMask(true, true, true, true);
    // The app's own GPU readbacks (the ride photo) leave wgpu's pack state
    // behind – its buffer bound, the picture's row length set – and every
    // readPixels into an array of ours would fail: the self-check blind for
    // the rest of the ride (streamed maps, 2026-12-22).
    const pack = [gl.PACK_ROW_LENGTH, gl.PACK_SKIP_ROWS, gl.PACK_SKIP_PIXELS].map((p) => [p, gl.getParameter(p)]);
    const packBuffer = gl.getParameter(gl.PIXEL_PACK_BUFFER_BINDING);
    gl.bindBuffer(gl.PIXEL_PACK_BUFFER, null);
    for (const [p] of pack) gl.pixelStorei(p, 0);
    const f = st.testFbo;
    const small = gl.createFramebuffer();
    const rb = gl.createRenderbuffer();
    try {
      if (f && src === f.fb && f.resolve) {
        gl.bindFramebuffer(gl.READ_FRAMEBUFFER, f.fb);
        gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, f.resolve.fb);
        gl.blitFramebuffer(0, 0, f.w, f.h, 0, 0, f.w, f.h, gl.COLOR_BUFFER_BIT, gl.NEAREST);
        src = f.resolve.fb;
      }
      gl.bindRenderbuffer(gl.RENDERBUFFER, rb);
      gl.renderbufferStorage(gl.RENDERBUFFER, gl.RGBA8, w, h);
      gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, small);
      gl.framebufferRenderbuffer(gl.DRAW_FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.RENDERBUFFER, rb);
      gl.bindFramebuffer(gl.READ_FRAMEBUFFER, src);
      gl.blitFramebuffer(x, y, x + sw, y + sh, 0, 0, w, h, gl.COLOR_BUFFER_BIT, gl.LINEAR);
      gl.bindFramebuffer(gl.READ_FRAMEBUFFER, small);
      const px = new Uint8Array(w * h * 4);
      gl.readPixels(0, 0, w, h, gl.RGBA, gl.UNSIGNED_BYTE, px);
      return px;
    } finally {
      restoreState(gl, saved);
      for (const [p, v] of pack) gl.pixelStorei(p, v);
      gl.bindBuffer(gl.PIXEL_PACK_BUFFER, packBuffer);
      gl.deleteFramebuffer(small);
      gl.deleteRenderbuffer(rb);
    }
  }

  // The test framebuffer's picture, scaled to `width` px wide: {w, h,
  // rgba: base64}, rows bottom-up (OpenGL's order).
  function readback(width) {
    const f = st.testFbo;
    if (!st.gl || !f) return null;
    const w = Math.max(16, Math.min(width || 640, f.w));
    const h = Math.max(8, Math.round(w * f.h / f.w));
    const px = pixels(f.fb, [0, 0, f.w, f.h], w, h);
    let s = "";
    for (let i = 0; i < px.length; i += 0x8000) s += String.fromCharCode.apply(null, px.subarray(i, i + 0x8000));
    return {w, h, rgba: root.btoa(s)};
  }

  // How much of a rect is lit (0..1); null when it cannot be read.
  function litOf(src, rect) {
    drainErrors();
    let lit = null;
    try {
      const px = pixels(src, rect, 16, 8);
      if (!st.gl.getError()) {
        let n = 0;
        for (let i = 0; i < px.length; i += 4) if (Math.max(px[i], px[i + 1], px[i + 2]) > LIT_LEVEL) n++;
        lit = n / (px.length / 4);
      }
    } catch (e) {
      lit = null;
    }
    drainErrors(); // the readback's own, never counted
    return lit;
  }

  // The self-check of a probe frame (see the top): did the picture arrive
  // in the headset's target – its framebuffers complete, the draw taken –
  // and how much of the target is lit, read from the target itself inside
  // the frame callback.
  function check(target, atStart, targetError, before, steps) {
    const gl = st.gl, h = st.health;
    if (before && !h.warnedBefore) {
      h.warnedBefore = true;
      console.warn(`ocw-xr: GL error ${before} before the copy (the app's, not the copy's)`);
    }
    const failed = steps ? Object.keys(steps).filter((k) => !k.endsWith("Status")) : [];
    const err = failed.length ? steps[failed[0]] : "";
    if (err) {
      h.glErrors++;
      const where = JSON.stringify(steps);
      if (h.glErrors <= 3 || where !== h.lastSteps) {
        console.error(`ocw-xr: GL error ${err} in the copy (${st.copy}) ${where} – frame ${st.frames}, ` +
          `the headset's framebuffer at the start of the frame: ${atStart || "-"}, the app's part ${Math.round(h.appMs)} ms, ` +
          `canvas ${gl.drawingBufferWidth}×${gl.drawingBufferHeight}, target ${st.size ? st.size.join("×") : "-"}`);
      }
      h.lastSteps = where;
      h.lastGlError = err;
      if (!st.error) st.error = `copy: GL error ${err}`;
    }
    // The target itself: the least lit of its parts.
    let lit = null, status = "";
    if (target) {
      status = targetStatus(target);
      if (status === "complete" || status === "canvas") {
        for (const p of target.parts) {
          const l = p.fb ? litOf(p.fb, p.vp) : litOf(null, [0, 0, gl.drawingBufferWidth, gl.drawingBufferHeight]);
          if (l !== null) lit = lit === null ? l : Math.min(lit, l);
        }
      }
    }
    // The app's own picture (our texture): what should have arrived.
    const k = st.draw && st.draw.tex && st.draw.w > 0 ? st.draw : null;
    h.appLit = k ? litOf(k.fb, [0, 0, k.w, k.h]) : null;
    const complete = status === "complete" || status === "canvas";
    const delivered = !!target && !targetError && complete && (!err || lit > 0);
    const dark = !delivered || lit === 0;
    h.checks++;
    h.lit = delivered ? lit : 0;
    if (dark) h.black++;
    if (delivered) {
      h.delivered++;
      h.failRun = 0;
    } else {
      h.notDelivered++;
      if (!h.failRun) h.failSince = performance.now();
      h.failRun++;
    }
    const why = targetError || (status && !complete ? `framebuffer status ${status}` : "") +
      (err ? `${status && !complete ? ", " : ""}GL error ${err}` : "");
    const picture = !delivered ? "not delivered" : lit === null ? "drawn, not read back" : lit > 0 ? "ok" : "black";
    if (picture !== h.picture) {
      console.log(`ocw-xr: the headset's picture: ${picture}${delivered && lit ? ` (${Math.round(lit * 100)} % lit)` : ""}` +
        `${!delivered && why ? ` (${why})` : ""} after ${st.frames} frames (${st.copy}, ` +
        `${query.get("xrdraw") === "blit" ? "blit" : "draw"}; the app's own picture ` +
        `${h.appLit === null ? "not read" : Math.round(h.appLit * 100) + " % lit"})`);
      h.picture = picture;
    }
    // Nothing arrives: the other way into the headset (from the next frame).
    if (h.failRun >= COPY_FAILS) {
      const next = ["projection", "webgl"].find((kind) => !st.tried.includes(kind));
      if (next && switchOutput(next, why)) return;
      if (performance.now() - h.failSince > BLACK_MS) {
        fail(`the picture could not be copied into the headset's framebuffer (${why}; tried ${st.tried.join(", ")})`);
        return;
      }
    }
    const since = performance.now() - st.t0;
    if (!h.judged && since > BLACK_MS && h.checks >= BLACK_SAMPLES) {
      h.judged = true;
      if (h.black === h.checks && h.delivered === h.checks) {
        fail(`the headset's picture stayed black for ${Math.round(since / 1000)} s (${h.checks} samples)`);
      }
    }
  }

  // The other way into the headset; false when the browser has none.
  function switchOutput(kind, why) {
    let out = null;
    const old = st.out;
    try { out = makeOutput(kind, st.session, st.gl); } catch (e) {
      console.warn(`ocw-xr: the ${kind} way into the headset failed: ${e}`);
    }
    if (!out) {
      st.tried.push(kind);
      return false;
    }
    console.warn(`ocw-xr: nothing arrives in the headset through the ${old.kind} way (${why}) – switching to ${kind}`);
    dropOutput();
    st.out = out;
    st.layer = out.layer;
    st.size = null;
    Object.assign(st.health, {switches: st.health.switches + 1, failRun: 0, black: 0, checks: 0, judged: false, picture: ""});
    return true;
  }

  function state() {
    const sorted = st.workMs.slice().sort((a, b) => a - b);
    const q = (p) => sorted.length ? Math.round(sorted[Math.min(sorted.length - 1, Math.round((sorted.length - 1) * p))] * 100) / 100 : null;
    return {
      state: st.state, why: st.why, space: st.spaceType, frames: st.frames, copy: st.copy, copies: st.copies, insidePresents: st.insidePresents, outsidePresents: st.outsidePresents,
      error: st.error, waiting: st.queued.size + st.pending.size,
      framebuffer: st.layer ? st.size || layerSize(st.layer) : null,
      output: st.out ? st.out.kind : null, tried: st.tried,
      work_ms_p50: q(0.5), work_ms_p95: q(0.95), device: st.device || null,
      step: st.step, steps: st.steps, rate: st.rate,
      beacon: {sent: st.beacon.sent, last: st.beacon.last, error: st.beacon.error},
      level: st.level, pads: st.pads,
      canvas: (() => { const c = doc.getElementById("ocw-canvas"); return c ? [c.width, c.height] : null; })(),
      shots: {sent: st.shots.sent, error: st.shots.error, bytes: st.shots.bytes},
      health: Object.assign({}, st.health), failed: st.failed,
      preparing: st.preparing, prepared_s: st.preparedS,
      draw: query.get("xrdraw") === "blit" ? "blit" : "draw",
    };
  }

  function recentre() { event("recentre", "page"); }

  root.ocwXr = {install, offer, enter, exit, state, readback, pair, report, recentre, shot, lastShot};
})(window);
