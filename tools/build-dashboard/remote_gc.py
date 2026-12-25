#!/usr/bin/env python3
"""scripts/remote-gc.sh: the build machines' cleanup by hand (spec 11.2).

  scripts/remote-gc.sh [-v] [MACHINE...]       dry run: what the rules would delete
  GC=1 scripts/remote-gc.sh [MACHINE...]       delete            (make remote-gc [GC=1])
  scripts/remote-gc.sh --branch BRANCH [MACHINE...]           dry run
  GC=1 scripts/remote-gc.sh --branch BRANCH [MACHINE...]      delete (make remote-gc-branch BRANCH=… [GC=1])
        cleanup on merge, whatever the age rules say; the coordinator runs it
        after merging or abandoning a branch. On every reachable machine
        (BRANCH's checkout – run it for merge/BRANCH too – and the same of the other
        trees): 1. the checkout's test-output/ is copied to this checkout's
        test-output/ (scripts/collect-test-output.sh: dated folders, the
        machine's index.md rows, loose media in DAY/<machine>-<checkout>/),
        then the art collector runs (../OCW-ART, diary.py collect); a machine
        whose copy fails keeps its checkout (reported). 2. then the WHOLE
        checkout directory is deleted – not the main checkout, <repo>-HEAD,
        the warm checkouts (merge, nightly, trace), a busy checkout (live task
        marker) or one synced within the last hour (OCW_GC_BRANCH_RECENT_H).
        3. its data/ goes with it only under 1 GB; a bigger data/ stays in
        place (the rest of the checkout goes) and is listed with path and
        size. Windows and macOS like Linux; deploy servers never.
  GC=1 scripts/remote-gc.sh --only NAME [MACHINE...]
        only the items whose path contains NAME (a checkout, "tmp/", "~/ocw-release")
  scripts/remote-gc.sh --selftest MACHINE...
        makes a scratch checkout there (<repo>-gc-selftest-N with paths longer
        than 260 characters in target/ and in a leftover target.ocw-gc.1) and
        deletes it with the real snippets: the check of the Windows deletion.
        On Linux and macOS also a gentle deletion that stops at a small limit
        and is finished by the next pass.
        In it a small src/ of its own shows the loose checkouts' rule: only
        the target/ of the folder with .ocw-sync/ and without .git goes

The rules are those of tools/build-dashboard/cleanup_rules.py – the same the
dashboard's janitor applies once a day on every enabled machine:

@RULES@

Thresholds (environment, also read by the janitor):
@LIMITS@

Default: every machine of config/machines.toml except the deploy servers
(role "deploy": never cleaned, naming one is refused); unreachable ones are
skipped. Prints per machine every deletion with its size and rule, what is
kept and why (-v: also every checkout without target/), totals per class
and the space freed (or that would be freed). Only machine names are
printed, never hosts. A checkout with a live task marker (running or
waiting) is never touched: the machine checks again right before deleting,
and a target/ or checkout is renamed before it is removed. On Linux and macOS
the removal is gentle (above; the thresholds named "gentle deletion"):
"PARTLY deleted" and "next pass" are what a limit left; the janitor's next
pass takes it, or this command run again. Every deletion
is logged to test-output/build-log/DAY/janitor.jsonl of the main checkout
(machine, path, size, reason), like the janitor's (OCW_BUILD_LOG=0: no log).
"""

from __future__ import annotations

import argparse
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import cleanup_rules as rules
import deploy_servers
import janitor

SOURCE = "remote-gc.sh"


def help_text() -> str:
    doc = rules.__doc__.split("\n\n")
    body = "\n\n".join(doc[1:-1])  # the rules, without the module's first and last paragraphs
    return __doc__.replace("@RULES@", body).replace("@LIMITS@", rules.limits_help())


