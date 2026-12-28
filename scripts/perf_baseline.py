#!/usr/bin/env python3
"""Frame-rate runs against their baselines (spec 11.4.2 S6, *Baselines and
comparison*): the median of several runs, the rules' majority, the
regression bands, the baseline files in `tests/perf-baselines/`, the
`index.md` line and the frame-time chart.

    scripts/perf_baseline.py check [--baseline FILE] RUN/perf.json ...
    scripts/perf_baseline.py write --out FILE --reason TEXT --machine M --scene S RUN/perf.json ...
    scripts/perf_baseline.py chart RUN/frames.json OUT.png [--title TEXT] [--target-fps 60]

A run is one `perf.json` of the app (`--perf-log`, `perf save`,
`window.ocw.frames()`); its `checks` are the absolute rules (a real GPU) or
the relative ones (lavapipe), applied by the app (`ocw_client::perf`).
Here: a rule fails when it fails in the majority of the runs (2 of 3);
the measures are the runs' medians; against a baseline a run is a
**regression** when it is worse than the band – p50 or p99 frame time
+15 %, 1 % low −15 %, hitches a minute +2, and on a software rasteriser
the p99 / p50 ratio +15 % – in the majority of the runs. A run on a busy
machine (`"busy": true` in its meta) is *not measured*. The frame-rate
tests only warn (11.4.2 Q3 (b)): `check` exits 0 unless `--strict`.

Baselines are written only when asked (`write`, `make perf-baseline`),
by a commit that says why (11.4.2 Q7 (a)).
"""
import argparse
import datetime
import json
import math
import os
import statistics
import sys

# The bands of 11.4.2 *Baselines and comparison*.
BAND_TIME = 0.15
BAND_LOW = 0.15
BAND_HITCHES = 2.0
BAND_RATIO = 0.15

# Summary fields that are medianed across runs.
MEASURES = [
    "mean_fps", "p50_ms", "p95_ms", "p99_ms", "max_ms", "low1_fps", "hitches_per_min",
    "hitches", "big_hitches", "unexplained", "jitter_ms", "p99_over_p50", "compiles_after_warmup",
    "stream_max_ms", "stream_over_budget", "counted_s",
]


def load(path):
    with open(path) as f:
        return json.load(f)


def majority(n):
    """Runs a finding must show in: 2 of 3, 1 of 1, 3 of 5."""
    return n // 2 + 1


def median_summary(runs):
    """The median of each measure over the runs' summaries."""
    out = {}
    for k in MEASURES:
        vals = [r["summary"].get(k) for r in runs if isinstance(r.get("summary", {}).get(k), (int, float))]
        if vals:
            out[k] = statistics.median(vals)
    return out


# The render counters (11.4.2 *Render counters*) in the text and the index
# line, in this order.
RENDER_KEYS = [
    "tris_main", "tris_shadow", "tris_total", "draws_main", "draws_shadow", "draws_other",
    "calls_main", "calls_shadow", "calls_other", "meshes_main", "meshes_shadow",
    "plants_near", "plants_far", "plants_close", "gpu_mb",
]


def render_medians(runs):
    """The render counters over the runs: the median of the runs' p50 and
    p95, the largest max (keys a run has: `summary.render`)."""
    out = {}
    for k in RENDER_KEYS:
        stats = [r["summary"]["render"][k] for r in runs if k in (r.get("summary", {}).get("render") or {})]
        if stats:
            out[k] = {
                "p50": statistics.median(st["p50"] for st in stats),
                "p95": statistics.median(st["p95"] for st in stats),
                "max": max(st["max"] for st in stats),
            }
    return out


# The GPU's pass groups (11.4.2 *GPU pass times*; ocw_client::perf::gpu).
GPU_GROUPS = ["shadow", "prepass", "opaque", "transparent", "sky", "post", "ui", "compute", "other"]


