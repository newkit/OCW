// The start of a VR session (apps/web/web/ocw-xr.js, spec 14I *A start that
// hung*) against a made-up headset, on a clock of the test's own: no
// browser, no picture. Run by scripts/test_web_xr_start.py (make test-unit):
//
//   node scripts/web_xr_start_cases.js apps/web/web/ocw-xr.js
//
// prints {case: "" or what went wrong}. (scripts/test-web-xr.py --only start
// runs the main cases in a real browser with the app.)
"use strict";
const vm = require("vm");
const source = require("fs").readFileSync(process.argv[2], "utf8");
const never = () => new Promise(() => {});

// A page with a headset. h: {session, compatible, attrs, space(type), rate,
// layer(), hidden, frames, endSilent, supported, screen}.
function page(h) {
  h = Object.assign({frames: true}, h);
  let now = 1000, nextTimer = 1;
  const timers = new Map(), log = [], events = [], elements = {};
  const timer = (cb, ms, every) => { timers.set(nextTimer, {cb, at: now + ms, every: every ? ms : 0}); return nextTimer++; };
  const line = (...a) => log.push(a.join(" "));
  const element = () => {
    const classes = new Set();
    return {style: {}, hidden: false, textContent: "", appendChild() {}, disabled: false, value: "", className: "",
      setAttribute(k, v) { this[k] = v; },
      classList: {toggle(k, on) { if (on) classes.add(k); else classes.delete(k); }, contains: (k) => classes.has(k)}};
  };
  const gl = new Proxy({drawingBufferWidth: 64, drawingBufferHeight: 32}, {get(t, k) {
    if (k in t) return t[k];
    if (k === "getContextAttributes") return () => h.attrs || {xrCompatible: true};
    if (k === "makeXRCompatible") return () => { t.asked = true; return h.compatible ? h.compatible() : Promise.resolve(); };
    if (k === "getSupportedExtensions") return () => [];
    if (k === "getError") return () => 0;
    if (k === "checkFramebufferStatus") return () => gl.FRAMEBUFFER_COMPLETE;
    if (/^[A-Z0-9_]+$/.test(k)) return String(k);
    return () => null;
  }, set(t, k, v) { t[k] = v; return true; }});
  elements["ocw-canvas"] = Object.assign(element(), {width: 64, height: 32, getContext: () => gl});
  const doc = {body: element(), createElement: element, getElementById: (id) => elements[id] || null};
  doc.body.appendChild = (e) => { elements[e.id] = e; if (e.id === "ocw-xr-pair") elements["ocw-xr-pair-state"] = element(); };

  const p = {log, events, elements, gl, sessions: [], windowFrames: 0};
  class Session {
    constructor() { Object.assign(this, {on: {}, waiting: [], over: false, visibilityState: h.hidden ? "hidden" : "visible",
      supportedFrameRates: [72, 90], frameRate: 90, rateAsked: null, askedAt: [], renderState: {}}); p.sessions.push(this); }
    addEventListener(name, cb) { (this.on[name] = this.on[name] || []).push(cb); }
    fire(name) { for (const cb of this.on[name] || []) cb({}); }
    requestAnimationFrame(cb) { this.askedAt.push(now); this.waiting.push(cb); }
    updateRenderState(s) { Object.assign(this.renderState, s); }
    requestReferenceSpace(type) { return h.space ? h.space(type) : Promise.resolve({type}); }
    updateTargetFrameRate(r) { this.rateAsked = r; return h.rate ? h.rate(this) : Promise.resolve(); }
    end() {
      if (h.endSilent) return never();
      this.over = true;
      return Promise.resolve().then(() => this.fire("end"));
    }
    frame() {
      const cbs = this.waiting; this.waiting = [];
      const at = {position: {x: 0, y: 1.6, z: 0}, orientation: {x: 0, y: 0, z: 0, w: 1}};
      const view = (eye) => ({eye, projectionMatrix: new Array(16).fill(0), transform: at});
      for (const cb of cbs) cb(now, {getViewerPose: (space) => { if (!space) throw new TypeError("no space"); return {transform: at, views: [view("left"), view("right")]}; }, getPose: () => null});
    }
  }
  class XRWebGLLayer {
    constructor(session) { if (h.layer) h.layer(p); this.session = session; this.framebuffer = null; this.framebufferWidth = 64; this.framebufferHeight = 32; }
    getViewport(v) { return {x: v.eye === "left" ? 0 : 32, y: 0, width: 32, height: 32}; }
  }
  const windowRaf = new Map();
  let nextRaf = 1;
  const win = {document: doc, location: {search: "?xr=1&xrwarm=0"}, isSecureContext: true, XRWebGLLayer,
    ocwScreen: h.screen, addEventListener() {},
    navigator: {userAgent: "OculusBrowser (the test's)", xr: {isSessionSupported: async () => h.supported !== false,
      requestSession: () => (h.session ? h.session(() => new Session()) : Promise.resolve(new Session()))}},
    requestAnimationFrame: (cb) => { windowRaf.set(nextRaf, cb); return nextRaf++; },
    cancelAnimationFrame: (id) => windowRaf.delete(id),
    btoa: (s) => s};
  const context = {window: win, console: {log: line, warn: (...a) => line("W", ...a), error: (...a) => line("E", ...a)},
    performance: {now: () => now}, URLSearchParams, Float32Array, Uint8Array,
    setTimeout: (cb, ms) => timer(cb, ms), clearTimeout: (id) => timers.delete(id),
    setInterval: (cb, ms) => timer(cb, ms, true), clearInterval: (id) => timers.delete(id)};
  vm.runInNewContext(source, context);
  p.xr = win.ocwXr;
  p.xr.install();
  p.app = {xrEvent: (n, d) => events.push(d ? `${n} ${d}` : n), xrFrame() {}, xrPads() {}, xr: () => "{}", devices: () => null,
    xrLayer: () => JSON.stringify({level: "headset", scale: 0.6, frame_rate: 72}), console() {}};
  // The app's own loop, as winit's: one step per frame it is given.
  const loop = () => { p.windowFrames++; win.requestAnimationFrame(loop); };
  win.requestAnimationFrame(loop);
  // The time goes on: 50 ms steps, the due timers, a frame of the window
  // and of the visible session, and whatever was answered meanwhile.
  p.run = async (ms) => {
    for (const end = now + ms; now < end;) {
      now += 50;
      for (const [id, t] of [...timers]) {
        if (!timers.has(id) || t.at > now) continue;
        if (t.every) t.at += t.every; else timers.delete(id);
        t.cb();
      }
      const cbs = [...windowRaf.values()]; windowRaf.clear();
      for (const cb of cbs) cb(now);
      for (const s of p.sessions) if (!s.over && p.h.frames && s.visibilityState !== "hidden") s.frame();
      await new Promise(setImmediate);
    }
  };
  p.h = h;
  p.press = () => { elements["ocw-xr-enter"].onclick(); };
  p.said = (text) => log.some((t) => t.includes(text));
  p.offer = async () => { await p.xr.offer(p.app); };
  return p;
}

