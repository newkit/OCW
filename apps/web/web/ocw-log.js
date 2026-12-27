// The page log (spec 14 Phase 10, 10G *The page log*): what a rider on a
// phone without a computer can see and send when the app fails – on an
// iPhone Safari's console needs a Mac and a cable, on Android
// chrome://inspect a computer.
//
// This is the page's FIRST script (index.html loads it before every other
// one), so it captures from the very first line, before the wasm loads:
// every console.log / info / warn / error / debug (the Rust side's lines
// too: Bevy's tracing-wasm writes "%cINFO%c file.rs:12 %cmessage" with
// console.log, its panic hook console.error), uncaught errors (message,
// file:line:column, the stack), failed script / image loads, unhandled
// promise rejections, CSP violations and the page's life (hidden / shown,
// pagehide, online / offline), and every 15 s the memory while the app
// runs. The capture is a cheap ring buffer of the last LIMIT lines; it is
// also kept in sessionStorage (this tab, survives a reload – also the one
// iOS makes after it killed the page), so the next load shows the previous
// page load's log.
//
// What the log costs (spec 14 Phase 10, 10G *The log's own cost*; the
// iPhone whose page died 292 s into a ride, 2026-12-26: the whole log,
// 370,000 characters by then, was written again every 1.5 s): it is stored
// in pieces of about PIECE_MAX characters. A save writes only the piece
// that grows, the full ones stay as they are; past STORE_MAX the oldest
// pieces go – never the first one (the browser, the build, the options) –
// and of those that go the errors and warnings stay (KEPT_MAX; more than
// that: the ones that say the same again go first). The next load takes
// the pieces where they lie, nothing is copied.
//
// A flood of one error or warning (Bevy wrote the same one in nearly every
// frame of a street with lamps at night: 596 of 841 stored lines) must not
// push the others out: after REPEAT_FIRST times the same words are only
// counted, one line every REPEAT_MS says how often they came again.
//
// The early log (spec 14 Phase 10, 10G *Bisecting a phone's crash*; the
// iPhone that lost the page 2 s into the first frames, 2026-11-27): for
// the first EARLY_MS every line is written to sessionStorage at once
// (synchronously – the last line before a kill survives), the first
// FRAMES_LOGGED frames are logged with their time (and every long one
// after), the memory is sampled every 100 ms (wasm, the JS heap where the
// browser has performance.memory) and logged when it moved by 1 MB or a
// second passed, and each sample goes to its own small key (KEY_PULSE): the
// next load says when the page last showed a sign of life. The app's
// pipeline compiles (name, ms) come as its own lines.
//
// The signs of life go on through the ride (BEAT_MS): the time, the wasm
// memory, the renderer's GPU memory and the frames a second of the last
// two minutes in the same small key, so the load after a death shows how
// the ride ran up to it.
//
// The world load's stages (10G: the iPhone that closed the page while a
// world's base was decoded, 2026-11-27): every "world load: …" line of the
// app (each with the wasm memory and the heap) is also kept at once in its
// own small key (KEY_STAGES, at any time, not only in the early log) and
// pulses; the next load adds the stages its saved log missed and names the
// last one in the title of "the page load before".
//
// The panel is built only when it is shown:
//   ?log=1 in the address, or five quick taps on the version stamp (bottom
//   right corner) or on the start page's build line; the panel's Hide ends
//   it (a reload keeps it open until then: sessionStorage);
//   "Show log", offered by itself when the page shows an error (the
//   status's class "error": too old, no WebGPU / WebGL 2, the module did
//   not load, a renderer failure, the ride stopped after crashes) or the
//   loading screen stays for 45 s (that offer goes when the ride shows, an
//   error's stays).
// Its buttons are icons that stand in one line with the ride's top-left
// row (☰, the eye, the console button), on from the console button and
// drawn like it: copy (the clipboard, else the text selected for the
// phone's own Copy), share (the share sheet: a .txt file, else the text),
// download (.txt), clear, and hide / show the log's text (kept for the
// page session). The row is the app's: it says where it is
// (ocwLog.reserve), and the console button closes the log. They are HTML
// all the same: copy and share need a real tap in the page, and they must
// work while the app is not there. Without a row – before the app draws
// it, on a desktop, after a crash – they stand at the page's edge with a
// close button of their own; they get that button in the row too when the
// app stops answering.
//
//   window.ocwLog.lines()        this page load's lines (strings)
//   window.ocwLog.tail(n, back)  JSON: the n lines ending `back` before the
//                                newest, with the counts (the panel in VR)
//   window.ocwLog.previous()     {started, ended, stage, lines} of the load before, or null
//   window.ocwLog.stages()       this load's world load stage lines
//   window.ocwLog.report()       Promise → the whole text (header, previous, this load)
//   window.ocwLog.header()       Promise → the environment header
//   window.ocwLog.show() / hide() / offer(why) / clear()
//   window.ocwLog.reserve(json)  the app's button row (or "null"); alive()
//                                every frame: the app answers
//   window.ocwLog.state()        JSON for the tests
//   window.ocwLog.scrub(text)    the redaction (tests)
//
// Old browsers must reach the log too ("this browser is too old"): plain
// ES2017 only – no optional chaining, no ??, no class fields.
(function () {
  "use strict";
  if (window.ocwLog) return;
  var LIMIT = 2000;
  var LINE_MAX = 4000;
  // Each page load's stored log stays below this many characters, in
  // pieces of about PIECE_MAX (a save writes one of them), with at most
  // KEPT_MAX characters of the errors and warnings of the pieces dropped.
  var STORE_MAX = 150000;
  var PIECE_MAX = 4000;
  var KEPT_MAX = 12000;
  var REPEAT_FIRST = 3;
  var REPEAT_MS = 10000;
  var KEY_RUN = "ocw.log.run";
  var KEY_PREV = "ocw.log.prev";
  // A piece: KEY_PIECE + the load's id + "." + its number; the lines
  // between RS.
  var KEY_PIECE = "ocw.log.p.";
  var RS = "\u001e";
  var KEY_SHOW = "ocw.log.show";
  var KEY_SIZE = "ocw.log.size";
  var KEY_PULSE = "ocw.log.pulse";
  var KEY_STAGES = "ocw.log.stages";
  var STAGES_MAX = 150;
  var STAGE = /world load: /;
  var stages = [];
  var EARLY_MS = 15000;
  var FRAMES_LOGGED = 30;
  var BEAT_MS = 5000;
  var BEATS = 24;
  var t0 = (window.performance && performance.timeOrigin) || Date.now();
  var now = function () { return window.performance && performance.now ? performance.now() : Date.now() - t0; };
  var started = new Date(t0).toISOString();
  var lines = [];
  var dropped = 0;
  // The lines not in a piece yet (at most the buffer's: no storage).
  var unsaved = [];
  var listeners = [];
  var storage = (function () { try { return window.sessionStorage; } catch (e) { return null; } })();
  var sget = function (k) { try { return storage ? storage.getItem(k) : null; } catch (e) { return null; } };
  var sset = function (k, v) { try { if (storage) storage.setItem(k, v); return true; } catch (e) { return false; } };
  var sdel = function (k) { try { if (storage) storage.removeItem(k); } catch (e) { /* none */ } };

  // Secrets never go into the log: tokens, the bridge's pairing code, a
  // sign-in code, the rider's name in the address.
  var SECRET_KEYS = /^(access_token|refresh_token|id_token|token|client_secret|secret|password|pass|auth|key|api_key|code|state|bridge|name|session|sig|signature)$/i;
  function scrub(text) {
    return String(text)
      .replace(/\b(access_token|refresh_token|id_token|client_secret|password|secret|api_key|token)(["']?\s*[:=]\s*["']?)(?!\(hidden\))[^"'&\s,;})]+/gi, "$1$2(hidden)")
      .replace(/([?&#](?:code|state|bridge|name)=)(?!\(hidden\))[^&#\s"']+/gi, "$1(hidden)")
      // The app's tracing fields: "name = Ada Rider;" (the rider's name).
      .replace(/\b(name|display_name|email) = (?!\(hidden\))[^;\n]+;/g, "$1 = (hidden);")
      .replace(/\b(Bearer|Basic)\s+[A-Za-z0-9._~+\/=-]{8,}/g, "$1 (hidden)")
      // The build machine's home folder in the app's source paths
      // (".../home/NAME/.cargo/registry/src/INDEX/bevy_…" → "cargo:bevy_…").
      .replace(/(?:\/(?:home|Users)\/[^\/\s]+|[A-Za-z]:\\Users\\[^\\\s]+)\/\.cargo\/registry\/src\/[^\/\s]+\//g, "cargo:")
      .replace(/\/(home|Users)\/[^\/\s]+\//g, "~/")
      .replace(/[A-Za-z]:\\Users\\[^\\\s]+\\/g, "~\\");
  }
  function query() {
    var out = [];
    try {
      new URLSearchParams(location.search).forEach(function (v, k) {
        out.push(k + "=" + (SECRET_KEYS.test(k) ? "(hidden)" : v));
      });
    } catch (e) { return "?"; }
    return out.length ? "?" + out.join("&") : "(none)";
  }

  // console's arguments as one line: "%c" styles dropped (the Rust lines),
  // %s / %d / %i / %f / %o / %O filled in, errors with their stack.
  function str(v) {
    if (typeof v === "string") return v;
    if (v instanceof Error) return (v.stack && v.stack.indexOf(v.message) >= 0 ? v.stack : String(v) + (v.stack ? "\n" + v.stack : ""));
    if (v === null || v === undefined || typeof v !== "object") return String(v);
    try {
      var s = String(v);
      if (s !== "[object Object]") return s;
      return JSON.stringify(v).slice(0, LINE_MAX);
    } catch (e) { return Object.prototype.toString.call(v); }
  }
  function format(args) {
    var a = Array.prototype.slice.call(args);
    var out = "";
    if (typeof a[0] === "string" && a[0].indexOf("%") >= 0) {
      var f = a.shift();
      out = f.replace(/%([csdifoO%])/g, function (m, c) {
        if (c === "%") return "%";
        if (!a.length) return m;
        var v = a.shift();
        if (c === "c") return "\u0001";
        if (c === "d" || c === "i") return String(parseInt(v, 10));
        if (c === "f") return String(Number(v));
        return str(v);
      });
    } else if (a.length) {
      out = str(a.shift());
    }
    for (var i = 0; i < a.length; i++) out += " " + str(a[i]);
    // A style switch between two words keeps them apart (tracing-wasm's
    // "%cINFO%c file.rs:12%cmessage" → "INFO file.rs:12 message").
    return out.replace(/(\S)\u0001+(?=\S)/g, "$1 ").replace(/\u0001/g, "");
  }
  // The Rust side's lines ("INFO crates/x.rs:12 message") keep their level.
  var RUST = /^(ERROR|WARN|INFO|DEBUG|TRACE) /;
  var LEVEL = {error: "E", warn: "W", info: "I", log: "L", debug: "D", uncaught: "!", page: "P"};
  function stamp(ms) {
    var s = (ms / 1000).toFixed(3);
    while (s.length < 8) s = " " + s;
    return "+" + s;
  }
  function add(kind, text) {
    var lv = LEVEL[kind] || "L";
    text = String(text);
    var m = RUST.exec(text);
    if (m) {
      lv = {ERROR: "E", WARN: "W", INFO: "I", DEBUG: "D", TRACE: "D"}[m[1]];
      text = "rs " + text.slice(m[0].length);
      // Bevy's note when a pipeline was tried before a shader library it
      // imports had loaded (spec 10G): it is tried again in a later frame
      // (the app's "pipeline N ok" line follows), not an error.
      if (/has an unresolved import/.test(text)) text += " [not yet loaded – tried again later, see the pipeline lines]";
    }
    if (text.length > LINE_MAX) text = text.slice(0, LINE_MAX) + " … (" + text.length + " characters)";
    if (/[EW!]/.test(lv) && again(lv + " " + text)) return;
    put(lv, text);
  }
  // The errors and warnings since the last REPEAT_MS: {level and words:
  // [times, times only counted]}. again(): this one is only counted.
  var repeats = new Map();
  function again(key) {
    var r = repeats.get(key);
    if (!r) {
      // Many different ones: what comes first is watched.
      if (repeats.size < 200) repeats.set(key, [1, 0]);
      return false;
    }
    if (++r[0] <= REPEAT_FIRST) return false;
    r[1]++;
    return true;
  }
  function tellRepeats() {
    repeats.forEach(function (r, key) {
      if (!r[1]) { repeats.delete(key); return; }
      put(key.charAt(0), key.slice(2) + " [" + r[1] + " times more]");
      r[1] = 0;
    });
  }
  setInterval(tellRepeats, REPEAT_MS);
  function put(lv, text) {
    var line = (stamp(now()) + " " + lv + " " + scrub(text)).split(RS).join(" ");
    lines.push(line);
    unsaved.push(line);
    if (lines.length > LIMIT + 200) {
      dropped += lines.length - LIMIT;
      lines.splice(0, lines.length - LIMIT);
      if (unsaved.length > LIMIT) unsaved.splice(0, unsaved.length - LIMIT);
    }
    // A world load's stage: at once in its own small key (the page may be
    // killed in the next step of the load).
    if (STAGE.test(text)) {
      stages.push(line);
      if (stages.length > STAGES_MAX) stages.splice(0, stages.length - STAGES_MAX);
      sset(KEY_STAGES, JSON.stringify({started: started, lines: stages}));
      pulse();
    }
    // The early log: at once (the page may be killed before a timer).
    if (now() < EARLY_MS) { save(); pulse(); } else dirty();
    for (var i = 0; i < listeners.length; i++) { try { listeners[i](line); } catch (e) { /* the panel */ } }
  }

  // The console, wrapped: the line first, then the browser's own console
  // (the developer tools show this file as the caller; add ocw-log.js to
  // their ignore list for the real one).
  var original = {};
  ["log", "info", "warn", "error", "debug"].forEach(function (k) {
    var f = console[k];
    if (typeof f !== "function") return;
    original[k] = f;
    console[k] = function () {
      try { add(k, format(arguments)); } catch (e) { /* never break a log call */ }
      return f.apply(console, arguments);
    };
  });

  // Uncaught errors (and failed loads of scripts, images, … : the capture
  // phase sees them), unhandled rejections, CSP violations.
  addEventListener("error", function (e) {
    var t = e.target;
    if (t && t !== window && (t.src || t.href)) {
      add("uncaught", "could not load " + (t.tagName || "").toLowerCase() + " " + (t.src || t.href));
      return;
    }
    var where = e.filename ? " (" + e.filename + ":" + (e.lineno || 0) + ":" + (e.colno || 0) + ")" : "";
    var stack = e.error && e.error.stack ? "\n" + e.error.stack : "";
    // "Script error." without a file: the browser hides an error of a
    // script from another origin. The page's own scripts load with
    // crossorigin="anonymous" (their errors show in full), so it is most
    // likely a script the browser itself put into the page (Firefox and
    // Chrome for iOS inject their own), not the app.
    var hidden = /^Script error\.?$/.test(e.message || "") && !e.filename
      ? " (the details are hidden: a script of another origin – on Firefox / Chrome for iOS most likely the browser's own, not the app's)" : "";
    add("uncaught", "uncaught " + (e.message || str(e.error)) + where + hidden + stack);
  }, true);
  addEventListener("unhandledrejection", function (e) {
    add("uncaught", "unhandled promise rejection: " + str(e.reason));
  });
  document.addEventListener("securitypolicyviolation", function (e) {
    add("uncaught", "blocked by the page's security policy: " + e.violatedDirective + " " + (e.blockedURI || ""));
  });
  // The page's life: iOS takes the GPU (and kills pages) in the background.
  document.addEventListener("visibilitychange", function () {
    add("page", "page " + document.visibilityState);
    save();
  });
  addEventListener("pageshow", function (e) {
    if (!e.persisted) return;
    // It lives on: a death from here on is one.
    ended = "";
    add("page", "page shown again from the back/forward cache");
    save();
    saveRun();
  });
  addEventListener("pagehide", function () {
    tellRepeats();
    add("page", "pagehide (a reload, a link or the tab closed)");
    save("closed normally (pagehide at " + stamp(now()).trim() + " s)");
  });
  addEventListener("online", function () { add("page", "online"); });
  addEventListener("offline", function () { add("page", "offline"); });
  document.addEventListener("freeze", function () { add("page", "frozen by the browser"); save(); });
  document.addEventListener("resume", function () { add("page", "resumed"); });
  // The memory every 15 s while the app runs (what it used before the
  // browser closed it), only when it changed by 8 MB or more.
  var lastMem = 0, lastGpu = 0;
  setInterval(function () {
    var wasm = 0;
    try { if (window.ocw && window.ocw.wasmMemory) wasm = window.ocw.wasmMemory(); } catch (e) { wasm = 0; }
    var g = gpuBytes();
    if (!wasm || (Math.abs(wasm - lastMem) < 8 * 1048576 && Math.abs(g - lastGpu) < 8 * 1048576)) return;
    lastMem = wasm;
    lastGpu = g;
    var js = window.performance && performance.memory
      ? ", JS heap " + mb(performance.memory.usedJSHeapSize) + " of " + mb(performance.memory.jsHeapSizeLimit) : "";
    add("page", "memory: wasm " + mb(wasm) + js + gpuText(g));
  }, 15000);
  function mb(b) { return Math.round(b / 1048576) + " MB"; }
  // The GPU memory the renderer allocated (textures and buffers created
  // through it: render targets, depth and shadow maps, meshes, images;
  // window.ocw.gpuAllocated(), 10G) plus the canvas' own buffers (about
  // two colour buffers and a depth buffer of its size, 4 bytes a pixel):
  // an estimate – the browser's GPU process keeps its own share.
  function gpuBytes() {
    var g = 0;
    try { if (window.ocw && window.ocw.gpuAllocated) g = Number(JSON.parse(window.ocw.gpuAllocated()).total || 0); } catch (e) { g = 0; }
    return g;
  }
  function canvasBytes() {
    var c = document.getElementById("ocw-canvas") || document.querySelector("canvas");
    return c && c.width && c.height ? c.width * c.height * 4 * 3 : 0;
  }
  function gpuText(g) {
    if (!g) return "";
    var c = canvasBytes();
    return ", gpu ~" + mb(g + c) + " (renderer " + mb(g) + (c ? ", canvas " + mb(c) : "") + ")";
  }

  // The early log's samples (every 100 ms for EARLY_MS) and frames.
  function wasmBytes() {
    try { if (window.ocw && window.ocw.wasmMemory) return window.ocw.wasmMemory() || 0; } catch (e) { /* not started */ }
    return 0;
  }
  function jsHeap() {
    var pm = window.performance && performance.memory;
    return pm ? pm.usedJSHeapSize : 0;
  }
  var pulseTimer = 0;
  // The last sign of life: one small key, written with every early line
  // and sample and every BEAT_MS of the ride (a few hundred bytes): the
  // time, the memory, the frames, the frames a second since the beat
  // before, and the last BEATS of them ([s, frames a second, wasm MB,
  // renderer's GPU MB]).
  var beats = [], beatAt = 0, beatFrames = 0, fps = null;
  function pulse() {
    if (!storage) return;
    var text = JSON.stringify({started: started, t: Math.round(now()), wasm: wasmBytes(), js: jsHeap(),
      gpu: gpuBytes(), frames: window.ocwFrames || 0, fps: fps, beats: beats,
      last: lines.length ? lines[lines.length - 1].slice(0, 200) : ""});
    write(KEY_PULSE, function () { return text; });
    if (squeezed) { saveRun(); squeezed = false; }
  }
  function beat() {
    // Not on the start page: nothing runs there.
    if (!wasmBytes()) return;
    var t = now(), f = window.ocwFrames || 0;
    // Hidden, the browser draws no frames: no rate.
    fps = document.hidden || t <= beatAt ? null : Math.round((f - beatFrames) / (t - beatAt) * 10000) / 10;
    beatAt = t;
    beatFrames = f;
    beats.push([Math.round(t / 1000), fps, Math.round(wasmBytes() / 1048576), Math.round(gpuBytes() / 1048576)]);
    if (beats.length > BEATS) beats.shift();
    pulse();
  }
  setInterval(beat, BEAT_MS);
  function beatsText(list) {
    return "signs of life (time: frames a second, wasm / renderer's GPU MB): " + list.map(function (b) {
      return "+" + b[0] + " s: " + (b[1] === null ? "hidden" : b[1]) + ", " + b[2] + " / " + b[3];
    }).join("; ");
  }
  var sampled = {t: -1e9, wasm: 0, js: 0, gpu: 0};
  function sample() {
    var t = now();
    if (t > EARLY_MS) { clearInterval(pulseTimer); add("page", "early log ends (" + (EARLY_MS / 1000) + " s): lines are saved every 1.5 s from now on"); return; }
    var wasm = wasmBytes(), js = jsHeap(), gpu = gpuBytes();
    pulse();
    var moved = Math.abs(wasm - sampled.wasm) >= 1048576 || Math.abs(js - sampled.js) >= 1048576
      || Math.abs(gpu - sampled.gpu) >= 1048576;
    if ((wasm || js) && (moved || t - sampled.t >= 1000)) {
      sampled = {t: t, wasm: wasm, js: js, gpu: gpu};
      add("page", "memory: wasm " + (wasm ? mb(wasm) : "-") + (js ? ", JS heap " + mb(js) : "") + gpuText(gpu) + ", frames " + (window.ocwFrames || 0));
    }
  }
  pulseTimer = setInterval(sample, 100);
  (function frames() {
    if (!window.requestAnimationFrame) return;
    var n = 0, last = 0;
    var tick = function (ts) {
      n++;
      if (last) {
        var dt = ts - last;
        if (n <= FRAMES_LOGGED + 1 || dt >= 250) add("page", "frame " + (n - 1) + ": " + dt.toFixed(0) + " ms" + (n > FRAMES_LOGGED + 1 ? " (a long one)" : ""));
      }
      last = ts;
      if (now() < EARLY_MS) requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  })();

  // sessionStorage: this load's lines (at most every 1.5 s, at once when
  // the page is hidden or closed) in pieces under KEY_PIECE, and KEY_RUN
  // {v, id, started, page, query, ended, dropped, pieces: [their numbers],
  // kept: [errors and warnings of the dropped ones], forgotten: how many of
  // those are gone too}, written when a piece is full or was dropped. The
  // load before moves to KEY_PREV; its pieces stay while there is room.
  var id = Math.round(t0).toString(36);
  function readPieces(m) {
    var out = [], n = 0;
    var take = function (k) {
      var raw = sget(KEY_PIECE + m.id + "." + k);
      if (raw !== null) out = out.concat(raw.split(RS));
      return raw !== null;
    };
    // What was dropped lay after the first piece – or it was the first.
    var gap = m.dropped ? (m.pieces[0] === 0 ? 1 : 0) : -1;
    for (var i = 0; i < m.pieces.length; i++) {
      if (i === gap) {
        out.push("… " + m.dropped + " lines dropped here"
          + (m.kept && m.kept.length ? "; their errors and warnings" + (m.forgotten ? " (" + m.forgotten + " of them left out)" : "") + ":" : ""));
        out = out.concat(m.kept || []);
      }
      take(m.pieces[i]);
      n = m.pieces[i] + 1;
    }
    // The piece that grew when the page ended.
    while (take(n)) n++;
    return out;
  }
  // The load before as shown is in memory; its stored copy is the first to
  // go for want of room (the next load shows this one).
  var previous = null, older = null;
  (function () {
    var raw = sget(KEY_RUN);
    if (raw) { sset(KEY_PREV, raw); sdel(KEY_RUN); } else raw = sget(KEY_PREV);
    var p = null;
    try { p = JSON.parse(raw || "null"); } catch (e) { p = null; }
    if (p && p.pieces) p.lines = readPieces(p);
    // Pieces of older loads (and of a load before without its KEY_RUN).
    try {
      var old = [];
      for (var k = 0; storage && k < storage.length; k++) {
        var name = storage.key(k);
        if (name.indexOf(KEY_PIECE) === 0 && !(p && p.id && name.indexOf(KEY_PIECE + p.id + ".") === 0)) old.push(name);
      }
      old.forEach(sdel);
    } catch (e) { /* none */ }
    if (!p || !p.lines || !p.lines.length) return;
    previous = p;
    older = [KEY_PREV];
    for (var j = 0; storage && j < storage.length; j++) {
      if (p.id && storage.key(j).indexOf(KEY_PIECE + p.id + ".") === 0) older.push(storage.key(j));
    }
    // The world load's stages its saved lines missed (written after its
    // last save), the last one, and its last sign of life: kept with it.
    var more = false;
    try {
      var st = JSON.parse(sget(KEY_STAGES) || "null");
      if (st && st.started === p.started && st.lines && st.lines.length) {
        var have = {};
        for (var i = 0; i < p.lines.length; i++) have[p.lines[i]] = true;
        p.missed = st.lines.filter(function (l) { return !have[l]; });
        p.stage = st.lines[st.lines.length - 1];
        more = true;
      }
    } catch (e) { /* none */ }
    try {
      var q = JSON.parse(sget(KEY_PULSE) || "null");
      if (!p.pulse && q && q.started === p.started) { p.pulse = q; more = true; }
    } catch (e) { /* none */ }
    if (p.missed && p.missed.length) p.lines = p.lines.concat(p.missed);
    if (more) {
      sset(KEY_PREV, JSON.stringify(p, function (k, v) { return k === "lines" && p.pieces ? undefined : v; }));
    }
  })();
  var saveTimer = 0, ended = "";
  // The full pieces {n, chars, count, kept: [errors and warnings]}, the
  // growing one, and what was dropped.
  var full = [], piece = {n: 0, lines: [], chars: 0}, storedChars = 0, storeDropped = 0;
  var kept = [], keptChars = 0, forgotten = 0;
  function dirty() {
    if (!saveTimer && storage) saveTimer = setTimeout(function () { saveTimer = 0; save(); }, 1500);
  }
  function runText() {
    return JSON.stringify({v: 2, id: id, started: started, page: location.pathname, query: query(),
      ended: ended, dropped: storeDropped, pieces: full.map(function (p) { return p.n; }).concat([piece.n]),
      kept: kept, forgotten: forgotten});
  }
  function saveRun() { return write(KEY_RUN, runText); }
  // The oldest full piece goes, the page's first one last; its errors and
  // warnings stay.
  function dropPiece() {
    var p = full.splice(full.length > 1 && full[0].n === 0 ? 1 : 0, 1)[0];
    sdel(KEY_PIECE + id + "." + p.n);
    storedChars -= p.chars;
    storeDropped += p.count;
    p.kept.forEach(function (l) { kept.push(l); keptChars += l.length; });
    if (keptChars > KEPT_MAX) forget(KEPT_MAX);
  }
  // Kept errors and warnings go until `max` characters are left: of the
  // words (numbers aside) that take the most room the second oldest line,
  // so the first and the last of each kind stay as long as there is room.
  function forget(max) {
    var kinds = new Map();
    var words = function (l) { return l.replace(/^\+\s*[\d.]+ /, "").replace(/\d+/g, "#"); };
    kept.forEach(function (l) {
      var k = words(l), g = kinds.get(k) || {lines: [], chars: 0};
      g.lines.push(l);
      g.chars += l.length;
      kinds.set(k, g);
    });
    var gone = new Set();
    while (keptChars > max) {
      var most = null;
      kinds.forEach(function (g) {
        if (g.lines.length > 2 && (!most || g.chars > most.chars)) most = g;
      });
      // Only different ones: the oldest.
      var l = most ? most.lines.splice(1, 1)[0] : kept.find(function (x) { return !gone.has(x); });
      if (l === undefined) break;
      if (most) most.chars -= l.length;
      gone.add(l);
      keptChars -= l.length;
    }
    forgotten += kept.length;
    kept = kept.filter(function (x) { return !gone.has(x); });
    forgotten -= kept.length;
    keptChars = kept.reduce(function (n, x) { return n + x.length; }, 0);
  }
  // Makes room when the storage takes no more (another page's keys): the
  // newest lines win. false: nothing is left to give.
  function squeeze() {
    if (older) {
      older.forEach(sdel);
      older = null;
    } else if (full.length) {
      dropPiece();
    } else if (kept.length) {
      forget(keptChars > 500 ? keptChars / 2 : 0);
      sset(KEY_RUN, runText());
    } else if (piece.lines.length > 1) {
      sdel(KEY_PIECE + id + "." + piece.n);
      storeDropped += piece.lines.splice(0, piece.lines.length >> 1).length;
      storedChars -= piece.chars;
      piece.chars = piece.lines.reduce(function (n, l) { return n + l.length + 1; }, 0);
      storedChars += piece.chars;
      piece.n++;
      sset(KEY_PIECE + id + "." + piece.n, piece.lines.join(RS));
    } else {
      return false;
    }
    squeezed = true;
    return true;
  }
  var squeezed = false;
  // sset, with room made for it; `text()` again after each step.
  function write(key, text) {
    while (!sset(key || KEY_PIECE + id + "." + piece.n, text())) if (!squeeze()) return false;
    return true;
  }
  function writePiece() {
    return write(null, function () { return piece.lines.join(RS); });
  }
  function save(end) {
    if (!storage) return;
    if (saveTimer) { clearTimeout(saveTimer); saveTimer = 0; }
    var run = !full.length && !piece.lines.length;
    if (end) { ended = end; run = true; }
    var add = unsaved;
    unsaved = [];
    for (var i = 0; i < add.length; i++) {
      if (piece.lines.length && piece.chars + add[i].length > PIECE_MAX) {
        writePiece();
        full.push({n: piece.n, chars: piece.chars, count: piece.lines.length, kept: piece.lines.filter(function (l) {
          return /^\+\s*[\d.]+ [EW!] /.test(l);
        }).map(function (l) { return l.slice(0, 600); })});
        piece = {n: piece.n + 1, lines: [], chars: 0};
        run = true;
      }
      piece.lines.push(add[i]);
      piece.chars += add[i].length + 1;
      storedChars += add[i].length + 1;
    }
    while (storedChars > STORE_MAX && full.length > 1) { dropPiece(); run = true; }
    if (add.length) writePiece();
    // After a piece went for want of room too: its errors are in there.
    if (run || squeezed) saveRun();
    squeezed = false;
  }

  // The crash panel's breadcrumb (spec 4C *The crash panel*; the user's
  // iPhone, 2026-12-02: "the dressing room still crashes on ios"): the
  // app names the step it is in before each risky one ("dressing room:
  // picker Torso open, thumbnails 2 rendering") through ocwLog.step(text);
  // the step, the memory (wasm, the renderer's GPU allocations, the
  // biggest textures) and the last STEP_LINES lines are written at once
  // (synchronously) to sessionStorage and localStorage, and again every
  // 2 s while a step lasts. pagehide marks the record closed. When iOS
  // kills the page ("A problem repeatedly occurred" and a reload), the
  // next load finds a record that was not closed and shows "The last visit
  // ended unexpectedly at: …" with Copy details.
  var KEY_STEP = "ocw.crash.step";
  var STEP_LINES = 50;
  // Another tab's record in localStorage is that tab's while it lives: it
  // writes every 2 s, so a record younger than this is left alone.
  var OTHER_TAB_MS = 10000;
  var local = (function () { try { return window.localStorage; } catch (e) { return null; } })();
  var lget = function (k) { try { return local ? local.getItem(k) : null; } catch (e) { return null; } };
  var lset = function (k, v) { try { if (local) local.setItem(k, v); } catch (e) { /* full */ } };
  var ldel = function (k) { try { if (local) local.removeItem(k); } catch (e) { /* none */ } };
  // closedMark: set by pagehide and kept (a visibilitychange after it must
  // not reopen the record); cleared when the page comes back from the
  // back/forward cache.
  var stepNow = "", stepAt = 0, killTest = false, closedMark = "";
  function topTextures(n) {
    try { if (window.ocw && window.ocw.gpuTextures) return JSON.parse(window.ocw.gpuTextures()).slice(0, n); } catch (e) { /* not started */ }
    return [];
  }
  function memoryNow() {
    return {wasm: wasmBytes(), gpu: gpuBytes(), canvas: canvasBytes(), js: jsHeap(), textures: topTextures(5)};
  }
  function writeStep(closed) {
    // After simulateKill nothing more is written (as when iOS kills it).
    if (killTest) return;
    if (closed) closedMark = closed;
    var rec = JSON.stringify({v: 1, started: started, wall: Date.now(), step: stepNow, t: Math.round(now()),
      at: Math.round(stepAt), closed: closedMark, hidden: document.visibilityState === "hidden",
      mem: memoryNow(), frames: window.ocwFrames || 0, page: location.pathname, last: lines.slice(-STEP_LINES)});
    sset(KEY_STEP, rec);
    lset(KEY_STEP, rec);
  }
  function step(text) {
    text = text ? scrub(String(text)).replace(/\s+/g, " ").slice(0, 300) : "";
    if (text === stepNow) return;
    stepNow = text;
    stepAt = now();
    if (text) add("page", "step: " + text);
    writeStep("");
  }
  setInterval(function () { if (stepNow) writeStep(""); }, 2000);
  addEventListener("pagehide", function () { if (!killTest) writeStep("pagehide at " + stamp(now()).trim() + " s"); });
  addEventListener("pageshow", function (e) { if (e.persisted) { closedMark = ""; if (stepNow) writeStep(""); } });
  document.addEventListener("visibilitychange", function () { if (stepNow) writeStep(""); });
  // The load before, if it died in a step (read once, then removed).
  var crashedBefore = null;
  (function () {
    var raw = sget(KEY_STEP), fromLocal = false;
    if (!raw) { raw = lget(KEY_STEP); fromLocal = true; }
    if (!raw) return;
    var r = null;
    try { r = JSON.parse(raw); } catch (e) { r = null; }
    if (fromLocal && r && Date.now() - (r.wall || 0) < OTHER_TAB_MS && !r.closed) return;
    sdel(KEY_STEP);
    ldel(KEY_STEP);
    if (r && r.started !== started && !r.closed && r.step) crashedBefore = r;
  })();

  // The environment header (built when it is shown or copied; the GPU
  // facts are asked once).
  var gpuFacts = null;
  function webgl2Facts() {
    try {
      var c = document.createElement("canvas");
      var gl = c.getContext("webgl2");
      if (!gl) return "no";
      var dbg = gl.getExtension("WEBGL_debug_renderer_info");
      var r = dbg ? gl.getParameter(dbg.UNMASKED_RENDERER_WEBGL) : gl.getParameter(gl.RENDERER);
      var v = dbg ? gl.getParameter(dbg.UNMASKED_VENDOR_WEBGL) : gl.getParameter(gl.VENDOR);
      var size = gl.getParameter(gl.MAX_TEXTURE_SIZE);
      // The limits and extensions an iPhone differs in (spec 4C *The crash
      // panel*): render buffers, MSAA samples, float render targets.
      var has = function (x) { return gl.getExtension(x) ? "yes" : "no"; };
      var limits = ", max renderbuffer " + gl.getParameter(gl.MAX_RENDERBUFFER_SIZE)
        + ", max samples " + gl.getParameter(gl.MAX_SAMPLES)
        + ", colour attachments " + gl.getParameter(gl.MAX_COLOR_ATTACHMENTS)
        + ", vertex uniforms " + gl.getParameter(gl.MAX_VERTEX_UNIFORM_VECTORS)
        + ", EXT_color_buffer_float " + has("EXT_color_buffer_float")
        + ", EXT_color_buffer_half_float " + has("EXT_color_buffer_half_float")
        + ", OES_texture_float_linear " + has("OES_texture_float_linear");
      var lose = gl.getExtension("WEBGL_lose_context");
      if (lose) lose.loseContext();
      return "yes – " + v + " / " + r + ", max texture " + size + limits;
    } catch (e) { return "no (" + e + ")"; }
  }
  function webgpuFacts() {
    if (!navigator.gpu) return Promise.resolve("no (navigator.gpu missing)");
    var ask = navigator.gpu.requestAdapter().then(function (a) {
      if (!a) return "navigator.gpu yes, but no adapter";
      var info = a.info ? Promise.resolve(a.info) : a.requestAdapterInfo ? a.requestAdapterInfo() : Promise.resolve(null);
      return info.then(function (i) {
        var parts = i ? [i.vendor, i.architecture, i.device, i.description].filter(function (x) { return x; }) : [];
        var lim = a.limits ? ", max texture " + a.limits.maxTextureDimension2D + ", max buffer " + mb(a.limits.maxBufferSize) : "";
        return "yes – adapter " + (parts.join(" / ") || "(no info)") + (a.isFallbackAdapter ? " (fallback adapter)" : "") + lim;
      });
    }).catch(function (e) { return "navigator.gpu yes, requestAdapter failed: " + e; });
    var late = new Promise(function (ok) { setTimeout(function () { ok("navigator.gpu yes, requestAdapter did not answer in 4 s"); }, 4000); });
    return Promise.race([ask, late]);
  }
  function simd() {
    try {
      if (window.ocwSimd !== undefined) return window.ocwSimd ? "yes" : "no";
      if (window.ocwGpuChoice) return window.ocwGpuChoice.simd(window.WebAssembly) ? "yes" : "no";
    } catch (e) { /* below */ }
    return "?";
  }
  function header() {
    if (!gpuFacts) gpuFacts = webgpuFacts().then(function (w) { return {webgpu: w, webgl2: webgl2Facts()}; });
    return gpuFacts.then(function (g) {
      var cfg = {};
      try { cfg = JSON.parse(window.ocwConfig || "{}") || {}; } catch (e) { cfg = {}; }
      var buildLine = "";
      for (var i = 0; i < lines.length && !buildLine; i++) {
        var m = /Open Cycling World (.+?) starting/.exec(lines[i]);
        if (m) buildLine = m[1];
      }
      var gpu = window.ocwGpu;
      var ratio = window.ocwPixelRatio;
      var pm = window.performance && performance.memory;
      var wasm = 0;
      try { if (window.ocw && window.ocw.wasmMemory) wasm = window.ocw.wasmMemory(); } catch (e) { wasm = 0; }
      var uad = navigator.userAgentData;
      var ctx = "";
      try { if (window.ocwGpuContext) ctx = window.ocwGpuContext(); } catch (e) { ctx = ""; }
      var rows = [
        ["page log", "Open Cycling World – started " + started + ", now " + stamp(now()).trim() + " s"],
        ["page build", (cfg.build || "(config.json has no build)") + (cfg.channel ? ", channel " + cfg.channel : "")],
        ["app build", buildLine || "(the app has not started)"],
        ["address", location.origin + location.pathname + " " + query()],
        ["user agent", navigator.userAgent],
        ["platform", (navigator.platform || "?") + (uad ? ", " + (uad.platform || "?") + (uad.mobile ? " (mobile)" : "") : "")
          + ", touch points " + (navigator.maxTouchPoints || 0) + ", language " + (navigator.language || "?")],
        ["screen", screen.width + " × " + screen.height + " CSS px, window " + innerWidth + " × " + innerHeight
          + ", pixel ratio " + (ratio ? ratio.device + " (drawn at " + ratio.used + ")" : window.devicePixelRatio)
          + (screen.orientation ? ", " + screen.orientation.type : "")
          + (navigator.standalone || (window.matchMedia && matchMedia("(display-mode: standalone), (display-mode: fullscreen)").matches)
            ? ", from the home screen" : "")],
        ["memory", "device " + (navigator.deviceMemory ? navigator.deviceMemory + " GB" : "?") + ", cores " + (navigator.hardwareConcurrency || "?")
          + (pm ? ", JS heap " + mb(pm.usedJSHeapSize) + " of " + mb(pm.jsHeapSizeLimit) : "")
          + (wasm ? ", wasm " + mb(wasm) : "")],
        ["WebAssembly", (typeof WebAssembly === "object" ? "yes" : "no") + ", SIMD " + simd()
          + ", threads " + (typeof SharedArrayBuffer === "function" && window.crossOriginIsolated ? "yes" : "no (not cross-origin isolated)")],
        ["WebGPU", g.webgpu],
        ["WebGL 2", g.webgl2],
        ["backend", gpu ? (gpu.api || "none") + " – " + gpu.reason : "(not chosen yet)"],
        ["GPU failure", window.ocwGpuFailure ? String(window.ocwGpuFailure) : "none"],
        ["GPU context", ctx || "-"],
        ["state", "frames " + (window.ocwFrames || 0) + ", " + (document.documentElement.classList.contains("ocw-riding") ? "riding" : "not riding")
          + ", " + (navigator.onLine === false ? "offline" : "online") + ", Web Bluetooth " + (navigator.bluetooth ? "yes" : "no")],
        ["lines", lines.length + " this load" + (dropped ? " (" + dropped + " older ones dropped)" : "")
          + (previous ? ", " + previous.lines.length + " of the load before" : "")
          + "; levels: E error, W warning, I info, L log, D debug, ! uncaught / load failure, P page; rs = the app (Rust)"],
      ];
      return rows.map(function (r) { return r[0] + ": " + scrub(r[1]); }).join("\n");
    });
  }
  function previousTitle() {
    return "--- the page load before: started " + previous.started + ", " + previous.lines.length + " lines"
      + (previous.dropped ? " (" + previous.dropped + " in the middle dropped)" : "") + ", "
      + (previous.ended || "ended without pagehide – the browser closed or killed the page (memory?), or it crashed")
      + (previous.pulse ? "; last sign of life at +" + (previous.pulse.t / 1000).toFixed(1) + " s (wasm " + mb(previous.pulse.wasm)
        + (previous.pulse.js ? ", JS heap " + mb(previous.pulse.js) : "")
        + (previous.pulse.gpu ? ", gpu renderer " + mb(previous.pulse.gpu) : "") + ", frames " + previous.pulse.frames
        + (typeof previous.pulse.fps === "number" ? ", " + previous.pulse.fps + " frames a second" : "") + ")" : "")
      + (previous.stage ? "; last world load stage: " + previous.stage.replace(/^.*?world load: /, "") : "") + " ---";
  }
  // The load before's signs of life, after its lines ("" without any).
  function previousBeats() {
    var b = previous && previous.pulse && previous.pulse.beats;
    return b && b.length ? beatsText(b) : "";
  }
  function report() {
    return header().then(function (h) {
      var out = [h, ""];
      if (previous) {
        out.push(previousTitle(), previous.lines.join("\n"));
        if (previousBeats()) out.push(previousBeats());
        out.push("");
      }
      out.push("--- this page load (" + started + ") ---", lines.join("\n"));
      if (beats.length) out.push(beatsText(beats));
      return out.join("\n") + "\n";
    });
  }

  // The panel: built when it is first shown.
  var panel = null, bar = null, box = null, body = null, note = null, offerBtn = null, shown = false, offered = "", barOnly = false, pending = [];
  // The app draws its row in linear light, the page blends in sRGB: black
  // at 0.45 there is 0.24 here, the white border's 0.3 about 0.48.
  var CSS = "#ocw-log{position:fixed;z-index:60;left:0;top:0;right:0;bottom:0;pointer-events:none;color:#e5e9f0;"
    + "font:12px/1.4 ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;-webkit-text-size-adjust:100%}"
    + "#ocw-log[hidden],#ocw-log [hidden],#ocw-log-offer[hidden]{display:none!important}"
    + "#ocw-log.away{display:none}"
    + "#ocw-log .bar{position:absolute;display:flex;pointer-events:auto;-webkit-user-select:none;user-select:none;touch-action:manipulation}"
    + "#ocw-log .bar.left{flex-direction:row-reverse}"
    + "#ocw-log .bar button{box-sizing:border-box;flex:none;height:100%;margin:0;padding:0;display:flex;align-items:center;"
    + "justify-content:center;border:0;--line:rgba(255,255,255,.48);border-radius:10px;background:rgba(0,0,0,.24);"
    + "color:rgba(255,255,255,.9);cursor:pointer;touch-action:manipulation;-webkit-tap-highlight-color:transparent}"
    + "#ocw-log .bar.edge button{background:rgba(10,13,18,.82)}"
    + "@media (hover:hover){#ocw-log .bar button:hover{--line:rgba(255,255,255,.75)}}"
    + "#ocw-log .bar button:active{background:rgba(0,0,0,.6)}"
    + "#ocw-log .bar button:focus-visible{outline:2px solid #88c0d0;outline-offset:1px}"
    + "#ocw-log .bar svg{display:block;flex:none;fill:none;stroke:currentColor;stroke-width:2.5;stroke-linecap:round;stroke-linejoin:round}"
    + "#ocw-log .box{position:absolute;pointer-events:auto;box-sizing:border-box;display:flex;flex-direction:column;"
    + "background:rgba(10,13,18,.93);border:1px solid rgba(136,192,208,.55);border-radius:8px;"
    + "-webkit-user-select:text;user-select:text;touch-action:auto}"
    // The text hidden: only the buttons, and for a moment their answer.
    + "#ocw-log.baronly .box{background:none;border:0;pointer-events:none;height:auto!important}#ocw-log.baronly .body{display:none}"
    + "#ocw-log .note{padding:6px 10px 0;color:#a3d9a5;font:13px/1.35 system-ui,sans-serif}#ocw-log .note:empty{display:none}"
    + "#ocw-log.baronly .note{align-self:flex-start;padding:6px 10px;border-radius:8px;background:rgba(10,13,18,.82)}"
    + "#ocw-log.baronly .box.left .note{align-self:flex-end}"
    + "#ocw-log .note.err{color:#ebcb8b}"
    + "#ocw-log .body{flex:1;min-height:0;overflow:auto;-webkit-overflow-scrolling:touch;overscroll-behavior:contain;margin:0;padding:6px 10px 10px;"
    + "white-space:pre-wrap;word-break:break-word}"
    + "#ocw-log .h{color:#c3cbd8}#ocw-log .sec{color:#88c0d0;margin-top:8px}"
    + "#ocw-log .E,#ocw-log .x{color:#ffb4a8}#ocw-log .W{color:#ebcb8b}#ocw-log .D{color:#8f9bb0}#ocw-log .P{color:#a3be8c}"
    + "#ocw-log .prev{opacity:.8}"
    + "#ocw-log textarea{flex:1;min-height:120px;margin:6px;font:inherit;background:#10141a;color:#e5e9f0;border:1px solid #4c566a;"
    + "border-radius:6px;pointer-events:auto;-webkit-user-select:text;user-select:text}"
    + "#ocw-log-offer{position:fixed;z-index:59;left:50%;transform:translateX(-50%);bottom:calc(18px + var(--safe-bottom,0px));"
    + "font:600 14px system-ui,sans-serif;min-height:40px;min-width:40px;padding:0 10px;border-radius:6px;border:0;"
    + "background:#88c0d0;color:#10141a;cursor:pointer;pointer-events:auto;box-shadow:0 2px 8px rgba(0,0,0,.5)}";
  // The buttons' icons (28 × 28, the row's line width).
  var ICONS = {
    copy: '<rect x="9.5" y="9.5" width="13.5" height="14.5" rx="2.5"/><path d="M5 18.5V6.75a2.5 2.5 0 0 1 2.5-2.5H17.5"/>',
    share: '<path d="M14 17V4M9.5 8.25L14 4l4.5 4.25M10 12H6.5v12h15V12H18"/>',
    download: '<path d="M14 4v12.5M9 12l5 4.75L19 12M5 19.5V24h18v-4.5"/>',
    clear: '<path d="M5 8h18M11 7.5V4.5h6v3M7.5 8.5l1 15.5h11l1-15.5M12 13v6.5M16 13v6.5"/>',
    hideText: '<path d="M6.5 17.5L14 10l7.5 7.5"/>',
    showText: '<path d="M6.5 10.5L14 18l7.5-7.5"/>',
    close: '<path d="M7.5 7.5l13 13M20.5 7.5l-13 13"/>',
  };
  function icon(b, name) {
    b.innerHTML = '<svg viewBox="0 0 28 28" aria-hidden="true">' + ICONS[name] + "</svg>";
  }
  function named(b, name) {
    b.title = name;
    b.setAttribute("aria-label", name);
  }
  function el(tag, cls, text) {
    var e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text) e.textContent = text;
    return e;
  }
  function style() {
    if (document.getElementById("ocw-log-css")) return;
    var s = el("style");
    s.id = "ocw-log-css";
    s.textContent = CSS;
    (document.head || document.documentElement).appendChild(s);
  }
  function lineEl(text, prev) {
    var m = /^\+\s*[\d.]+ (\S)/.exec(text);
    var lv = m ? m[1] : "L";
    return el("div", (lv === "!" ? "x" : lv) + (prev ? " prev" : ""), text);
  }
  function say(text, err) {
    if (!note) return;
    note.textContent = text;
    note.className = "note" + (err ? " err" : "");
    var said = text;
    setTimeout(function () { if (note.textContent === said) note.textContent = ""; }, 6000);
  }
  function fileName() {
    return "ocw-log-" + new Date().toISOString().replace(/[:T]/g, "-").slice(0, 19) + ".txt";
  }
  function copy() {
    report().then(function (text) {
      var done = function () { say("Copied – paste it into a message or an e-mail."); };
      var fallback = function () {
        // The text selected in a box: the phone's own Copy, or execCommand.
        var ta = box.querySelector("textarea") || el("textarea");
        ta.value = text;
        ta.setAttribute("readonly", "");
        if (!ta.parentNode) box.insertBefore(ta, body);
        ta.hidden = false;
        ta.focus();
        ta.select();
        try { ta.setSelectionRange(0, text.length); } catch (e) { /* select() did it */ }
        var ok = false;
        try { ok = document.execCommand("copy"); } catch (e) { ok = false; }
        ta.hidden = ok;
        if (ok) done(); else say("The text is selected below: press and hold it, then Copy.", true);
      };
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(text).then(done, fallback);
      } else fallback();
    });
  }
  function share() {
    report().then(function (text) {
      if (!navigator.share) { say("This browser cannot share – use Copy.", true); return; }
      var data = {title: "Open Cycling World log", text: text};
      try {
        var f = new File([text], fileName(), {type: "text/plain"});
        if (navigator.canShare && navigator.canShare({files: [f]})) data = {title: "Open Cycling World log", files: [f]};
      } catch (e) { /* the text then */ }
      navigator.share(data).then(function () { say("Shared."); }, function (e) {
        if (e && e.name === "AbortError") return;
        say("Sharing failed (" + (e && e.name || e) + ") – use Copy.", true);
      });
    });
  }
  function download() {
    report().then(function (text) {
      var url = URL.createObjectURL(new Blob([text], {type: "text/plain"}));
      var a = el("a");
      a.href = url;
      a.download = fileName();
      document.body.appendChild(a);
      a.click();
      a.remove();
      setTimeout(function () { URL.revokeObjectURL(url); }, 60000);
      say("Downloaded " + a.download + ".");
    });
  }
  function render() {
    body.textContent = "";
    var h = el("div", "h", "(reading the browser's facts …)");
    body.appendChild(h);
    headerEl = h;
    header().then(function (t) { h.textContent = t; });
    var frag = document.createDocumentFragment();
    if (previous) {
      frag.appendChild(el("div", "sec", previousTitle()));
      for (var i = 0; i < previous.lines.length; i++) frag.appendChild(lineEl(previous.lines[i], true));
      if (previousBeats()) frag.appendChild(el("div", "P prev", previousBeats()));
    }
    frag.appendChild(el("div", "sec", "--- this page load (" + started + ") ---"));
    for (var j = 0; j < lines.length; j++) frag.appendChild(lineEl(lines[j], false));
    body.appendChild(frag);
    body.scrollTop = body.scrollHeight;
  }
  var flushing = false;
  function flush() {
    flushing = false;
    if (!shown || !pending.length) { pending = []; return; }
    var atEnd = body.scrollTop + body.clientHeight >= body.scrollHeight - 30;
    var frag = document.createDocumentFragment();
    for (var i = 0; i < pending.length; i++) frag.appendChild(lineEl(pending[i], false));
    pending = [];
    body.appendChild(frag);
    var extra = body.childNodes.length - (LIMIT + (previous ? previous.lines.length : 0) + 60);
    // The oldest lines of this load leave the panel as they leave the buffer.
    while (extra-- > 0) {
      var n = body.querySelector("div:not(.h):not(.sec):not(.prev)");
      if (!n) break;
      n.remove();
    }
    if (atEnd) body.scrollTop = body.scrollHeight;
  }
  // The header follows the page while the panel is open (config.json,
  // the app's build and backend come after the first lines).
  var headerEl = null;
  setInterval(function () {
    if (!shown || !headerEl) return;
    var h = headerEl;
    header().then(function (t) { if (h.textContent !== t) h.textContent = t; });
  }, 3000);
  // The text shown, or only the buttons (the ride shows again; the log
  // keeps being collected, copy / share / download still take all of it).
  // Kept for the page session (KEY_SIZE).
  var btn = {};
  function setBarOnly(on) {
    barOnly = !!on;
    if (on) sset(KEY_SIZE, "bar"); else sdel(KEY_SIZE);
    if (!panel) return;
    panel.classList.toggle("baronly", barOnly);
    icon(btn.size, barOnly ? "showText" : "hideText");
    named(btn.size, barOnly ? "Show the log text" : "Hide the log text");
    btn.size.setAttribute("aria-expanded", barOnly ? "false" : "true");
  }

  // The app's button row (reserve): the console button's box in CSS px,
  // where the room beside it ends (limit), where the text may start, the
  // HUD's scale, the side of the corner; null while it draws none.
  var row = null;
  // The app answers (alive, every frame): the ticks of TICK_MS since. A
  // page that stands still for a long frame does not tick either.
  var TICK_MS = 500, STALE_TICKS = 6;
  var ticks = 0, seenApp = false, canvasLost = false;
  function appGone() { return !seenApp || ticks >= STALE_TICKS; }
  function inset(side) {
    var v = parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--safe-" + side));
    return isFinite(v) ? v : 0;
  }
  // The buttons in `avail` px: as wide and as far apart as the row's (48
  // and 8 px), down to 36 and 4; then download goes (the share sheet saves
  // a file too), then copy – never both ways to get the text out.
  var FULL_W = 48, MIN_W = 36, FULL_GAP = 8, MIN_GAP = 4;
  function fitButtons(avail, names) {
    var left = names.slice();
    var go = names.indexOf("share") >= 0 ? ["download", "copy", "clear"] : ["download", "clear"];
    var room = function (w, g) { return left.length * w + (left.length - 1) * g; };
    while (go.length && room(MIN_W, MIN_GAP) > avail) {
      var i = left.indexOf(go.shift());
      if (i >= 0) left.splice(i, 1);
    }
    var min = room(MIN_W, MIN_GAP), t = (avail - min) / (room(FULL_W, FULL_GAP) - min);
    t = Math.max(0, Math.min(1, t));
    return {names: left, w: MIN_W + t * (FULL_W - MIN_W), gap: MIN_GAP + t * (FULL_GAP - MIN_GAP)};
  }
  function layout() {
    if (!panel || !shown) return;
    var gone = appGone();
    var inRow = !!row && !canvasLost;
    // Over the ride's open menu only ☰ stays; the log comes back with the
    // row (at once when the app is gone).
    panel.classList.toggle("away", inRow && row.covered && !gone);
    var W = document.documentElement.clientWidth || innerWidth, H = innerHeight;
    var st = inset("top"), sr = inset("right"), sb = inset("bottom"), sl = inset("left");
    var close = !inRow || gone;
    var names = ["copy", "share", "download", "clear", "size", "close"].filter(function (n) {
      return (n !== "share" || navigator.share) && (n !== "close" || close);
    });
    var left = inRow && row.left_handed;
    var top = st + 12, h = FULL_W, start = sl + 12, avail = W - sr - 12 - start, text = top + h;
    // The HUD's scale without a row: as the app picks it for this screen.
    var k = Math.max(0.75, Math.min(1, Math.min(W - sl - sr, H - st - sb) / 540));
    if (inRow) {
      k = row.scale;
      top = row.top;
      h = row.bottom - row.top;
      start = left ? W - (row.left - FULL_GAP) : row.right + FULL_GAP;
      avail = left ? row.left - FULL_GAP - row.limit : row.limit - start;
      text = row.text;
    }
    var fit = fitButtons(avail, names);
    bar.className = "bar" + (left ? " left" : "") + (inRow ? "" : " edge");
    bar.style.top = top + "px";
    bar.style.height = h + "px";
    bar.style.left = left ? "auto" : start + "px";
    bar.style.right = left ? start + "px" : "auto";
    bar.style.gap = fit.gap + "px";
    var size = Math.min(28 * k, Math.min(fit.w, h) - 4 * k - 4);
    for (var n in btn) {
      var b = btn[n];
      b.hidden = fit.names.indexOf(n) < 0;
      b.style.width = fit.w + "px";
      // A shadow, not a border: a border is cut to whole pixels.
      b.style.boxShadow = "inset 0 0 0 " + 2 * k + "px var(--line)";
      b.style.borderRadius = 10 * k + "px";
      b.firstChild.style.width = b.firstChild.style.height = size + "px";
    }
    box.className = "box" + (left ? " left" : "");
    box.style.top = text + 6 + "px";
    box.style.left = sl + 12 + "px";
    box.style.right = sr + 12 + "px";
    // It ends above the arrows of a junction (spec 2.2.1, ocw-junction.js).
    var end = Math.min(H - sb, window.ocwJunction && window.ocwJunction.top || H);
    box.style.height = Math.max(80, Math.min(0.58 * H, end - 6 - (text + 6))) + "px";
  }
  setInterval(function () {
    if (document.hidden) return;
    ticks++;
    layout();
  }, TICK_MS);
  addEventListener("ocw-junction", layout);
  // A turned phone: a row of an app that is gone is not there any more.
  addEventListener("resize", function () {
    if (appGone()) row = null;
    layout();
  });
  function build() {
    style();
    panel = el("section");
    panel.id = "ocw-log";
    panel.setAttribute("aria-label", "Log");
    bar = el("div", "bar");
    bar.setAttribute("role", "toolbar");
    bar.setAttribute("aria-label", "Log");
    var buttons = [["copy", copy, "Copy the log"], ["share", share, "Share the log"],
      ["download", download, "Download the log as a text file"],
      ["clear", function () { clear(); say("Cleared."); }, "Clear the log"],
      ["size", function () { setBarOnly(!barOnly); layout(); }, ""],
      ["close", hide, "Close the log"]];
    for (var i = 0; i < buttons.length; i++) {
      var b = el("button");
      b.type = "button";
      b.setAttribute("data-log", buttons[i][0]);
      b.onclick = buttons[i][1];
      btn[buttons[i][0]] = b;
      if (buttons[i][0] !== "size") {
        icon(b, buttons[i][0]);
        named(b, buttons[i][2]);
      }
      bar.appendChild(b);
    }
    panel.appendChild(bar);
    box = el("div", "box");
    note = el("div", "note");
    note.setAttribute("role", "status");
    box.appendChild(note);
    body = el("div", "body");
    box.appendChild(body);
    panel.appendChild(box);
    setBarOnly(sget(KEY_SIZE) === "bar");
    // Touches in the panel stay in the panel (the ride's steering, the
    // page's blocked gestures).
    ["pointerdown", "touchstart", "touchmove", "wheel", "keydown"].forEach(function (t) {
      panel.addEventListener(t, function (e) { e.stopPropagation(); }, {passive: true});
    });
    document.body.appendChild(panel);
    listeners.push(function (line) {
      if (!shown) return;
      pending.push(line);
      if (!flushing) { flushing = true; requestAnimationFrame(flush); }
    });
  }
  function show() {
    if (!document.body) { document.addEventListener("DOMContentLoaded", show); return; }
    if (!panel) build();
    shown = true;
    sset(KEY_SHOW, "1");
    panel.hidden = false;
    if (offerBtn) offerBtn.hidden = true;
    layout();
    render();
  }
  function hide() {
    shown = false;
    sdel(KEY_SHOW);
    if (panel) {
      panel.hidden = true;
      note.textContent = "";
      var ta = box.querySelector("textarea");
      if (ta) ta.remove();
    }
    if (offerBtn && offered) offerBtn.hidden = false;
    // Opened from the crash panel: back to it.
    if (crashBehind && crashBox) crashBox.hidden = false;
    crashBehind = false;
    var c = document.getElementById("ocw-canvas");
    if (c) c.focus();
  }
  function clear() {
    lines = [];
    unsaved = [];
    dropped = 0;
    if (previous && previous.pieces) {
      for (var i = previous.pieces[previous.pieces.length - 1] + 1; sget(KEY_PIECE + previous.id + "." + i) !== null; i++) previous.pieces.push(i);
      previous.pieces.forEach(function (n) { sdel(KEY_PIECE + previous.id + "." + n); });
    }
    previous = null;
    sdel(KEY_PREV);
    full.concat([piece]).forEach(function (p) { sdel(KEY_PIECE + id + "." + p.n); });
    full = [];
    piece = {n: 0, lines: [], chars: 0};
    kept = [];
    older = null;
    repeats.clear();
    storedChars = storeDropped = keptChars = forgotten = 0;
    sdel(KEY_STAGES);
    stages = [];
    sdel(KEY_RUN);
    if (shown) render();
  }
  // "Show log" on an error or a stuck loading screen. `slow`: only the
  // slow load asked for it – withdrawn once the ride shows
  // (withdrawSlow); an error's offer stays, also over a slow one's.
  var offeredSlow = false;
  function offer(why, slow) {
    if (!document.body) { document.addEventListener("DOMContentLoaded", function () { offer(why, slow); }); return; }
    if (offered) {
      if (offeredSlow && !slow) {
        offeredSlow = false;
        offered = String(why || "offered");
        add("page", "\"Show log\" stays: " + offered);
      }
      return;
    }
    offered = String(why || "offered");
    offeredSlow = slow === true;
    add("page", "\"Show log\" offered: " + offered);
    style();
    offerBtn = el("button", "", "Show log");
    offerBtn.id = "ocw-log-offer";
    offerBtn.type = "button";
    offerBtn.onclick = show;
    offerBtn.hidden = shown;
    document.body.appendChild(offerBtn);
  }
  // The slow load ended in a ride: the offer goes (the log stays open if
  // it is, and reachable from the button row, the console and ?log=1).
  function withdrawSlow() {
    if (!offered || !offeredSlow) return;
    add("page", "\"Show log\" withdrawn: the loading screen is gone");
    offered = "";
    offeredSlow = false;
    if (offerBtn) offerBtn.remove();
    offerBtn = null;
  }

  // The crash panel (spec 4C *The crash panel*): a short text the rider
  // can screenshot or copy – where the app was (the breadcrumb's step),
  // the memory then, the biggest textures – shown at once on a Rust panic,
  // an uncaught error or rejection, a lost WebGL context, and on the next
  // load after the page died in a step. No personal data: the scrubbed
  // lines, no tokens, no names.
  var crashBox = null, crashNow = null, crashBehind = false;
  var CRASH_CSS = "#ocw-crash{position:fixed;z-index:61;left:calc(10px + var(--safe-left,0px));right:calc(10px + var(--safe-right,0px));"
    + "top:calc(10px + var(--safe-top,0px));max-height:calc(100% - 20px - var(--safe-top,0px) - max(var(--safe-bottom,0px),var(--junction-bottom,0px)));overflow:auto;"
    + "box-sizing:border-box;padding:12px 14px;background:rgba(40,14,14,.95);color:#fbeaea;border:2px solid #ff8a7a;border-radius:10px;"
    + "font:14px/1.4 system-ui,sans-serif;-webkit-user-select:text;user-select:text;touch-action:auto;max-width:640px;margin:0 auto}"
    + "#ocw-crash b{display:block;font-size:16px;margin-bottom:6px}"
    + "#ocw-crash pre{margin:8px 0;white-space:pre-wrap;word-break:break-word;font:12px/1.35 ui-monospace,Menlo,Consolas,monospace;color:#ffe1dc}"
    + "#ocw-crash .row{display:flex;flex-wrap:wrap;gap:8px;margin-top:8px}"
    + "#ocw-crash button{font:600 15px system-ui,sans-serif;min-height:44px;padding:0 14px;border-radius:8px;border:0;background:#ff8a7a;color:#2a0d0a;cursor:pointer}"
    + "#ocw-crash button.plain{background:rgba(255,255,255,.12);color:#fbeaea;border:1px solid rgba(255,255,255,.35)}"
    + "#ocw-crash .note{min-height:0;color:#c9f0c0;font-size:13px}";
  function crashMemory(mem) {
    if (!mem) return "";
    var parts = [];
    if (mem.wasm) parts.push("wasm " + mb(mem.wasm));
    if (mem.gpu) parts.push("GPU " + mb(mem.gpu) + (mem.canvas ? " + canvas " + mb(mem.canvas) : ""));
    if (mem.js) parts.push("JS heap " + mb(mem.js));
    return parts.join(", ");
  }
  // The short text: what happened, where, the memory, the biggest textures.
  function crashSummary(c) {
    var out = [c.title, (c.at ? "At: " + c.at : "At: (no step recorded)")];
    if (c.when) out.push(c.when);
    if (c.mem) out.push("Memory then: " + (crashMemory(c.mem) || "-"));
    if (c.mem && c.mem.textures && c.mem.textures.length) out.push("Biggest textures: " + c.mem.textures.join("; "));
    if (c.why) out.push("Why: " + c.why);
    out.push("Page: " + location.pathname + " " + query() + ", started " + started);
    return out.join("\n");
  }
  function crashDetails(c) {
    return header().then(function (h) {
      return [crashSummary(c), "", h, "", "--- the last " + (c.last || []).length + " lines before ---",
        (c.last || []).join("\n"), ""].join("\n");
    });
  }
  function crashShow(c) {
    if (!document.body) { document.addEventListener("DOMContentLoaded", function () { crashShow(c); }); return; }
    crashNow = c;
    var s = document.getElementById("ocw-crash-css");
    if (!s) {
      s = el("style");
      s.id = "ocw-crash-css";
      s.textContent = CRASH_CSS;
      (document.head || document.documentElement).appendChild(s);
    }
    if (!crashBox) {
      crashBox = el("section");
      crashBox.id = "ocw-crash";
      crashBox.setAttribute("role", "alert");
      ["pointerdown", "touchstart", "touchmove", "wheel", "keydown"].forEach(function (t) {
        crashBox.addEventListener(t, function (e) { e.stopPropagation(); }, {passive: true});
      });
      document.body.appendChild(crashBox);
    }
    crashBox.textContent = "";
    crashBox.hidden = false;
    crashBox.appendChild(el("b", "", c.title));
    var pre = el("pre", "", crashSummary(c).split("\n").slice(1).join("\n"));
    crashBox.appendChild(pre);
    var note = el("div", "note");
    var row = el("div", "row");
    var mk = function (label, cls, f) {
      var b = el("button", cls, label);
      b.type = "button";
      b.setAttribute("data-crash", label.toLowerCase().replace(/\s+/g, "-"));
      b.onclick = f;
      row.appendChild(b);
    };
    mk("Copy details", "", function () {
      crashDetails(c).then(function (text) {
        var done = function () { note.textContent = "Copied – paste it into a message."; };
        var fallback = function () {
          var ta = el("textarea");
          ta.value = text;
          ta.setAttribute("readonly", "");
          ta.style.cssText = "width:100%;height:9em;margin-top:8px";
          crashBox.appendChild(ta);
          ta.focus();
          ta.select();
          var ok = false;
          try { ok = document.execCommand("copy"); } catch (e) { ok = false; }
          note.textContent = ok ? "Copied – paste it into a message." : "The text is selected below: press and hold it, then Copy.";
        };
        if (navigator.clipboard && navigator.clipboard.writeText) navigator.clipboard.writeText(text).then(done, fallback);
        else fallback();
      });
    });
    // (The log's buttons would lie under this panel: it comes back when the
    // log closes.)
    mk("Show log", "plain", function () { crashBehind = true; crashBox.hidden = true; show(); });
    mk("Close", "plain", function () { crashBox.hidden = true; });
    crashBox.appendChild(row);
    crashBox.appendChild(note);
  }
  // A crash in this load: shown at once (the first one; later ones go to
  // the log only).
  function crashed(title, why) {
    if (crashNow && crashNow.live) return;
    var c = {live: true, title: title, why: String(why || "").slice(0, 600), at: stepNow,
      when: "+" + (now() / 1000).toFixed(1) + " s after the page started" + (stepNow ? ", " + ((now() - stepAt) / 1000).toFixed(1) + " s into this step" : ""),
      mem: memoryNow(), last: lines.slice(-STEP_LINES)};
    add("page", "crash panel: " + title + (stepNow ? " (at: " + stepNow + ")" : ""));
    writeStep("");
    crashShow(c);
    // No console button to close the log with, until the app answers again.
    ticks = STALE_TICKS;
    layout();
  }
  var PANICKED = /panicked at|RuntimeError: unreachable|unreachable executed/;
  listeners.push(function (line) {
    var m = /^\+\s*[\d.]+ (\S) (.*)$/.exec(line);
    if (!m || m[2].indexOf("crash panel: ") === 0) return;
    if ((m[1] === "E" || m[1] === "!") && PANICKED.test(m[2])) crashed("The app stopped (a crash in the app)", m[2]);
    else if (m[1] === "!" && /^uncaught /.test(m[2]) && !/^uncaught Script error\.?/.test(m[2])) crashed("The app stopped (an error in the page)", m[2]);
    // A rejected promise is often harmless (an aborted download, a sound
    // the browser did not let play): the panel only for the wasm's own
    // failures (a RuntimeError, out of memory); the rest stays in the log.
    else if (m[1] === "!" && /^unhandled promise rejection.*(RuntimeError|out of memory|Out of memory|memory access out of bounds)/.test(m[2])) {
      crashed("The app stopped (an error in the page)", m[2]);
    }
  });
  addEventListener("webglcontextlost", function (e) {
    add("uncaught", "WebGL context lost" + (e && e.statusMessage ? ": " + e.statusMessage : "") + " – the browser took the graphics (memory?)");
    canvasLost = true;
    crashed("The graphics were lost (the browser took the WebGL context – often memory)", "webglcontextlost");
  }, true);
  addEventListener("webglcontextrestored", function () {
    canvasLost = false;
    add("page", "WebGL context restored");
    layout();
  }, true);
  if (crashedBefore) {
    var r = crashedBefore;
    add("page", "the last visit ended unexpectedly at: " + r.step + " (+" + (r.t / 1000).toFixed(1) + " s, " + crashMemory(r.mem) + ")");
    crashShow({title: "The last visit ended unexpectedly", at: r.step,
      when: "+" + (r.t / 1000).toFixed(1) + " s after that page started, " + ((r.t - r.at) / 1000).toFixed(1) + " s into this step, frames " + r.frames
        + (r.hidden ? " (the page was in the background – iOS may have closed it to free memory)" : ""),
      mem: r.mem, why: "the page ended without closing (iOS reloads a page it killed, often for memory)", last: r.last || []});
  }

  // Five quick taps on the version stamp (the app draws it 11 px high in
  // the bottom right corner) or on the start page's build line.
  var taps = [];
  addEventListener("pointerdown", function (e) {
    var onStamp = e.clientX >= innerWidth - 170 && e.clientY >= innerHeight - 34;
    var onBuild = e.target && e.target.closest && e.target.closest("#ocw-start-build");
    if (!onStamp && !onBuild) { taps = []; return; }
    var t = now();
    taps.push(t);
    while (taps.length && t - taps[0] > 3000) taps.shift();
    if (taps.length >= 5) {
      taps = [];
      add("page", "five taps on the version stamp");
      if (shown) hide(); else show();
    }
  }, true);

  function watchStatus() {
    var status = document.getElementById("ocw-status");
    if (!status) return;
    var check = function () {
      if (status.hidden) withdrawSlow();
      if (!status.hidden && /\berror\b/.test(status.className)) {
        offer("the page shows an error: " + status.textContent.replace(/\s+/g, " ").trim().slice(0, 200));
      }
    };
    if (window.MutationObserver) {
      new MutationObserver(check).observe(status, {attributes: true, attributeFilter: ["class", "hidden"], childList: true});
    }
    check();
    // A loading screen that stays (the module never starts, a world that
    // does not come): after 45 s.
    var since = 0;
    setInterval(function () {
      if (status.hidden || /\berror\b/.test(status.className)) { since = 0; return; }
      if (!since) since = now();
      if (now() - since > 45000) offer("still loading after 45 s: " + status.textContent.replace(/\s+/g, " ").trim().slice(0, 200), true);
    }, 5000);
  }
  var wanted = false;
  try { wanted = /^(1|true|on|yes)$/.test(new URLSearchParams(location.search).get("log") || ""); } catch (e) { wanted = false; }
  var ready = function () {
    watchStatus();
    if (wanted || sget(KEY_SHOW)) show();
  };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", ready); else ready();

  add("page", "page log started (" + location.pathname + " " + query() + ")" + (previous ? "; the load before is kept" : ""));
  window.ocwLog = {
    lines: function () { return lines.slice(); },
    tail: function (count, back) {
      var end = Math.max(0, lines.length - (back || 0));
      var errors = 0, warnings = 0;
      for (var i = 0; i < lines.length; i++) {
        var m = /^\+\s*[\d.]+ (\S)/.exec(lines[i]);
        if (m && (m[1] === "E" || m[1] === "!")) errors++;
        else if (m && m[1] === "W") warnings++;
      }
      return JSON.stringify({added: lines.length + dropped, kept: lines.length, errors: errors, warnings: warnings,
        lines: lines.slice(Math.max(0, end - count), end)});
    },
    previous: function () { return previous ? {started: previous.started, ended: previous.ended, stage: previous.stage || null, lines: previous.lines.slice()} : null; },
    stages: function () { return stages.slice(); },
    report: report,
    header: header,
    show: show,
    hide: hide,
    isShown: function () { return shown; },
    // The app's button row (10G *The console button*), as JSON: {left, top,
    // right, bottom} of the console button in CSS px, limit (where the
    // room beside it ends), text (the text may start below), scale (the
    // HUD's), left_handed, covered (the ride's menu is open); "null"
    // while it draws none. Called when it changes; alive() every frame.
    reserve: function (json) {
      try { row = JSON.parse(json); } catch (e) { row = null; }
      ticks = 0;
      seenApp = true;
      layout();
    },
    alive: function () {
      var was = appGone();
      ticks = 0;
      seenApp = true;
      if (was) layout();
    },
    // The buttons that fit into `avail` px (tests).
    fit: function (avail, names) { return JSON.stringify(fitButtons(avail, names)); },
    offer: offer,
    clear: clear,
    scrub: scrub,
    add: function (text) { add("log", text); },
    // The crash panel (spec 4C): the app's step ("" when nothing risky
    // runs), the crash shown now (or null), and for the tests a load that
    // ends without marking its record closed (as iOS kills a page).
    step: step,
    stepNow: function () { return stepNow; },
    crash: function () { return crashNow ? JSON.stringify({title: crashNow.title, at: crashNow.at || "", summary: crashSummary(crashNow), shown: !!(crashBox && !crashBox.hidden)}) : null; },
    crashDetails: function () { return crashNow ? crashDetails(crashNow) : Promise.resolve(""); },
    simulateKill: function () { writeStep(""); killTest = true; },
    state: function () {
      return JSON.stringify({lines: lines.length, dropped: dropped, shown: shown, built: !!panel, size: barOnly ? "bar" : "normal", offered: offered,
        in_row: !!row && !canvasLost, app_gone: appGone(), row: row,
        previous: previous ? previous.lines.length : 0, previous_ended: previous ? previous.ended : null,
        previous_pulse: previous && previous.pulse ? previous.pulse : null, early_ms: EARLY_MS,
        rendered: body ? body.childNodes.length : 0, share: !!navigator.share, clipboard: !!(navigator.clipboard && navigator.clipboard.writeText)});
    },
  };
})();
