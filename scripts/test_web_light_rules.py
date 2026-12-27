#!/usr/bin/env python3
"""The rules of the light version of phones and tablets (spec 14 Phase 10,
10G; `ocwLight` in apps/web/web/ocw-gpu.js) as a table: 15 devices, the
address, a saved quality, the memory of closed rides. Needs Node.js, no
browser and no build; about a second. The page itself in WebKit and
Chromium: scripts/test-web-light.py.

    python3 scripts/test_web_light_rules.py

Part of `make test-unit`, of every merge check (merge_check.py EXTRA_A) and
of GitHub's CI. Without Node.js the cases are skipped and said so; with
OCW_NEED_NODE=1 (GitHub's CI) a missing Node.js is a failure.
"""
import importlib.util
import json
import os
import shutil
import subprocess
import sys
import unittest
from pathlib import Path

sys.dont_write_bytecode = True  # no __pycache__ in scripts/
HERE = Path(__file__).resolve().parent


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, HERE / file)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


GPU_JS = HERE.parent / "apps/web/web/ocw-gpu.js"
# The page's rules of the light version (ocw-gpu.js `ocwLight`), as Node.js
# runs them: each device of scripts/test-web-light.py by a plain link, then
# the rules for one iPhone, one Android phone and one computer.
LIGHT_NODE = r"""
(0, eval)(require("fs").readFileSync(process.argv[1], "utf8"));
const devices = JSON.parse(process.argv[2]);
const G = globalThis.ocwGpuChoice, L = globalThis.ocwLight;
const mem = (init) => { const m = new Map(Object.entries(init || {})); return {map: m, getItem: (k) => m.has(k) ? m.get(k) : null,
  setItem: (k, v) => m.set(k, String(v)), removeItem: (k) => m.delete(k)}; };
const broken = {getItem() { throw new Error("x"); }, setItem() { throw new Error("x"); }, removeItem() { throw new Error("x"); }};
const facts = {}, table = {};
for (const [n, d] of Object.entries(devices)) {
  const nav = {userAgent: d.ua, platform: d.platform, vendor: d.vendor, maxTouchPoints: d.touch};
  if (d.uad !== null) nav.userAgentData = {mobile: d.uad};
  const win = {matchMedia: (q) => ({matches: d.coarse && q === "(pointer: coarse)"})};
  const f = facts[n] = G.facts(nav, win);
  const r = L.decide({facts: f, query: new URLSearchParams("route=hills"), kind: "route", saved: "auto"});
  table[n] = {kind: f.kind, info: G.deviceInfo(nav, win).kind, level: r.level, memory: r.memory, quality: r.quality, light: r.light,
    line: L.line(r, f), pixels: G.pixelRatioCap(f, new URLSearchParams(""), d.size[2], d.engine !== "webkit", r.level)};
}
const decide = (n, q, o) => { const r = L.decide(Object.assign({facts: facts[n], query: new URLSearchParams(q), kind: "world",
  saved: "auto"}, o || {})); return [r.level, r.memory, r.quality, r.light, r.stop]; };
// The browser's locks, as far as the page uses them: `die` drops a tab's.
const fakeLocks = () => { const held = new Map(); return {held, die: (tab) => held.delete("ocw.light.ride." + tab),
  request(name, f) { const p = f({name}); if (p) { held.set(name, 1); p.then(() => held.delete(name)); } return Promise.resolve(p); },
  query: async () => ({held: [...held.keys()].map((name) => ({name}))})}; };
// A life of rides on one device: each step a ride of `q` for `s` seconds,
// ended by `end` ("closed": normally, "died", "background": died there, "alive": not),
// in this tab or in a new one (`tab`), `wait` seconds after the last.
// `opened`: in the background, `chose`: a graphics quality in the ride,
// `locks`: the browser has Web Locks.
const life = async (n, steps, locks) => {
  let t = 1e12, build = "1";
  const local = mem(), out = [], known = locks ? fakeLocks() : undefined;
  let tab = mem();
  for (const s of steps) {
    if (s.build) build = s.build;
    if (s.tab) tab = mem();
    if (s.wait) t += s.wait * 1000;
    const rides = L.rides({facts: facts[n], local, tab, build, locks: known, now: () => t});
    const kind = s.kind || "world", saved = s.saved || "auto", query = new URLSearchParams(s.q || "");
    const after = rides.died(await L.living(known));
    const d = L.decide({facts: facts[n], query, kind, record: rides.record(), saved, after, anyway: s.anyway});
    out.push([d.stop ? "stop" : d.level, d.quality, after && after.what].concat(s.note ? [L.deathNote(d, after, facts[n], query)] : []));
    if (d.stop) continue;
    rides.start({kind, level: d.level, quality: d.quality || query.get("quality") || saved}, !!s.opened);
    if (s.chose) rides.quality(s.chose);
    for (let i = 0; i < (s.s || 60) / 5; i++) { t += 5000; rides.beat(true); }
    if (s.end === "background") rides.hidden(true);
    if (s.end === "closed" || !s.end) { rides.close(); await null; }
    else if (known && s.end !== "alive") known.die(tab.getItem("ocw.light.tab"));
  }
  return out;
};
const died = {end: "died"};
(async () => {
const out = {
  table, start: L.START, levels: L.LEVELS,
  asked: Object.fromEntries(["", "light=off", "light=on", "light=minimal", "light=nonsense", "memory=normal", "memory=phone", "memory=auto",
    "quality=high", "quality=low"].map((q) => [q, decide("iphone", q)])),
  asked_pc: Object.fromEntries(["", "light=on", "light=saver", "memory=saver", "light=saver&quality=high"].map((q) => [q, decide("pc-chrome", q)])),
  saved: [decide("android-phone", "", {saved: "high"}), decide("android-phone", "quality=low", {saved: "high"})],
  toml: [L.savedQuality(mem({"ocw-settings": '[audio]\nquality = "low"\n\n[display]\nfps = true\nquality = "high"\n'})),
    L.savedQuality(mem()), L.savedQuality(broken), L.savedQuality(mem({"ocw-settings": '[audio]\nquality = "high"\n'}))],
  iphone: await life("iphone", [died, died, {}, {anyway: true, end: "died"}, {}, {kind: "route"}, {q: "light=saver"}, {build: "2"}]),
  android: await life("android-phone", [died, died, {}, {tab: true}]),
  held: await life("iphone", [died, {s: 400}, died, {}, {tab: true}, {}]),
  long: await life("iphone", [died, {s: 900, end: "died"}, {}]),
  background: await life("iphone", [{end: "background"}, {}]),
  // In a new tab: soon after, with and without locks; an hour later.
  new_tab: await life("iphone", [died, {tab: true, wait: 1}], true),
  new_tab_alive: await life("iphone", [{end: "alive"}, {tab: true, wait: 10}], true),
  no_locks: await life("iphone", [died, {tab: true, wait: 3, s: 5, kind: "route"}, {tab: true, wait: 30}]),
  later_tab: await life("iphone", [died, {tab: true, wait: 3600}]),
  two_die: await life("iphone", [died, {tab: true, wait: 1, s: 5, end: "died"}, {tab: true, wait: 30}]),
  // Two marks at once: this tab's ride was closed behind, the other died.
  died_and_behind: (() => { const local = mem(), tab = mem(), o = {facts: facts.iphone, local, build: "1"}, ride = {kind: "world", level: "saver",
      quality: "auto"};
    L.rides(Object.assign({tab: mem(), now: () => 1e12}, o)).start(ride);
    L.rides(Object.assign({tab, now: () => 1e12 + 1000}, o)).start(ride, true);
    const r = L.rides(Object.assign({tab, now: () => 1e12 + 60000}, o));
    return [r.died(null).what, r.record().died, r.died(null)]; })(),
  opened_behind: await life("android-phone", [{opened: true, end: "died"}, {}]),
  quality: await life("android-phone", [{saved: "high", end: "died", note: 1}, {saved: "high", note: 1}, {saved: "high", note: 1}, {saved: "medium"}]),
  // quality=high in the address closes the page twice: the levels are fine.
  quality_link: await life("iphone", [{q: "quality=high", end: "died"}, {tab: true, wait: 60, q: "quality=high", note: 1},
    {q: "quality=high", end: "died"}, {tab: true, wait: 60, note: 1}]),
  // A saved high, but the ride ran low: the level it is.
  quality_unused: await life("iphone", [{saved: "high", q: "quality=low", end: "died"}, {saved: "high", q: "quality=low", note: 1}]),
  // High chosen in the ride: what it dies of; chosen again: tried again.
  quality_chosen: await life("iphone", [{chose: "high", end: "died"}, {saved: "high", chose: "high"}, {saved: "high", end: "died"},
    {saved: "high"}]),
  other_kind: await life("iphone", [died, {kind: "route", note: 1}]),
  lightest_first: await life("iphone", [{kind: "route", q: "light=minimal", end: "died"}, {tab: true, wait: 60, kind: "route"}]),
  lighter_first: await life("android-phone", [{q: "light=saver", end: "died"}, {tab: true, wait: 60}, {q: "light=phone", end: "died"}, {}]),
  pc: await life("pc-chrome", [died, died, {}, {}]),
  no_storage: (() => { const r = L.rides({facts: facts.iphone, local: broken, tab: broken, build: "1"}); r.start({kind: "world", level: "saver"});
    r.beat(true); r.hidden(true); r.quality("high"); r.close(); r.forget(); return [r.died(null), r.record()]; })(),
  card: L.stopCard("world", facts["iphone"], "https://h/ride/?world=x&free=1&memory=minimal&quality=low&gpu=webgl2"),
  card_smallest: L.stopCard("route", facts["ipad-as-mac"], "https://h/ride/?route=loop&bots=0&light=minimal"),
  failed: await (async () => {
    const o = {gpu: null, webgl2: () => true}, out = {};
    for (const [n, light] of [["android-phone", true], ["pc-chrome", false]]) {
      const storage = mem();
      G.remember(storage, facts[n].ua, "device lost", "2026-12-01", "1");
      out[n] = [(await G.choose(Object.assign({facts: facts[n], storage, light, query: new URLSearchParams("")}, o))).note,
        (await G.choose(Object.assign({facts: facts[n], storage, light, query: new URLSearchParams("gpu=webgl2&webgpu-failed=1")}, o))).note];
    }
    return out;
  })(),
};
console.log(JSON.stringify(out));
})();
"""


