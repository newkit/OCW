#!/usr/bin/env python3
"""Tests of scripts/spec_version.py: renumbering `| next |` rows at landing,
the lint, and the merge driver with real `git merge` runs in a scratch repo."""

import datetime
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import spec_version as sv  # noqa: E402

SPEC = """# Open Cycling World

Project Description and Technical Architecture
Version 10.85 – November 2026

| Version | Change |
|---|---|
| 10.85 | **Workshop flicker** fixed. |
| 10.84 | **Mac kiosk** (11.6). |
| 10.83 | **Log panel** bar only. |

## 1 Introduction

Text that says nothing about versions.

## 11.2 Build machines

- **Faster merges (v10.04).** Merge checks.
"""

D = datetime.date(2026, 12, 19)


def with_rows(text: str, *rows: str) -> str:
    return text.replace("|---|---|\n", "|---|---|\n" + "".join(r + "\n" for r in rows), 1)


class Renumber(unittest.TestCase):
    def test_no_next_rows_changes_nothing(self):
        out, given = sv.renumber(SPEC, D)
        self.assertEqual(out, SPEC)
        self.assertEqual(given, [])

    def test_one_row_and_reference(self):
        t = with_rows(SPEC, "| next | **Merge queue** (11.2 *The merge queue*). |")
        t = t.replace("Merge checks.", "Merge checks. **The merge queue (v-next).**")
        out, given = sv.renumber(t, D)
        self.assertEqual(given, ["10.86"])
        self.assertIn("| 10.86 | **Merge queue**", out)
        self.assertIn("**The merge queue (v10.86).**", out)
        self.assertNotIn("next |", out)
        self.assertIn("Version 10.86 – December 2026\n", out)
        self.assertEqual(sv.lint(out, strict=True), [])

    def test_several_rows_newest_on_top(self):
        t = with_rows(SPEC, "| next | A newest |", "| next | B |", "| next | C oldest |")
        out, given = sv.renumber(t, D)
        self.assertEqual(given, ["10.88", "10.87", "10.86"])
        rows = [ln for ln in out.splitlines() if ln.startswith("| 10.")]
        self.assertEqual(rows[:4], ["| 10.88 | A newest |", "| 10.87 | B |", "| 10.86 | C oldest |",
                                    "| 10.85 | **Workshop flicker** fixed. |"])

    def test_next_row_below_numbered_rows_moves_to_the_top(self):
        # a union merge put main's newer numbered row above the branch's next row
        t = with_rows(SPEC, "| 10.86 | landed first |", "| next | the branch |")
        out, given = sv.renumber(t, D)
        self.assertEqual(given, ["10.87"])
        rows = [ln for ln in out.splitlines() if ln.startswith("| 10.")]
        self.assertEqual(rows[:2], ["| 10.87 | the branch |", "| 10.86 | landed first |"])
        self.assertIn("Version 10.87 – December 2026", out)

    def test_a_row_that_landed_with_another_branch_is_not_numbered_again(self):
        """Batches 34-37: a branch built on a branch brought its rows along,
        and three rows got two to four numbers."""
        text = with_rows(SPEC, "| next | **New** thing. |", "| next | **Workshop flicker** fixed. |")
        out, given = sv.renumber(text, D)
        self.assertEqual(given, ["10.86"])
        self.assertEqual(out.count("**Workshop flicker** fixed."), 1)
        self.assertIn("| 10.86 | **New** thing. |\n| 10.85 | **Workshop flicker** fixed. |", out)
        self.assertEqual(sv.lint(out, strict=True), [])

    def test_a_landed_row_with_its_own_number_in_the_text(self):
        text = with_rows(SPEC, "| next | **New** thing. |", "| next | **Rule** (11.2 *Rule (v-next)*). |",
                         "| 10.86 | **Rule** (11.2 *Rule (v10.86)*). |")
        out, given = sv.renumber(text, D)
        self.assertEqual(given, ["10.87"])
        self.assertEqual(out.count("**Rule**"), 1)

    def test_only_landed_rows_leave_no_next_and_no_v_next(self):
        text = with_rows(SPEC, "| next | **Mac kiosk** (11.6). |").replace("Merge checks.", "Merge checks (v-next).")
        out, given = sv.renumber(text, D)
        self.assertEqual(given, [])
        self.assertIn("Version 10.85 –", out)
        self.assertIn("Merge checks (v10.84).", out)
        self.assertEqual(sv.lint(out, strict=True), [])

    def test_repeats_with_two_numbers_keep_the_first_and_no_number_is_reused(self):
        text = with_rows(SPEC, "| next | **New** thing. |", "| 10.87 | **Mac kiosk** (11.6). |", "| 10.86 | **Other** row. |")
        out, given = sv.renumber(text, D)
        self.assertEqual(given, ["10.88"])
        self.assertNotIn("| 10.87 |", out)
        self.assertIn("| 10.84 | **Mac kiosk** (11.6). |", out)
        self.assertIn("| 10.86 | **Other** row. |", out)

    def test_header_in_another_month_and_year(self):
        t = with_rows(SPEC, "| next | x |")
        out, _ = sv.renumber(t, datetime.date(2027, 1, 2))
        self.assertIn("Version 10.86 – January 2027\n", out)
        self.assertNotIn("November", out.split("| Version")[0])

    def test_minor_rolls_over(self):
        t = with_rows(SPEC.replace("10.85", "10.99"), "| next | a |", "| next | b |")
        out, given = sv.renumber(t, D)
        self.assertEqual(given, ["11.01", "11.00"])

    def test_two_digit_minor_compares_as_number(self):
        t = SPEC.replace("| 10.83 |", "| 10.9 |")  # an old one-digit row is lower than 10.85
        out, given = sv.renumber(with_rows(t, "| next | x |"), D)
        self.assertEqual(given, ["10.86"])

    def test_idempotent(self):
        t = with_rows(SPEC, "| next | a |", "| next | b |").replace("Merge checks.", "see v-next")
        once, _ = sv.renumber(t, D)
        twice, given = sv.renumber(once, D)
        self.assertEqual(once, twice)
        self.assertEqual(given, [])

    def test_whitespace_in_next_cell(self):
        out, given = sv.renumber(with_rows(SPEC, "|  next  | spaced |"), D)
        self.assertEqual(given, ["10.86"])
        self.assertIn("| 10.86 | spaced |", out)

    def test_word_next_elsewhere_is_left(self):
        t = with_rows(SPEC, "| next | row |").replace("Merge checks.", "the next merge; v-nextgen; vnext")
        out, _ = sv.renumber(t, D)
        self.assertIn("the next merge; v-nextgen; vnext", out)

    def test_v_next_in_a_code_span_is_a_mention_and_stays(self):
        t = with_rows(SPEC, "| next | rows written `\\| next \\|`, refs `v-next` |").replace(
            "Merge checks.", "Merge checks (v-next): write `v-next` or ``a `v-next` b``.")
        out, _ = sv.renumber(t, D)
        self.assertIn("Merge checks (v10.86): write `v-next` or ``a `v-next` b``.", out)
        self.assertIn("refs `v-next` |", out)
        self.assertEqual(sv.lint(out, strict=True), [])
        only_mentions = SPEC.replace("Merge checks.", "write `v-next`")
        self.assertEqual(sv.lint(only_mentions), [])
        self.assertEqual(sv.lint(only_mentions, strict=True), [])

    def test_cli_write(self):
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "SPECIFICATION.md"
            p.write_text(with_rows(SPEC, "| next | cli |"), encoding="utf-8")
            self.assertEqual(sv.main(["renumber", str(p), "--date", "2026-12-19"]), 0)
            self.assertIn("| next | cli |", p.read_text(encoding="utf-8"))  # without --write: unchanged
            self.assertEqual(sv.main(["renumber", "--write", str(p), "--date", "2026-12-19"]), 0)
            self.assertIn("| 10.86 | cli |", p.read_text(encoding="utf-8"))
            self.assertEqual(sv.main(["lint", "--strict", str(p)]), 0)