def selftest_script(m, name: str) -> str:
    """Makes the scratch checkout `name` next to the main one: sources, a
    target/ and a leftover target.ocw-gc.1, both with a file 330 characters
    deep (beyond Windows' MAX_PATH)."""
    if m.os == "windows":
        return r"""
$ErrorActionPreference = 'Stop'
$s = Join-Path (Join-Path (Split-Path @REPO@) @NAME@) 'src'
foreach ($f in 'OCW\target', 'swipe-HEAD\target', 'swipe-HEAD\test-output', 'swipe-HEAD\.ocw-sync', 'plain-HEAD\target', 'clone\target', 'clone\.ocw-sync', 'clone\.git') { [void][IO.Directory]::CreateDirectory((Join-Path $s $f)); [IO.File]::WriteAllText((Join-Path (Join-Path $s $f) 'f.txt'), 'x') }
[void](New-Item -ItemType Junction -Path (Join-Path $s 'link-HEAD') -Value (Join-Path $s 'swipe-HEAD'))
$c = Join-Path (Split-Path @REPO@) @NAME@; $deep = (('d' * 40) + '\') * 8
foreach ($t in 'target', 'target.ocw-gc.1') { $q = '\\?\' + (Join-Path (Join-Path $c $t) $deep); [void][IO.Directory]::CreateDirectory($q); [IO.File]::WriteAllText($q + 'f.txt', 'x') }
[void](New-Item -ItemType Directory -Force -Path (Join-Path $c 'crates')); [IO.File]::WriteAllText((Join-Path $c 'crates\lib.rs'), 'x')
'@@made'
""".replace("@REPO@", rules._psq(m.repo_path)).replace("@NAME@", rules._psq(name))
    return r"""
r=@REPO@; c=${r%/*}/@NAME@
for d in OCW/target swipe-HEAD/target swipe-HEAD/test-output swipe-HEAD/.ocw-sync plain-HEAD/target clone/target clone/.ocw-sync clone/.git; do mkdir -p "$c/src/$d" && echo x >"$c/src/$d/f.txt" || exit 1; done
ln -s swipe-HEAD "$c/src/link-HEAD"
deep=$(printf 'dddddddddddddddddddddddddddddddddddddddd/%.0s' 1 2 3 4 5 6 7 8)
for t in target target.ocw-gc.1; do mkdir -p "$c/$t/$deep" && echo x >"$c/$t/${deep}f.txt" || exit 1; done
mkdir -p "$c/crates" && echo x >"$c/crates/lib.rs" && echo @@made
""".replace("@REPO@", rules._sh_path(m.repo_path)).replace("@NAME@", name)


def selftest_gentle(ssh, inner) -> tuple:
    """(lines, ok): the gentle deletion on two 24 MB target/ folders of the
    scratch checkout: a pass limited to 8 MB, in 2 MB portions, deletes a part
    of the first and does not begin the second; the next pass finds the
    leftover at once and deletes the rest."""
    lines, ok = [], True

    def check(good, text):
        nonlocal ok
        ok = ok and bool(good)
        lines.append("  %-4s %s" % ("ok" if good else "FAIL", text))
    src = rules._sh_path(inner.repo_path)
    made = ssh(inner, "r=%s; for c in a b; do for d in deps build; do t=$r-bulk-$c/target/debug/$d; mkdir -p \"$t\" || exit 1; "
                      "for i in 1 2 3 4 5 6; do dd if=/dev/urandom of=\"$t/f$i\" bs=1048576 count=2 2>/dev/null || exit 1; done; done; "
                      "done; sync; echo @@made" % src, 300)
    if "@@made" not in made:
        return ["  FAIL could not make the scratch folders of the gentle deletion"], False
    opts = dict(rules.gentle_opts(rules.limits({})), full_pct=101, max_kb=8192, kb=2048, small_kb=1024, big_kb=1024)
    ops = ["target|OCW-bulk-a", "target|OCW-bulk-b"]
    t0 = time.monotonic()
    res = janitor.run_ops(ssh, inner, ops, gentle=opts)
    a, b = res[ops[0]], res[ops[1]]
    check(a["result"] == "partial" and a.get("why") == "limit" and 8e6 < (a["bytes"] or 0) < 16e6,
          "%-9s %s: %.0f of 24 MB in %.0f s, stopped by: %s" % (a["result"], ops[0], (a["bytes"] or 0) / 1e6,
                                                                time.monotonic() - t0, a.get("why")))
    check(b["result"] == "later", "%-9s %s" % (b["result"], ops[1]))
    inv = janitor.inventory(ssh, inner)
    p = rules.plan(inv, rules.make_facts(["main"], merged=["main"]), rules.limits({}))
    left = [i for i in p["items"] if i["kind"] == "stray" and i["delete"]]
    check(len(left) == 1, "leftover found by the next pass: %s" % (", ".join(i["path"] for i in left) or "none"))
    ops = [i["op"] for i in left] + [ops[1]]
    for op, r in janitor.run_ops(ssh, inner, ops, gentle=dict(opts, max_kb=-1)).items():
        check(r["result"] == "deleted", "%-9s %s" % (r["result"], op))
    return lines, ok


