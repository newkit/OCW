// A headset that leaves the start of a session open, for the WebXR test
// (scripts/test-web-xr.py; spec 14I *A start that hung*). Injected after the
// emulator (iwer), before the page.
//
//   window.ocwFakeStart (before this script):
//     rate: "never"      updateTargetFrameRate() never settles (the Meta
//                        Quest 3 of 2026-12-26, as its log shows it)
//           "refused"    it is refused
//     frames: false      the session delivers no frames (until frames(true))
//     hidden: true       the session starts behind a system dialog: hidden,
//                        without frames (until show())
//   window.ocwStart      {rateAsked, frames(on), show()}
(() => {
  const cfg = window.ocwFakeStart;
  const proto = window.XRSession.prototype;
  let on = cfg.frames !== false, hidden = !!cfg.hidden, held = [];

  const raf = proto.requestAnimationFrame;
  proto.requestAnimationFrame = function (cb) {
    if (on && !hidden) return raf.call(this, cb);
    held.push([this, cb]);
    return 0;
  };
  // What was held comes now – in a session that still runs.
  function release() {
    if (!on || hidden) return;
    const h = held;
    held = [];
    for (const [session, cb] of h) raf.call(session, cb);
  }

  const state = Object.getOwnPropertyDescriptor(proto, "visibilityState").get;
  Object.defineProperty(proto, "visibilityState", {configurable: true, get() { return hidden ? "hidden" : state.call(this); }});

  let current = null;
  const request = navigator.xr.requestSession;
  navigator.xr.requestSession = async function () {
    current = await request.apply(this, arguments);
    return current;
  };

  const start = window.ocwStart = {
    rateAsked: null,
    frames(yes) { on = yes; release(); },
    show() {
      hidden = false;
      current.dispatchEvent(new Event("visibilitychange"));
      release();
    },
  };

  proto.updateTargetFrameRate = function (rate) {
    start.rateAsked = rate;
    return cfg.rate === "refused" ? Promise.reject(new DOMException("not today (the test's headset)", "InvalidStateError"))
      : new Promise(() => {});
  };
})();
