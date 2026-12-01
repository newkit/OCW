#!/usr/bin/env python3
"""The brand font's served files (spec 3.2.7 *Brand font*), made on a build
machine by `scripts/brand-font.sh build` – never on deb, never in git.

    python3 brand_font_subset.py SRC_DIR OUT_DIR

SRC_DIR holds the licensed "Gobold Uplow.otf" and "Gobold Uplow Italic.otf";
OUT_DIR gets

    gobold-uplow.woff2         the web pages' headings (the home page, the
    gobold-uplow-italic.woff2  account pages, the art site)
    gobold-uplow.otf           the apps (desktop font folder, the browser
                               app fetches it from the public server)

subset to the characters the headings use (the same set as the open
fallback Oswald Bold, crates/ocw-render/assets/fonts/README.md). Needs
fontTools and brotli (the build machine's ~/.cache/ocw/fonttools-venv).
"""
from __future__ import annotations

import sys
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont

UNICODES = ("U+0020-007E,U+00A0-017F,U+0192,U+02C6-02DD,U+2010-2027,U+2030-203A,U+2044,U+20AC,U+2122,"
            "U+2190-2193,U+2212")
FEATURES = ["kern", "liga", "calt", "case", "lnum", "tnum"]
# (source file, output base name, which outputs)
JOBS = (("Gobold Uplow.otf", "gobold-uplow", ("woff2", "otf")),
        ("Gobold Uplow Italic.otf", "gobold-uplow-italic", ("woff2",)))


def make(src: Path, out: Path, flavor: str | None) -> None:
    opts = subset.Options()
    opts.layout_features = FEATURES
    opts.name_IDs = ["*"]
    opts.name_languages = ["*"]
    opts.notdef_outline = True
    opts.flavor = flavor
    font = TTFont(str(src))
    s = subset.Subsetter(opts)
    s.populate(unicodes=subset.parse_unicodes(UNICODES))
    s.subset(font)
    subset.save_font(font, str(out), opts)


def main(argv: list[str]) -> int:
    if len(argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    src, out = Path(argv[1]), Path(argv[2])
    out.mkdir(parents=True, exist_ok=True)
    made = 0
    for name, base, kinds in JOBS:
        if not (src / name).is_file():
            print("brand font: %s missing" % name, file=sys.stderr)
            continue
        for kind in kinds:
            make(src / name, out / ("%s.%s" % (base, kind)), "woff2" if kind == "woff2" else None)
            made += 1
    print("brand font: %d file(s) made" % made, file=sys.stderr)
    return 0 if made else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
