#!/usr/bin/env python3
"""The piece machines of a two-pass world build (scripts/two-pass-build.sh):
the Linux build machines the build dashboard has enabled and online.

    scripts/two-pass/machines.py [--status FILE] [--only "A B"] [--fallback "A B"]

Prints the usable machines, one per line, in the dashboard's order (or in
the order of --only). Rules:

- candidates: --only (OCW_TP_MACHINES) when given, else every machine of
  the dashboard whose `os` is linux and that is not a deploy server;
- a candidate is used only when the dashboard lists it enabled and online –
  a disabled or offline machine is never used, also not one named by --only;
- the dashboard not reachable (or --status names no file): the --only list,
  else the --fallback list (the config's DATA_HOST), unchecked here – the
  driver still asks `scripts/remote.sh M enabled` for each.

The status is the dashboard's /api/status (OCW_DASHBOARD_URL, default
http://127.0.0.1:8765); --status FILE reads it from a file (tests).
"""
import argparse
import json
import os
import sys
import urllib.request


def fetch_status(url):
    try:
        with urllib.request.urlopen(url.rstrip("/") + "/api/status", timeout=5) as r:
            return json.load(r)
    except (OSError, ValueError):
        return None


def usable(status, only=None, fallback=None):
    """The machines to build pieces on (see the module's rules)."""
    only = [m for m in (only or []) if m]
    if status is None:
        return list(only or fallback or [])
    by = {m.get("name"): m for m in status.get("machines", [])}
    if only:
        names = only
    else:
        names = [
            m.get("name")
            for m in status.get("machines", [])
            if m.get("os") == "linux" and "deploy" not in (m.get("roles") or [])
        ]
    out = []
    for n in names:
        m = by.get(n)
        if m and m.get("enabled", True) and m.get("online") and n not in out:
            out.append(n)
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--status", help="the dashboard status JSON from a file (tests)")
    ap.add_argument("--only", default="", help="the candidates (space separated)")
    ap.add_argument("--fallback", default="", help="used when the dashboard cannot be reached")
    a = ap.parse_args()
    if a.status:
        try:
            with open(a.status, encoding="utf-8") as f:
                status = json.load(f)
        except (OSError, ValueError):
            status = None
    else:
        status = fetch_status(os.environ.get("OCW_DASHBOARD_URL", "http://127.0.0.1:8765"))
    for m in usable(status, a.only.split(), a.fallback.split()):
        print(m)
    return 0


if __name__ == "__main__":
    sys.exit(main())
