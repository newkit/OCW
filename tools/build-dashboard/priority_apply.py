#!/usr/bin/env python3
"""Re-prioritise the build jobs already running on a machine (dashboard
1.18.0, spec 11.2 *Build priority*): "Apply to running jobs".

Only the processes `scripts/remote.sh run` started: the PIDs of its task
files (`/tmp/ocw-tasks*/PID-START.json`, Windows `%TEMP%\\ocw-tasks`) and
their descendants, owned by the build user – never another user's or the
desktop's processes. The snippets run on the machine over the dashboard's SSH
(`dashboard.run_ssh`; POSIX ones under /bin/sh):

  Linux    renice -n N and ionice (-c3 idle for low / background, -c2 -n4
           best effort for normal)
  macOS    renice -n N and taskpolicy -b (background) / -B (clears it); the
           QoS clamp `low` sets at launch (taskpolicy -c) cannot be changed
           on a running process, so low = nice 15 only
  Windows  the priority class (Normal / BelowNormal / Idle) of every process
           in the jobs' trees

Raising a job's priority back (a lower nice value) needs a privilege the build
user usually lacks: renice fails for those processes, and the result says so
(`failed`); new jobs get the new priority anyway.
"""

from __future__ import annotations

import re

from task_files import TASKS_SH

LEVELS = ("normal", "low", "background")
# `@@result total=N changed=C unchanged=U failed=F` ends every snippet's
# output; `@@error TEXT` lines come before it.
_RESULT = re.compile(r"@@result total=(\d+) changed=(\d+) unchanged=(\d+) failed=(\d+)")


def nice_for(level: str, nice) -> int:
    """The nice value a level means (normal 0; low 15, background 19; an
    explicit `nice` replaces the value of low / background)."""
    if level == "normal":
        return 0
    if isinstance(nice, int) and not isinstance(nice, bool) and 0 <= nice <= 19:
        return nice
    return 19 if level == "background" else 15


POSIX_SNIPPET = r'''
me=$(id -u); os=@OS@; level=@LEVEL@; want=@NICE@
@TASKS@
roots=
for f in $(ocw_tasks_ls); do
  b=${f##*/}; p=${b%%-*}
  case $p in ''|*[!0-9]*) continue ;; esac
  [ "$(ps -o uid= -p "$p" 2>/dev/null | tr -d ' ')" = "$me" ] || continue
  case $(ps -o comm= -p "$p" 2>/dev/null) in *sh|*zsh|*bash|*taskpolicy|*nice|*ionice) roots="$roots $p" ;; esac
done
pids=$(ps -axo pid=,ppid=,uid= | awk -v roots="$roots" -v me="$me" '
  BEGIN { n = split(roots, r, " "); for (i = 1; i <= n; i++) want[r[i]] = 1 }
  { pid[NR] = $1; par[NR] = $2; uid[NR] = $3 }
  END { do { c = 0; for (i = 1; i <= NR; i++) if (!(pid[i] in want) && (par[i] in want) && uid[i] == me) { want[pid[i]] = 1; c = 1 } } while (c)
        for (k in want) print k }')
total=0; changed=0; unchanged=0; failed=0
for p in $pids; do
  [ "$(ps -o uid= -p "$p" 2>/dev/null | tr -d ' ')" = "$me" ] || continue
  total=$((total + 1))
  cur=$(ps -o ni= -p "$p" 2>/dev/null | tr -d ' ')
  ok=1
  if [ "$cur" = "$want" ]; then :; else renice -n "$want" -p "$p" >/dev/null 2>&1 || ok=0; fi
  if [ "$os" = macos ]; then
    if [ "$level" = background ]; then taskpolicy -b -p "$p" >/dev/null 2>&1 || ok=0; else taskpolicy -B -p "$p" >/dev/null 2>&1 || :; fi
  elif command -v ionice >/dev/null 2>&1; then
    if [ "$level" = normal ]; then ionice -c2 -n4 -p "$p" >/dev/null 2>&1 || ok=0; else ionice -c3 -p "$p" >/dev/null 2>&1 || ok=0; fi
  fi
  if [ "$ok" = 0 ]; then
    kill -0 "$p" 2>/dev/null || { total=$((total - 1)); continue; }
    failed=$((failed + 1))
  elif [ "$cur" = "$want" ]; then unchanged=$((unchanged + 1))
  else changed=$((changed + 1)); fi
done
[ "$failed" -gt 0 ] && echo "@@error renice to nice $want was refused for $failed process(es) (raising the priority needs a privilege the build user lacks)"
echo "@@result total=$total changed=$changed unchanged=$unchanged failed=$failed"
'''