def selftest(m, ssh) -> tuple:
    """(lines, ok): the real delete snippets against a scratch checkout."""
    name = "%s-gc-selftest-%d" % (rules.base_name(m.repo_path), int(time.time()))
    lines, ok = ["== %s: selftest with %s" % (m.name, name)], True
    try:
        if "@@made" not in ssh(m, selftest_script(m, name), 120):
            return lines + ["  FAIL could not make the scratch checkout"], False
        # the loose checkouts' rule, on the scratch src/ inside it
        inner = rules.tree_machine(m, name)
        inner.repo_path += "\\src\\OCW" if m.os == "windows" else "/src/OCW"
        found = {c["name"]: c["cls"] for c in janitor.inventory(ssh, inner)["checkouts"]}
        good = found == {"OCW": "main", "swipe-HEAD": "loose"}
        ok = ok and good
        lines.append("  %-4s inventory lists %s" % ("ok" if good else "FAIL", ", ".join(sorted(found)) or "nothing"))
        for op, delete, recent_s, want in (
                ("loose|swipe-HEAD", True, 3600, "recent"), ("loose|swipe-HEAD", False, 0, "would"),
                ("loose|plain-HEAD", True, 0, "refused"), ("loose|clone", True, 0, "refused"),
                ("loose|link-HEAD", True, 0, "refused"), ("loose|swipe-HEAD", True, 0, "deleted"),
                ("loose|swipe-HEAD", True, 0, "gone")):
            got = janitor.run_ops(ssh, inner, [op], dry=not delete, recent_s=recent_s).get(op, {}).get("result")
            ok = ok and got == want
            lines.append("  %-4s %-9s %s" % ("ok" if got == want else "FAIL", got, op))
        if m.os != "windows":
            more, good = selftest_gentle(ssh, inner)
            lines += more
            ok = ok and good
        steps = [(["target|" + name, "stray|%s/target.ocw-gc.1" % name], False, "would"),
                 (["target|" + name, "stray|%s/target.ocw-gc.1" % name], True, "deleted"),
                 (["target|" + name], True, "gone"), (["branchco|" + name], False, "would"),
                 (["branchco|" + name], True, "deleted"), (["branchco|" + name], True, "gone")]
        for ops, delete, want in steps:
            res = janitor.run_ops(ssh, m, ops, dry=not delete)
            for op in ops:
                got = res.get(op, {}).get("result")
                ok = ok and got == want
                lines.append("  %-4s %-9s %s" % ("ok" if got == want else "FAIL", got, op))
    except Exception as e:
        return lines + ["  FAIL %s: %s" % (type(e).__name__, e)], False
    return lines, ok


def gc_machine(m, ssh, facts, lim, delete: bool, branch: str | None, verbose: bool, log, only: str | None = None,
               trees=()) -> tuple:
    """(lines, bytes freed or to free) for one machine; `trees`: (name,
    facts) of the other trees (cleanup_rules.other_trees), after the main one."""
    try:
        ssh(m, "'@@ok'" if m.os == "windows" else "echo @@ok", 45)
    except Exception as e:
        return ["== %s: unreachable, skipped (%s)" % (m.name, e)], 0
    left = {"until": time.monotonic() + lim.get("pass_max_min", 1800.0)}
    lines, freed = gc_tree(m, ssh, facts, lim, delete, branch, verbose, log, only, left=left)
    for name, tree_facts in trees:
        if lim.get("pass_max_gb"):
            left["bytes"] = max(0, lim["pass_max_gb"] - freed)
        more, more_freed = gc_tree(rules.tree_machine(m, name), ssh, tree_facts, lim, delete, branch, verbose, log, only,
                                   label="%s (%s)" % (m.name, name), left=left)
        lines += more
        freed += more_freed
    return lines, freed