class Lint(unittest.TestCase):
    def test_clean_spec(self):
        self.assertEqual(sv.lint(SPEC), [])
        self.assertEqual(sv.lint(SPEC, strict=True), [])

    def test_next_rows_fine_on_a_branch_not_on_main(self):
        t = with_rows(SPEC, "| next | a |").replace("Merge checks.", "(v-next)")
        self.assertEqual(sv.lint(t), [])
        probs = sv.lint(t, strict=True)
        self.assertEqual(len(probs), 2)
        self.assertEqual(probs[0][0], 8)
        self.assertIn("renumber --write", probs[0][1])

    def test_a_row_twice_is_a_problem_on_main(self):
        text = with_rows(SPEC, "| 10.86 | **Mac kiosk** (11.6). |")
        self.assertEqual(sv.lint(text), [])
        self.assertEqual([m for _, m in sv.lint(text, strict=True)], ["version row 10.84 repeats row 10.86"])

    def test_reference_without_row(self):
        t = SPEC.replace("Merge checks.", "(v-next)")
        probs = sv.lint(t)
        self.assertEqual(len(probs), 1)
        self.assertIn("without", probs[0][1])

    def test_missing_header_and_table(self):
        self.assertTrue(sv.lint(SPEC.replace("Version 10.85 – November 2026", "Version ten")))
        self.assertTrue(sv.lint("# no table\n"))

    def test_real_spec_passes_the_branch_lint(self):
        spec = HERE.parent / "SPECIFICATION.md"
        self.assertEqual(sv.lint(spec.read_text(encoding="utf-8")), [])