def gpu_medians(runs):
    """The GPU's time per pass over the runs: the median of the runs' p50
    and p95 by group and in all, the single passes' mean; or why there is
    none (`status`, `why`). `frame_ms` is the mean frame: a GPU at its limit
    hands frames out unevenly, so the median frame can be shorter than the
    GPU's work. {} for runs from before the measure."""
    got = [r["summary"]["gpu_times"] for r in runs if (r.get("summary") or {}).get("gpu_times")]
    timed = [g for g in got if g.get("total")]
    if not timed:
        return {k: got[0][k] for k in ("status", "why") if got[0].get(k)} if got else {}
    med = statistics.median
    def stat(sts):  # noqa: E306
        return {"p50": med(s["p50"] for s in sts), "p95": med(s["p95"] for s in sts), "max": max(s["max"] for s in sts)}
    groups = {k: stat([g["groups"][k] for g in timed if k in g["groups"]])
              for k in GPU_GROUPS if any(k in g["groups"] for g in timed)}
    names = sorted({n for g in timed for n in g.get("passes", {})})
    fps = [r["summary"].get("mean_fps") for r in runs if ((r.get("summary") or {}).get("gpu_times") or {}).get("total")]
    fps = [f for f in fps if f]
    return {
        "status": "measured", "runs": len(timed), "total": stat([g["total"] for g in timed]), "groups": groups,
        "passes": {n: med(g["passes"][n]["mean"] for g in timed if n in g["passes"]) for n in names},
        "untimed": sorted({n for g in timed for n in g.get("untimed", [])}),
        "frame_ms": med(1000 / f for f in fps) if fps else None,
    }


def upload_medians(runs):
    """What the frames sent to the GPU (`summary.uploads`), the median of the
    runs, with the MB a second; {} for older runs."""
    got = [(r["summary"]["uploads"], r["summary"].get("counted_s") or 0) for r in runs if (r.get("summary") or {}).get("uploads")]
    if not got:
        return {}
    out = {k: statistics.median(u[k] for u, _ in got) for k in ("frames", "mesh_mb", "texture_mb", "max_mb", "max_new_entities")}
    for k in ("mesh", "texture"):
        out[f"{k}_mb_s"] = statistics.median(u[f"{k}_mb"] / s if s else 0.0 for u, s in got)
    return out


def gpu_text(gpu):
    """`GPU 7.90 ms (shadow 1.20, opaque 4.10 …)`, or why there is none."""
    if not gpu:
        return ""
    if "total" not in gpu:
        return f"GPU pass times {gpu['status']}" + (f" ({gpu['why']})" if gpu.get("why") else "")
    return f"GPU {gpu['total']['p50']:.2f} ms (" + ", ".join(f"{k} {v['p50']:.2f}" for k, v in gpu["groups"].items()) + ")"


def short_count(v):
    """1.23 M, 45.6 k, 789."""
    if v >= 1e6:
        return f"{v / 1e6:.2f} M"
    if v >= 1e4:
        return f"{v / 1e3:.1f} k"
    return f"{v:.0f}"


def rule_results(runs):
    """Each rule with the runs it failed in; failed when the majority did."""
    names = []
    for r in runs:
        for c in r.get("checks", []):
            if c["name"] not in names:
                names.append(c["name"])
    out = []
    for name in names:
        cs = [c for r in runs for c in r.get("checks", []) if c["name"] == name]
        fails = sum(1 for c in cs if not c["pass"])
        values = [c["value"] for c in cs]
        out.append({
            "name": name,
            "value": statistics.median(values) if values else None,
            "limit": cs[0]["limit"] if cs else None,
            "unit": cs[0].get("unit", "") if cs else "",
            "failed_runs": fails,
            "pass": fails < majority(len(runs)),
        })
    return out


def regressions(runs, baseline):
    """The measures worse than the baseline's band in the majority of runs."""
    if not baseline:
        return []
    base = baseline["summary"]
    software = baseline.get("meta", {}).get("gpu") == "software"
    tests = [
        ("p50_ms", lambda v, b: v > b * (1 + BAND_TIME), f"+{BAND_TIME:.0%}"),
        ("p99_ms", lambda v, b: v > b * (1 + BAND_TIME), f"+{BAND_TIME:.0%}"),
        ("low1_fps", lambda v, b: v < b * (1 - BAND_LOW), f"-{BAND_LOW:.0%}"),
        ("hitches_per_min", lambda v, b: v > b + BAND_HITCHES, f"+{BAND_HITCHES:g}/min"),
    ]
    if software:
        tests.append(("p99_over_p50", lambda v, b: v > b * (1 + BAND_RATIO), f"+{BAND_RATIO:.0%}"))
    out = []
    for key, worse, band in tests:
        if key not in base:
            continue
        vals = [r["summary"].get(key) for r in runs if key in r.get("summary", {})]
        n_worse = sum(1 for v in vals if worse(v, base[key]))
        if vals and n_worse >= majority(len(vals)):
            out.append({
                "measure": key,
                "baseline": base[key],
                "now": statistics.median(vals),
                "band": band,
                "runs": f"{n_worse} of {len(vals)}",
            })
    return out


