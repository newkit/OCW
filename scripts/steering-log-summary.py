#!/usr/bin/env python3
"""Summarises a steering debug log (spec 5.2.1 *Steering debug log*).

    scripts/steering-log-summary.py FILE [FILE ...]

FILE is a `steering-YYYYMMDD-HHMMSS.jsonl` written by the app
(setting `debug.steering_log`, console `steering.log on`, or
`ocw-desktop --steering-log`); `-` reads standard input. Prints plain
text: the header, the line and plate reading rates, gaps, the angle
range and distribution, the angle -> intent mapping, the time at the
steering limits, the predicted vs server divergence, junction events
and the device's connects / disconnects.
"""

import json
import math
import sys
from collections import Counter, defaultdict

LEAN_LIMIT_MRAD = 700  # ocw_sim::physics::MAX_STEER_LEAN (0.70 rad) in mrad
FULL_LOCK_DEG = 33.5


def pct(xs, p):
    if not xs:
        return float("nan")
    xs = sorted(xs)
    k = (len(xs) - 1) * p / 100.0
    lo, hi = math.floor(k), math.ceil(k)
    return xs[lo] + (xs[hi] - xs[lo]) * (k - lo)


def fmt(v, dp=2):
    return "-" if v is None or (isinstance(v, float) and math.isnan(v)) else f"{v:.{dp}f}"


def read(paths):
    for p in paths:
        f = sys.stdin if p == "-" else open(p, encoding="utf-8", errors="replace")
        with f:
            for n, line in enumerate(f, 1):
                line = line.strip()
                if not line:
                    continue
                try:
                    yield json.loads(line)
                except json.JSONDecodeError:
                    print(f"warning: {p}:{n}: not JSON (a line cut by a crash?)", file=sys.stderr)


def histogram(values, edges, width=40):
    counts = [0] * (len(edges) + 1)
    for v in values:
        i = 0
        while i < len(edges) and v >= edges[i]:
            i += 1
        counts[i] += 1
    total = max(1, len(values))
    top = max(counts) or 1
    out = []
    labels = [f"< {edges[0]:+g}"] + [f"{a:+g} .. {b:+g}" for a, b in zip(edges, edges[1:])] + [f">= {edges[-1]:+g}"]
    for lab, c in zip(labels, counts):
        if c == 0:
            continue
        bar = "#" * max(1, round(width * c / top))
        out.append(f"  {lab:>14} deg  {100.0 * c / total:5.1f} %  {bar}")
    return out


