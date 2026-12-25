#!/usr/bin/env python3
"""GitHub's CI result of main (spec 11.2 *GitHub's CI is watched*).

Asks GitHub with `gh` (as it is set up on this machine) for the runs of main,
per workflow file in .github/workflows/, and says in plain words: the latest
finished run, since which commit and time it fails and for how many runs,
whether a newer run waits or runs, and for a failing run each failing job and
step with the first error lines of its log.

Exit: 0 the latest finished run of every workflow passed, 1 one failed,
2 GitHub could not be asked (offline, rate limit, no gh), 3 only with
--since-landing: the commit's runs have not finished (or not started).

State in the main checkout's test-output/ci-status/ ($OCW_CI_STATUS_DIR):
  latest.json    the last answer; after a failed question the answer before
                 it stays, with `error` and `checked_at` of the question
  events.jsonl   only the changes: {time, event, workflow, sha, run, url,
                 since, text}; event `failed` (pass -> fail), `new-cause`
                 (still failing, for another reason), `passed` (fail -> pass)

A cancelled or skipped run is no result: the run before it counts.
"""

from __future__ import annotations

import argparse
import contextlib
import datetime
import fcntl
import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FIELDS = "databaseId,number,headSha,status,conclusion,createdAt,updatedAt,url,displayTitle,workflowName"
FAILED = ("failure", "timed_out", "startup_failure", "action_required")
LIMITS = (100, 1000)  # runs asked for; the second only when none of the first passed
LOG_LINES = 15
LINE_CHARS = 240
GH_TIMEOUT_S = 60

ANSI = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]")
STAMP = re.compile(r"^\ufeff?\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d+Z ?")
TOKEN = re.compile(r"\b(?:gh[a-z]_\w{10,}|github_pat_\w+)")
# The first line of a failure, as the tools of our jobs print it.
ERROR = re.compile(r"^\s*(?:error(?:\[\w+\])?: |Error: |E: |FAIL(?:ED)?\b|fatal: |make(?:\[\d+\])?: \*\*\* "
                   r"|\w*(?:Error|Exception): |test .* \.\.\. FAILED|thread .* panicked at )")


class AskError(Exception):
    """GitHub could not be asked."""


class NotFound(AskError):
    pass


def scrub(s: str) -> str:
    return TOKEN.sub("***", s)


def gh(args: list) -> str:
    env = dict(os.environ, GH_PROMPT_DISABLED="1", GH_NO_UPDATE_NOTIFIER="1", NO_COLOR="1")
    try:
        r = subprocess.run(["gh", *args], cwd=str(ROOT), capture_output=True, text=True, errors="replace",
                           timeout=GH_TIMEOUT_S, env=env, stdin=subprocess.DEVNULL)
    except FileNotFoundError:
        raise AskError("gh is not installed") from None
    except subprocess.TimeoutExpired:
        raise AskError("GitHub did not answer within %d s" % GH_TIMEOUT_S) from None
    if r.returncode:
        msg = scrub(" ".join((r.stderr or r.stdout).split()))[:300] or "gh ended with exit code %d" % r.returncode
        raise (NotFound if "HTTP 404" in msg or "could not find any workflows" in msg else AskError)(msg)
    return r.stdout


def gh_json(args: list):
    out = gh(args)
    try:
        return json.loads(out)
    except ValueError:
        raise AskError("gh gave no JSON") from None


def iso(t: float) -> str:
    return datetime.datetime.fromtimestamp(t).astimezone().isoformat(timespec="seconds")


def local(z) -> str:
    """GitHub's UTC time as this machine's local time."""
    try:
        return datetime.datetime.fromisoformat(str(z).replace("Z", "+00:00")).astimezone().isoformat(timespec="seconds")
    except ValueError:
        return str(z)


def short_time(t) -> str:
    return str(t or "?")[:16].replace("T", " ")


# ---------------------------------------------------------------- the log


