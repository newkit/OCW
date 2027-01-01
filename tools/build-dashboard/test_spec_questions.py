"""Tests of spec_questions.py (no network, no git)."""

import os
import tempfile
import time
import unittest
from pathlib import Path

import spec_questions as sq

SPEC = """# Open Cycling World

Version 2.63 – November 2026

### 3.2.1 Menu

**Open questions**

Still open: switching rides.

### Phase 4 – Avatar and Bicycle Editor

#### 4K – Milestones (proposal)

- **W5 – Backend (Phase 5):** account ledger.
- **W6 – Later:** persistent damage (if Phase 12 Q6 says so), translations.
- **W7 – Kit:** apparel prices (after Q4).
- **W8 – Touch:** touch tests (after Q5).

#### 4L – Open questions (for the user)

- **Q1 – When changes apply:** at once when leaving the workshop (in free ride; new `BikeChange` message, proposal), or keep "from the next start" (v2.7)?
- **Q4 – Apparel:** kit priced in hearts like parts (proposal; body always free), or all apparel free?
- **Q5 – Touch on the kiosk: decided (2026-11-13):** no touchscreen; synthetic events.

### Phase 9 – Sky, Time, Seasons and Weather (planning, 2026-11-12)

#### 9H – Open questions (for the user)

- **Q1 – Whose "now"? Decided (2026-11-12):** the time of the place **in the virtual world**.
- **Q2 – Shared sessions:** who controls the time machine: host / organiser only (recommended), or a personal override?
- **Q6 – Own photos: postponed (2026-11-13):** not possible for now.
- **Q8 – 3D building data (2026-11-13: research):** swissBUILDINGS3D to confirm.
- **Q10 – Priority:** order of S1–S8. Proposal: S1 → S3 → S2.

#### 9G – Architecture and milestones (proposal)

- **Milestones:**
  - **S6** – physics: wind (Q5 decides the trainer part);
  - **S1** – time & sun.

### Phase 11 – VR mode

#### 11E – Open questions (for the user)

- **Q1 – decided (v2.48):** an **Oculus Rift CV1** is the development headset.
- **Q7 – Gates:** make them solid, solid only in wild mode, or only show them (proposal: shown, not solid on the routed road)?

### Phase 12 – Collisions

#### 12J – Open questions (for the user)

- **Q6 – Persistence:** injuries reset per ride (proposal), or carry over?

## 15. Quality Goals

- **Q1 – Stray:** a question outside any phase?
"""


