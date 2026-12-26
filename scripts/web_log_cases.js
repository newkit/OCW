// The page log's store (apps/web/web/ocw-log.js, spec 14 Phase 10, 10G
// *The log's own cost*) in a made-up page on a clock of the test's own: no
// browser. Run by scripts/test_web_scripts.py (make test-unit):
//
//   node scripts/web_log_cases.js apps/web/web/ocw-log.js
//
// prints {case: "" or what went wrong}.
"use strict";
const vm = require("vm");
const source = require("fs").readFileSync(process.argv[2], "utf8");

// sessionStorage of one tab: `room` characters, counting what is written.
function tab(room = 5e6) {
  const map = new Map();
  const t = {map, written: 0, writes: 0, most: 0, size: () => [...map].reduce((n, [k, v]) => n + k.length + v.length, 0),
    log: () => [...map].filter(([k]) => k.startsWith("ocw.log.")).reduce((n, [, v]) => n + v.length, 0)};
  t.api = {
    get length() { return map.size; },
    key: (i) => [...map.keys()][i] || null,
    getItem: (k) => (map.has(k) ? map.get(k) : null),
    removeItem: (k) => map.delete(k),
    setItem(k, v) {
      v = String(v);
      const old = map.has(k) ? map.get(k).length : -k.length;
      if (t.size() - old + v.length > room) throw new Error("QuotaExceededError");
      map.set(k, v);
      t.written += v.length;
      t.writes++;
      t.most = Math.max(t.most, v.length);
    },
  };
  return t;
}

// One page load in `store`, started at wall time `at` (ms), riding.
function load(store, at) {
  let now = 0, next = 1;
  const timers = new Map(), on = {};
  const timer = (cb, ms, every) => { timers.set(next, {cb, at: now + ms, every: every ? ms : 0}); return next++; };
  const listen = (name, cb) => { (on[name] = on[name] || []).push(cb); };
  const sink = () => {};
  const w = {sessionStorage: store.api, performance: {timeOrigin: at, now: () => now}, URLSearchParams, Promise,
    console: {log: sink, info: sink, warn: sink, error: sink, debug: sink}, ocwFrames: 0,
    ocw: {wasmMemory: () => 336 * 1048576, gpuAllocated: () => JSON.stringify({total: 52 * 1048576})},
    location: {pathname: "/ride/", search: "?route=hills", origin: "https://example.test", href: "https://example.test/ride/"},
    addEventListener: listen, setTimeout: (cb, ms) => timer(cb, ms, false), setInterval: (cb, ms) => timer(cb, ms, true),
    clearTimeout: (n) => timers.delete(n), clearInterval: (n) => timers.delete(n), navigator: {}, innerWidth: 430, innerHeight: 731,
    document: {hidden: false, visibilityState: "visible", readyState: "loading", addEventListener: listen,
      getElementById: () => null, querySelector: () => null, documentElement: {classList: {contains: () => true}}}};
  w.window = w;
  w.globalThis = w;
  vm.runInNewContext(source, w);
  const p = {w, log: w.ocwLog, now: () => now, fps: 45};
  // Rides `s` seconds; every(t) once a second.
  p.ride = (s, every) => {
    const end = now + s * 1000;
    while (now < end) {
      now += 100;
      w.ocwFrames += p.fps / 10;
      for (const [n, t] of [...timers]) {
        if (t.at > now || !timers.has(n)) continue;
        if (t.every) t.at = now + t.every; else timers.delete(n);
        t.cb();
      }
      if (every && now % 1000 === 0) every(now / 1000);
    }
  };
  p.close = () => (on.pagehide || []).forEach((cb) => cb({}));
  return p;
}