def error_lines(log: str, n: int = LOG_LINES) -> list:
    """The first error of a job's log and what follows it, at most n lines."""
    lines = [scrub(ANSI.sub("", STAMP.sub("", x))).rstrip()[:LINE_CHARS] for x in log.splitlines()]
    end = next((i for i, x in enumerate(lines) if x.startswith("Post job cleanup")), len(lines))
    marks = [i for i in range(end) if lines[i].startswith("##[error]")]
    if marks:
        end = marks[-1]
    # Only the step that failed: earlier steps may print harmless errors.
    start = max((i for i in range(end) if lines[i].startswith("##[group]Run ")), default=0)
    step = [x for x in lines[start:end] if x.strip() and not x.startswith(("##[group]", "##[endgroup]"))]
    first = next((i for i, x in enumerate(step) if ERROR.match(x)), None)
    last = lines[end][len("##[error]"):] if marks else ""
    if first is not None:
        return step[first:first + n]
    if last and not last.startswith("Process completed with exit code"):
        return [last]  # GitHub's own words, e.g. a step that ran out of time
    return step[-n:] or ([last] if last else [])


def failures(run_id: int) -> tuple:
    """(the failing jobs of a run, whether every log could be read)."""
    data = gh_json(["api", "repos/{owner}/{repo}/actions/runs/%d/jobs?per_page=100" % run_id])
    out, whole = [], True
    for j in data.get("jobs") or []:
        if j.get("conclusion") not in FAILED:
            continue
        steps = [s.get("name") for s in j.get("steps") or [] if s.get("conclusion") in FAILED]
        job = {"job": j.get("name"), "step": ", ".join(filter(None, steps)), "url": j.get("html_url"), "lines": []}
        try:
            job["lines"] = error_lines(gh(["api", "repos/{owner}/{repo}/actions/jobs/%d/logs" % j["id"]]))
        except AskError as e:  # an expired log must not hide the failing job
            job["log_error"], whole = str(e), False
        out.append(job)
    return out, whole


# ---------------------------------------------------------------- the runs


def workflow_files(root: Path) -> list:
    """[(file name, the workflow's name)]"""
    out = []
    for f in sorted((root / ".github" / "workflows").glob("*.y*ml")):
        m = re.search(r"^name:\s*(.+?)\s*$", f.read_text(errors="replace"), re.M)
        out.append((f.name, m.group(1).strip("'\"") if m else f.name))
    return out


def result(run: dict):
    """True passed, False failed, None: not finished, or cancelled / skipped."""
    if run.get("status") != "completed":
        return None
    return True if run.get("conclusion") == "success" else False if run.get("conclusion") in FAILED else None


def brief(run: dict) -> dict:
    return {"run": run["databaseId"], "number": run["number"], "sha": run["headSha"],
            "time": local(run["createdAt"]), "finished": local(run["updatedAt"]) if run["status"] == "completed" else None,
            "status": run["status"], "conclusion": run.get("conclusion") or None,
            "title": run.get("displayTitle"), "url": run.get("url")}


def ask_workflow(file: str, name: str, old: dict | None) -> dict:
    """One workflow's state; `old` (the last answer) spares the logs of a run
    that was read already."""
    runs, limit = [], 0
    for limit in LIMITS:
        runs = gh_json(["run", "list", "--workflow", file, "--branch", "main", "--limit", str(limit), "--json", FIELDS])
        if len(runs) < limit or any(result(r) for r in runs):
            break
    runs.sort(key=lambda r: r["number"], reverse=True)
    done = [r for r in runs if result(r) is not None]
    w = {"file": file, "name": name, "state": "none", "latest": None, "newer": None}
    newest = done[0]["number"] if done else -1
    newer = [r for r in runs if r["number"] > newest and r["status"] != "completed"]
    if newer:
        w["newer"] = brief(newer[0])
    if not done:
        return w
    w["latest"] = brief(done[0])
    if result(done[0]):
        w["state"] = "pass"
        return w
    w["state"] = "fail"
    streak = []
    for r in done:
        if result(r):
            break
        streak.append(r)
    w["since"] = brief(streak[-1])
    w["failed_runs"] = len(streak)
    # No passing run seen: it may fail for longer than the list reaches.
    w["since_known"] = len(streak) < len(done) or len(runs) < limit
    prev = old or {}
    if prev.get("logs_read") and (prev.get("latest") or {}).get("run") == w["latest"]["run"] \
            and prev["latest"].get("finished") == w["latest"]["finished"]:
        w["jobs"], w["logs_read"] = prev["jobs"], True
    else:
        w["jobs"], w["logs_read"] = failures(done[0]["databaseId"])
    return w


