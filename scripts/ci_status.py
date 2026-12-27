#!/usr/bin/env python3
"""GitHub's CI result of main (spec 11.2 *GitHub's CI is watched*).

Asks GitHub with `gh` (as it is set up on this machine) for the runs of main,
per workflow file in .github/workflows/, and says in plain words: the latest
finished run, since which commit and time it fails and for how many runs,
whether a newer run waits or runs, and for a failing run each failing job and
step with the first error lines of its log.

Exit: 0 the latest finished run of every workflow passed, 1 one failed,
2 GitHub could not be asked (offline, rate limit, no gh), 3 only with
--since-landing: the commit's runs have not finished (or not started),
4 "no runner": nothing failed, but jobs never got a machine at GitHub.

"No runner": every job of a run that did not succeed was cancelled with no
step, and GitHub's annotation says no runner took it (a job cancelled by a
person or with steps run is not that). scripts/ci-mac-local.sh runs the macOS
jobs on our own Mac and records it in test-output/checks/mac-local/SHA.json:
with a pass there such a run counts as passed (exit 0), with a fail as failed
(exit 1).

State in the main checkout's test-output/ci-status/ ($OCW_CI_STATUS_DIR):
  latest.json    the last answer; after a failed question the answer before
                 it stays, with `error` and `checked_at` of the question
  events.jsonl   only the changes: {time, event, workflow, sha, run, url,
                 since, text}; event `failed` (pass -> fail), `new-cause`
                 (still failing, for another reason), `passed` (fail -> pass)

A cancelled or skipped run is no result: the run before it counts (unless it
is "no runner").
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
NOT_ACQUIRED = "was not acquired by Runner"  # GitHub's annotation
MAC_JOBS = ("macos-app", "build-check (macos-latest)")  # what ci-mac-local.sh runs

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


def run_jobs(run_id: int) -> list:
    return gh_json(["api", "repos/{owner}/{repo}/actions/runs/%d/jobs?per_page=100" % run_id]).get("jobs") or []


def never_got_runner(job: dict) -> bool:
    """Cancelled before any step, and GitHub says no runner took it (a person
    who cancels a waiting job leaves no step either, but not these words)."""
    if job.get("conclusion") != "cancelled" or job.get("steps"):
        return False
    notes = gh_json(["api", "repos/{owner}/{repo}/check-runs/%d/annotations" % job["id"]])
    return any(NOT_ACQUIRED in (a.get("message") or "") for a in notes)


def no_runner_jobs(jobs: list) -> tuple:
    """(the jobs that never got a runner, whether nothing else went wrong)."""
    names, clean = [], True
    for j in jobs:
        if j.get("conclusion") in ("success", "skipped"):
            continue
        if never_got_runner(j):
            names.append(j.get("name"))
        else:
            clean = False
    return names, clean


def failures(jobs: list) -> tuple:
    """(the failing jobs of a run, whether every log could be read)."""
    out, whole = [], True
    for j in jobs:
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


# ----------------------------------------------------------- our own Mac


def mac_local_dir(d: Path) -> Path:
    return d.parent / "checks" / "mac-local"


def mac_local(d: Path, sha: str, jobs: list):
    """"pass" / "fail" of scripts/ci-mac-local.sh for this commit, or None:
    not run, or a job without a runner is one it does not run."""
    if not jobs or not set(jobs) <= set(MAC_JOBS):
        return None
    try:
        r = json.loads((mac_local_dir(d) / (sha + ".json")).read_text()).get("result")
    except (OSError, ValueError, AttributeError):
        return None
    return r if r in ("pass", "fail") else None


def effective(w: dict):
    """The state with our own Mac's result counted."""
    if w.get("state") == "no-runner":
        return {"pass": "pass", "fail": "fail"}.get(w.get("mac_local"), "no-runner")
    return w.get("state")


def exit_of(states: list) -> int:
    return 1 if "fail" in states else 4 if "no-runner" in states else 0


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


def examine(run: dict, cache: dict, old: dict) -> tuple:
    """(True passed | False failed | "no-runner" | None: no result, the jobs
    without a runner, the run's jobs if they were asked for)."""
    res = result(run)
    if res or run.get("status") != "completed" or run.get("conclusion") not in (*FAILED, "cancelled"):
        return res, [], None
    key = "%s:%s" % (run["databaseId"], run["updatedAt"])
    if key in old:
        cache[key] = old[key]
    else:
        try:
            jobs = run_jobs(run["databaseId"])
        except AskError:
            if res is None:  # a cancelled run stays no result
                return res, [], None
            raise
        try:
            names, clean = no_runner_jobs(jobs)
        except AskError:  # asked again next time
            return res, [], jobs
        cache[key] = ["no-runner" if names and clean else "", names]
        return ("no-runner" if cache[key][0] else res), names, jobs
    kind, names = cache[key]
    return ("no-runner" if kind else res), names, None