def main(argv):
    if len(argv) < 2 or argv[1] in ("-h", "--help"):
        print(__doc__.strip())
        return 0 if len(argv) >= 2 else 2
    headers, ticks, events = [], [], []
    for rec in read(argv[1:]):
        k = rec.get("k")
        if k == "start":
            headers.append(rec)
        elif k == "tick":
            ticks.append(rec)
        elif k == "event":
            events.append(rec)
    out = []
    p = out.append
    p(f"Steering log summary: {', '.join(argv[1:])}")
    p("")
    for h in headers[:1]:
        s = h.get("settings", {})
        p(f"App:      {h.get('app')}")
        p(f"Course:   {h.get('course')} ({'free ride' if h.get('free_ride') else 'route'})")
        p(f"Device:   {h.get('device') or '-'}  serial {h.get('serial') or '-'}  "
          f"battery {h.get('battery') if h.get('battery') is not None else '-'} %  "
          f"unlocked {h.get('unlocked')}")
        p(f"Settings: sensitivity {s.get('sensitivity')} %, dead zone {s.get('dead_zone')} deg, "
          f"invert {s.get('invert')}, calibrations {s.get('calibrations')}")
    if len(headers) > 1:
        p(f"({len(headers)} start lines: a rotation or a new ride's client)")
    if not ticks:
        p("")
        p("No tick lines.")
        print("\n".join(out))
        return 0

    t0, t1 = ticks[0]["t"], ticks[-1]["t"]
    span = max(1e-9, t1 - t0)
    p("")
    p("== Rates ==")
    p(f"Lines:    {len(ticks)} ticks over {span:.1f} s = {len(ticks) / span:.1f} /s; {len(events)} events")
    frame_dt = [b["t"] - a["t"] for a, b in zip(ticks, ticks[1:])]
    if frame_dt:
        p(f"Line gaps: median {fmt(pct(frame_dt, 50) * 1000, 0)} ms, p99 {fmt(pct(frame_dt, 99) * 1000, 0)} ms, "
          f"max {fmt(max(frame_dt) * 1000, 0)} ms (frames slower than 20 ms show here)")
    readings = sum(t.get("n", 0) for t in ticks)
    plate = [t for t in ticks if t.get("link") not in (None, "off")]
    p(f"Plate:    {readings} readings = {readings / span:.1f} /s over the log"
      + (f"; while linked {readings / max(1e-9, plate[-1]['t'] - plate[0]['t']):.1f} /s" if len(plate) > 1 else ""))
    hz = [t["hz"] for t in plate if t.get("hz")]
    if hz:
        p(f"Plate rate per second: min {min(hz):.1f}, median {pct(hz, 50):.1f}, max {max(hz):.1f} Hz")
    links = Counter(t.get("link") for t in ticks)
    p("Link:     " + ", ".join(f"{k} {100.0 * v / len(ticks):.1f} %" for k, v in links.most_common()))
    srcs = Counter(t.get("src") for t in ticks)
    p("Source:   " + ", ".join(f"{k} {100.0 * v / len(ticks):.1f} %" for k, v in srcs.most_common()))

    gaps = [e for e in events if e.get("what") == "gap"]
    p("")
    p("== Gaps (no plate reading > 200 ms) ==")
    if gaps:
        g = [e.get("value", 0.0) for e in gaps]
        p(f"{len(gaps)} gaps: median {pct(g, 50):.3f} s, max {max(g):.3f} s, total {sum(g):.2f} s")
        for e in gaps[:10]:
            p(f"  t {e['t']:9.3f}  {e.get('text')}")
        if len(gaps) > 10:
            p(f"  ... {len(gaps) - 10} more")
    else:
        p("none")

    st = [t for t in ticks if t.get("src") == "sterzo" and t.get("raw") is not None]
    p("")
    p("== Angles (while the plate steers) ==")
    if st:
        raw = [t["raw"] for t in st]
        bar = [t["bar"] for t in st if t.get("bar") is not None]
        wheel = [t["wheel"] for t in st if t.get("wheel") is not None]
        centre = [t["centre"] for t in st if t.get("centre") is not None]
        p(f"Raw:      {min(raw):+.2f} .. {max(raw):+.2f} deg (median {pct(raw, 50):+.2f})")
        p(f"Bar:      {min(bar):+.2f} .. {max(bar):+.2f} deg; p5 {pct(bar, 5):+.2f}, p95 {pct(bar, 95):+.2f}")
        p(f"Wheel:    {min(wheel):+.2f} .. {max(wheel):+.2f} deg (after calibration, dead zone, sensitivity)")
        if centre:
            p(f"Centre:   {min(centre):+.2f} .. {max(centre):+.2f} deg (auto centre and drift moved it "
              f"{max(centre) - min(centre):.2f} deg)")
        jitter = [abs(b["raw"] - a["raw"]) for a, b in zip(st, st[1:]) if b.get("n", 0) > 0]
        if jitter:
            p(f"Step between lines: median {pct(jitter, 50):.2f} deg, p99 {pct(jitter, 99):.2f} deg")
        p("Bar angle distribution:")
        out.extend(histogram(bar, [-30, -20, -10, -5, -2.5, -1, 1, 2.5, 5, 10, 20, 30]))
        dz = headers[0].get("settings", {}).get("dead_zone") if headers else None
        if dz is not None:
            inside = sum(1 for w in wheel if abs(w) < 1e-6)
            p(f"In the dead zone ({dz} deg, wheel 0): {100.0 * inside / len(wheel):.1f} % of the time")
    else:
        p("the plate did not steer in this log")

    p("")
    p("== Angle -> intent ==")
    rows = defaultdict(list)
    for t in st:
        it = t.get("intent") or {}
        if not it.get("lean"):
            continue
        w = t.get("wheel")
        if w is None:
            continue
        b = int(math.floor(w / 2.5)) * 2.5
        rows[b].append((it.get("mrad", 0), t["pred"]["v"], t["pred"]["curv"]))
    if rows:
        p(f"  {'wheel deg':>12}  {'lines':>5}  {'lean mrad':>9}  {'speed m/s':>9}  {'curvature 1/m':>13}")
        for b in sorted(rows):
            r = rows[b]
            p(f"  {b:+6.1f}..{b + 2.5:+5.1f}  {len(r):5d}  {pct([x[0] for x in r], 50):9.0f}  "
              f"{pct([x[1] for x in r], 50):9.2f}  {pct([x[2] for x in r], 50):13.5f}")
    else:
        p("no lean intents from the plate")
    manual = [t for t in ticks if (t.get("intent") or {}).get("lean")]
    if manual:
        at_lean = [t for t in manual if abs(t["intent"].get("mrad", 0)) >= LEAN_LIMIT_MRAD - 1]
        p(f"At the lean limit (|lean| >= {LEAN_LIMIT_MRAD} mrad): {100.0 * len(at_lean) / len(manual):.1f} % of the lean-steered time")
    if st:
        at_lock = [t for t in st if abs(t.get("wheel") or 0) >= FULL_LOCK_DEG * 0.95]
        p(f"At full lock (|wheel| >= {FULL_LOCK_DEG * 0.95:.1f} deg): {100.0 * len(at_lock) / len(st):.1f} % of the plate time")
    edge = [t for t in ticks if t.get("limit") and abs(t["pred"]["lat"]) >= t["limit"] - 0.05]
    p(f"At the road's lateral limit: {100.0 * len(edge) / len(ticks):.1f} % of the time")

    p("")
    p("== Predicted vs server ==")
    both = [t for t in ticks if t.get("srv")]
    if both:
        dl = [t["pred"]["lat"] - t["srv"]["lat"] for t in both]
        dd = [t["pred"]["d"] - t["srv"]["d"] for t in both]
        err = [abs(t.get("err") or 0.0) for t in both]
        p(f"Lateral (pred - srv): median {pct(dl, 50):+.3f} m, p95 |.| {pct([abs(x) for x in dl], 95):.3f} m, "
          f"max |.| {max(abs(x) for x in dl):.3f} m")
        p(f"Distance (pred - srv): median {pct(dd, 50):+.2f} m (the server's state is older by the round trip)")
        p(f"Reconcile error |err|: median {pct(err, 50):.3f} m, max {max(err):.3f} m")
        snaps = sum(1 for e in err if e > 2.0)
        if snaps:
            p(f"Corrections over 2 m: {snaps} lines")
    else:
        p("no server state in this log")

    p("")
    p("== Modes ==")
    p(f"Wild {100.0 * sum(1 for t in ticks if t.get('wild')) / len(ticks):.1f} %, autodrive "
      f"{100.0 * sum(1 for t in ticks if t.get('auto')) / len(ticks):.1f} %, menu hold "
      f"{100.0 * sum(1 for t in ticks if t.get('held')) / len(ticks):.1f} %, off the route "
      f"{100.0 * sum(1 for t in ticks if t.get('off_route')) / len(ticks):.1f} %")

    p("")
    p("== Events ==")
    kinds = Counter(e.get("what") for e in events)
    p(", ".join(f"{k} {v}" for k, v in kinds.most_common()) or "none")
    dev = [e for e in events if e.get("what") == "device"]
    if dev:
        reconnects = sum(1 for e in dev if "disconnected" in e.get("text", ""))
        p(f"Device: {len(dev)} events, {reconnects} disconnects")
        for e in dev[:20]:
            r = f" rssi {e['rssi']} dBm" if "rssi" in e else ""
            p(f"  t {e['t']:9.3f}  {e.get('text')}{r}")
    for what in ("link", "junction", "path", "dropped"):
        es = [e for e in events if e.get("what") == what]
        if es:
            p(f"{what.capitalize()}:")
            for e in es[:15]:
                p(f"  t {e['t']:9.3f}  {e.get('text')}")
            if len(es) > 15:
                p(f"  ... {len(es) - 15} more")
    print("\n".join(out))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