def headline(w: dict) -> str:
    """The failing jobs with their first error line, in one line."""
    return "; ".join("job %s%s%s" % (j["job"], ', step "%s"' % j["step"] if j["step"] else "",
                                     ": " + j["lines"][0].strip() if j["lines"] else "")
                     for j in w.get("jobs") or []) or "GitHub names no failing job"


def same_cause(a: dict, b: dict) -> bool:
    """The same jobs, steps and first error lines (numbers aside); a log that
    could not be read never makes a new cause."""
    ja, jb = [{(j["job"], j["step"]): re.sub(r"\d+", "#", j["lines"][0].strip()) if j["lines"] else None
               for j in w.get("jobs") or []} for w in (a, b)]
    return ja.keys() == jb.keys() and all(None in (ja[k], jb[k]) or ja[k] == jb[k] for k in ja)


def changes(old: dict, new: dict, now: float) -> list:
    """The events between two answers ({file: workflow})."""
    out = []
    for f, w in new.items():
        p = old.get(f) or {}
        was, state = p.get("state"), w["state"]
        if state == "fail":
            kind = "failed" if was != "fail" else None if same_cause(p, w) else "new-cause"
        else:
            kind = "passed" if state == "pass" and was == "fail" else None
        if not kind:
            continue
        sha = w["latest"]["sha"][:10]
        if kind == "passed":
            text = "GitHub %s of main passes again at %s (failed since %s)" % (
                w["name"], sha, short_time((p.get("since") or {}).get("time")))
        else:
            text = "GitHub %s of main %s at %s: %s" % (
                w["name"], "fails" if kind == "failed" else "fails for another reason", sha, headline(w))
        out.append({"time": iso(now), "event": kind, "workflow": w["name"], "sha": w["latest"]["sha"],
                    "run": w["latest"]["run"], "url": w["latest"]["url"],
                    "since": (w.get("since") or {}).get("time"), "text": text[:600]})
    return out


# --------------------------------------------------------------- the state


def state_dir(root: Path = ROOT) -> Path:
    if os.environ.get("OCW_CI_STATUS_DIR"):
        return Path(os.environ["OCW_CI_STATUS_DIR"])
    r = subprocess.run(["git", "rev-parse", "--path-format=absolute", "--git-common-dir"], cwd=str(root),
                       capture_output=True, text=True)
    return (Path(r.stdout.strip()).parent if r.returncode == 0 else root) / "test-output" / "ci-status"


def load(d: Path) -> dict:
    try:
        v = json.loads((d / "latest.json").read_text())
        return v if isinstance(v, dict) else {}
    except (OSError, ValueError):
        return {}


def save(d: Path, st: dict):
    tmp = d / "latest.json.tmp"
    tmp.write_text(json.dumps(st, indent=1, ensure_ascii=False) + "\n")
    tmp.replace(d / "latest.json")


@contextlib.contextmanager
def locked(d: Path):
    """One call at a time: the dashboard and the coordinator must not both
    report the same change."""
    d.mkdir(parents=True, exist_ok=True)
    with open(d / "lock", "a") as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        yield


def check(d: Path, root: Path = ROOT) -> dict:
    """Asks GitHub about main, records the answer and the changes."""
    with locked(d):
        now, st = time.time(), load(d)
        old = {w["file"]: w for w in st.get("workflows") or []}
        try:
            new = []
            for file, name in workflow_files(root):
                try:
                    new.append(ask_workflow(file, name, old.get(file)))
                except NotFound:  # a workflow GitHub does not have yet
                    new.append({"file": file, "name": name, "state": "unknown", "latest": None, "newer": None})
            if all(w["state"] == "unknown" for w in new):
                raise AskError("GitHub knows none of the workflows (is gh signed in for this repository?)")
        except AskError as e:
            st.update(checked_at=iso(now), exit=2, error=str(e))
            save(d, st)
            return st
        ev = changes(old, {w["file"]: w for w in new}, now)
        with open(d / "events.jsonl", "a") as f:
            f.writelines(json.dumps(e, ensure_ascii=False) + "\n" for e in ev)
        st.update(checked_at=iso(now), answered_at=iso(now), error=None, workflows=new,
                  exit=1 if any(w["state"] == "fail" for w in new) else 0)
        save(d, st)
        return dict(st, changes=ev)