def gc_tree(m, ssh, facts, lim, delete: bool, branch: str | None, verbose: bool, log, only: str | None = None,
            label: str | None = None, left: dict | None = None) -> tuple:
    """(lines, bytes) for the checkouts next to `m.repo_path`. `left`: what
    the machine's pass has left ({"bytes", "until"}, time.monotonic)."""
    label = label or m.name
    base = rules.base_name(m.repo_path)
    lines = []
    try:
        if branch:
            items = [rules.branch_item(base, branch)]
        else:
            inv = janitor.inventory(ssh, m)
            p = rules.plan(inv, facts, lim, time.time())
            rules.apply_low_disk(p, inv.get("disk") or {}, lim)
            if only:
                p = dict(p, items=[i for i in p["items"] if only in i["path"]])
            items = p["items"]
            disks = ", ".join("%s %s%% used, %s free" % (d["name"], janitor.disk_pct(d), rules.gb(d.get("free")))
                              for d in inv["disks"])
            lines.append("== %s: %s; %d checkouts" % (label, disks, len(inv["checkouts"])))
            lines += rules.plan_text(p, verbose, delete)
        todo = [i for i in items if i["delete"]]
        budget = rules.NO_LIMIT
        if branch:
            lines.append("== %s" % label)
        else:
            budget = rules.pass_budget(lim, janitor.disk_pct(inv.get("disk") or {}), m.os)
            if left is not None and left.get("bytes") is not None:
                budget = min(budget, left["bytes"]) if budget != rules.NO_LIMIT else budget
            todo, later = rules.pass_limit(todo, budget)
            if later:
                lines.append("  one pass deletes at most %s here (OCW_GC_PASS_MAX_GB); next pass: %d item(s), %s: %s" % (
                    rules.gb(budget), len(later), rules.gb(sum(i["bytes"] or 0 for i in later)),
                    ", ".join(i["path"] for i in later)))
        if not delete and not branch:
            freed = sum(i["bytes"] for i in todo)
        else:
            left_s = None if left is None else left["until"] - time.monotonic()
            res = janitor.run_ops(ssh, m, [i["op"] for i in todo], dry=not delete,
                                  gentle=rules.gentle_opts(lim, budget, left_s))
            freed = 0
            for i in todo:
                r = res.get(i["op"], {"result": "failed"})
                size = r.get("bytes") or 0
                if r["result"] in ("deleted", "would", "partial"):
                    freed += size
                if r["result"] == "gone" and branch:
                    lines.append("  (no target/ of %s)" % i["name"])
                elif r["result"] != "gone":
                    word = {"deleted": "deleted", "would": "would delete", "busy": "in use now, kept",
                            "kept": "kept (output in it)", "recent": "used just now, kept", "refused": "refused",
                            "failed": "DELETE FAILED", "partial": "PARTLY deleted", "later": "next pass"}[r["result"]]
                    why = " (%s)" % rules.stopped_text(r) if r["result"] in ("partial", "later") else ""
                    lines.append("  %-16s %9s  %-50s %s" % (word, rules.gb(size), i["path"], i["reason"] + why))
                if r["result"] in ("deleted", "failed", "partial"):
                    log({"machine": m.name, "path": i["path"], "bytes": size, "reason": i["reason"], "kind": i["kind"],
                         "class": i["cls"], "action": "delete" if r["result"] == "deleted" else r["result"],
                         "mode": "on", "source": SOURCE})
    except Exception as e:
        return lines + ["== %s: failed (%s: %s)" % (label, type(e).__name__, e)], 0
    lines.append("  %s %s on %s" % ("freed" if delete else "would free" + ("" if branch else " (GC=1)"),
                                    rules.gb(freed), label))
    return lines, freed


