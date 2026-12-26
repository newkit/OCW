#!/usr/bin/env python3
"""The first corner of a triangle counts on every WebGL 2 canvas of our pages
(spec 14 Phase 10, 10G *The index copies*): without it WebKit holds more than
a gigabyte of rewritten triangles for a ride. Needs Node.js, no browser:

    python3 scripts/test_web_first_vertex.py

  - both pages load ocw-gpu.js before the script that starts the app, and
    loading it alone sets the corner on every context a canvas makes;
  - no shader of ours has an input marked `flat` that nobody looked at: its
    value comes from one corner, and which one differs with this setting.

Whether the memory itself stays away only WebKit on a Mac shows
(`make test-web-ios` there, by hand). Part of `make test-unit`, of every
merge check (merge_check.py EXTRA_A) and of GitHub's CI (OCW_NEED_NODE=1:
a missing Node.js is a failure).
"""
import json
import os
import re
import shutil
import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
GPU = ROOT / "apps/web/web/ocw-gpu.js"
PAGES = ("apps/web/web/index.html", "apps/workshop/web/index.html")
# (shader, input): why its value is the same at the triangle's three corners.
FLAT_OK = {}
FLAT = re.compile(r"@interpolate\(\s*flat[^)]*\)\s*(\w+)")
NODE = r"""
const vm = require("vm"), set = [];
const gl = {getExtension: (n) => n === "WEBGL_provoking_vertex"
  ? {FIRST_VERTEX_CONVENTION_WEBGL: 0x8E4D, provokingVertexWEBGL: (m) => set.push(m)} : null};
class HTMLCanvasElement { getContext(type) { return type === "webgl2" ? gl : null; } }
const w = {HTMLCanvasElement, console: {log() {}, info() {}, warn() {}, error() {}}, navigator: {}, location: {search: "", href: ""},
  addEventListener() {}, document: {addEventListener() {}}};
w.window = w; w.globalThis = w;
vm.runInNewContext(require("fs").readFileSync(process.argv[1], "utf8"), w);
const same = new HTMLCanvasElement().getContext("webgl2", {antialias: false}) === gl;
console.log(JSON.stringify({same, set}));
"""


def flat_inputs(root):
    """(shader, input) of every `flat` input in our shaders."""
    for top in ("crates", "apps"):
        for d, dirs, files in os.walk(root / top):
            dirs[:] = [x for x in dirs if x not in ("target", "node_modules")]
            for f in files:
                if f.endswith((".wesl", ".wgsl", ".rs")):
                    p = Path(d, f)
                    for m in FLAT.finditer(p.read_text(encoding="utf-8", errors="replace")):
                        yield str(p.relative_to(root)), m.group(1)


class FirstVertex(unittest.TestCase):
    def test_loading_the_script_sets_it_on_a_canvas(self):
        node = shutil.which("node") or shutil.which("nodejs")
        if not node:
            self.assertNotEqual(os.environ.get("OCW_NEED_NODE"), "1", "no Node.js here")
            self.skipTest("no Node.js here: the page's setting was not tested")
        r = subprocess.run([node, "-e", NODE, str(GPU)], capture_output=True, text=True, timeout=60)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(json.loads(r.stdout), {"same": True, "set": [0x8E4D]})

    def test_the_pages_load_it_before_the_app(self):
        for page in PAGES:
            with self.subTest(page):
                text = (ROOT / page).read_text(encoding="utf-8")
                script = re.search(r'<script src="ocw-gpu\.js"([^>]*)>', text)
                self.assertIsNotNone(script)
                # Neither async nor deferred: before the module that follows.
                self.assertNotRegex(script.group(1), r"\b(async|defer)\b")
                self.assertLess(script.start(), text.index('<script type="module">'))

    def test_no_shader_has_a_flat_input_nobody_looked_at(self):
        found = set(flat_inputs(ROOT))
        self.assertEqual(found - set(FLAT_OK), set(),
                         "a `flat` input takes its value from one corner of the triangle, and the pages change which "
                         "one (spec 10G *The index copies*): make it equal at all three corners and add it to FLAT_OK "
                         "with the reason")
        self.assertEqual(set(FLAT_OK) - found, set(), "gone from the shaders: remove it from FLAT_OK")

    def test_a_flat_input_is_found(self):
        for line in ("    @location(7) @interpolate(flat) kind: u32,", "@location(1) @interpolate(flat, either) kind: u32"):
            self.assertEqual(FLAT.findall(line), ["kind"])
        self.assertEqual(FLAT.findall("@location(1) @interpolate(linear) uv: vec2<f32>"), [])


class RunByTheChecks(unittest.TestCase):
    def test_in_the_unit_tests_the_merge_check_and_githubs_ci(self):
        line = "python3 scripts/test_web_first_vertex.py"
        unit = (ROOT / "Makefile").read_text().split("\ntest-unit:", 1)[1].split("\n\n", 1)[0]
        self.assertIn("\t" + line, unit)
        extra = (ROOT / "scripts/merge_check.py").read_text().split("EXTRA_A = [", 1)[1].split("EXTRA_B", 1)[0]
        self.assertIn(line, extra)
        self.assertIn("OCW_NEED_NODE=1 " + line, (ROOT / ".github/workflows/ci.yml").read_text())


if __name__ == "__main__":
    unittest.main()