def brief(run: dict) -> dict:
    return {"run": run["databaseId"], "number": run["number"], "sha": run["headSha"],
            "time": local(run["createdAt"]), "finished": local(run["updatedAt"]) if run["status"] == "completed" else None,
            "status": run["status"], "conclusion": run.get("conclusion") or None,
            "title": run.get("displayTitle"), "url": run.get("url")}


def ask_workflow(file: str, name: str, old: dict | None) -> dict:
    """One workflow's state; `old` (the last answer) spares the jobs and logs
    of runs that were read already."""
    runs, limit = [], 0
    for limit in LIMITS:
        runs = gh_json(["run", "list", "--workflow", file, "--branch", "main", "--limit", str(limit), "--json", FIELDS])
        if len(runs) < limit or any(result(r) for r in runs):
            break
    runs.sort(key=lambda r: r["number"], reverse=True)
    prev = old or {}
    cache, known = {}, prev.get("kinds") or {}
    w = {"file": file, "name": name, "state": "none", "latest": None, "newer": None, "kinds": cache}
    at, res, names, jobs = None, None, [], None
    for i, r in enumerate(runs):
        res, names, jobs = examine(r, cache, known)
        if res is not None:
            at = i
            break
    newest = runs[at]["number"] if at is not None else -1
    newer = [r for r in runs if r["number"] > newest and r["status"] != "completed"]
    if newer:
        w["newer"] = brief(newer[0])
    if at is None:
        return w
    latest = runs[at]
    w["latest"] = brief(latest)
    w["no_runner"] = names
    if res is True:
        w["state"] = "pass"
        return w
    if res == "no-runner":
        w["state"] = "no-runner"
        return w
    w["state"] = "fail"
    streak, ended = [latest], False
    for r in runs[at + 1:]:
        try:
            older = examine(r, cache, known)[0]
        except AskError:
            older = result(r)
        if older is None:
            continue
        if older is not False:
            ended = True
            break
        streak.append(r)
    w["since"] = brief(streak[-1])
    w["failed_runs"] = len(streak)
    # No passing run seen: it may fail for longer than the list reaches.
    w["since_known"] = ended or len(runs) < limit
    if prev.get("logs_read") and (prev.get("latest") or {}).get("run") == w["latest"]["run"] \
            and prev["latest"].get("finished") == w["latest"]["finished"]:
        w["jobs"], w["logs_read"] = prev["jobs"], True
    else:
        w["jobs"], w["logs_read"] = failures(jobs if jobs is not None else run_jobs(latest["databaseId"]))
    return w


def with_mac(d: Path, w: dict, old: dict) -> dict:
    """What our own Mac says about a "no runner" run, read anew every time."""
    if w["state"] == "no-runner":
        w["mac_local"] = mac_local(d, w["latest"]["sha"], w["no_runner"])
        if effective(w) == "fail":
            w.update(since=w["latest"], failed_runs=1, since_known=True, jobs=[])
        elif effective(w) == "no-runner" and (effective(old) == "fail" or old.get("was_failing")):
            # A failure not yet seen to pass: the pass still is an event later.
            w["was_failing"] = old.get("was_failing") or old.get("since")
    return w


def headline(w: dict) -> str:
    """The failing jobs with their first error line, in one line."""
    if w.get("state") == "no-runner":
        return "%s; %s on our own Mac" % (runner_words(w), "failed" if w.get("mac_local") == "fail" else "passed")
    return "; ".join("job %s%s%s" % (j["job"], ', step "%s"' % j["step"] if j["step"] else "",
                                     ": " + j["lines"][0].strip() if j["lines"] else "")
                     for j in w.get("jobs") or []) or "GitHub names no failing job"


def runner_words(w: dict) -> str:
    return "%s never got a machine at GitHub" % ", ".join(w.get("no_runner") or [])