def evaluate(runs, baseline=None, beside_work=False):
    """The result of a set of runs: PASS, FAIL, REGRESSION or NOT MEASURED.
    `beside_work`: when every run was on a busy machine, their numbers
    without a verdict (BESIDE OTHER WORK)."""
    measured = [r for r in runs if not r.get("meta", {}).get("busy")]
    if not measured and beside_work and runs:
        return {"status": "BESIDE OTHER WORK", "runs": len(runs), "measured": len(runs), "rules": [], "regressions": [],
                "summary": median_summary(runs), "render": render_medians(runs), "gpu_times": gpu_medians(runs), "uploads": upload_medians(runs),
                "baseline": False}
    if not measured:
        return {"status": "NOT MEASURED", "runs": len(runs), "measured": 0, "rules": [], "regressions": [], "summary": {}}
    rules = rule_results(measured)
    regs = regressions(measured, baseline)
    status = "PASS"
    if any(not r["pass"] for r in rules):
        status = "FAIL"
    elif regs:
        status = "REGRESSION"
    return {
        "status": status,
        "runs": len(runs),
        "measured": len(measured),
        "rules": rules,
        "regressions": regs,
        "summary": median_summary(measured),
        "render": render_medians(measured),
        "gpu_times": gpu_medians(measured),
        "uploads": upload_medians(measured),
        "baseline": bool(baseline),
    }


def result_meta(machine, app, scene, runs, kind):
    """What a result is of (the dashboard's Smoothness card groups by it,
    11.4.2 S10): the machine, app, scene, date, kind (scene, web, soak),
    the GPU, and the hitch causes of the run with the most hitches."""
    meta = runs[0].get("meta", {}) if runs else {}
    worst = max(runs, key=lambda r: r.get("summary", {}).get("hitches_per_min", 0), default={})
    return {
        "machine": machine, "app": app, "scene": scene, "kind": kind,
        "date": datetime.datetime.now().isoformat(timespec="seconds"),
        "gpu": meta.get("gpu"), "preset": meta.get("preset"), "window": meta.get("window"),
        "causes": (worst.get("summary") or {}).get("causes") or {},
    }


def baseline_name(machine, app, preset, scene, window, uncapped=False):
    """`tests/perf-baselines/` file of a machine × app × preset × scene × size
    (runs without the frame cap have baselines of their own)."""
    parts = [machine, app, preset or "auto", scene, window or "any"] + (["uncapped"] if uncapped else [])
    safe = ["".join(ch if ch.isalnum() or ch in "-_." else "-" for ch in p.lower()) for p in parts]
    return "-".join(safe) + ".json"


def make_baseline(runs, machine, scene, reason, date=None):
    """A baseline: the runs' median summary with what it is for and why."""
    meta = dict(runs[0].get("meta", {}))
    meta.update({"machine": machine, "scene": scene})
    return {
        "schema": 1,
        "meta": meta,
        "date": date or datetime.date.today().isoformat(),
        "runs": len(runs),
        "reason": reason,
        "summary": median_summary(runs),
    }


