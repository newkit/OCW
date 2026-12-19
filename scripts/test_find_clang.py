#!/usr/bin/env python3
"""Tests of scripts/find-clang.sh with fake clang binaries in a temp dir."""
import os, stat, subprocess, tempfile, unittest

SCRIPT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "find-clang.sh")


def fake(d, name, version, ok=True):
    # --version prints a clang banner; compiling (stdin '-') succeeds only when ok
    p = os.path.join(d, name)
    open(p, "w").write(
        "#!/bin/sh\n"
        'case "$1" in --version) echo "clang version %s.1.0 (fake)"; exit 0;; esac\n'
        "cat >/dev/null; exit %d\n" % (version, 0 if ok else 1))
    os.chmod(p, os.stat(p).st_mode | stat.S_IXUSR)


class FindClang(unittest.TestCase):
    def run_find(self, setup):
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as d:
            setup(d)
            # only the fakes plus the basic tools (no real clang): a private bin with symlinks
            tools = os.path.join(d, "tools"); os.mkdir(tools)
            for t in ("bash", "sed", "head", "sort", "uname", "cat", "env", "printf"):
                for base in ("/usr/bin", "/bin"):
                    if os.path.exists(os.path.join(base, t)):
                        os.symlink(os.path.join(base, t), os.path.join(tools, t)); break
            env = {"PATH": d + ":" + tools}
            r = subprocess.run([os.path.join(tools, "bash"), SCRIPT], env=env, capture_output=True, text=True)
            return r.returncode, r.stdout.strip(), r.stderr.strip(), d

    def test_versioned_clang_21(self):
        def s(d): fake(d, "clang++-21", 21); fake(d, "clang-21", 21)
        rc, out, err, d = self.run_find(s)
        self.assertEqual(rc, 0, err)
        self.assertEqual(out, "CC=%s/clang-21 CXX=%s/clang++-21" % (d, d))

    def test_highest_version_wins(self):
        def s(d):
            for n in (21, 22): fake(d, "clang++-%d" % n, n); fake(d, "clang-%d" % n, n)
        rc, out, err, d = self.run_find(s)
        self.assertEqual(rc, 0, err)
        self.assertIn("clang++-22", out)

    def test_plain_clang_22(self):
        def s(d): fake(d, "clang++", 22); fake(d, "clang", 22)
        rc, out, err, d = self.run_find(s)
        self.assertEqual(rc, 0, err)
        self.assertEqual(out, "CC=%s/clang CXX=%s/clang++" % (d, d))

    def test_clang_18_refused(self):
        def s(d): fake(d, "clang++", 18); fake(d, "clang", 18); fake(d, "clang++-18", 18)
        rc, out, err, d = self.run_find(s)
        self.assertEqual(rc, 1)
        self.assertIn("needs clang >= 21", err)
        self.assertIn("sudo dnf install clang clang-devel lld", err)

    def test_no_clang_at_all(self):
        rc, out, err, d = self.run_find(lambda d: None)
        self.assertEqual(rc, 1)
        self.assertIn("needs clang >= 21", err)

    def test_broken_header_test_refused(self):
        def s(d): fake(d, "clang++-21", 21, ok=False); fake(d, "clang-21", 21)
        rc, out, err, d = self.run_find(s)
        self.assertEqual(rc, 1)
        self.assertIn("cannot compile '#include <algorithm>'", err)


if __name__ == "__main__":
    unittest.main()
