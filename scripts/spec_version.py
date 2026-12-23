#!/usr/bin/env python3
"""Spec version numbers given at landing (spec 11.2 *The merge queue*, stage 1).

A branch writes its row of SPECIFICATION.md's version table as `| next | …`
and refers to it in the body as v-next (plain text: inside `code` it is a
mention of the form and stays); the merge that lands it on main
gives the real number:

  spec_version.py renumber [--write] [--date YYYY-MM-DD] SPECIFICATION.md
      every `| next |` row gets a number above the highest numbered row
      (consecutive, the topmost next row the highest; the next rows move to
      the top of the table in their order), `v-next` in the body becomes the
      topmost next row's number, the header line becomes
      "Version X.YY – Month YYYY". Without next rows nothing changes. A row
      that is in the table already (a branch built on a branch that landed
      first brings its rows along) is dropped, not numbered again.
  spec_version.py lint [--strict] SPECIFICATION.md
      branch mode: next rows are fine, `v-next` needs a next row;
      --strict (merges and main): no next row, no `v-next` left, no row twice.
  spec_version.py merge-driver BASE OURS THEIRS [MARKER_SIZE]
      git merge driver for SPECIFICATION.md: the version table is merged as
      a union (rows of both sides, no conflict when both add rows at the top),
      the rest of the file as git's normal three-way merge.
  spec_version.py install-driver
      sets the driver up in this repository's git config (shared by its
      worktrees); .gitattributes names it for SPECIFICATION.md.

Versions are MAJOR.MINOR with a two-digit minor: 10.85 → 10.86, 10.99 → 11.00.
"""

import argparse
import datetime
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

TABLE_HEAD = re.compile(r"^\|\s*Version\s*\|\s*Change\s*\|\s*$")
TABLE_SEP = re.compile(r"^\|\s*-+\s*\|\s*-+\s*\|\s*$")
NEXT_ROW = re.compile(r"^\|\s*next\s*\|")
NUM_ROW = re.compile(r"^\|\s*(\d+)\.(\d+)\s*\|")
HEADER = re.compile(r"^Version (\d+)\.(\d+) – [A-Z][a-z]+ \d{4}\s*$", re.M)
VNEXT = re.compile(r"\bv-next\b")
# `v-next` inside an inline code span is a mention of the form, not a reference
_CODE_OR_VNEXT = re.compile(r"(`+)(?:.*?)\1|\bv-next\b")


def _sub_vnext(text: str, repl: str) -> str:
    return _CODE_OR_VNEXT.sub(lambda m: m.group(0) if m.group(1) else repl, text)


def _has_vnext(line: str) -> bool:
    return any(not m.group(1) for m in _CODE_OR_VNEXT.finditer(line))
MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August",
          "September", "October", "November", "December"]


def table_span(lines: list):
    """(first row index, end index) of the version table's rows, or None."""
    for i, line in enumerate(lines):
        if TABLE_HEAD.match(line) and i + 1 < len(lines) and TABLE_SEP.match(lines[i + 1]):
            j = i + 2
            while j < len(lines) and lines[j].startswith("|"):
                j += 1
            return i + 2, j
    return None


def _key(m) -> tuple:
    return int(m.group(1)), int(m.group(2))


def _fmt(v: tuple) -> str:
    return "%d.%02d" % v


def _inc(v: tuple) -> tuple:
    return (v[0] + 1, 0) if v[1] >= 99 else (v[0], v[1] + 1)


def drop_repeats(rows: list) -> list:
    """(rows without repeats, {repeat's own text: the number it has}). A
    branch built on another branch brings that branch's `| next |` rows along;
    when the other branch lands first they are in the table twice, once with
    the number. A row whose text already has a number goes; of rows with the
    same text and two numbers the lowest (the landing) stays."""
    first = {}  # text after the number -> its lowest number
    for r in rows:
        m = NUM_ROW.match(r)
        if m:
            k = r[m.end():]
            first[k] = min(first.get(k, _key(m)), _key(m))
    out, had = [], {}
    for r in rows:
        m = NUM_ROW.match(r)
        if m:
            if _key(m) == first[r[m.end():]]:
                out.append(r)
            continue
        if NEXT_ROW.match(r):
            rest = NEXT_ROW.sub("", r, count=1)
            v = first.get(rest)
            if v is None and _has_vnext(rest):  # v-next in the row became its number
                v = next((n for k, n in first.items() if _sub_vnext(rest, "v" + _fmt(n)) == k), None)
            if v is not None:
                had[r] = v
                continue
        out.append(r)
    return out, had