class ParseTest(unittest.TestCase):
    def setUp(self):
        self.qs = sq.parse_questions(SPEC)
        self.by = {q["id"]: q for q in self.qs}

    def test_finds_every_question_with_phase_and_section(self):
        self.assertEqual([q["id"] for q in self.qs], [
            "Phase 4 Q1", "Phase 4 Q4", "Phase 4 Q5", "Phase 9 Q1", "Phase 9 Q2", "Phase 9 Q6", "Phase 9 Q8",
            "Phase 9 Q10", "Phase 11 Q1", "Phase 11 Q7", "Phase 12 Q6", "15 Q1"])
        q = self.by["Phase 4 Q1"]
        self.assertEqual((q["phase"], q["phase_title"], q["section"]), (4, "Avatar and Bicycle Editor", "4L"))
        self.assertEqual(self.by["Phase 9 Q2"]["phase_title"], "Sky, Time, Seasons and Weather")
        self.assertEqual(q["title"], "When changes apply")
        self.assertIn("BikeChange message", q["text"])
        self.assertNotIn("`", q["text"])

    def test_code_block_comments_are_not_headings(self):
        # 11.7's questions were listed under "skip_version" (2026-12-08):
        # a "# comment" in a ```toml block above them was read as a heading.
        text = ("### 11.7 Windows installer\n\n```toml\n# skip_version = \"\"\n```\n\n"
                "- **Q2 (open) – Code signing?** Options: (a) none. Proposal: (a).\n")
        q = sq.parse_questions(text)
        self.assertEqual(len(q), 1)
        self.assertEqual(q[0]["heading"], "11.7 Windows installer")
        self.assertEqual(q[0]["section"], "11.7")

    def test_status_from_the_bold_label(self):
        st = {k: (v["status"], v["status_note"]) for k, v in self.by.items()}
        self.assertEqual(st["Phase 4 Q1"], ("open", ""))
        self.assertEqual(st["Phase 4 Q5"], ("decided", "decided (2026-11-13)"))
        self.assertEqual(st["Phase 9 Q1"], ("decided", "Decided (2026-11-12)"))
        self.assertEqual(self.by["Phase 9 Q1"]["title"], 'Whose "now"?')
        self.assertEqual(st["Phase 9 Q6"], ("decided", "postponed (2026-11-13)"))
        self.assertEqual(st["Phase 9 Q8"], ("open", "2026-11-13: research"))
        self.assertEqual(st["Phase 11 Q1"][0], "decided")
        # A label without a title takes it from the text.
        self.assertEqual(self.by["Phase 11 Q1"]["title"], "an Oculus Rift CV1 is the development headset")

    def test_proposals(self):
        p = {k: v["proposal"] for k, v in self.by.items()}
        self.assertEqual(p["Phase 4 Q1"], "at once when leaving the workshop (in free ride; new BikeChange message)")
        self.assertEqual(p["Phase 4 Q4"], "kit priced in hearts like parts (body always free)")
        self.assertEqual(p["Phase 9 Q2"], "host / organiser only")
        self.assertEqual(p["Phase 9 Q10"], "S1 → S3 → S2")
        self.assertEqual(p["Phase 11 Q7"], "shown, not solid on the routed road")
        self.assertEqual(p["Phase 12 Q6"], "injuries reset per ride")
        self.assertIsNone(p["Phase 9 Q8"])
        self.assertIsNone(p["Phase 4 Q5"])  # decided: no proposal

    def test_blocked_work_names_open_questions_only(self):
        b = sq.blocked_work(SPEC, self.qs)
        self.assertEqual([(x["phase"], x["milestone"], x["waits_for"]) for x in b],
                         [(4, "W6", ["Phase 12 Q6"]), (4, "W7", ["Phase 4 Q4"])])
        # W8 waits for Q5, which is decided; S6's Q5 of Phase 9 does not exist.

    def test_summary_groups_by_phase(self):
        s = sq.summary(self.qs)
        self.assertEqual((s["open"], s["decided"]), (8, 4))
        g = {x["group"]: (x["open"], x["decided"]) for x in s["groups"]}
        self.assertEqual(g["Phase 4"], (2, 1))
        self.assertEqual(g["Phase 9"], (3, 2))
        self.assertEqual([x["group"] for x in s["groups"]][:2], ["Phase 4", "Phase 9"])

    def test_plain(self):
        self.assertEqual(sq.plain("**on** and `ride.damage` [docs](http://x) *Profile*"), "on and ride.damage docs Profile")
        self.assertEqual(sq.plain("ride_input and snake_case stay"), "ride_input and snake_case stay")

    def test_real_spec_parses(self):
        spec = Path(__file__).resolve().parent.parent.parent / "SPECIFICATION.md"
        if not spec.is_file():
            self.skipTest("no SPECIFICATION.md")
        qs = sq.parse_questions(spec.read_text(encoding="utf-8"))
        self.assertGreater(len(qs), 20)
        self.assertEqual(len({q["id"] for q in qs}), len(qs), "question ids are unique")
        for q in qs:
            self.assertTrue(q["title"], q["id"])
            self.assertIn(q["status"], ("open", "decided"))