class LightVersion(unittest.TestCase):
    """Phones and tablets ride the light version by themselves (spec 14
    Phase 10, 10G *The light version*): the page's rules as a table. The
    page itself in WebKit and Chromium: scripts/test-web-light.py."""

    @classmethod
    def setUpClass(cls):
        node = shutil.which("node") or shutil.which("nodejs")
        if not node:
            if os.environ.get("OCW_NEED_NODE") == "1":
                raise AssertionError("no Node.js here")
            raise unittest.SkipTest("no Node.js here: the light version's rules were not tested")
        cls.devices = load("test_web_light", "test-web-light.py").DEVICES
        r = subprocess.run([node, "-e", LIGHT_NODE, str(GPU_JS), json.dumps(cls.devices)],
                           capture_output=True, text=True, timeout=60)
        if r.returncode:
            raise AssertionError(r.stderr)
        cls.got = json.loads(r.stdout)

    def test_each_device_by_a_plain_link(self):
        for name, d in self.devices.items():
            got = self.got["table"][name]
            light = d["kind"] in ("phone", "tablet")
            pixels = 1.5 if d["engine"] == "webkit" and light else None
            self.assertEqual(got, {"kind": d["kind"], "info": d["kind"], "level": d["level"], "memory": d["memory"],
                                   "quality": None, "light": light, "pixels": pixels,
                                   "line": "Light version · more detail: Settings → Display"
                                   if light else ""}, name)

    def test_the_levels_are_the_apps_and_the_start_is_one_of_them(self):
        rust = (HERE.parent / "apps/web/src/memory.rs").read_text()
        self.assertEqual(self.got["levels"][0], "full")
        for level in self.got["levels"][1:]:
            self.assertIn(f'"{level}" => Some(Some(Self::', rust)
        for level in self.got["start"].values():
            self.assertIn(level, self.got["levels"][1:])

    def test_the_address_wins(self):
        # [level, memory, quality, light, stop]
        self.assertEqual(self.got["asked"], {
            "": ["saver", "saver", None, True, False],
            "light=off": ["full", "normal", None, False, False],
            "light=on": ["saver", "saver", None, True, False],
            "light=minimal": ["minimal", "minimal", None, True, False],
            "light=nonsense": ["saver", "saver", None, True, False],
            "memory=normal": ["full", "normal", None, False, False],
            "memory=phone": ["phone", "phone", None, True, False],
            "memory=auto": ["saver", "saver", None, True, False],
            "quality=high": ["saver", "saver", None, False, False],
            "quality=low": ["saver", "saver", None, True, False]})
        self.assertEqual(self.got["asked_pc"], {
            "": ["full", None, None, False, False],
            "light=on": ["phone", "phone", "low", True, False],
            "light=saver": ["saver", "saver", "low", True, False],
            "memory=saver": ["saver", "saver", "low", False, False],
            "light=saver&quality=high": ["saver", "saver", None, False, False]})

    def test_a_saved_quality_wins(self):
        self.assertEqual(self.got["toml"], ["high", "auto", "auto", "auto"])
        self.assertEqual(self.got["saved"], [["phone", "phone", None, False, False], ["phone", "phone", None, True, False]])

    def test_a_closed_ride_is_remembered(self):
        # [the level (or stop), a lower quality, what the last ride's end was]
        self.assertEqual(self.got["iphone"], [
            ["saver", None, None], ["minimal", None, "level"], ["stop", None, "level"],
            ["minimal", None, None],                              # Try again …
            ["stop", None, "level"], ["saver", None, None],       # … a test route is remembered for itself
            ["saver", None, None],                                # light=saver in the address
            ["saver", None, None]])                               # an update of the app
        self.assertEqual(self.got["android"], [["phone", None, None], ["saver", None, "level"], ["minimal", None, "level"],
                                               ["minimal", None, None]])

    def test_what_held_is_ridden_again(self):
        # Closed once at the lightest level, but a long ride held there.
        self.assertEqual(self.got["held"], [["saver", None, None], ["minimal", None, "level"], ["minimal", None, None],
                                            ["stop", None, "level"], ["minimal", None, None], ["minimal", None, None]])
        self.assertEqual(self.got["long"], [["saver", None, None], ["minimal", None, "level"], ["minimal", None, "long"]])

    def test_what_is_no_closed_ride(self):
        self.assertEqual(self.got["background"], [["saver", None, None], ["saver", None, "background"]])
        # It goes on in another tab.
        self.assertEqual(self.got["new_tab_alive"][1], ["saver", None, None])
        # Opened in the background and closed there, never looked at.
        self.assertEqual(self.got["opened_behind"], [["phone", None, None], ["phone", None, "background"]])

    def test_a_ride_that_died_in_another_tab(self):
        # The rider opens the link again in a new tab: at once with the
        # browser's locks …
        self.assertEqual(self.got["new_tab"][1], ["minimal", None, "level"])
        # … without them the mark of the first ride stays, whatever is
        # ridden meanwhile, and counts once it is old enough.
        self.assertEqual(self.got["no_locks"], [["saver", None, None], ["saver", None, None], ["minimal", None, "level"]])
        self.assertEqual(self.got["later_tab"][1], ["minimal", None, "level"])
        self.assertEqual(self.got["died_and_behind"], ["level", {"world": ["saver"]}, None])
        self.assertEqual(self.got["two_die"][1:], [["saver", None, None], ["minimal", None, "level"]])

    def test_a_quality_that_was_too_much_goes_first(self):
        note = "The browser closed the last ride, probably because it took too much memory. " \
            "This ride uses the low graphics quality instead of high."
        self.assertEqual(self.got["quality"], [["phone", None, None, ""], ["phone", "low", "quality", note],
                                               ["phone", "low", None, ""], ["phone", None, None]])
        # Never the level's fault, however often the link closes the page.
        self.assertEqual(self.got["quality_link"], [["saver", None, None], ["saver", "low", "quality", note],
                                                    ["saver", None, None], ["saver", None, "quality", ""]])

    def test_only_the_quality_the_ride_used_is_blamed(self):
        level, quality, what, note = self.got["quality_unused"][1]
        self.assertEqual([level, quality, what], ["minimal", None, "level"])
        self.assertIn("This ride shows less", note)

    def test_a_quality_chosen_in_the_ride(self):
        self.assertEqual(self.got["quality_chosen"], [["saver", None, None], ["saver", "low", "quality"],
                                                      ["saver", None, None], ["saver", "low", "quality"]])

    def test_a_note_speaks_of_this_ride(self):
        # A real map closed the page; the test route starts as always.
        self.assertEqual(self.got["other_kind"][1], ["saver", None, "level", ""])

    def test_nothing_heavier_than_what_died(self):
        self.assertEqual(self.got["lightest_first"][1][0], "stop")
        self.assertEqual([x[0] for x in self.got["lighter_first"]], ["saver", "minimal", "phone", "minimal"])

    def test_an_old_webgpu_failure_is_no_news_on_a_phone(self):
        phone, pc = self.got["failed"]["android-phone"], self.got["failed"]["pc-chrome"]
        self.assertIsNone(phone[0])
        for note in (phone[1], *pc):
            self.assertIn("WebGPU failed in this browser", note)

    def test_a_computer_forgets_with_a_normal_end(self):
        self.assertEqual(self.got["pc"], [["full", None, None], ["saver", "low", "level"], ["minimal", "low", "level"],
                                          ["full", None, None]])

    def test_a_blocked_storage_rides(self):
        self.assertEqual(self.got["no_storage"], [None, {"died": {}, "quality": [], "held": {}}])

    def test_the_last_card_offers_what_works(self):
        labels = [x["label"] for x in self.got["card"]["links"]]
        self.assertEqual(labels, ["Ride a small test route", "Copy the link for a computer", "Try again"])
        self.assertEqual(self.got["card"]["links"][0]["href"], "?route=loop&bots=0&light=minimal")
        self.assertEqual(self.got["card"]["links"][1]["copy"], "https://h/ride/?world=x&free=1")
        self.assertIn("this phone", self.got["card"]["text"])
        self.assertEqual([x["label"] for x in self.got["card_smallest"]["links"]], labels[1:])


class RunByTheChecks(unittest.TestCase):
    """Else the light version could break and the merge check still pass."""

    def test_in_the_unit_tests_the_merge_check_and_githubs_ci(self):
        line = "python3 scripts/test_web_light_rules.py"
        root = HERE.parent
        unit = (root / "Makefile").read_text().split("\ntest-unit:", 1)[1].split("\n\n", 1)[0]
        self.assertIn("\t" + line, unit)
        extra = (HERE / "merge_check.py").read_text().split("EXTRA_A = [", 1)[1].split("EXTRA_B", 1)[0]
        self.assertIn(line, extra)
        self.assertIn("OCW_NEED_NODE=1 " + line, (root / ".github/workflows/ci.yml").read_text())


if __name__ == "__main__":
    unittest.main()