def check_landing(d: Path, sha: str, root: Path = ROOT) -> dict:
    """Only the runs of one commit; main's state and the events stay as they are."""
    r = subprocess.run(["git", "rev-parse", "--verify", "--quiet", sha + "^{commit}"], cwd=str(root),
                       capture_output=True, text=True)
    full = r.stdout.strip() if r.returncode == 0 else sha
    out = {"sha": full, "checked_at": iso(time.time()), "runs": [], "error": None}
    with locked(d):
        try:
            runs = gh_json(["run", "list", "--commit", full, "--branch", "main", "--limit", "50", "--json", FIELDS])
            for run in sorted(runs, key=lambda x: (x["workflowName"], x["number"])):
                b = dict(brief(run), name=run["workflowName"])
                if result(run) is False:
                    b["jobs"], _ = failures(run["databaseId"])
                out["runs"].append(b)
            res = [result(x) for x in runs]
            out["exit"] = 1 if False in res else 3 if not res or None in res else 0
        except AskError as e:
            out.update(exit=2, error=str(e))
        save(d, dict(load(d), landing=out))
    return out


# --------------------------------------------------------------- the words


def job_lines(jobs: list) -> list:
    out = []
    for j in jobs:
        out.append('  job %s%s:' % (j["job"], ', step "%s"' % j["step"] if j["step"] else ""))
        out += ["    " + x for x in j["lines"]] or ["    (its log could not be read: %s)" % j.get("log_error", "empty")]
    return out


def text(st: dict) -> list:
    out = []
    if st.get("error"):
        out.append("GitHub could not be asked: %s" % st["error"])
        if st.get("answered_at"):
            out.append("The last answer is of %s:" % short_time(st["answered_at"]))
    for w in st.get("workflows") or []:
        r, n = w["latest"], w["newer"]
        if w["state"] == "unknown":
            out.append("%s (%s): GitHub does not know this workflow yet" % (w["name"], w["file"]))
        elif not r:
            out.append("%s: no finished run on main yet" % w["name"])
        else:
            out.append("%s: %s – run %s of %s, %s" % (w["name"], "passed" if w["state"] == "pass" else "FAILED",
                                                      r["number"], r["sha"][:10], short_time(r["time"])))
        if w["state"] == "fail":
            s = w["since"]
            out.append("  failing since %s%s (commit %s, run %s): %d run%s in a row" % (
                "" if w["since_known"] else "at least ", short_time(s["time"]), s["sha"][:10], s["number"],
                w["failed_runs"], "" if w["failed_runs"] == 1 else "s"))
        if n:
            out.append("  a newer run is %s: run %s of %s, %s" % (
                "running" if n["status"] == "in_progress" else "waiting", n["number"], n["sha"][:10], short_time(n["time"])))
        if w["state"] == "fail":
            out += job_lines(w["jobs"]) + ["  " + str(r["url"])]
    return out


def landing_text(la: dict) -> list:
    sha = la["sha"][:10]
    if la["error"]:
        return ["GitHub could not be asked about %s: %s" % (sha, la["error"])]
    if not la["runs"]:
        return ["%s: not finished yet – no run of this commit "
                "(GitHub runs only the last commit of a push; give that one)" % sha]
    out = [{0: "%s: passed", 1: "%s: FAILED", 3: "%s: not finished yet"}[la["exit"]] % sha]
    for r in la["runs"]:
        out.append("%s: %s (run %s)" % (r["name"], r["conclusion"] or r["status"].replace("_", " "), r["number"]))
        if r.get("jobs") is not None:
            out += job_lines(r["jobs"]) + ["  " + str(r["url"])]
    return out


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(prog="ci-status.sh", description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--json", action="store_true", help="print the answer as JSON")
    ap.add_argument("--quiet", action="store_true", help="print nothing, only the exit code")
    ap.add_argument("--since-landing", metavar="SHA", help="only the runs of this commit; exit 3 while they are not finished")
    a = ap.parse_args(argv)
    d = state_dir()
    st = check_landing(d, a.since_landing) if a.since_landing else check(d)
    if not a.quiet:
        print(json.dumps(st, indent=1, ensure_ascii=False) if a.json
              else "\n".join(landing_text(st) if a.since_landing else text(st)))
    return st["exit"]


if __name__ == "__main__":
    sys.exit(main())
