// Look around with the phone (spec 3.2.9): the control beside the
// location button while that one is on, its note, and the orientation
// sensors.
//
// An iPhone gives the sensors only to a click on the page, so the control
// is an element of the page:
//
//   window.ocwLookShow("{...}")   the control and the note
//                                 (ocw_client::look_around::view::View::json;
//                                 no direction)
//   window.ocwLookStop()          the app needs no direction any more
//
// and this file tells the app what happened: ocw.lookEvent(kind, values).
// The sensors are read only while the view is on. Their values go into
// that call and nowhere else: not into the log, the storage, a request or
// a variable of the page. The camera of the phone is never asked for.
(function () {
  "use strict";
  // Only a device held in the hand: a fingers' screen with the sensors'
  // events (a desktop browser has the events too, but nothing in them).
  if (!window.DeviceOrientationEvent || !window.isSecureContext) return;
  if (!(navigator.maxTouchPoints > 0 && window.matchMedia && matchMedia("(pointer: coarse)").matches)) return;
  var on = false, heard = false, waiting = 0, state = {}, button = null, card = null, reset = null, before = "";

  function tell(kind, values) {
    if (window.ocw && window.ocw.lookEvent) window.ocw.lookEvent(kind, new Float64Array(values || []));
  }
  // 90: the phone's top edge to the left. iPhones and Android phones both
  // have the old number; the new one is for the others.
  function turned() {
    if (typeof window.orientation === "number") return window.orientation;
    return window.screen && screen.orientation ? screen.orientation.angle || 0 : 0;
  }
  function turn(e) {
    if (!on || typeof e.alpha !== "number" || typeof e.beta !== "number" || typeof e.gamma !== "number") return;
    heard = true;
    var absolute = e.type === "deviceorientationabsolute" || e.absolute === true;
    var compass = typeof e.webkitCompassHeading === "number" ? e.webkitCompassHeading : NaN;
    var sure = typeof e.webkitCompassAccuracy === "number" ? e.webkitCompassAccuracy : NaN;
    // (An iPhone's own angles never count from north.)
    tell("turn", [e.alpha, e.beta, e.gamma, absolute && compass !== compass ? 1 : 0, compass, sure, turned()]);
  }
  function listen() {
    heard = false;
    if (!("ondeviceorientationabsolute" in window)) {
      addEventListener("deviceorientation", turn);
      return;
    }
    // With a compass; without one it stays silent, and the other event
    // still tells the turns.
    addEventListener("deviceorientationabsolute", turn);
    waiting = setTimeout(function () {
      if (!on || heard) return;
      removeEventListener("deviceorientationabsolute", turn);
      addEventListener("deviceorientation", turn);
    }, 1200);
  }
  function stop() {
    on = false;
    clearTimeout(waiting);
    removeEventListener("deviceorientation", turn);
    removeEventListener("deviceorientationabsolute", turn);
  }
  function tap() {
    if (on) {
      stop();
      tell("off");
      return;
    }
    on = true;
    tell("on");
    var ask = window.DeviceOrientationEvent.requestPermission;
    if (typeof ask !== "function") {
      listen();
      return;
    }
    // In the click itself: no wait before it, or the iPhone says no.
    var asked;
    try { asked = ask.call(window.DeviceOrientationEvent); } catch (e) { asked = Promise.reject(e); }
    Promise.resolve(asked).then(function (answer) {
      if (!on) return;
      if (answer === "granted") listen();
      else tell("denied");
    }, function () {
      if (on) tell("denied");
    });
  }

  var css = "#ocw-look,#ocw-look-reset{position:fixed;box-sizing:border-box;margin:0;padding:0;display:flex;"
    + "align-items:center;justify-content:center;border:0;cursor:pointer;color:rgba(255,255,255,.95);"
    + "background:rgba(0,0,0,.4);box-shadow:inset 0 0 0 1.5px rgba(255,255,255,.48);touch-action:manipulation;"
    + "-webkit-tap-highlight-color:transparent;-webkit-user-select:none;user-select:none}"
    + "#ocw-look[hidden],#ocw-look-reset[hidden],#ocw-look-card[hidden]{display:none}"
    + "#ocw-look svg{display:block;width:28px;height:28px;fill:none;stroke:currentColor;stroke-width:2.2;"
    + "stroke-linecap:round;stroke-linejoin:round}"
    + "#ocw-look[aria-pressed=true]{color:#7cc0ff;background:rgba(10,60,130,.7);box-shadow:inset 0 0 0 1.5px #7cc0ff}"
    + "#ocw-look:active,#ocw-look-reset:active{background:rgba(0,0,0,.65)}"
    + "#ocw-look:focus-visible,#ocw-look-reset:focus-visible,#ocw-look-card button:focus-visible"
    + "{outline:2px solid #88c0d0;outline-offset:1px}"
    + "#ocw-look-reset{height:44px;padding:0 14px;border-radius:10px;font:15px system-ui,sans-serif;white-space:nowrap}"
    + "#ocw-look-card{position:fixed;box-sizing:border-box;left:50%;transform:translateX(-50%);display:flex;gap:10px;"
    + "align-items:center;width:min(400px,calc(100% - 24px - var(--safe-left,0px) - var(--safe-right,0px)));"
    + "padding:8px 8px 8px 14px;border-radius:10px;background:rgba(14,21,31,.94);color:#e5e9f0;"
    + "font:15px/1.35 system-ui,sans-serif;box-shadow:0 4px 18px rgba(0,0,0,.45);touch-action:manipulation}"
    + "#ocw-look-card p{margin:0;flex:1}"
    + "#ocw-look-card button{flex:none;min-width:52px;min-height:44px;border:0;border-radius:8px;font:inherit;"
    + "color:#e5e9f0;background:rgba(76,86,106,.75);cursor:pointer}"
    + "html[data-scene=workshop] #ocw-look,html[data-scene=workshop] #ocw-look-reset,"
    + "html[data-scene=workshop] #ocw-look-card{display:none!important}"
    + "#ocw-status:not([hidden])~#ocw-look,#ocw-status:not([hidden])~#ocw-look-reset,"
    + "#ocw-status:not([hidden])~#ocw-look-card{visibility:hidden}";

  function focusRide() {
    var c = document.getElementById("ocw-canvas");
    if (c) c.focus();
  }
  function make() {
    var s = document.createElement("style");
    s.textContent = css;
    document.head.appendChild(s);
    button = document.createElement("button");
    button.id = "ocw-look";
    button.type = "button";
    button.hidden = true;
    // Our own drawing: a phone that turns, with the world in it.
    button.innerHTML = '<svg viewBox="0 0 28 28" aria-hidden="true"><rect x="9" y="4" width="10" height="20" rx="2.2"/>'
      + '<path d="M9.5 18l3-4 2.5 2.5 1.5-1.5 2 3"/><path d="M5.5 9.5C2.8 12 2.8 16 5.5 18.5M22.5 9.5c2.7 2.5 2.7 6.5 0 9"/></svg>';
    button.onclick = function () { tap(); focusRide(); };
    reset = document.createElement("button");
    reset.id = "ocw-look-reset";
    reset.type = "button";
    reset.hidden = true;
    reset.textContent = "Back to the compass";
    reset.onclick = function () { tell("reset"); focusRide(); };
    card = document.createElement("section");
    card.id = "ocw-look-card";
    card.hidden = true;
    card.setAttribute("role", "status");
    card.setAttribute("aria-label", "Look around");
    card.innerHTML = '<p></p><button type="button">OK</button>';
    card.querySelector("button").onclick = function () { tell("read"); focusRide(); };
    var next = document.getElementById("ocw-type-bar");
    [button, reset, card].forEach(function (e) { next.parentNode.insertBefore(e, next); });
    show();
    setInterval(place, 250);
    addEventListener("resize", place);
  }
  function rect(id) {
    var e = document.getElementById(id);
    if (!e || e.hidden) return null;
    var r = e.getBoundingClientRect();
    return r.width && getComputedStyle(e).visibility !== "hidden" ? r : null;
  }
  // Under the location button, below that one's card while it shows; the
  // own note below both.
  function place() {
    if (!button) return;
    var here = rect("ocw-here"), above = rect("ocw-here-card");
    var hide = !here || !state.offered || !(window.ocw && window.ocw.lookEvent);
    if (button.hidden !== hide) button.hidden = hide;
    reset.hidden = hide || !state.on || !state.corrected;
    card.hidden = hide || !state.note;
    if (hide) return;
    var size = Math.max(44, Math.round(here.height)), top = Math.round((above ? above.bottom : here.bottom) + 8);
    var left = Math.round(Math.max(8, Math.min(here.left + (here.width - size) / 2, innerWidth - size - 8)));
    var look = [size, top, left].join();
    if (look === before) return;
    before = look;
    var b = button.style, r = reset.style, right = left + size / 2 > innerWidth / 2;
    b.width = b.height = size + "px";
    b.borderRadius = Math.round(size / 4.4) + "px";
    b.left = left + "px";
    b.top = r.top = top + "px";
    r.height = size + "px";
    r.left = right ? "" : left + size + 8 + "px";
    r.right = right ? innerWidth - left + 8 + "px" : "";
    card.style.top = top + size + 8 + "px";
  }
  function show() {
    if (!button) return;
    var label = state.label || "Look around with the phone";
    button.setAttribute("aria-label", label);
    button.title = label;
    button.setAttribute("aria-pressed", String(!!state.on));
    card.querySelector("p").textContent = state.note || "";
    place();
  }

  window.ocwLookShow = function (json) {
    try { state = JSON.parse(json); } catch (e) { return; }
    show();
  };
  window.ocwLookStop = stop;
  // Closed, or kept for "back": nothing goes on.
  addEventListener("pagehide", function () {
    if (!on) return;
    stop();
    tell("off");
  });
  if (document.readyState === "loading") addEventListener("DOMContentLoaded", make);
  else make();
})();