def renumber(text: str, today: datetime.date = None):
    """(new text, the numbers given, top first). Unchanged without next rows.
    Rows that are in the table already are dropped (`drop_repeats`)."""
    lines = text.split("\n")
    span = table_span(lines)
    if not span:
        return text, []
    a, b = span
    rows = lines[a:b]
    nxt = [r for r in rows if NEXT_ROW.match(r)]
    if not nxt:
        return text, []
    nums = [_key(m) for m in (NUM_ROW.match(r) for r in rows) if m]
    v = max(nums) if nums else (0, 0)  # also above a repeat's number: no number is used twice
    rows, had = drop_repeats(rows)
    nxt = [r for r in rows if NEXT_ROW.match(r)]
    if not nxt:  # every next row had landed before
        lines[a:b] = rows
        return _sub_vnext("\n".join(lines), "v" + _fmt(max(had.values()))), []
    given = []
    for _ in nxt:
        v = _inc(v)
        given.append(v)
    given.reverse()  # the topmost next row is the newest: the highest number
    new_rows = [NEXT_ROW.sub("| %s |" % _fmt(g), r, count=1) for r, g in zip(nxt, given)]
    rest = [r for r in rows if not NEXT_ROW.match(r)]
    lines[a:b] = new_rows + rest
    out = "\n".join(lines)
    out = _sub_vnext(out, "v" + _fmt(given[0]))
    today = today or datetime.date.today()
    out = HEADER.sub("Version %s – %s %d" % (_fmt(given[0]), MONTHS[today.month - 1], today.year), out, count=1)
    return out, [_fmt(g) for g in given]


def next_rows(text: str) -> list:
    """The `| next |` rows of the version table, top first."""
    lines = text.split("\n")
    span = table_span(lines)
    return [r for r in lines[span[0]:span[1]] if NEXT_ROW.match(r)] if span else []


def order_next(text: str, groups: list) -> str:
    """The `| next |` rows put in queue order before a batch is numbered
    (spec 11.2 *Batched merges*): `groups` holds each branch's next rows in
    queue order (the first branch queued first); the last branch's rows go on
    top, so `renumber` gives the first branch the lowest numbers. Each
    branch's rows keep their order; next rows of no group stay below them
    in their order. The rest of the table is untouched."""
    lines = text.split("\n")
    span = table_span(lines)
    if not span:
        return text
    a, b = span
    rows = lines[a:b]
    nxt = [r for r in rows if NEXT_ROW.match(r)]
    if not nxt:
        return text
    left = list(nxt)
    ordered = []
    for g in reversed(groups):
        for r in g:
            if r in left:
                left.remove(r)
                ordered.append(r)
    ordered += left
    rest = [r for r in rows if not NEXT_ROW.match(r)]
    lines[a:b] = ordered + rest
    return "\n".join(lines)


def numbers_of(text: str, rows: list) -> list:
    """The numbers the `| next |` rows `rows` got in the landed text (rows
    not found are left out)."""
    lines = text.split("\n")
    span = table_span(lines)
    if not span:
        return []
    out = []
    numbered = {}
    for r in lines[span[0]:span[1]]:
        m = NUM_ROW.match(r)
        if m:
            numbered.setdefault(r[m.end():], _fmt(_key(m)))
    for r in rows:
        rest = NEXT_ROW.sub("", r, count=1)
        hit = numbered.get(rest)
        if hit is None:  # v-next inside the row became the number: compare without it
            hit = next((v for k, v in numbered.items() if _sub_vnext(rest, "v" + v) == k), None)
        if hit:
            out.append(hit)
    return out


def lint(text: str, strict: bool = False) -> list:
    """Problems as (line number, message)."""
    lines = text.split("\n")
    span = table_span(lines)
    out = []
    if not span:
        return [(1, "no version table (| Version | Change |) found")]
    a, b = span
    nxt = [i + 1 for i in range(a, b) if NEXT_ROW.match(lines[i])]
    refs = [i + 1 for i, line in enumerate(lines) if _has_vnext(line) and not (a <= i < b and NEXT_ROW.match(line))]
    if strict:
        out += [(n, "a `| next |` version row on main: run `scripts/spec_version.py renumber --write SPECIFICATION.md` "
                    "before landing") for n in nxt]
        out += [(n, "`v-next` on main: run `scripts/spec_version.py renumber --write SPECIFICATION.md` before landing")
                for n in refs]
        seen = {}
        for i in range(a, b):
            m = NUM_ROW.match(lines[i])
            if m and seen.setdefault(lines[i][m.end():], _fmt(_key(m))) != _fmt(_key(m)):
                out.append((i + 1, "version row %s repeats row %s" % (_fmt(_key(m)), seen[lines[i][m.end():]])))
    elif refs and not nxt:
        out += [(n, "`v-next` without a `| next |` version row") for n in refs]
    if not HEADER.search(text):
        out.append((1, "no header line `Version X.YY – Month YYYY`"))
    return out


# ---------------------------------------------------------------------------
# git merge driver
# ---------------------------------------------------------------------------

PLACEHOLDER = "<!-- ocw-spec-version-table: merged by scripts/spec_version.py -->"