class FileTest(unittest.TestCase):
    def test_reparsed_when_the_file_changes(self):
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "SPECIFICATION.md"
            p.write_text(SPEC, encoding="utf-8")
            s = sq.SpecQuestions(p)
            self.assertEqual(s.get()["open"], 8)
            self.assertEqual(s.get()["spec_version"], "2.63")
            p.write_text(SPEC.replace("- **Q2 – Shared sessions:**", "- **Q2 – Shared sessions: decided (2026-11-14):**"),
                         encoding="utf-8")
            t = time.time() + 5
            os.utime(p, (t, t))
            self.assertEqual(s.get()["open"], 7)

    def test_missing_file_is_an_error_not_a_crash(self):
        s = sq.SpecQuestions(Path("/nonexistent/SPECIFICATION.md"))
        self.assertIn("error", s.get())
        self.assertEqual(sq.SpecQuestions(None).get()["open"], 0)



class BracketStatusAndLint(unittest.TestCase):
    """Regression (2026-11-17): "Q30 (open) – …" bullets were not read, and
    answers written outside the bold label stayed "open" in the dashboard."""

    TEXT = """### 14 Phases

#### 4N – Character editor

  - **Q30 (open) – kit pickers as tiles:** proposal: tiles with a colour row.
  - **Q28 – hair tiles without the helmet: decided (2026-11-17, the user): yes** – done.
- **Q5 – Riders see the drone?** **Decided 2026-11-16: yes** – written outside the label.
- **Q7 broken label without a dash** text
"""

    def test_a_bracketed_status_before_the_dash_is_read(self):
        qs = {q["n"]: q for q in sq.parse_questions(self.TEXT)}
        self.assertEqual(qs[30]["title"], "kit pickers as tiles")
        self.assertEqual(qs[30]["status"], "open")
        self.assertEqual(qs[28]["status"], "decided")

    def test_lint_names_unreadable_bullets_and_answers_outside_the_label(self):
        kinds = {(p["line"], p["kind"]) for p in sq.lint(self.TEXT)}
        self.assertIn((7, "decision outside the label"), kinds)
        self.assertIn((8, "unparsed"), kinds)
        self.assertEqual(len(kinds), 2)

    def test_question_numbers_span_sections_but_can_restart_in_another_phase(self):
        text = """### Phase 4 – Workshop
#### 4L – Garage
- **Q1 – Bikes: decided (2026-11-13):** yes.
#### 4T – Layout
- **Q1 (open) – Names:** a list?
- **Q1 – Rows:** how many?
### Phase 5 – Routes
- **Q1 – Length:** how far?
"""
        problems = sq.lint(text)
        self.assertEqual([(p["line"], p["kind"]) for p in problems],
                         [(5, "duplicate question id"), (6, "duplicate question id")])
        for p in problems:
            self.assertIn("Phase 4 Q1", p["text"])
            self.assertIn("line 3", p["text"])

    def test_the_real_spec_has_no_format_problems(self):
        spec = Path(__file__).resolve().parents[2] / "SPECIFICATION.md"
        if spec.exists():
            self.assertEqual(sq.lint(spec.read_text(encoding="utf-8")), [])


class OverviewTest(unittest.TestCase):
    SPEC = """# Spec

### Phase 4 – Workshop

- **Q1 – Paint: decided (2026-11-13):** red.
- **Q2 (open) – Wheels:** proposal: deep rims (aero). Or shallow?
- **Q3 – Frames: superseded (2026-11-18):** gone.

## Appendix B – Notes
"""

    def test_lists_only_open_questions_and_is_idempotent(self):
        import spec_questions as sq
        once = sq.write_overview(self.SPEC)
        self.assertIn("## Appendix C – Open questions (overview)", once)
        self.assertIn("**Phase 4 Q2 – Wheels:** proposal: deep rims (aero). Or shallow?", once)
        self.assertNotIn("Phase 4 Q1**", once)
        self.assertNotIn("Phase 4 Q3**", once)  # superseded counts as closed
        self.assertIn("1 open questions (of 3)", once)
        self.assertEqual(sq.write_overview(once), once)


if __name__ == "__main__":
    unittest.main()