def git(cwd, *args, check=True):
    return subprocess.run(["git", *args], cwd=cwd, capture_output=True, text=True, check=check)


class GitMerge(unittest.TestCase):
    """Two branches add `| next |` rows at the same place: with the driver git
    merges them without a conflict; without it git conflicts."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="ocw-spec-version-test-")
        self.repo = Path(self.tmp.name)
        git(self.repo, "init", "-q", "-b", "main")
        git(self.repo, "config", "user.email", "ada.rider@example.invalid")
        git(self.repo, "config", "user.name", "Ada Rider")
        git(self.repo, "config", "commit.gpgsign", "false")
        (self.repo / ".gitattributes").write_text("SPECIFICATION.md merge=ocw-spec\n")
        (self.repo / "SPECIFICATION.md").write_text(SPEC, encoding="utf-8")
        git(self.repo, "add", ".")
        git(self.repo, "commit", "-q", "-m", "base")

    def tearDown(self):
        self.tmp.cleanup()

    def driver(self):
        script = str(HERE / "spec_version.py")
        git(self.repo, "config", "merge.ocw-spec.driver",
            '"%s" "%s" merge-driver %%O %%A %%B %%L' % (sys.executable, script))

    def branch(self, name, edit):
        git(self.repo, "checkout", "-q", "-b", name, "main")
        p = self.repo / "SPECIFICATION.md"
        p.write_text(edit(p.read_text(encoding="utf-8")), encoding="utf-8")
        git(self.repo, "commit", "-q", "-am", name)
        git(self.repo, "checkout", "-q", "main")

    def two_branches(self):
        self.branch("a", lambda t: with_rows(t, "| next | **A** feature. |").replace(
            "Text that says nothing about versions.", "Text. **A (v-next).**"))
        self.branch("b", lambda t: with_rows(t, "| next | **B** feature. |").replace(
            "- **Faster merges (v10.04).** Merge checks.", "- **Faster merges (v10.04).** Merge checks.\n- **B (v-next).**"))

    def land(self, name):
        """The merge agent's landing: merge, renumber, commit."""
        r = git(self.repo, "merge", "--no-ff", "-q", "-m", "Merge " + name, name, check=False)
        if r.returncode:
            return r
        p = self.repo / "SPECIFICATION.md"
        out, _ = sv.renumber(p.read_text(encoding="utf-8"), D)
        p.write_text(out, encoding="utf-8")
        git(self.repo, "commit", "-q", "-am", "Spec: version numbers at landing")
        return r

    def test_without_driver_git_conflicts(self):
        self.two_branches()
        git(self.repo, "merge", "-q", "--no-ff", "-m", "a", "a")
        r = git(self.repo, "merge", "-q", "--no-ff", "-m", "b", "b", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("CONFLICT", r.stdout + r.stderr)

    def test_landing_one_after_the_other(self):
        self.driver()
        self.two_branches()
        self.assertEqual(self.land("a").returncode, 0)
        # main moved: b lands on top of a's numbered row
        r = self.land("b")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        text = (self.repo / "SPECIFICATION.md").read_text(encoding="utf-8")
        rows = [ln for ln in text.splitlines() if ln.startswith("| 10.")]
        self.assertEqual(rows[:3], ["| 10.87 | **B** feature. |", "| 10.86 | **A** feature. |",
                                    "| 10.85 | **Workshop flicker** fixed. |"])
        self.assertIn("**A (v10.86).**", text)
        self.assertIn("**B (v10.87).**", text)
        self.assertIn("Version 10.87 – December 2026", text)
        self.assertEqual(sv.lint(text, strict=True), [])
        self.assertNotIn("<<<<<<<", text)

    def test_branch_takes_in_main_without_conflict(self):
        # the branch merges main after another branch landed (both added rows at the top)
        self.driver()
        self.two_branches()
        self.land("a")
        git(self.repo, "checkout", "-q", "b")
        r = git(self.repo, "merge", "-q", "--no-ff", "-m", "main into b", "main", check=False)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        text = (self.repo / "SPECIFICATION.md").read_text(encoding="utf-8")
        self.assertIn("| next | **B** feature. |", text)
        self.assertIn("| 10.86 | **A** feature. |", text)
        self.assertEqual(sv.lint(text), [])
        out, given = sv.renumber(text, D)
        self.assertEqual(given, ["10.87"])
        self.assertLess(out.index("| 10.87 |"), out.index("| 10.86 |"))

    def test_body_conflicts_still_conflict(self):
        self.driver()
        self.branch("x", lambda t: t.replace("Text that says nothing about versions.", "Text X."))
        self.branch("y", lambda t: t.replace("Text that says nothing about versions.", "Text Y."))
        git(self.repo, "merge", "-q", "--no-ff", "-m", "x", "x")
        r = git(self.repo, "merge", "-q", "--no-ff", "-m", "y", "y", check=False)
        self.assertNotEqual(r.returncode, 0)
        text = (self.repo / "SPECIFICATION.md").read_text(encoding="utf-8")
        self.assertIn("<<<<<<< ours", text)
        self.assertIn("Text X.", text)
        self.assertIn("Text Y.", text)
        self.assertIn("| 10.85 |", text)  # the table is back in place
        self.assertNotIn(sv.PLACEHOLDER, text)

    def test_installed_driver_command(self):
        # the command install-driver writes runs the checkout's script and falls back without it
        git(self.repo, "config", "merge.ocw-spec.driver", sv.DRIVER)
        (self.repo / "scripts").mkdir()
        (self.repo / "scripts" / "spec_version.py").write_text((HERE / "spec_version.py").read_text())
        git(self.repo, "add", ".")
        git(self.repo, "commit", "-q", "-m", "script")
        self.two_branches()
        self.assertEqual(self.land("a").returncode, 0)
        self.assertEqual(self.land("b").returncode, 0)
        text = (self.repo / "SPECIFICATION.md").read_text(encoding="utf-8")
        self.assertIn("| 10.87 | **B** feature. |", text)


class MergeCheckLanding(unittest.TestCase):
    """merge_check.py's part: the strict lint of the landed tree and main, and
    the landing commit after a passing --merge check."""

    def setUp(self):
        import merge_check as mc
        self.mc = mc
        self.tmp = tempfile.TemporaryDirectory(prefix="ocw-spec-landing-test-")
        self.repo = Path(self.tmp.name)
        git(self.repo, "init", "-q", "-b", "main")
        git(self.repo, "config", "user.email", "bea.climber@example.invalid")
        git(self.repo, "config", "user.name", "Bea Climber")
        git(self.repo, "config", "commit.gpgsign", "false")
        (self.repo / "scripts").mkdir()
        (self.repo / "scripts" / "spec_version.py").write_text((HERE / "spec_version.py").read_text())
        (self.repo / "lib.rs").write_text("fn a() {}\n")
        (self.repo / "SPECIFICATION.md").write_text(with_rows(SPEC, "| next | **Landing** test. |"), encoding="utf-8")
        git(self.repo, "add", ".")
        git(self.repo, "commit", "-q", "-m", "merge")
        (self.repo / "other.rs").write_text("uncommitted\n")  # never part of the landing commit

    def tearDown(self):
        self.tmp.cleanup()

    def test_the_spec_lint_checks_next_rows_and_is_strict_after_landing(self):
        mc = self.mc
        self.assertIn("scripts/spec_version.py lint SPECIFICATION.md", mc.SPEC_LINT)
        self.assertTrue(mc.SPEC_LINT_STRICT.endswith("--strict"))
        p = {"lint": [("fmt", "f"), ("spec-lint", mc.SPEC_LINT)], "spec-lint": [("spec-lint", mc.SPEC_LINT)]}
        self.assertIs(mc.with_spec_lint(p, False), p)
        strict = mc.with_spec_lint(p, True)
        self.assertEqual(strict["lint"], [("fmt", "f"), ("spec-lint", mc.SPEC_LINT_STRICT)])
        self.assertEqual(strict["spec-lint"], [("spec-lint", mc.SPEC_LINT_STRICT)])
        self.assertIn(("spec-version", "python3 scripts/test_spec_version.py"), mc.EXTRA_A)

    def test_land_spec_commits_only_the_spec_and_the_landed_tree_needs_the_spec_lint_only(self):
        mc = self.mc
        checked = mc.tree_hash(self.repo)
        rdir = self.repo.parent / (self.repo.name + "-checks")
        self.addCleanup(subprocess.run, ["rm", "-rf", str(rdir)])
        mc.write_record({"tree": checked, "exit": 0, "time": "t"}, rdir)
        self.assertEqual(mc.land_spec(self.repo), ["10.86"])
        self.assertEqual(git(self.repo, "status", "--porcelain").stdout.strip(), "?? other.rs")
        self.assertIn("version numbers at landing (10.86)", git(self.repo, "log", "-1", "--format=%s").stdout)
        text = (self.repo / "SPECIFICATION.md").read_text(encoding="utf-8")
        self.assertIn("| 10.86 | **Landing** test. |", text)
        kind, base, _ = mc.decide(mc.tree_hash(self.repo), [(checked, checked)], rdir, self.repo)
        self.assertEqual((kind, base), ("spec-lint", checked))
        self.assertEqual(mc.land_spec(self.repo), [], "nothing left to number")
        # a branch whose only next row landed with another branch: the row goes
        (self.repo / "SPECIFICATION.md").write_text(with_rows(text, "| next | **Landing** test. |"), encoding="utf-8")
        git(self.repo, "commit", "-q", "-am", "stacked branch")
        self.assertEqual(mc.land_spec(self.repo), ["no new row"])
        self.assertEqual((self.repo / "SPECIFICATION.md").read_text(encoding="utf-8"), text)

    def test_a_passing_merge_check_lands_and_checks_the_landed_tree(self):
        mc = self.mc
        calls = []

        def fake_check(a):
            calls.append((a.merge, a.landed, list(a.base)))
            return 0
        saved = mc.check, mc.land_spec, mc.tree_hash
        self.addCleanup(lambda: setattr(mc, "check", saved[0]) or setattr(mc, "land_spec", saved[1])
                        or setattr(mc, "tree_hash", saved[2]))
        mc.check = fake_check
        mc.land_spec = lambda: saved[1](self.repo)
        mc.tree_hash = lambda root=None: saved[2](self.repo)
        checked = mc.tree_hash()
        self.assertEqual(mc.main(["--merge"]), 0)
        self.assertEqual(calls, [(True, False, []), (True, True, [checked])])
        # a branch's own check and a failed merge check never land
        calls.clear()
        (self.repo / "SPECIFICATION.md").write_text(with_rows(SPEC, "| next | again |"), encoding="utf-8")
        git(self.repo, "commit", "-q", "-am", "again")
        self.assertEqual(mc.main([]), 0)
        self.assertEqual(calls, [(False, False, [])])
        mc.check = lambda a: 1
        self.assertEqual(mc.main(["--merge"]), 1)
        self.assertIn("| next | again |", (self.repo / "SPECIFICATION.md").read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main(verbosity=2)