const is = (p, what, ok) => { if (!ok) throw new Error(`${what}\n  ${JSON.stringify(p.xr.state().steps)}\n  ${p.log.join("\n  ")}`); };
const riding = (p) => p.xr.state().state === "running" && p.xr.state().frames > 10;

// The flat ride goes on and Enter VR works again.
async function wellAgain(p) {
  const before = p.windowFrames, asked = p.sessions.length;
  await p.run(1000);
  is(p, "the flat ride's frames stopped", p.windowFrames - before >= 15);
  const b = p.elements["ocw-xr-enter"];
  is(p, "Enter VR is not on the page again", !b.disabled && !b.hidden && b.textContent === "Enter VR");
  Object.assign(p.h, {frames: true, session: null, space: null, layer: null, endSilent: false, hidden: false, rate: null, compatible: null});
  p.press();
  await p.run(2000);
  is(p, "a second press does not ride", p.sessions.length > asked && riding(p) && !p.xr.state().failed);
}

const cases = {
  async "an unsupported headset stops laying out the page after the note"() {
    let placed = 0;
    const p = page({supported: false, screen: {placeVr() { placed++; }, placeNote: () => true}});
    await p.offer(); await p.run(15500);
    is(p, "the notice was not shown or did not expire", placed > 0 && p.elements["ocw-xr-note"].hidden);
    const before = placed;
    await p.run(1500);
    is(p, "the page keeps moving invisible buttons", placed === before);
  },
  async "a frame rate that is never answered"() {
    const p = page({rate: never});
    await p.offer(); p.press(); await p.run(20000);
    is(p, "no frames", riding(p) && p.xr.state().frames > 300);
    is(p, "the rate was not asked for", p.sessions[0].rateAsked === 72);
    is(p, "the log does not say so", p.said("updateTargetFrameRate(72): no answer in 10 s"));
    const steps = p.xr.state().steps.map((s) => s.step);
    is(p, "the steps", JSON.stringify(steps.slice(0, 5)) === JSON.stringify(["session asked", "session granted",
      "output made (webgl)", "first frame asked", "reference space (local-floor)"]) && steps[5] === "first frame"
      && steps[6] === "frame rate asked (72 Hz)" && steps.length === 7);
  },
  async "a frame rate that is refused"() {
    const p = page({rate: () => Promise.reject(new Error("not today"))});
    await p.offer(); p.press(); await p.run(8000);
    is(p, "no frames", riding(p));
    is(p, "the log does not say so", p.said("updateTargetFrameRate(72): Error: not today – the ride goes on"));
  },
  async "a frame rate that is taken"() {
    const p = page({rate: async (s) => { s.frameRate = 72; }});
    await p.offer(); p.press(); await p.run(2000);
    is(p, "no answer in the log", riding(p) && p.said("start: frame rate answered (72 Hz)"));
  },
  async "nothing waits between the session and the first frame"() {
    const p = page({space: never, compatible: never, rate: never});
    await p.offer(); p.press(); await p.run(50);
    const s = p.sessions[0];
    is(p, "the first frame was not asked for at once", s.askedAt.length > 0 && s.askedAt[0] <= 1050);
    is(p, "a listener is missing", s.on.end && s.on.visibilitychange);
  },
  async "no frames from the headset"() {
    const p = page({frames: false, rate: never});
    await p.offer(); p.press(); await p.run(8000);
    const st = p.xr.state();
    is(p, "not ended", st.state === "ended");
    is(p, "the step or the visibility is not named",
      /no frame from the headset in 6 s \(last step: reference space \(local-floor\); the session is visible\)/.test(st.failed));
    is(p, "the page does not say it", p.elements["ocw-xr-note"].textContent.includes(st.failed));
    is(p, "the app was not told", p.events.includes("ended"));
    await wellAgain(p);
  },
  async "a hidden session is not ended by the limit"() {
    const p = page({hidden: true, rate: never});
    await p.offer(); p.press(); await p.run(50000);
    is(p, "ended while hidden", p.xr.state().state === "running" && !p.xr.state().failed);
    is(p, "the log does not say so", p.said("the session is hidden") && p.said("limit waits"));
    is(p, "the app was not told", p.events.includes("visibility hidden"));
    p.h.hidden = false;
    p.sessions[0].visibilityState = "visible"; p.sessions[0].fire("visibilitychange");
    await p.run(2000);
    is(p, "no ride afterwards", riding(p));
  },
  async "a session that stays hidden"() {
    const p = page({hidden: true, rate: never});
    await p.offer(); p.press(); await p.run(55000);
    is(p, "ended too early", p.xr.state().state === "running");
    await p.run(10000);
    const st = p.xr.state();
    is(p, "never ended", st.state === "ended" && p.sessions[0].over);
    is(p, "the reason", /did not show the session: hidden for 60 s, without a first frame \(last step: reference space \(local-floor\); the session is hidden\)/.test(st.failed));
    is(p, "the page does not say it", p.elements["ocw-xr-note"].textContent.includes(st.failed));
    is(p, "the app was not told", p.events.includes("ended"));
    await wellAgain(p);
  },
  async "a session that stays hidden, and no reference space"() {
    const p = page({hidden: true, space: never});
    await p.offer(); p.press(); await p.run(65000);
    is(p, "never ended", p.xr.state().state === "ended" && p.sessions[0].over && p.xr.state().failed.includes("hidden for 60 s"));
    await wellAgain(p);
  },
  async "hidden after a frame, and no reference space"() {
    const p = page({space: never});
    await p.offer(); p.press(); await p.run(1000);
    is(p, "no frame came", p.xr.state().frames > 0);
    p.sessions[0].visibilityState = "hidden"; p.sessions[0].fire("visibilitychange");
    await p.run(125000);
    is(p, "never ended", p.xr.state().state === "ended" && p.sessions[0].over
      && p.xr.state().failed.includes("the reference space local: no answer in 60 s with the session hidden"));
    await wellAgain(p);
  },
  async "hidden, and an incompatible context whose question stays open"() {
    const p = page({hidden: true, attrs: {xrCompatible: false}, compatible: never, layer() { throw new Error("not compatible"); }});
    await p.offer(); p.press(); await p.run(65000);
    is(p, "waited for ever", p.said("makeXRCompatible: no answer in 60 s with the session hidden") && p.sessions[0].over);
    await wellAgain(p);
  },
  async "hidden, then visible without frames"() {
    const p = page({hidden: true, frames: false});
    await p.offer(); p.press(); await p.run(20000);
    p.sessions[0].visibilityState = "visible"; p.sessions[0].fire("visibilitychange");
    await p.run(5000);
    is(p, "ended too early", p.xr.state().state === "running");
    await p.run(2000);
    is(p, "not ended", p.xr.state().state === "ended" && p.xr.state().failed.includes("no frame from the headset"));
    await wellAgain(p);
  },
  async "a floor that is never answered"() {
    const p = page({space: (type) => (type === "local-floor" ? never() : Promise.resolve({type}))});
    await p.offer(); p.press(); await p.run(8000);
    is(p, "no ride without the floor", riding(p) && p.xr.state().space === "local");
    is(p, "the log does not say so", p.said("the reference space local-floor: no answer in 5 s"));
  },
  async "no reference space at all"() {
    const p = page({space: never});
    await p.offer(); p.press(); await p.run(12000);
    is(p, "not ended with the step", p.xr.state().state === "ended" && p.xr.state().failed.includes("the reference space local: no answer in 5 s"));
    await wellAgain(p);
  },
  async "an incompatible context whose question stays open"() {
    const p = page({attrs: {xrCompatible: false}, compatible: never, layer() { throw new Error("not compatible"); }});
    await p.offer(); p.press(); await p.run(6000);
    is(p, "the log does not say so", p.said("makeXRCompatible: no answer in 5 s"));
    is(p, "no reason", p.elements["ocw-xr-note"].textContent.includes("not compatible"));
    is(p, "the session was left open", p.sessions[0].over);
    await wellAgain(p);
  },
  async "a context made compatible on the way"() {
    const p = page({layer(q) { if (!q.gl.asked) throw new Error("not compatible"); }});
    await p.offer(); p.press(); await p.run(2000);
    is(p, "no ride", riding(p));
  },
  async "a session that is never granted, then late"() {
    let grant;
    const p = page({session: (make) => new Promise((resolve) => { grant = () => resolve(make()); })});
    await p.offer(); p.press(); await p.run(30000);
    is(p, "no word while it waits", p.said("still waiting for the headset to grant the session"));
    await p.run(31000);
    is(p, "the wait has no end", p.elements["ocw-xr-note"].textContent.includes("requestSession: no answer in 60 s"));
    grant(); await p.run(500);
    is(p, "the late session was left open", p.sessions[0].over);
    await wellAgain(p);
  },
  async "a session that is refused"() {
    const p = page({session: () => Promise.reject(new Error("NotAllowedError"))});
    await p.offer(); p.press(); await p.run(500);
    is(p, "the app was not told", p.events.some((e) => e.startsWith("failed ")));
    await wellAgain(p);
  },
  async "the headset ends the session before its first frame"() {
    const p = page({frames: false});
    await p.offer(); p.press(); await p.run(1000);
    p.sessions[0].end(); await p.run(100);
    is(p, "no reason", p.xr.state().state === "ended" && p.xr.state().failed.includes("before its first frame"));
    await wellAgain(p);
  },
  async "the session's end is never confirmed"() {
    const p = page({frames: false, endSilent: true});
    await p.offer(); p.press(); await p.run(12000);
    is(p, "the flat view did not come back", p.xr.state().state === "ended" && p.said("did not confirm the session's end"));
    await wellAgain(p);
  },
  async "only a new pairing closes the trainer's box"() {
    const p = page({});
    const bridge = {supported: true, code: null, paired: false};
    p.app.devices = () => JSON.stringify({bridge, rider_power_w: 215});
    await p.offer();
    const show = p.elements["ocw-xr-pair-show"], panel = p.elements["ocw-xr-pair"];
    const closed = () => panel.hidden && show["aria-expanded"] === "false";
    const line = p.elements["ocw-xr-pair-state"];
    is(p, "not closed until asked", closed() && show.textContent === "Pair trainer");
    show.onclick();
    is(p, "cannot enter the code", !panel.hidden && show["aria-expanded"] === "true");
    bridge.code = "TEST";
    await p.run(1000);
    is(p, "no pairing state", show.textContent === "Pairing …" && !panel.hidden);
    bridge.paired = true;
    await p.run(2500);
    is(p, "closes before the rider can read the power", !panel.hidden && show.textContent.includes("215 W"));
    await p.run(500);
    is(p, "still open two seconds after pairing", closed() && show.classList.contains("ok"));
    show.onclick(); await p.run(4000);
    is(p, "cannot look at a paired trainer", !panel.hidden);
    Object.assign(bridge, {paired: false, code: null});
    await p.run(1000);
    is(p, "last power or code stays after bridge.stop", show.textContent === "Pair trainer"
      && !show.classList.contains("ok") && !line.textContent.includes("TEST"));
    Object.assign(bridge, {paired: true, code: "NEXT"});
    await p.run(1000);
    bridge.paired = false;
    await p.run(2000);
    bridge.paired = true;
    await p.run(1000);
    is(p, "uses the old pairing's timer", !panel.hidden);
    await p.run(2000);
    is(p, "does not close for the new trainer", closed());
  },
  async "a remembered trainer stays open when asked"() {
    const p = page({});
    p.app.devices = () => JSON.stringify({bridge: {supported: true, paired: true, code: "TEST"}});
    await p.offer();
    p.elements["ocw-xr-pair-show"].onclick();
    await p.run(4000);
    is(p, "an old pairing closed the trainer's box", !p.elements["ocw-xr-pair"].hidden);
  },
  async "the rider leaves and comes back"() {
    const p = page({});
    await p.offer(); p.elements["ocw-xr-pair-show"].onclick(); p.press(); await p.run(2000);
    is(p, "no ride", riding(p));
    p.press(); await p.run(500);
    is(p, "the trainer's box opened by itself", p.elements["ocw-xr-pair"].hidden === true
      && p.elements["ocw-xr-pair-show"]["aria-expanded"] === "false");
    is(p, "leaving looks like a failure", p.xr.state().state === "ended" && !p.xr.state().failed && !p.elements["ocw-xr-note"].textContent);
    await wellAgain(p);
  },
};

(async () => {
  const result = {};
  for (const [name, run] of Object.entries(cases)) {
    try { await run(); result[name] = ""; } catch (e) { result[name] = String(e && e.stack || e); }
  }
  console.log(JSON.stringify(result));
})();