def _split(text: str):
    lines = text.split("\n")
    span = table_span(lines)
    if not span:
        return None
    a, b = span
    return "\n".join(lines[:a] + [PLACEHOLDER] + lines[b:]), "\n".join(lines[a:b]) + "\n"


def _merge_file(ours: str, base: str, theirs: str, marker: int, union: bool):
    with tempfile.TemporaryDirectory(prefix="ocw-spec-merge-") as d:
        ps = []
        for name, t in (("ours", ours), ("base", base), ("theirs", theirs)):
            p = Path(d) / name
            p.write_text(t, encoding="utf-8")
            ps.append(str(p))
        cmd = ["git", "merge-file", "-p", "--marker-size=%d" % marker, "-L", "ours", "-L", "base", "-L", "theirs"]
        if union:
            cmd.append("--union")
        r = subprocess.run(cmd + ps, capture_output=True)
        if r.returncode < 0 or r.returncode > 127:
            raise RuntimeError("git merge-file failed: %s" % r.stderr.decode(errors="replace"))
        return r.stdout.decode("utf-8"), r.returncode


def merge_texts(base: str, ours: str, theirs: str, marker: int = 7):
    """(merged text, conflicts): the version table as a union, the rest as
    git's three-way merge."""
    parts = [_split(t) for t in (base, ours, theirs)]
    if not all(parts):
        return _merge_file(ours, base, theirs, marker, False)
    (b_body, b_tab), (o_body, o_tab), (t_body, t_tab) = parts
    tab, _ = _merge_file(o_tab, b_tab, t_tab, marker, True)
    body, conflicts = _merge_file(o_body, b_body, t_body, marker, False)
    if body.count(PLACEHOLDER) != 1:  # the table moved on one side: no special merge
        return _merge_file(ours, base, theirs, marker, False)
    return body.replace(PLACEHOLDER + "\n", tab, 1).replace(PLACEHOLDER, tab.rstrip("\n"), 1), conflicts


def merge_driver(base: Path, ours: Path, theirs: Path, marker: int = 7) -> int:
    text, conflicts = merge_texts(base.read_text(encoding="utf-8"), ours.read_text(encoding="utf-8"),
                                  theirs.read_text(encoding="utf-8"), marker)
    ours.write_text(text, encoding="utf-8")
    return 1 if conflicts else 0


DRIVER = ('f=scripts/spec_version.py; if [ -f "$f" ]; then python3 "$f" merge-driver %O %A %B %L; '
          'else git merge-file --marker-size=%L %A %O %B; fi')


def install_driver(repo: Path) -> None:
    subprocess.run(["git", "-C", str(repo), "config", "merge.ocw-spec.name",
                    "OCW spec: version table as a union (scripts/spec_version.py)"], check=True)
    subprocess.run(["git", "-C", str(repo), "config", "merge.ocw-spec.driver", DRIVER], check=True)


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0], epilog=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("renumber", help="give the `| next |` rows their numbers")
    r.add_argument("spec", type=Path)
    r.add_argument("--write", action="store_true", help="write the file (else print the numbers only)")
    r.add_argument("--date", help="the landing date YYYY-MM-DD (default today) for the header's month")
    lp = sub.add_parser("lint", help="next rows and v-next references")
    lp.add_argument("spec", type=Path)
    lp.add_argument("--strict", action="store_true", help="main / merge mode: no next row, no v-next")
    m = sub.add_parser("merge-driver", help="git merge driver (%%O %%A %%B %%L)")
    m.add_argument("base", type=Path)
    m.add_argument("ours", type=Path)
    m.add_argument("theirs", type=Path)
    m.add_argument("marker", type=int, nargs="?", default=7)
    i = sub.add_parser("install-driver", help="set the merge driver up in this repository's git config")
    i.add_argument("--repo", type=Path, default=Path(__file__).resolve().parents[1])
    a = ap.parse_args(argv)
    if a.cmd == "renumber":
        text = a.spec.read_text(encoding="utf-8")
        day = datetime.date.fromisoformat(a.date) if a.date else None
        out, given = renumber(text, day)
        if a.write and out != text:
            a.spec.write_text(out, encoding="utf-8")
        if not given:
            print("%s: no %s`| next |` rows" % (a.spec, "new " if out != text else ""))
            return 0
        print("%s: %s %s" % (a.spec, "numbered" if a.write else "would number", ", ".join(given)))
        return 0
    if a.cmd == "lint":
        probs = lint(a.spec.read_text(encoding="utf-8"), a.strict)
        for n, msg in probs:
            print("%s:%d: %s" % (a.spec, n, msg))
        return 1 if probs else 0
    if a.cmd == "merge-driver":
        return merge_driver(a.base, a.ours, a.theirs, a.marker)
    install_driver(a.repo)
    print("merge driver ocw-spec set up in %s's git config" % a.repo)
    return 0


if __name__ == "__main__":
    sys.exit(main())