def same_cause(a: dict, b: dict) -> bool:
    """The same jobs, steps and first error lines (numbers aside); a log that
    could not be read never makes a new cause."""
    if (a.get("state") == "no-runner") != (b.get("state") == "no-runner"):
        return False
    ja, jb = [{(j["job"], j["step"]): re.sub(r"\d+", "#", j["lines"][0].strip()) if j["lines"] else None
               for j in w.get("jobs") or []} for w in (a, b)]
    return ja.keys() == jb.keys() and all(None in (ja[k], jb[k]) or ja[k] == jb[k] for k in ja)


def changes(old: dict, new: dict, now: float) -> list:
    """The events between two answers ({file: workflow})."""
    out = []
    for f, w in new.items():
        p = old.get(f) or {}
        was, state = effective(p), effective(w)
        if state == "fail":
            kind = "failed" if was != "fail" else None if same_cause(p, w) else "new-cause"
        else:
            kind = "passed" if state == "pass" and (was == "fail" or p.get("was_failing")) else None
        if not kind:
            continue
        sha = w["latest"]["sha"][:10]
        if kind == "passed":
            text = "GitHub %s of main passes again at %s (failed since %s)" % (
                w["name"], sha, short_time((p.get("was_failing") or p.get("since") or {}).get("time")))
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
                    new.append(with_mac(d, ask_workflow(file, name, old.get(file)), old.get(file) or {}))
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
                  exit=exit_of([effective(w) for w in new]))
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
            res = []
            for run in sorted(runs, key=lambda x: (x["workflowName"], x["number"])):
                b = dict(brief(run), name=run["workflowName"])
                verdict, names, jobs = examine(run, {}, {})
                if verdict is False:
                    b["jobs"], _ = failures(jobs if jobs is not None else run_jobs(run["databaseId"]))
                    b["no_runner"] = names
                    res.append("fail")
                elif verdict == "no-runner":
                    b.update(state="no-runner", no_runner=names, mac_local=mac_local(d, full, names))
                    res.append(effective(b))
                else:
                    res.append("pass" if verdict else None)
                out["runs"].append(b)
            out["exit"] = 1 if "fail" in res else 3 if not res or None in res else exit_of(res)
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


def no_runner_text(name: str, number, sha: str, w: dict) -> list:
    mac = w.get("mac_local")
    out = ["%s: NO RUNNER - run %s of %s: %s; everything else passed%s" % (
        name, number, sha[:10], runner_words(w), "; %s on our own Mac" % {"pass": "passed", "fail": "failed"}[mac]
        if mac else "")]
    if not mac and set(w.get("no_runner") or []) <= set(MAC_JOBS):
        out.append("  check it on our own Mac: scripts/ci-mac-local.sh %s" % sha[:10])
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
        elif w["state"] == "no-runner":
            out += no_runner_text(w["name"], r["number"], r["sha"], w)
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
            if w.get("no_runner"):
                out.append("  also: " + runner_words(w))
            out += job_lines(w["jobs"]) + ["  " + str(r["url"])]
    return out


def landing_text(la: dict) -> list:
    sha = la["sha"][:10]
    if la["error"]:
        return ["GitHub could not be asked about %s: %s" % (sha, la["error"])]
    if not la["runs"]:
        return ["%s: not finished yet – no run of this commit "
                "(GitHub runs only the last commit of a push; give that one)" % sha]
    out = [{0: "%s: passed", 1: "%s: FAILED", 3: "%s: not finished yet", 4: "%s: NO RUNNER"}[la["exit"]] % sha]
    for r in la["runs"]:
        if r.get("state") == "no-runner":
            out += no_runner_text(r["name"], r["number"], la["sha"], r) + ["  " + str(r["url"])]
            continue
        out.append("%s: %s (run %s)" % (r["name"], r["conclusion"] or r["status"].replace("_", " "), r["number"]))
        if r.get("jobs") is not None:
            out += job_lines(r["jobs"]) + ["  " + str(r["url"])]
    return out


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(prog="ci-status.sh", description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--json", action="store_true", help="print the answer as JSON")
    ap.add_argument("--quiet", action="store_true", help="print nothing, only the exit code")
    ap.add_argument("--since-landing", metavar="SHA", help="only the runs of this commit; exit 3 while they are not finished, 4 jobs never got a runner")
    a = ap.parse_args(argv)
    d = state_dir()
    st = check_landing(d, a.since_landing) if a.since_landing else check(d)
    if not a.quiet:
        print(json.dumps(st, indent=1, ensure_ascii=False) if a.json
              else "\n".join(landing_text(st) if a.since_landing else text(st)))
    return st["exit"]


if __name__ == "__main__":
    sys.exit(main())