def checkout_repo(m, name: str) -> str:
    """The machine's path of checkout `name` (a sibling of repo_path)."""
    return rules.tree_path(m.repo_path, name)


def default_fetch(m, name: str, dest: Path, main_repo: Path) -> tuple:
    """Copies the checkout's test-output/ to dest/test-output with
    scripts/remote.sh fetch (rsync; tar on Windows). (ok, message)"""
    env = dict(os.environ, OCW_REMOTE_DIR=checkout_repo(m, name))
    dest.mkdir(parents=True, exist_ok=True)
    try:
        r = subprocess.run([str(main_repo / "scripts" / "remote.sh"), m.name, "fetch", "test-output", str(dest)],
                           cwd=main_repo, env=env, capture_output=True, text=True, timeout=3600)
    except subprocess.TimeoutExpired:
        return False, "timeout"
    if r.returncode != 0:
        return False, "exit %d" % r.returncode
    return True, ""


def default_collect(staged: list, main_repo: Path) -> list:
    """The collectors, once for all copies: scripts/collect-test-output.sh
    (into the main checkout's test-output/), then the art project's collector
    when ../OCW-ART exists. Returns (ok, message) per step as lines; a failure
    of the first one is `ok False`."""
    lines = []
    r = subprocess.run([str(main_repo / "scripts" / "collect-test-output.sh")] + [str(x) for x in staged], cwd=main_repo,
                       capture_output=True, text=True, timeout=3600)
    if r.returncode != 0:
        return [(False, "collect-test-output.sh failed (exit %d)" % r.returncode)]
    lines.append((True, "collected into test-output/ of the main checkout"))
    art = main_repo.parent / "OCW-ART"
    if (art / "diary.py").is_file():
        a = subprocess.run(["./diary.py", "collect"], cwd=art, capture_output=True, text=True, timeout=3600)
        lines.append((a.returncode == 0, "art collector %s" % ("ran" if a.returncode == 0 else "failed (exit %d; "
                      "the hourly collector finds the media in test-output/)" % a.returncode)))
    else:
        lines.append((True, "art collector not found next to this checkout (the hourly one finds the media)"))
    return lines


