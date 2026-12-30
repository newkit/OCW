// The choice at a junction is never covered (spec 2.2.1): the page's part.
//
// The app draws the arrows into the canvas, and every HTML element of the
// page lies over it. While the arrows show the app says where, in CSS px
// (apps/web/src/junction_box.rs, every frame):
//
//   window.ocwJunction("[left,top,right,bottom]")   the choice shows there
//   window.ocwJunction("null")                      it does not (any more)
//
// Then whatever of the page would touch that box – or take a tap there
// unseen – is hidden until the choice is over. There is no list of
// elements here: the page is walked from the body, so a new notice, button
// or panel makes way without anybody thinking of it. Only the canvas stays,
// and a screen of its own (painted over the whole window: loading, an
// error, the start page).
//
// An element that has a better place to go moves there first: on the
// window's "ocw-junction" event or with the CSS variable
// --junction-bottom, the height from the window's lower edge up to 8 px
// above the choice (0px: none). window.ocwJunction.box is the choice's box,
// window.ocwJunction.top its upper edge in CSS px (null: none).
//
// An app that stops calling (a crash, a hidden tab) holds nothing back:
// after QUIET_MS everything is there again.
(function () {
  "use strict";
  var MARK = "data-junction-aside", QUIET_MS = 1500, TICK_MS = 100, SCREEN = 0.98;
  var box = null, told = "null", heard = 0, timer = 0, watch = null, due = false, waiting = false;

  // Computed colours: "rgba(r, g, b, a)" or "name(... / a)"; without an
  // alpha they are opaque ("rgb(204, 0, 0)").
  function clear(colour) {
    return !colour || colour === "transparent" || /(^rgba\(.*,|\/)\s*0(\.0+)?%?\s*\)$/.test(colour);
  }
  // Something drawn by ::before or ::after.
  function pseudo(e, which) {
    return !/^(none|normal|)$/.test(getComputedStyle(e, which).content);
  }
  // Whether the element itself draws something (its children aside).
  function paints(e, cs) {
    if (/^(IMG|CANVAS|SVG|VIDEO|IFRAME|INPUT|TEXTAREA|SELECT|BUTTON|OBJECT|PROGRESS|HR)$/i.test(e.tagName)) return true;
    if (!clear(cs.backgroundColor) || cs.backgroundImage !== "none" || cs.boxShadow !== "none") return true;
    if (cs.outlineStyle !== "none" && parseFloat(cs.outlineWidth) > 0 && !clear(cs.outlineColor)) return true;
    var sides = ["Top", "Right", "Bottom", "Left"];
    for (var i = 0; i < 4; i++) {
      if (parseFloat(cs["border" + sides[i] + "Width"]) > 0 && !clear(cs["border" + sides[i] + "Color"])) return true;
    }
    for (var n = e.firstChild; n; n = n.nextSibling) {
      if (n.nodeType === 3 && n.data.trim()) return true;
    }
    return pseudo(e, "::before") || pseudo(e, "::after");
  }
  function touches(r) {
    return r.right > box[0] + 0.5 && r.left < box[2] - 0.5 && r.bottom > box[1] + 0.5 && r.top < box[3] - 0.5;
  }
  function walk(e, seen, found) {
    if (e.id === "ocw-canvas" || /^(SCRIPT|STYLE|LINK|TEMPLATE|NOSCRIPT)$/.test(e.tagName)) return;
    var cs = getComputedStyle(e);
    if (cs.display === "none") return;
    var r = e.getBoundingClientRect(), here = touches(r);
    seen = seen && parseFloat(cs.opacity) > 0;
    if (r.width && r.height && cs.visibility === "visible") {
      var whole = r.width >= SCREEN * innerWidth && r.height >= SCREEN * innerHeight;
      var drawn = seen && (here || whole) && paints(e, cs);
      if (drawn && whole) return;
      if (here && (drawn || cs.pointerEvents !== "none")) {
        found.push(e);
        return;
      }
    }
    // A clipping box shows nothing outside itself.
    if (!here && r.width && cs.overflowX !== "visible" && cs.overflowY !== "visible") return;
    for (var c = e.firstElementChild; c; c = c.nextElementSibling) walk(c, seen, found);
  }
  function release() {
    var old = document.querySelectorAll("[" + MARK + "]");
    for (var i = 0; i < old.length; i++) old[i].removeAttribute(MARK);
  }
  function look() {
    due = false;
    release();
    if (!box || !document.body) return;
    var found = [];
    for (var c = document.body.firstElementChild; c; c = c.nextElementSibling) walk(c, true, found);
    found.forEach(function (e) { e.setAttribute(MARK, ""); });
  }
  // Before the next picture, once for many changes.
  function soon() {
    if (due) return;
    due = true;
    Promise.resolve().then(look);
  }
  function tick() {
    if (performance.now() - heard <= QUIET_MS) { look(); return; }
    // A long frame can hold up this timer as well. A visible app gets
    // one chance to draw again before we declare it stopped. A hidden
    // tab may never get another animation frame.
    if (document.hidden) { told = ""; set(null); return; }
    if (waiting) return;
    waiting = true;
    var last = heard;
    requestAnimationFrame(function () {
      waiting = false;
      if (box && heard === last) { told = ""; set(null); }
    });
  }
  function set(next) {
    box = next;
    window.ocwJunction.box = box;
    window.ocwJunction.top = box ? box[1] : null;
    var up = box ? Math.max(0, Math.round(innerHeight - box[1] + 8)) : 0;
    document.documentElement.style.setProperty("--junction-bottom", up + "px");
    if (box && !timer) {
      timer = setInterval(tick, TICK_MS);
      watch = new MutationObserver(soon);
      watch.observe(document.body, {childList: true, subtree: true, attributes: true,
        attributeFilter: ["hidden", "style", "class"]});
    } else if (!box && timer) {
      clearInterval(timer);
      timer = 0;
      watch.disconnect();
    }
    // Who has another place moves, the rest is hidden.
    window.dispatchEvent(new Event("ocw-junction"));
    look();
  }
  window.ocwJunction = function (json) {
    heard = performance.now();
    if (json === told) return;
    told = json;
    var b = null;
    try { b = JSON.parse(json); } catch (e) { b = null; }
    set(Array.isArray(b) && b.length === 4 && document.body ? b : null);
  };
  window.ocwJunction.box = window.ocwJunction.top = null;
  addEventListener("resize", function () { if (box) set(box); });
  var s = document.createElement("style");
  s.textContent = "[" + MARK + "],[" + MARK + "] *{visibility:hidden!important;pointer-events:none!important}";
  document.head.appendChild(s);
})();