def index_line(machine, scene, runs, result):
    """`machine, app, preset, scene, p50 / p99 / 1 % low / hitches a minute, PASS`."""
    meta = runs[0].get("meta", {}) if runs else {}
    s = result.get("summary", {})
    if not s:
        return f"- {machine} {meta.get('app', '?')} {meta.get('preset', '?')} {scene}: {result['status']}"
    r = result.get("render") or {}
    counters = ""
    if "tris_main" in r and "draws_main" in r:
        counters = (
            f", {short_count(r['tris_main']['p50'])} / {short_count(r.get('tris_shadow', {}).get('p50', 0))} triangles, "
            f"{r['draws_main']['p50']:.0f} / {r.get('draws_shadow', {}).get('p50', 0):.0f} draws (main / shadow)"
        )
    gpu = gpu_text(result.get("gpu_times"))
    gpu = f", {gpu}" if gpu else ""
    cap = ", uncapped" if meta.get("capped") is False and meta.get("gpu") == "real" else ""
    return (
        f"- {machine} {meta.get('app', '?')} {meta.get('preset', '?')} {scene} {meta.get('window', '')} "
        f"({meta.get('gpu', '?')} GPU{cap}, {result['measured']} runs): "
        f"p50 {s.get('p50_ms', 0):.1f} ms, "
        f"p99 {s.get('p99_ms', 0):.1f} ms, 1 % low {s.get('low1_fps', 0):.0f} fps, "
        f"{s.get('hitches_per_min', 0):.1f} hitches/min{counters}{gpu}: **{result['status']}**"
    )


def report_text(machine, scene, runs, result, baseline=None):
    """The comparison as text (the run's report, the console)."""
    lines = [index_line(machine, scene, runs, result).lstrip("- ")]
    for r in result["rules"]:
        lines.append(
            f"  rule {r['name']}: {r['value']:.2f} {r['unit']} (limit {r['limit']:.2f}) "
            f"{'ok' if r['pass'] else 'FAIL'} – failed in {r['failed_runs']} of {result['measured']}"
        )
    if baseline:
        b = baseline["summary"]
        s = result["summary"]
        lines.append(f"  baseline {baseline.get('date', '?')} ({baseline.get('runs', '?')} runs: {baseline.get('reason', '')}):")
        for k in ("p50_ms", "p99_ms", "low1_fps", "hitches_per_min", "p99_over_p50"):
            if k in b and k in s:
                d = (s[k] - b[k]) / b[k] * 100 if b[k] else 0.0
                lines.append(f"    {k:16} {b[k]:8.2f} → {s[k]:8.2f} ({d:+.1f} %)")
        for g in result["regressions"]:
            lines.append(f"  REGRESSION {g['measure']}: {g['baseline']:.2f} → {g['now']:.2f} (band {g['band']}, {g['runs']} runs)")
    else:
        lines.append("  no baseline yet (make perf-baseline writes one when asked)")
    render = result.get("render") or {}
    if render:
        lines.append("  render counters (median of the runs' p50 / p95, the largest max):")
        for k, st in render.items():
            lines.append(f"    {k:14} {st['p50']:12.0f} {st['p95']:12.0f} {st['max']:12.0f}")
    up = result.get("uploads") or {}
    if up:
        lines.append(f"  uploads: meshes {up['mesh_mb_s']:.2f} MB/s, textures {up['texture_mb_s']:.2f} MB/s, largest frame {up['max_mb']:.1f} MB, "
                     f"{up['frames']:.0f} frames over 0.25 MB; at most {up['max_new_entities']:.0f} new entities in a frame")
    gpu = result.get("gpu_times") or {}
    if gpu.get("total"):
        lines.append("  GPU ms per pass (median of the runs' p50 / p95, the largest max):")
        for k, st in [("total", gpu["total"]), *gpu["groups"].items()]:
            lines.append(f"    {k:14} {st['p50']:12.2f} {st['p95']:12.2f} {st['max']:12.2f}")
        if gpu.get("frame_ms"):
            lines.append(f"    mean frame     {gpu['frame_ms']:12.2f}  (uncapped: near the total, the GPU is the limit)")
        lines.append("  single passes (mean): " + ", ".join(f"{n} {v:.2f}" for n, v in gpu["passes"].items()))
        if gpu["untimed"]:
            lines.append("  not timed on this platform: " + ", ".join(gpu["untimed"]))
    elif gpu:
        lines.append(f"  {gpu_text(gpu)}")
    return "\n".join(lines)


CAUSE_COLOURS = ["#e67e22", "#8e44ad", "#16a085", "#c0392b", "#2c3e50", "#d35400", "#7f8c8d", "#27ae60"]
NOT_CAUSES = ("snapshot", "correction", "note", "save")