def branch_cleanup(machines, ssh, delete: bool, branch: str, lim: dict, log, main_repo: Path, tree_names=(),
                   fetch=default_fetch, collect=default_collect, stage_root: Path | None = None) -> tuple:
    """Cleanup on merge (spec 11.2): copy first, then delete the whole
    checkout. (lines, bytes freed or to free, kept data/ [(path, bytes)])."""
    recent_s = int(lim.get("branch_recent_h", 3600.0))
    targets = []  # (label, machine, checkout name, op)
    lines, freed, data_kept = [], 0, []
    for m in machines:
        try:
            ssh(m, "'@@ok'" if m.os == "windows" else "echo @@ok", 45)
        except Exception as e:
            lines.append("== %s: unreachable, skipped (%s)" % (m.name, e))
            continue
        for label, tm in [(m.name, m)] + [("%s (%s)" % (m.name, n), rules.tree_machine(m, n)) for n in tree_names]:
            it = rules.branch_item(rules.base_name(tm.repo_path), branch)
            targets.append((label, tm, it))
    # 1. what is there (dry run: sizes, busy, recent)
    state = {}
    for label, tm, it in targets:
        try:
            res = janitor.run_ops(ssh, tm, [it["op"]], dry=True, recent_s=recent_s).get(it["op"], {"result": "failed"})
        except Exception as e:
            res = {"result": "failed", "why": "%s: %s" % (type(e).__name__, e)}
        state[it["op"], label] = res
    # 2. copy test-output/ to deb, collect, then 3. delete
    ok_copy, staged, stage = {}, [], None
    if delete:
        stage = Path(tempfile.mkdtemp(prefix="gc-fetch-", dir=stage_root))
        for label, tm, it in targets:
            res = state[it["op"], label]
            if res["result"] != "would" or not res.get("test_output"):
                continue
            co = stage / ("%s-%s" % (tm.name, it["name"]))
            ok, why = fetch(tm, it["name"], co, main_repo)
            ok_copy[it["op"], label] = (ok, why)
            if ok:
                staged.append(co)
                log({"machine": tm.name, "path": it["path"], "bytes": res["test_output"], "reason": it["reason"],
                     "kind": "test-output", "class": it["cls"], "action": "copy", "mode": "on", "source": SOURCE})
        if staged:
            steps = collect(staged, main_repo)
            for ok, msg in steps:
                lines.append("  %s %s" % ("ok  " if ok else "FAIL", msg))
            if not steps or not steps[0][0]:  # nothing was archived: nothing may be deleted that holds media
                for k in list(ok_copy):
                    if ok_copy[k][0]:
                        ok_copy[k] = (False, "the collector failed")
        if stage and stage.exists():
            if all(ok_copy[k][0] for k in ok_copy):
                shutil.rmtree(stage, ignore_errors=True)
    # 4. report / delete
    for label, tm, it in targets:
        res = state[it["op"], label]
        r = res["result"]
        head = "== %s" % label
        if r == "gone":
            lines += [head, "  (no checkout %s)" % it["name"]]
            continue
        if r in ("busy", "recent", "refused", "kept", "failed"):
            word = {"busy": "in use now, kept", "recent": "synced within the last hour, kept (run again later)",
                    "refused": "refused", "kept": "kept", "failed": "FAILED to inspect"}[r]
            lines += [head, "  %-16s %-40s %s" % (word, it["path"], res.get("why", ""))]
            continue
        size, to_b, data_b = res.get("bytes") or 0, res.get("test_output") or 0, res.get("data") or 0
        keep_data = data_b >= rules.DATA_KEEP_KB * 1024
        cp = ok_copy.get((it["op"], label))
        lines.append(head)
        if to_b:
            lines.append("  %-16s %9s  %s/test-output -> test-output/ of the main checkout" % (
                ("copied" if cp and cp[0] else "COPY FAILED" if cp else "would copy"), rules.gb(to_b), it["path"]))
        if cp and not cp[0]:
            lines.append("  %-16s %9s  %-50s copy failed (%s): checkout kept" % ("NOT deleted", rules.gb(size), it["path"], cp[1]))
            continue
        if keep_data:
            data_kept.append(("%s on %s" % (checkout_repo(tm, it["name"]) + ("\\data" if tm.os == "windows" else "/data"), tm.name),
                              data_b))
        got = size
        if not delete:
            freed += size
            lines.append("  %-16s %9s  %-50s %s" % ("would delete", rules.gb(size), it["path"] + " (whole checkout)", it["reason"]))
        else:
            out = janitor.run_ops(ssh, tm, [it["op"]], dry=False, recent_s=recent_s, gentle=rules.gentle_opts(lim)).get(it["op"], {"result": "failed"})
            rr, b = out["result"], out.get("bytes") or 0
            got = b if rr in ("deleted", "partial") else 0
            freed += got
            word = {"deleted": "deleted", "busy": "in use now, kept", "recent": "synced just now, kept", "kept": "kept",
                    "refused": "refused", "failed": "DELETE FAILED", "gone": "gone", "partial": "PARTLY deleted",
                    "later": "NOT deleted"}.get(rr, rr)
            why = " (%s)" % rules.stopped_text(out) if rr == "partial" else (
                " (%s; run it again)" % rules.STOPPED.get(out.get("why"), "stopped") if rr == "later" else "")
            lines.append("  %-16s %9s  %-50s %s" % (word, rules.gb(b), it["path"] + " (whole checkout)", it["reason"] + why))
            if rr in ("deleted", "failed", "partial"):
                log({"machine": tm.name, "path": it["path"], "bytes": b, "reason": it["reason"], "kind": it["kind"],
                     "class": it["cls"], "action": "delete" if rr == "deleted" else rr, "mode": "on", "source": SOURCE})
        if keep_data:
            lines.append("  %-16s %9s  %s/data (1 GB or more: kept, decide by hand)" % ("DATA KEPT", rules.gb(data_b), it["path"]))
        lines.append("  %s %s on %s" % ("freed" if delete else "would free", rules.gb(got), label))
    return lines, freed, data_kept


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(prog="remote-gc.sh", add_help=False)
    ap.add_argument("-h", "--help", action="store_true")
    ap.add_argument("--branch")
    ap.add_argument("--only")
    ap.add_argument("--selftest", action="store_true")
    ap.add_argument("-n", "--dry-run", action="store_true")
    ap.add_argument("-v", "--verbose", action="store_true")
    ap.add_argument("--config", type=Path)
    ap.add_argument("machines", nargs="*")
    a = ap.parse_args(argv)
    if a.help:
        print(help_text())
        return 0
    gc_env = os.environ.get("GC", "")
    delete = gc_env == "1"  # a dry run unless GC=1 (also with --branch: it deletes whole checkouts)
    if a.dry_run:
        delete = False
    if a.branch is not None and (a.branch in ("HEAD", "merge", "") or a.branch in rules.integration_branches() or not re.fullmatch(r"[A-Za-z0-9._/+-]+", a.branch)):
        print("remote-gc: refusing branch '%s'" % a.branch, file=sys.stderr)
        return 2
    import dashboard  # the machines of config/machines.toml and their ssh
    repo = Path(__file__).resolve().parent.parent.parent
    cfg = a.config or dashboard.find_config_dir(repo)
    if not (cfg / "machines.toml").is_file():
        print("%s/machines.toml missing" % cfg, file=sys.stderr)
        return 1
    machines = dashboard.load_machines(cfg)
    if a.machines:
        by = {m.name: m for m in machines}
        unknown = [n for n in a.machines if n not in by]
        if unknown:
            print("remote-gc: unknown machine(s): %s" % " ".join(unknown), file=sys.stderr)
            return 2
        machines = [by[n] for n in a.machines]
        named = [m.name for m in machines if deploy_servers.is_deploy(m)]
        if named:
            print("remote-gc: %s: deploy server(s), never cleaned (spec 11.6)" % " ".join(named), file=sys.stderr)
            return 2
    # Deploy servers (role "deploy") are never cleaned: not in the default list.
    machines = deploy_servers.build_only(machines)
    main_repo = dashboard.main_checkout(repo)
    log_root = None if os.environ.get("OCW_BUILD_LOG", "1") == "0" else main_repo / "test-output" / "build-log"
    logger = janitor.Janitor([], main_repo, log_root, "on")
    ssh = lambda m, script, timeout, stdin=None: dashboard.run_ssh(m, script, timeout, stdin, None)  # noqa: E731
    if a.selftest:
        if not a.machines:
            print("remote-gc: --selftest needs machine names", file=sys.stderr)
            return 2
        bad = 0
        for m in machines:
            lines, ok = selftest(m, ssh)
            print("\n".join(lines))
            bad += not ok
        return 1 if bad else 0
    if a.branch:
        lim = rules.limits()
        lines, freed, data_kept = branch_cleanup(machines, ssh, delete, a.branch, lim, logger.log, main_repo,
                                                 [n for n, _ in rules.other_trees(main_repo)])
        print("\n".join(lines))
        print("total: %s %s" % ("freed" if delete else "would free", rules.gb(freed)))
        if data_kept:
            print("data/ kept (1 GB or more; delete by hand if not needed):")
            for path, b in data_kept:
                print("  %9s  %s" % (rules.gb(b), path))
        if not delete:
            print("dry run: GC=1 scripts/remote-gc.sh --branch %s copies test-output/ to deb and deletes" % a.branch)
        return 0
    facts = rules.git_facts(main_repo)
    trees = [(n, rules.git_facts(p)) for n, p in rules.other_trees(main_repo)]
    lim = rules.limits()
    with ThreadPoolExecutor(max_workers=max(1, len(machines))) as ex:
        results = list(ex.map(lambda m: gc_machine(m, ssh, facts, lim, delete, None, a.verbose, logger.log, a.only,
                                                   trees), machines))
    total = 0
    for lines, freed in results:
        print("\n".join(lines))
        total += freed
    print("total: %s %s" % ("freed" if delete else "would free", rules.gb(total)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
