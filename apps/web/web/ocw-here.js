// Where I am (spec 3.2.9): the location button of the ride's button row,
// its note and its question.
//
// The browser gives the location only to a click on the page, so the
// button is an element of the page like the Devices button; the app says
// where its slot in the row is (apps/web/src/console_button.rs):
//
//   window.ocwHereRow("{...}")      the row, or "null" (no row: the button
//                                   stands beside the Devices button)
//   window.ocwHereShow("{...}")     the icon's state, the note, the question
//                                   (ocw_client::here::Here::json; no place)
//   window.ocwHereStop()            the app needs no location any more
//
// and this file tells the app what happened: ocw.hereEvent(kind, lat, lon,
// accuracy). The place goes from the browser's answer into that call and
// nowhere else: not into the log, the address, the storage, a request or
// a variable of the page. Nothing is asked before the click; the second
// click and closing the page end it.
(function () {
  "use strict";
  // On HTTP the browser can withhold the API entirely. Keep the button
  // there so the tap can still explain how to use HTTPS.
  if (window.isSecureContext && !navigator.geolocation) return;
  var row = null, watch = null, generation = 0, state = {state: "off"}, button = null, card = null, before = "";

  function tell(kind, c) {
    if (!window.ocw || !window.ocw.hereEvent) return;
    window.ocw.hereEvent(kind, c ? c.latitude : 0, c ? c.longitude : 0, c ? c.accuracy : 0);
  }
  function stop() {
    // A previous watch may have a callback queued even after clearWatch.
    generation++;
    if (watch !== null) navigator.geolocation.clearWatch(watch);
    watch = null;
    if (window.ocwLookStop) window.ocwLookStop();
  }
  function tap() {
    if (watch !== null) {
      stop();
      tell("off");
      return;
    }
    tell("on");
    if (!window.isSecureContext) {
      tell("insecure");
      return;
    }
    // In the click itself: no wait before it, or the browser does not ask.
    var mine = ++generation;
    try {
      watch = navigator.geolocation.watchPosition(
        function (p) {
          if (generation !== mine) return;
          var c = p && p.coords;
          // Do not let a missing reading become (0, 0) in the numeric bridge.
          if (c && [c.latitude, c.longitude, c.accuracy].every(Number.isFinite)) tell("fix", c);
          else tell("none");
        },
        function (e) { if (generation === mine) tell(e.code === 1 ? "denied" : "none"); },
        {enableHighAccuracy: true, timeout: 20000, maximumAge: 10000});
    } catch (e) {
      tell("denied");
    }
  }

  var css = "#ocw-here{position:fixed;box-sizing:border-box;margin:0;padding:0;display:flex;align-items:center;"
    + "justify-content:center;width:36px;height:36px;border:0;border-radius:8px;cursor:pointer;overflow:hidden;"
    + "--line:rgba(255,255,255,.48);background:rgba(0,0,0,.24);color:rgba(255,255,255,.9);"
    + "box-shadow:inset 0 0 0 1.5px var(--line);touch-action:manipulation;-webkit-tap-highlight-color:transparent;"
    + "-webkit-user-select:none;user-select:none}"
    + "#ocw-here[hidden],#ocw-here-card[hidden],#ocw-here-card [hidden]{display:none}"
    + "html.ocw-here-active #ocw-screen-tip{visibility:hidden}"
    + "#ocw-here svg{display:block;flex:none;width:22px;height:22px;fill:none;stroke:currentColor;stroke-width:2.5;"
    + "stroke-linecap:round;stroke-linejoin:round}"
    + "#ocw-here .dot{fill:currentColor;stroke:none}#ocw-here .no{display:none}"
    + "#ocw-here:active{background:rgba(0,0,0,.6)}#ocw-here:focus-visible{outline:2px solid #88c0d0;outline-offset:1px}"
    + "@media (hover:hover){#ocw-here:hover{--line:rgba(255,255,255,.75)}}"
    + "#ocw-here[data-state=on]{color:#7cc0ff;--line:#7cc0ff;background:rgba(10,60,130,.55)}"
    + "#ocw-here[data-state=refused]{color:#ebcb8b}#ocw-here[data-state=refused] .no{display:inline}"
    + "#ocw-here[data-state=refused] .dot{display:none}"
    + "#ocw-here[data-state=searching]{color:#7cc0ff}#ocw-here[data-state=searching] svg{animation:ocw-here 1.2s ease-in-out infinite}"
    + "@keyframes ocw-here{50%{opacity:.35}}"
    + "@media (prefers-reduced-motion:reduce){#ocw-here[data-state=searching] svg{animation:none;stroke-dasharray:3 4}}"
    // Hidden controls cannot start a watch. Keep a visible way to stop one.
    + "html.ocw-controls-hidden #ocw-here:not(.in-row):not(:focus-visible):is([data-state=off],[data-state=refused])"
    + "{opacity:0;pointer-events:none}"
    + "html[data-scene=workshop] #ocw-here,html[data-scene=workshop] #ocw-here-card{display:none!important}"
    + "#ocw-status:not([hidden])~#ocw-here,#ocw-status:not([hidden])~#ocw-here-card{visibility:hidden}"
    + "#ocw-here-card{position:fixed;box-sizing:border-box;left:50%;transform:translateX(-50%);"
    + "width:min(400px,calc(100% - 24px - var(--safe-left,0px) - var(--safe-right,0px)));padding:12px 14px;"
    + "border-radius:10px;background:#0e151f;color:#e5e9f0;font:15px/1.4 system-ui,sans-serif;"
    + "box-shadow:0 4px 18px rgba(0,0,0,.45);overflow-y:auto;touch-action:manipulation}"
    + "#ocw-here-card b{display:block;margin-bottom:4px;font-size:16px}"
    + "#ocw-here-card p{margin:0}"
    + "#ocw-here-card div{display:flex;flex-wrap:wrap;gap:8px;margin-top:10px}"
    + "#ocw-here-card[role=status]:not([hidden]){display:flex;align-items:center;gap:10px;padding:8px 8px 8px 14px}"
    + "#ocw-here-card[role=status] p{flex:1}#ocw-here-card[role=status] div{flex:none;margin:0}"
    + "#ocw-here-card button{flex:1 1 auto;min-height:44px;padding:0 14px;border:0;border-radius:8px;"
    + "font:inherit;color:#e5e9f0;background:rgba(76,86,106,.75);cursor:pointer}"
    + "#ocw-here-card button.yes{background:#1f6fd0;color:#fff}"
    + "#ocw-here-card button:focus-visible{outline:2px solid #88c0d0;outline-offset:1px}";

  function make() {
    var s = document.createElement("style");
    s.textContent = css;
    document.head.appendChild(s);
    button = document.createElement("button");
    button.id = "ocw-here";
    button.setAttribute("data-ride-control", "");
    button.type = "button";
    button.hidden = true;
    // Our own drawing: the sight of a map's location button.
    button.innerHTML = '<svg viewBox="0 0 28 28" aria-hidden="true"><circle cx="14" cy="14" r="7.5"/>'
      + '<circle class="dot" cx="14" cy="14" r="3"/><path d="M14 2.5v4M14 21.5v4M2.5 14h4M21.5 14h4"/>'
      + '<path class="no" d="M5 5l18 18"/></svg>';
    button.onclick = function (e) {
      if (!e.isTrusted) return;
      tap();
      focusRide();
    };
    card = document.createElement("section");
    card.id = "ocw-here-card";
    card.setAttribute("data-ride-control", "");
    card.hidden = true;
    card.innerHTML = '<b></b><p></p><div><button type="button" class="yes"></button>'
      + '<button type="button" class="no"></button></div>';
    card.querySelector(".yes").onclick = function () { tell("yes"); focusRide(); };
    card.querySelector(".no").onclick = function () { tell(state.question ? "no" : "read"); focusRide(); };
    // The card over the page's notes and tips, under its full screens.
    var next = document.getElementById("ocw-type-bar"), over = document.getElementById("ocw-safe-probe");
    next.parentNode.insertBefore(button, next);
    over.parentNode.insertBefore(card, over);
    show();
    // Outside the row, follow Devices. The phone control observes this
    // button at the same DOM depth. Changing its size during resize
    // delivery can trigger a loop error, so write on the next frame.
    var observer = new ResizeObserver(function () {
      if (!row) requestAnimationFrame(place);
    });
    ["ocw-devices-show", "ocw-devices", "ocw-status"].forEach(function (id) {
      var e = document.getElementById(id);
      if (e) observer.observe(e);
    });
    addEventListener("resize", place);
    addEventListener("ocw-junction", place);
  }
  function focusRide() {
    var c = document.getElementById("ocw-canvas");
    if (c) c.focus();
  }
  function shown(id) {
    var e = document.getElementById(id);
    if (!e || e.hidden) return null;
    var r = e.getBoundingClientRect();
    // The junction check temporarily hides neighbours without moving them.
    // Their previous marks are still present as the choice disappears.
    return r.width && (e.hasAttribute("data-junction-aside")
      || getComputedStyle(e).visibility !== "hidden") ? r : null;
  }
  // In landscape the ride data stands beside the row and can be taller
  // than the buttons. Keep the notes and Reset view below it.
  window.ocwHereBelow = function (bottom) {
    if (window.ocw && window.ocw.hudLayout) {
      try {
        var panel = JSON.parse(window.ocw.hudLayout() || "{}").top_panel;
        if (panel) return Math.max(bottom, panel[1] + panel[3]);
      } catch (e) { /* The app is still opening. */ }
    }
    return bottom;
  };
  // The button in its slot, or (a mouse and a keyboard: no row) left of the
  // Devices button at the bottom right; the card under it, else over it.
  function place() {
    if (!button) return;
    var at = row && row.here, s = button.style, k = row ? row.scale : 1;
    var ready = !!(window.ocw && window.ocw.hereEvent);
    var beside = row ? null : shown("ocw-devices-show") || shown("ocw-devices");
    var hide = !ready || (row ? !at || row.covered : !beside);
    if (button.hidden !== hide) button.hidden = hide;
    var look = "";
    if (at) {
      var h = at[3] - at[1], icon = Math.min(28 * k, h - 4 * k - 4);
      look = "left:" + at[0] + "px;top:" + at[1] + "px;width:" + (at[2] - at[0]) + "px;height:" + h
        + "px;border-radius:" + 10 * k + "px;box-shadow:inset 0 0 0 " + 2 * k + "px var(--line)|" + icon;
    } else if (beside) {
      look = "right:" + Math.round(innerWidth - beside.left + 8) + "px;bottom:"
        + Math.round(Math.max(0, innerHeight - beside.bottom)) + "px|22";
    }
    if (look !== before) {
      before = look;
      var p = look.split("|");
      s.cssText = p[0];
      var svg = button.querySelector("svg").style;
      svg.width = svg.height = p[1] ? p[1] + "px" : "";
      button.classList.toggle("in-row", !!at);
    }
    if (card.hidden) return;
    var bottom = at ? at[3] : row ? 120 : 0, c = card.style;
    if (bottom) {
      bottom = window.ocwHereBelow(bottom);
      c.top = bottom + 8 + "px";
      c.bottom = "";
      c.maxHeight = "calc(100% - " + (bottom + 20) + "px - var(--safe-bottom, 0px))";
    } else {
      c.top = "";
      c.bottom = (beside ? Math.round(innerHeight - beside.top + 10) : 80) + "px";
      c.maxHeight = Math.max(80, (beside ? beside.top : innerHeight - 70) - 22) + "px";
    }
  }
  function show() {
    if (!button) return;
    var label = state.label || "Show where I am", q = state.question;
    button.dataset.state = state.state;
    button.setAttribute("aria-label", label);
    button.title = label;
    button.setAttribute("aria-pressed", String(state.state === "on"));
    var text = q ? q.text : state.note || "";
    card.hidden = !text;
    // Keep the fullscreen hint's size for the page's layout, but keep
    // it off the notice, the pin and the phone view.
    document.documentElement.classList.toggle("ocw-here-active", !!text || state.state === "on");
    card.setAttribute("role", q ? "alertdialog" : "status");
    card.setAttribute("aria-label", q ? q.title : "Where I am");
    var b = card.querySelector("b"), yes = card.querySelector(".yes"), no = card.querySelector(".no");
    b.textContent = q ? q.title : "";
    b.hidden = !q;
    card.querySelector("p").textContent = text;
    yes.hidden = !q;
    yes.textContent = q ? q.yes : "";
    no.textContent = q ? q.no : "OK";
    place();
  }

  window.ocwHereRow = function (json) {
    try { row = JSON.parse(json); } catch (e) { row = null; }
    place();
  };
  window.ocwHereShow = function (json) {
    try { state = JSON.parse(json); } catch (e) { return; }
    show();
  };
  window.ocwHereStop = stop;
  // Closed, or kept for "back": nothing goes on.
  addEventListener("pagehide", function () {
    if (watch === null) return;
    stop();
    tell("off");
  });
  if (document.readyState === "loading") addEventListener("DOMContentLoaded", make);
  else make();
})();