def chart_data(frames_json):
    """Times, frame times and the cause markers' points of a frames.json."""
    data = load(frames_json)
    cols = data["frame_columns"]
    it, idt = cols.index("t_s"), cols.index("dt_ms")
    t = [f[it] for f in data["frames"]]
    dt = [f[idt] for f in data["frames"]]
    index = {f[0]: (f[it], f[idt]) for f in data["frames"]}
    marks = {}
    for m in data.get("markers", []):
        if m[1] not in NOT_CAUSES and m[0] in index:
            marks.setdefault(m[1], []).append(index[m[0]])
    return t, dt, marks


def title_line(title, perf):
    if not perf:
        return title
    s = perf["summary"]
    # The app's own verdict does not know that the machine was busy.
    verdict = "beside other work" if perf.get("meta", {}).get("busy") else perf["verdict"]
    return title + (f"\np50 {s['p50_ms']:.1f} ms · p99 {s['p99_ms']:.1f} ms · 1 % low {s['low1_fps']:.0f} fps · "
                    f"{s['hitches_per_min']:.1f} hitches/min · {verdict}")


def chart_pil(frames_json, out, title="", target_fps=60.0, perf=None):
    """The chart with Pillow only (machines without matplotlib)."""
    from PIL import Image, ImageDraw, ImageFont
    t, dt, marks = chart_data(frames_json)
    W, H, L, R, T, B = 1210, 470, 70, 20, 64, 46
    img = Image.new("RGB", (W, H), "white")
    d = ImageDraw.Draw(img)
    try:
        font = ImageFont.load_default(size=13)
        small = ImageFont.load_default(size=11)
    except TypeError:
        font = small = ImageFont.load_default()
    period = 1000.0 / target_fps
    top = max([2.5 * period] + sorted(dt)[int(len(dt) * 0.999):][:1]) if dt else 3 * period
    ymax = min(top * 1.1, 10 * period)
    x0, x1 = (min(t), max(t)) if t else (0.0, 1.0)
    x1 = x1 if x1 > x0 else x0 + 1
    X = lambda v: L + (v - x0) / (x1 - x0) * (W - L - R)  # noqa: E731
    Y = lambda v: H - B - min(v, ymax) / ymax * (H - T - B)  # noqa: E731
    for i in range(6):
        v = ymax * i / 5
        d.line([(L, Y(v)), (W - R, Y(v))], fill="#e6e6e6")
        d.text((8, Y(v) - 7), f"{v:.0f} ms", fill="#444", font=small)
    for i in range(7):
        v = x0 + (x1 - x0) * i / 6
        d.text((X(v) - 12, H - B + 6), f"{v:.0f} s", fill="#444", font=small)
    d.rectangle([L, T, W - R, H - B], outline="#888")
    pts = [(X(a), Y(b)) for a, b in zip(t, dt)]
    if len(pts) > 1:
        d.line(pts, fill="#3a7bd5", width=1)
    d.line([(L, Y(period)), (W - R, Y(period))], fill="#2e9e44", width=2)
    d.line([(L, Y(2 * period)), (W - R, Y(2 * period))], fill="#d64541", width=1)
    legend = [("frame time", "#3a7bd5"), (f"target {target_fps:g} fps ({period:.1f} ms)", "#2e9e44"),
              (f"hitch (> {2 * period:.1f} ms)", "#d64541")]
    for i, (kind, ps) in enumerate(sorted(marks.items())):
        c = CAUSE_COLOURS[i % len(CAUSE_COLOURS)]
        for a, b in ps:
            d.ellipse([X(a) - 3, Y(b) - 3, X(a) + 3, Y(b) + 3], fill=c)
        legend.append((kind, c))
    lx = W - R - 8
    for name, c in reversed(legend):
        w = d.textlength(name, font=small) + 22
        lx -= w
        d.rectangle([lx, T + 6, lx + 12, T + 16], fill=c)
        d.text((lx + 16, T + 4), name, fill="#222", font=small)
    for i, line in enumerate(title_line(title, perf).split("\n")):
        d.text((L, 8 + 18 * i), line, fill="#111", font=font)
    d.text((W // 2 - 30, H - 18), "time (s)", fill="#444", font=small)
    img.save(out)
    return out


def chart(frames_json, out, title="", target_fps=60.0, perf=None):
    """Frame time over the ride with the hitches' causes marked (PNG;
    matplotlib, else Pillow)."""
    try:
        import matplotlib
    except ImportError:
        return chart_pil(frames_json, out, title, target_fps, perf)
    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
    data = load(frames_json)
    cols = data["frame_columns"]
    it, idt = cols.index("t_s"), cols.index("dt_ms")
    t = [f[it] for f in data["frames"]]
    dt = [f[idt] for f in data["frames"]]
    index = {f[0]: (f[it], f[idt]) for f in data["frames"]}
    period = 1000.0 / target_fps
    fig, ax = plt.subplots(figsize=(11, 4.2), dpi=110)
    ax.plot(t, dt, lw=0.7, color="#3a7bd5", label="frame time")
    ax.axhline(period, color="#2e9e44", lw=1, ls="--", label=f"target {target_fps:g} fps ({period:.1f} ms)")
    ax.axhline(2 * period, color="#d64541", lw=1, ls=":", label=f"hitch (> {2 * period:.1f} ms)")
    marks = {}
    for m in data.get("markers", []):
        kind = m[1]
        if kind in ("snapshot", "correction", "note", "save"):
            continue
        if m[0] in index:
            marks.setdefault(kind, []).append(index[m[0]])
    colours = ["#e67e22", "#8e44ad", "#16a085", "#c0392b", "#2c3e50", "#d35400", "#7f8c8d", "#27ae60"]
    for i, (kind, pts) in enumerate(sorted(marks.items())):
        ax.scatter([p[0] for p in pts], [p[1] for p in pts], s=14, color=colours[i % len(colours)], label=kind, zorder=3)
    top = max([2.5 * period] + sorted(dt)[int(len(dt) * 0.999):][:1]) if dt else 3 * period
    ax.set_ylim(0, min(top * 1.1, 10 * period))
    ax.set_xlabel("time (s)")
    ax.set_ylabel("frame time (ms)")
    ax.set_title(title_line(title, perf), fontsize=10)
    ax.legend(loc="upper right", fontsize=7, ncol=2)
    ax.grid(alpha=0.3)
    fig.tight_layout()
    fig.savefig(out)
    plt.close(fig)
    return out


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("check")
    c.add_argument("runs", nargs="+")
    c.add_argument("--baseline")
    c.add_argument("--machine", default="?")
    c.add_argument("--scene", default="?")
    c.add_argument("--json", help="write the result here")
    c.add_argument("--strict", action="store_true", help="exit 1 on FAIL or REGRESSION (default: warn only, Q3)")
    w = sub.add_parser("write")
    w.add_argument("runs", nargs="+")
    w.add_argument("--out", required=True)
    w.add_argument("--reason", required=True)
    w.add_argument("--machine", required=True)
    w.add_argument("--scene", required=True)
    g = sub.add_parser("chart")
    g.add_argument("frames")
    g.add_argument("out")
    g.add_argument("--title", default="")
    g.add_argument("--target-fps", type=float, default=60.0)
    g.add_argument("--perf", help="the run's perf.json (numbers in the title)")
    a = p.parse_args(argv)
    if a.cmd == "check":
        runs = [load(r) for r in a.runs]
        base = load(a.baseline) if a.baseline and os.path.exists(a.baseline) else None
        result = evaluate(runs, base)
        print(report_text(a.machine, a.scene, runs, result, base))
        if a.json:
            with open(a.json, "w") as f:
                json.dump(result, f, indent=1)
        return 1 if a.strict and result["status"] in ("FAIL", "REGRESSION") else 0
    if a.cmd == "write":
        runs = [load(r) for r in a.runs]
        b = make_baseline(runs, a.machine, a.scene, a.reason)
        os.makedirs(os.path.dirname(a.out) or ".", exist_ok=True)
        with open(a.out, "w") as f:
            json.dump(b, f, indent=1, sort_keys=True)
            f.write("\n")
        print(f"baseline {a.out}: {len(runs)} runs, p50 {b['summary'].get('p50_ms', 0):.2f} ms")
        return 0
    if a.cmd == "chart":
        perf = load(a.perf) if a.perf else None
        print(chart(a.frames, a.out, a.title, a.target_fps, perf))
        return 0
    return 2


if __name__ == "__main__":
    sys.exit(main())