WINDOWS_SNIPPET = r'''
$ErrorActionPreference = 'SilentlyContinue'
$class = '@CLASS@'
$dir = Join-Path $env:TEMP 'ocw-tasks'
$roots = @(Get-ChildItem -LiteralPath $dir -Filter '*.json' | ForEach-Object { $q = ($_.BaseName -split '-')[0]; if ($q -match '^\d+$') { [int]$q } } | Where-Object { Get-Process -Id $_ })
$all = @{}
foreach ($r in $roots) { $all[$r] = $true }
try {
  $parents = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId
  do { $c = $false; foreach ($p in $parents) { if (-not $all.ContainsKey([int]$p.ProcessId) -and $all.ContainsKey([int]$p.ParentProcessId)) { $all[[int]$p.ProcessId] = $true; $c = $true } } } while ($c)
} catch { }
$total = 0; $changed = 0; $unchanged = 0; $failed = 0
foreach ($id in $all.Keys) {
  $pr = Get-Process -Id $id
  if (-not $pr) { continue }
  $total++
  if ("$($pr.PriorityClass)" -eq $class) { $unchanged++; continue }
  try { $pr.PriorityClass = $class; $changed++ } catch { $failed++ }
}
if ($failed -gt 0) { '@@error the priority class was refused for ' + $failed + ' process(es)' }
'@@result total=' + $total + ' changed=' + $changed + ' unchanged=' + $unchanged + ' failed=' + $failed
'''

WINDOWS_CLASS = {"normal": "Normal", "low": "BelowNormal", "background": "Idle"}


def snippet(os_name: str, level: str, nice) -> str:
    """The script that applies `level` (and `nice`) to the running jobs."""
    if level not in LEVELS:
        raise ValueError("priority must be normal, low or background")
    if str(os_name).lower() == "windows":
        return WINDOWS_SNIPPET.replace("@CLASS@", WINDOWS_CLASS[level])
    plat = "macos" if str(os_name).lower() == "macos" else "linux"
    return (POSIX_SNIPPET.replace("@OS@", plat).replace("@LEVEL@", level)
            .replace("@NICE@", str(nice_for(level, nice))).replace("@TASKS@", TASKS_SH))


def parse_output(out: str) -> dict:
    """{total, changed, unchanged, failed, errors} from a snippet's output;
    total None when it printed no result."""
    res = {"total": None, "changed": 0, "unchanged": 0, "failed": 0, "errors": []}
    for line in (out or "").replace("\r", "").splitlines():
        line = line.strip()
        m = _RESULT.match(line)
        if m:
            res.update(total=int(m.group(1)), changed=int(m.group(2)), unchanged=int(m.group(3)),
                       failed=int(m.group(4)))
        elif line.startswith("@@error "):
            res["errors"].append(line[8:200])
    return res


def summary(r: dict) -> str:
    """One sentence for the card and the event log."""
    if r.get("error"):
        return "could not apply to the running jobs: %s" % r["error"]
    if not r.get("total"):
        return "no running jobs of ours there – new jobs get it"
    t = "%d process%s of the running jobs: %d changed, %d already so" % (
        r["total"], "" if r["total"] == 1 else "es", r["changed"], r["unchanged"])
    if r["failed"]:
        t += ", %d refused (a lower nice value needs a privilege the build user lacks; new jobs get it anyway)" % r["failed"]
    return t


def apply_to_running(m, level: str, nice, ssh) -> dict:
    """Applies the priority to the running jobs of Machine m through
    ssh(m, script, timeout) (dashboard.run_ssh); never raises: a failure is
    in `error`."""
    out = {"machine": m.name, "level": level, "nice": nice_for(level, nice), "total": None, "changed": 0,
           "unchanged": 0, "failed": 0, "errors": [], "error": ""}
    try:
        text = ssh(m, snippet(m.os, level, nice), 40)
    except (RuntimeError, ValueError, OSError) as e:
        out["error"] = str(e)[:200]
        out["summary"] = summary(out)
        return out
    out.update(parse_output(text))
    if out["total"] is None:
        out["error"] = "the machine gave no result"
        out["total"] = 0
    out["summary"] = summary(out)
    return out