// What the app of 2026-12-22 wrote every 2 s: six lines, 2,600 characters.
const flood = (p) => (t) => {
  if (t % 2) return;
  for (let i = 0; i < 6; i++) p.w.console.info("%cINFO%c apps/web/src/world.rs:1445%c draws at " + t + " s, part " + i + ": " + "far view 25/128, ".repeat(25), "", "", "");
};
const died = (store, s, more) => {
  const p = load(store, 1.79e12);
  p.w.console.error("made-up error at the start");
  p.ride(s, (t) => { flood(p)(t); if (more) more(p, t); });
  return p;
};
const cases = {
  // Every minute costs the same, however long the ride: the iPhone's log
  // wrote 15 million characters a minute after five minutes.
  "a minute's saves are bounded": () => {
    const store = tab(), p = died(store, 60);
    for (let m = 2; m <= 12; m++) {
      store.written = store.writes = store.most = 0;
      p.ride(60, flood(p));
      if (store.written > 260000) return `minute ${m}: ${store.written} characters written`;
      if (store.most > 16000) return `minute ${m}: ${store.most} characters at once`;
      if (store.log() > 180000) return `minute ${m}: ${store.log()} characters stored`;
    }
  },
  "a quiet ride writes only its signs of life": () => {
    const store = tab(), p = load(store, 1.79e12);
    p.ride(30);
    store.written = 0;
    p.ride(60);
    if (store.written > 12000) return `${store.written} characters a minute`;
    if (!store.written) return "no sign of life";
  },
  "the last minute, the errors and the first lines are there after a death": () => {
    const store = tab();
    died(store, 292, (p, t) => { if (t === 30) p.w.console.warn("made-up warning in the middle"); if (t === 290) p.fps = 13; });
    const next = load(store, 1.79e12 + 293000), prev = next.log.previous(), text = prev.lines.join("\n");
    if (prev.ended) return "said it was closed: " + prev.ended;
    for (let t = 232; t <= 290; t += 2) for (let i = 0; i < 6; i++) if (!text.includes(`draws at ${t} s, part ${i}`)) return `no line of ${t} s, part ${i}`;
    for (const l of ["page log started", "made-up error at the start", "made-up warning in the middle"]) if (!text.includes(l)) return "lost: " + l;
    const order = prev.lines.map((l) => parseFloat(l.slice(1))).filter((x) => x === x);
    if (order[0] > 1 || order[order.length - 1] < 290) return `from ${order[0]} to ${order[order.length - 1]} s`;
  },
  "the signs of life go on to the end": () => {
    const store = tab();
    died(store, 292, (p, t) => { if (t === 200) p.fps = 13; });
    const q = JSON.parse(load(store, 1.79e12 + 293000).log.state()).previous_pulse;
    if (!(q.t >= 285000)) return `the last one at ${q.t} ms`;
    if (Math.abs(q.fps - 13) > 0.5) return `${q.fps} frames a second`;
    if (q.wasm !== 336 * 1048576 || q.gpu !== 52 * 1048576) return "no memory";
    if (q.beats.length !== 24 || q.beats[0][0] > 180) return `${q.beats.length} beats from ${q.beats[0][0]} s`;
    if (Math.abs(q.beats[0][1] - 45) > 0.5) return `the frame rate before: ${q.beats[0]}`;
  },
  "a closed page says so, and only one load before is kept": () => {
    const store = tab();
    for (let i = 0; i < 4; i++) { const p = load(store, 1.79e12 + i * 1e6); p.ride(120, flood(p)); p.close(); }
    const p = load(store, 1.79e12 + 9e6), prev = p.log.previous();
    if (!/closed normally/.test(prev.ended)) return "ended: " + prev.ended;
    if (store.log() > 180000) return `${store.log()} characters stored`;
    const loads = new Set([...store.map.keys()].filter((k) => k.startsWith("ocw.log.p.")).map((k) => k.split(".")[3]));
    if (loads.size > 2) return `the pieces of ${loads.size} loads`;
    p.log.clear();
    if (p.log.previous()) return "clear kept the load before";
    if (store.log() > 2000) return `${store.log()} characters after clear`;
    p.w.console.log("after the clear");
    p.ride(3);
    const after = load(store, 1.79e12 + 1e7).log.previous();
    if (!after || !after.lines.some((l) => l.includes("after the clear"))) return "nothing kept after a clear";
  },
  "little room: the newest lines win": () => {
    const store = tab(30000);
    died(store, 120);
    const text = load(store, 1.79e12 + 1e6).log.previous().lines.join("\n");
    if (!text.includes("draws at 118 s, part 5")) return "the last lines are gone";
  },
  "the log of a page of the version before is read": () => {
    const store = tab();
    store.map.set("ocw.log.run", JSON.stringify({v: 1, started: "2026-12-26T00:00:00.000Z", page: "/ride/", query: "", ended: "", dropped: 3, lines: ["+   1.000 L old"]}));
    const prev = load(store, 1.79e12).log.previous();
    if (!prev || prev.lines[0] !== "+   1.000 L old") return JSON.stringify(prev);
    const again = load(store, 1.79e12 + 1e6).log.previous();
    if (!again.lines[0].includes("page log started")) return "the next load: " + again.lines[0];
  },
};
const out = {};
for (const [name, run] of Object.entries(cases)) {
  try { out[name] = run() || ""; } catch (e) { out[name] = String(e && e.stack || e); }
}
console.log(JSON.stringify(out));
process.exit(0);
