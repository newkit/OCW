# Build server dashboard

A small web page that shows how busy the build machines from
`config/machines.toml` are and which build/test tasks run or wait on them.
Python 3 standard library only (3.8+), no installs.

```bash
python3 tools/build-dashboard/dashboard.py                    # http://<this machine>:8765/
python3 tools/build-dashboard/dashboard.py --host 127.0.0.1   # local only
python3 tools/build-dashboard/dashboard.py --port 9000
python3 tools/build-dashboard/dashboard.py --once             # print once as text (e.g. over SSH)
python3 tools/build-dashboard/dashboard.py --once --json      # the same as JSON
python3 tools/build-dashboard/dashboard.py --janitor dry-run  # log what the janitor would delete, delete nothing
python3 tools/build-dashboard/dashboard.py --janitor-plan     # dry run on every machine now, then exit (make janitor-plan)
python3 tools/build-dashboard/dashboard.py --no-coordinator   # without the coordinator card and the Claude tasks
python3 tools/build-dashboard/coordinator.py                  # one sample of this machine as JSON
scripts/agent-slots.sh                                        # agent limit, running agents, free slots (exit 0 / 3)
curl -s localhost:8765/api/status                             # JSON for scripts
python3 -m unittest discover tools/build-dashboard            # tests (no network)
```

In a git worktree it reads the main checkout's `config/` (like
`scripts/remote.sh`); `--config DIR` overrides.

## Versions

The dashboard has its own version, `VERSION` in `dashboard.py` (also
`dashboard.py --version`, the page's header with the checkout's commit, and
`dashboard` in `/api/status`). **Every change of the dashboard – server, page
or systemd unit – bumps it and adds a line here** (minor for features, patch
for fixes; a test checks that the newest line here matches `VERSION`). An
open page reloads itself when the server runs another version (after a pull
and a restart); while something is typed it shows a banner instead.

When a change touches `ocw-build-dashboard.service`, the running unit changes
only after `make dashboard-install` (it copies the unit, reloads systemd and
restarts); every other change needs only a restart (the page's *Restart*
button, or `systemctl --user restart ocw-build-dashboard.service`).

| Version | Date | Change | Unit changed |
|---|---|---|---|
| 1.35.2 | 2027-01-01 | **Keep each answer with its question** (spec 11.2). Questions within a phase show their own sections. Lint reports duplicate IDs. The dashboard hides answers for an ambiguous ID and rejects replies to ambiguous or already decided questions. | no |
| 1.35.1 | 2026-12-30 | **Workflow reviewers keep separate rows and agent slots** (spec 11.2.1). The eight characters in the diary can be the same for every reviewer in a workflow. The dashboard uses the numbered reviewer name so that one report finishes only that review. | no |
| 1.35.0 | 2026-12-28 | **The jobs of a second build account on a machine are seen and counted** (spec 11.2 *Two build accounts on one machine*): the task files of every account are read (`/tmp/ocw-tasks` and `/tmp/ocw-tasks-UID`), by the janitor and `remote-gc.sh` too; jobs and branches of the other account carry "(second account)"; a merge slot held by a run without a task file is busy. The unit is unchanged. |
| 1.34.1 | 2026-12-27 | *GitHub CI*: a run whose jobs never got a runner at GitHub is amber ("no runner") without an alert, not red; green with a pass of `scripts/ci-mac-local.sh` on our own Mac, red with a failure there | no |
| 1.34.0 | 2026-12-26 | **The build log's `servers.jsonl` is small: 11 MB a day instead of 1.1 GB** (*The build log's status lines* below): a line holds the fields its readers use and what changed since the line before; the first line of a day and of a start is whole. Nothing is lost: `server_log.py cat FILE` prints every line with its whole status, old logs too. `server_log.py shrink FILE…` says how much smaller old files would get; it replaces them only with `--replace`. The unit is unchanged. |
| 1.33.0 | 2026-12-25 | **GitHub's CI result of main is on the dashboard** (spec 11.2 *GitHub's CI is watched*): the *GitHub CI* panel, fed by `scripts/ci-status.sh` every 15 minutes (longer waits while GitHub cannot be asked): per workflow passed / failed, failing since when, the failing job with its first error line and a link to the run; a red alert while one fails, an amber one without an answer for 3 hours; one line in the day's `incidents.jsonl` (`github-ci-failed` / `github-ci-passed`) per change; `github_ci` in `/api/status`. The unit is unchanged. |
| 1.32.0 | 2026-12-24 | **A job that waits for memory says so, and a machine whose memory is taken up shows it** (spec 11.2 *Memory guard*): `hold` `memory` with the reason (`why`) in the queue; `memory_notes` on a Linux machine's card when a `/tmp` in memory holds more than 5 GB or less than 10 % of the swap is free (sizes only, never file names); `tmp_used` and `mem_pressure` in `/api/status`, which `scripts/pick-machine.sh` uses to leave out a machine short of memory. The unit is unchanged. |
| 1.31.0 | 2026-12-24 | **Jobs and agents show the Claude model they run with** (spec 11.2.1): a small label ("Opus 5.6") on every agent of the Claude tasks and on every running or waiting job of an agent's checkout or of the main checkout; `model` / `model_id` in `/api/status`, the model in `--once`; nothing where it is not known. The unit is unchanged. |
| 1.30.0 | 2026-12-23 | **Work landed on `realism` counts as finished in the cleanup, and a fast-filling disk gets its emergency pass sooner** (spec 11.2 *Disk – one rule set*): a branch contained in `main` or `realism` on origin (`OCW_GC_INTEGRATION_BRANCHES`) is merged, the reason names the branch, the integration branches are never finished and a branch without commits of its own stays protected; above 90 % the janitor's next pass of a machine comes after 10 minutes instead of an hour when the last pass saw 90 % or less or freed something. The unit is unchanged. |
| 1.29.0 | 2026-12-22 | **The janitor also clears the `target/` of loose checkouts** (spec 11.2 *Disk – one rule set*): folders `remote.sh` made next to the main checkout under another name (`swipe-before-HEAD`, `main-tree-HEAD`), which no inventory listed (54 GB on leela, 140 GB on marge). Proof is the folder's `.ocw-sync/` and no `.git`; only the `target/` goes, after 24 h idle (`OCW_GC_LOOSE_IDLE_H`; 1 h on a full disk), never while a task or a process uses it, checked twice on the machine. `remote-gc.sh --selftest` shows the rule on a scratch folder | no |
| 1.28.2 | 2026-12-22 | **The size cap covers `<repo>-HEAD` and works on Windows** (spec 11.2 *Warm checkouts stay small*): a `target/` above `OCW_GC_WARM_MAX_GB` (80 GB) in the release / deploy checkout goes once it was idle for `OCW_GC_TARGET_IDLE_H`; the Windows deletion script no longer refuses the `target/` of the fixed checkouts (Win11Builder's disk ran full with 168 GB in `OCW-HEAD/target`) | no |
| 1.28.1 | 2026-12-21 | **The merge queue notes each landed merge for the Windows catch-up**: the batch called `windows-catchup.sh add` with its tip, the spec-only landing commit, which `add` skipped as "changes no Rust code" (and the exit code was dropped), so `pending.txt` stayed empty; now every landed branch's merge commit is noted and a failing `add` is an event `catchup-failed` (`scripts/merge_queue.py`). | no |
| 1.28.0 | 2026-12-19 | **Build times card** (spec 11.2 *Every run records its profile*): `/api/status` carries `build_times` (`build_times.py`, from `scripts/build_trends.py`: the median wall time per kind of run and machine over the last 7 days against the 7 before, the crates and tests that grew most, the slowest ones; read every 15 min from `runs.jsonl` and the merge-check records) and the page a *Build times* card; the text output has a section. | no |
| 1.27.0 | 2026-12-20 | **The dashboard runs the merge queue** (decided 2026-12-20; spec 11.2 *Batched merges*): `merge_queue_runner.py` looks every 30 s at the queue (`scripts/merge-queue.sh`, files in the main checkout's `test-output/merge-queue/`) and the machines and starts `scripts/merge_queue.py run-batch` (as its own systemd user scope, so a dashboard restart does not stop it) when a branch waits, no batch runs, no batch error in the last 30 min and the merge lane's slot (`merge_check.merge_lane()`: marge, or leela while marge is out) is free; a batch takes at most 6 branches. `/api/status` carries `merge_queue` (entries in order, the batch, held batches that need a bisection, recent landings and rejections with their logs, the runner's last decision); the page has a *Merge queue* panel, `--once` a text section. `--merge-queue on\|dry-run\|off` (default from `OCW_MERGE_QUEUE`, the kill switch; `--once` never starts a batch) | no |
| 1.26.0 | 2026-12-20 | **Jobs are shown by what they are** (asked 2026-12-20): `remote.sh` writes an optional `label` into the task marker (`OCW_REMOTE_LABEL`), the job's description is the label (the command stays in the tooltip); set by `merge_check.py` ("merge check BRANCH: tests-a + tests-b", the waiting marker, nightly), `two-pass-build.sh`, `windows-catchup.sh`; without a label the description skips the boilerplate (sweep stamp, `ocw_rc=0;`), reads `cargo nextest run`, `step.sh CONF STAGE` and `@@step PART/NAME` markers; `/api/status` tasks and queued runs carry `label` | no |
| 1.25.0 | 2026-12-19 | **Finished checkouts lose their `target/` after 1 hour** (user 2026-12-19; leela's 1 TB disk filled twice in a day): the never-touch window of a checkout is now `OCW_GC_TARGET_IDLE_H` (default 1 h; replaces `OCW_GC_RECENT_H`, still read as a fallback; was 24 h); the pressure pass starts above 90 % (was 85 %) with the same 1 h minimum (was 24 h), clears the least recently used idle agent, merge and other checkouts' `target/` first (oldest by whole hours, the largest first among equal age) until the estimate is below 85 %; `/api/status` janitor carries `target_idle_h` and `levels.lru_stop`; main, HEAD, warm checkouts, busy checkouts and open branches' rules unchanged | no |
| 1.24.0 | 2026-12-18 | **Merge slot shown per machine**: `/api/status` carries `queue.merge_slot` (`{busy, branch, since, elapsed, waiting: [{branch, since, elapsed}]}`, waiting merge checks in queue order); the machine card has a *Merge slot* line: `free`, or `busy – BRANCH (running N min) · M waiting` with the waiting branches listed | no |
| 1.23.0 | 2026-12-18 | **Cleanup on merge removes the whole checkout** (spec 11.2 *A merged branch's checkout is removed whole*): `remote-gc.sh --branch BRANCH` (dry run unless `GC=1`) first copies the branch checkout's `test-output/` to the main checkout's `test-output/` (`collect-test-output.sh`, then the art collector), then deletes the whole `<repo>-<branch>` / `<repo>-merge-<branch>` directory on every reachable machine (new op kind `branchco`; never main, HEAD, the warm checkouts, a busy checkout or one synced within `OCW_GC_BRANCH_RECENT_H`, 1 h); `data/` goes with it only under 1 GB, a bigger one stays and is listed; a failed copy keeps the checkout; deletions and copies are in `janitor.jsonl` | no |
| 1.22.0 | 2026-12-18 | **Size cap for the warm checkouts** (spec 11.2 *Warm checkouts stay small*): the cleanup rules clear the `target/` of `<repo>-merge`, `<repo>-nightly` and `<repo>-trace` when it is above `OCW_GC_WARM_MAX_GB` (default 80 GB) and no task uses it (listed with its reason; the checkout itself stays; `remote-gc.sh` shows it in its dry run) | no |
| 1.21.0 | 2026-12-18 | **Checks panel** (`checks.py`, spec 11.2 *Only what changed*, stage 2): the merge check's full runs from the main checkout's `test-output/checks/` – the last nightly full run without skipping (`nightly/latest.json`: time, commit, pass / fail, failed parts, machines; stale after 36 h), the last traced weekly run (`trace/latest.json`: pass / fail / incomplete, the unknown reads per crate and the ready-to-paste `[inputs]` entry; stale after 9 days) and the **skip-bug alarm** (`skip-bugs.jsonl`: a unit that failed with the fingerprint of a recorded pass; the panel is red while one of the last 7 days is there); `checks` in `/api/status`, the text output, `python3 checks.py [REPO] [--json]`; read every 5 minutes. Cleanup rules: `<repo>-nightly` and `<repo>-trace`, the warm checkouts of those runs, are never cleaned (class `warm`, like `<repo>-merge`) | no |
| 1.20.0 | 2026-12-17 | **The janitor clears old scratch folders from the build machines' RAM-backed /tmp** (spec 11.2): `tmp.*` folders of `mktemp -d` holding only app scratch (`config`, `data`, `worlds`, `cache`, `home`, `runtime`, …), `appimage_extracted_*` and `ocw-lean-site-*`, ours, older than 12 h (`OCW_GC_TMP_HOURS`) and open by no process, on Linux and the Mac; a tmpfs `/tmp` above 50 % used (`tmp_pct` in the machine status) starts a pass at once; kind `scratch` in `janitor.jsonl`, listed by `remote-gc.sh` | no |
| 1.19.1 | 2026-12-17 | **Stale slot holders:** a build slot whose lock is held by a process that is no `remote.sh` job (a daemon a job started, e.g. `adb … fork-server`, that inherited the lock fd) shows as "stale holder: <program>" on the machine card; `remote.sh` no longer lets jobs inherit the lock (spec 11.2 build slots) | no |
| 1.19.0 | 2026-12-15 | **Merge checks in the queue** (spec 11.2 *Faster merges*): task markers carry the run class (`kind`: merge, long, normal) and `hold` (a long job waiting until the machine's merge check is over); the machine card names a running merge check next to the build slots (`queue.merge`, outside the numbered slots: on Linux it holds the merge slot), task rows say "merge check" / "long", queued rows "merge check" or "waits for the merge check". Cleanup rules: `<repo>-merge`, the warm merge checkout every merge reuses, is never cleaned (class `warm`; also refused by the machine-side snippets and by `remote-gc.sh --branch merge`). (Numbered after the build-priority change, 1.18.0; may be renumbered at merge.) | no |
| 1.18.0 | 2026-12-15 | **Build priority is set on the machine cards** (user, 2026-12-15): a level (normal / low / background / default) and an optional nice value 0-19 per machine, stored as `priority` / `nice` in `config/build-machines.toml` like the slots (`POST /api/machines` `priority`, `nice`; CLI `build_machines.py set M --priority … --nice …`); precedence `OCW_REMOTE_PRIORITY` per call > the dashboard > `machines.toml` > the OS default, the card shows the effective value and where it comes from, `remote.sh MACHINE priority` prints the same; **Apply to running jobs** (checkbox with the change, and an Apply now button; `apply_running` in the POST): `priority_apply.py` re-prioritises only the processes `remote.sh run` started – the task files PIDs and their descendants, owned by the build user – with renice + ionice (Linux), renice + `taskpolicy -b` / `-B` (macOS), the priority class (Windows); raising a priority back that the build user may not do is counted as refused and shown, new jobs get it anyway; every apply is an event (`kind: priority-apply`) in `machines.jsonl`; tests `test_priority.py`; `--build-machines FILE` and `--token-file FILE` (and `OCW_BUILD_MACHINES` for remote.sh) let a scratch instance use its own settings and token | no |
| 1.17.1 | 2026-12-13 | **Cleanup on a full disk:** a `target/` whose rename to `target.ocw-gc.PID` fails (no space left) is deleted in place (`rm -rf`; Windows: the long-path delete) instead of ending as DELETE FAILED; **low-disk mode** (`OCW_GC_LOW_FREE_GB`, default 15 GB): with less free space on the checkouts' disk the janitor and `remote-gc.sh` also delete the `target/` of merged (or gone) agent, merge and other branches synced within 24 h, oldest first, until the space is back; open branches, main, HEAD and busy checkouts stay (`cleanup_rules.apply_low_disk`) | no |
| 1.17.0 | 2026-12-10 | **Memory early warning on the coordinator card** (deb ran out of memory 2026-12-10 00:25): used memory (total - MemAvailable) at 85 % or more in 2 samples in a row raises a `warn` alert, 95 % a `bad` one, cleared below 80 % (`MemWatch`, one event per crossing, also logged to the journal); the alert and the card name the 3 biggest systemd units by RSS (`top_cgroups`, from /proc/PID/{stat,cgroup}, no command lines); `memwatch` in `/api/status` coordinator. The dashboard has no push channel, so the banner and card are the notification | no |
| 1.16.1 | 2026-12-08 | **Questions under the right heading:** `spec_questions.py` skips fenced code blocks, so a `# comment` line in a code block (11.7's `skip_version`) is no longer read as a heading and its section's questions and answers are listed under 11.7 again | no |
| 1.16.0 | 2026-12-06 | **Other trees in the cleanup** (spec 10 *The hosting is private*): `scripts/remote.sh` also builds the private hosting repository (`OCW_REMOTE_TREE`, `~/src/ocw-server` and `ocw-server-<branch>` on the machines); the janitor and `remote-gc.sh` clean those checkouts by the same rules with that repository's branches (`cleanup_rules.other_trees`, `tree_machine`) – only when its checkout is next to this one on deb, never its main checkout; without it nothing of it is touched. The deploy-server panel needs nothing of the private kit (its own health snippet). | no |
| 1.15.0 | 2026-12-05 | **World quality panel** (spec 4.8.10 W1, Q4 (a)): the worlds measured by `world-builder quality` (their `quality.json` and `findings.jsonl` in the main checkout's `test-output/world-quality/<world>/`, `world_quality.py`) – per world the quality level (share of the road length free of quality findings) against its `quality_min`, accepted or not, the safety findings (failing / pending until their milestone), the level per class, a per-tile map of the findings and the findings list (`world_quality` in `/api/status`, `/api/world-quality?world=NAME[&class=C][&limit=N]`) | no |
| 1.14.0 | 2026-12-05 | **Smoothness card** (`smoothness.py`, spec 11.4.2 S10): the frame-rate results of `make test-perf`, `test-web-perf` and `test-soak` in the main checkout's `test-output/perf/` – per machine × app × scene the last result (PASS / FAIL / REGRESSION / NOT MEASURED, against a baseline or not), p50 / p99 frame time, 1 % low, hitches a minute, a p50 trend of the last 8 results and the hitch causes of the worst run; the gate of 11.4.2 Q3 (b): the ride tests block (`cargo test`), the frame-rate tests warn here and in the text output, and a scene bad in its last two results is a task (`smoothness` in `/api/status`; `python3 smoothness.py [REPO] [--json]` for a merge report); read every 10 minutes | no |
| 1.13.0 | 2026-12-02 | **Build priority on the machine cards** (spec 11.2 *Build priority*): each build machine's card shows the priority `remote.sh run` gives its builds – `priority` in machines.toml, default low on macOS (QoS utility, I/O throttled, nice 15), normal elsewhere; a value remote.sh would refuse shows as invalid (`priority` in each machine of `/api/status`) | no |
| 1.12.0 | 2026-11-30 | **Fix commits without a test where the rider saw the bug** (`fix_tests.py`, spec 11.4.3 T4): the fix commits of the last 14 days that changed Rust code (subject says fix / regression / bug; no merges), read from the main checkout every 10 minutes, sorted by the tests they added – none, only in the pure crates (L1: `ocw-sim`, `ocw-world`, `ocw-protocol`, …), or at a layer the rider reaches (`ocw-client`, `ocw-ui`, `ocw-render`, the apps, the server, `scripts/test-*`); the first two kinds listed in the *Fix commits* panel (`fix_tests` in `/api/status`, the text output); `python3 fix_tests.py [REPO] [--days N] [--json]` | no |
| 1.11.0 | 2026-11-29 | **Deploy servers** (`deploy_servers.py`, spec 11.6): a machine with the role `deploy` is never a build machine – no slots, queue, janitor pass, `remote-gc.sh` cleanup (naming one is refused), battery probe or cutover check, `build_machines.py` cannot enable it; the dashboard polls it with its own read-only snippet (load, memory, disks, the kit's services, the server's `state/health.json`: certificates by role, join endpoint, last syncs) over its own SSH port and shows it in a *Deploy servers* panel (`deploy_servers` in `/api/status`), with amber alerts for a failed service, a disk above 85 %, a certificate ending within 14 days or a stale report; an entry not set up yet (`enabled = false` in machines.toml, or a placeholder host / user / key) is never reached; its domains are masked like hosts | no |
| 1.10.0 | 2026-11-28 | **Routine cleanup**: the janitor applies the cleanup rules shared with `scripts/remote-gc.sh` (`cleanup_rules.py`: every checkout class – agent, merge, release, other –, whole checkouts idle for 30 days, leftovers of failed deletions, the web tests' browser profiles, old release output) once a day on every enabled, reachable machine and at once above 75 % or below 40 GB free; the last pass per machine (when, why, freed) on the cards and in the Janitor panel, kept across restarts (`build-log/janitor-state.json`); kill switch `OCW_JANITOR=off\|dry-run`; long-path safe deletion on Windows; `remote_gc.py` is `remote-gc.sh`'s program | no |
| 1.9.2 | 2026-11-19 | Appendix C lists each open question with its full text (what it is about, the options, the proposal), not just its title | no |
| 1.9.1 | 2026-11-19 | Question ids without the paragraph sign ("2.8.1 Q6"), as the spec no longer uses it | no |
| 1.9.0 | 2026-11-19 | **Open questions overview**: `spec_questions.py overview SPEC [--write]` prints or writes Appendix C of the spec (all open questions grouped by phase / section, with their proposals, between generated markers); "superseded" counts as closed like decided / postponed | no |
| 1.8.0 | 2026-11-18 | **Battery guard** (`battery_guard.py`): per machine a stop and a start threshold (`battery_stop` / `battery_start` in `config/build-machines.toml`, `build_machines.py set NAME --battery-guard 20:80\|off`, *Battery guard…* on the card, `battery_guard` in `POST /api/machines`); below the stop value (two readings in a row) the machine is disabled with "battery guard: N % (below S %) – building again above R %" and `disabled_by = "battery-guard"`, above the start value it is enabled again – only when the guard disabled it; unreachable or missing readings change nothing; "battery guard 20 % / 80 %" and its last action on the card; actions in `machines.jsonl` (`kind` `battery-guard`) and the dashboard's log. leela: 20 % / 80 % | no |
| 1.7.0 | 2026-11-17 | **Battery on the machine cards** (`battery.py`): laptops (Windows `GetSystemPowerStatus` + `CallNtPowerInformation`, Linux `/sys/class/power_supply`, macOS `pmset -g batt`) with percent, charging / on mains but discharging / on battery, rate and time left, red below 20 %, amber below 40 % or when draining on mains (with a warning), a 4 h sparkline; the **Meta Quest** on a Windows machine with the Meta runtime (level, charging / discharging, USB / Link, Touch controllers from the runtime's `DeviceCache.json` and service log); every 2 min per machine with a 25 s timeout, unreachable machines keep the last value with its age; `--no-battery` | no |
| 1.6.0 | 2026-11-17 | **Open questions kept current**: "Q30 (open) – …" bullets are read (a status in brackets before the dash), `spec_questions.py refresh` fast-forwards the main checkout (only on `main` without tracked changes) and lints the questions (bullets the dashboard cannot read, answers written outside the bold label), every 15 minutes by the new `ocw-spec-questions.timer` (report `test-output/answers/questions-refresh.json`); `spec_questions.py lint SPEC` | yes (new timer; `make dashboard-install`) |
| 1.5.0 | 2026-11-16 | **Agents on the coordinator selectable**: `[coordinator] max_agents` in `config/build-machines.toml` (default 5, 1–16; − N + on the Coordinator card with the token, `POST /api/coordinator`, `build_machines.py agents N`), `agents` in `/api/status`, "agents N of M" on the card and in the Claude tasks header (amber at the limit, red above it) with deb's available memory, `scripts/agent-slots.sh` for the sessions | no |
| 1.4.1 | 2026-11-16 | The cutover line is gone from the Claude tasks card; the worktree list stays open (kept in the browser across refreshes and updates) | no |
| 1.4.0 | 2026-11-16 | Versioning: `VERSION`, `--version`, version and commit in the header and `/api/status`, the page reloads itself on a new version | no |
| 1.3.0 | 2026-11-16 | Temp files on disk (`TMPDIR=%h/tmp` in the unit; deb's `/tmp` is a tmpfs); the Claude tasks section also reads `~/tmp/claude-*` | **yes** – `make dashboard-install` |
| 1.2.0 | 2026-11-16 | *Restart* button (`POST /api/restart`, token), and a changed `config/machines.toml` restarts it with the new machines | no |
| 1.1.0 | 2026-11-16 | Favicon: a bicycle wheel with a live status dot | no |
| 1.0.0 | 2026-11-15 | Everything before versioning: machines, tasks and queue, open questions and answers, enable/disable and slots, janitor, art status, coordinator (deb) card, Claude tasks | – |

## What it shows

Every machine is polled every 5 s in its own thread, with one SSH call that
runs a read-only snippet (same SSH options as `scripts/remote.sh`; connections
are reused through an SSH control socket in `$XDG_RUNTIME_DIR` or the temp
directory, never in the repository).

- **Overview:** machines online, running tasks, runs waiting for a build slot,
  build slots used of the total (the sum of all machines' slots: 2 + 2 + 1 + 1
  = 6 with the default counts).
- **Per machine:** online/unreachable (with the error type: timeout,
  connection refused, no route to host, host key mismatch, …), CPU busy %,
  load per core (Windows: threads running or ready to run per core, plus the
  processor queue length when counters are allowed), memory and swap, free
  disk space, uptime.
- **Running tasks:** one row per running `remote.sh run` from its task marker
  (below): checkout – `main` (`~/src/OCW`), `agent <id>`
  (`~/src/OCW-worktree-agent-<id>`), a branch name (`~/src/OCW-<branch>`) –,
  the command, running time (since it got its slot), its slot, and the CPU
  (100 % = one core) and memory of the checkout's processes, per process kind (cargo, build script, rustc, link, test binary,
  ocw-desktop/ocw-server, ffmpeg, weston, Xvfb). Processes of a checkout
  without a marker (older remote.sh, manual runs) are listed as "no marker".
  The checkout of a process comes from its working directory, its arguments
  or its parent.
- **What each job is for:** above its command, every running and queued
  job gets one sentence on what the build is trying to achieve (below).
- **Build slots:** used of total and which checkout holds each one (markers;
  for runs without one, Linux: the `/tmp/ocw-build-slot-N.lock` flocks,
  macOS: the `/tmp/ocw-build-slot-N.d` lock directories).
- **Queue:** the runs waiting for a build slot, oldest first: checkout,
  command, how long and since when they wait. Waiters of an older remote.sh
  (blocked in `flock 9`, no marker) are listed with "(no marker)".
- **Kiosk** (machines with `/var/tmp/ocw`): whether the kiosk app runs and
  since when, the deployed build (`VERSION`), connected Bluetooth devices
  (names only).
- **Disks:** the home volume and, if it is another file system, the one
  holding the checkouts (`repo_path`'s directory); Windows: the checkouts'
  drive and C:. Use is df's (used / (used + free)); the bars turn amber
  above 75 % and red above 85 %, and a red banner over the page names every
  disk above 92 %.
- **Janitor:** its mode and schedule, the last pass per machine (when,
  routine or full disk, what it deleted or, in dry-run mode, would delete,
  how much it freed, and why) and the recent log entries; the size of
  `test-output/` on this machine (never deleted).
- **Art project:** the last run of the hourly art collector
  (`collect.sh` of the art project's own repository
  [OCW-ART](https://github.com/newkit/OCW-ART), its `ART-PROJECT.md` §5.1;
  installed there with `make install-timer`), from the newest
  `test-output/build-log/DAY/art.json` of the main checkout, where the
  collector still writes its status: time, status
  (ok / failed / locked), new files, media of today, the mask check and
  any errors; "late" when no run ended for 2.5 h (or a run never ended).
  Also in `--once` and `/api/status` (`art`).
- **GitHub CI:** the latest finished run of main per workflow, from
  `test-output/ci-status/` of the main checkout, written by
  `scripts/ci-status.sh` (run by the dashboard every 15 minutes and by the
  coordinator after a landing; needs `gh` signed in for the dashboard's
  user). `--once` only shows the last answer.
  A run whose jobs GitHub never found a machine for is amber ("no runner"),
  green or red with the result of `scripts/ci-mac-local.sh` (our own Mac).
- **Coordinator (deb)** and **Claude tasks:** the machine the dashboard
  runs on and the agents working there, at the top of the page (below).
- **Open questions:** every question for the user in `SPECIFICATION.md`
  (below), grouped by phase, with its id, title, text and proposal; the
  count is in the overview. Decided ones are hidden behind "show decided".
  Milestones that name an open question are listed as blocked work.

## Battery (laptops, Meta Quest)

`battery.py`: a card shows a **Battery** line when the machine has a system
battery (a laptop build machine; desktops, a mouse's battery and a Mac mini
show nothing), and a **Quest** line when a Windows machine has the Meta
Quest runtime (`%LOCALAPPDATA%\Oculus`, e.g. Weela with the Quest on Link).
Each machine is probed in its own thread every **2 min** (machines without
a battery every 10 min) over the same SSH control socket, with a **25 s**
timeout, so a slow or unreachable machine never holds up the page. Also in
`/api/status` (`battery` of a machine), `--once` and the build log
(`servers.jsonl`, without the sparkline). `--no-battery` turns it off.

| Platform | Source (read-only, no admin rights) |
|---|---|
| Windows | kernel32 `GetSystemPowerStatus` (percent, mains, charging) and powrprof `CallNtPowerInformation(SystemBatteryState)` (capacity, rate in mW, Windows' estimate), bound in memory like the main poll's Win32 calls; CIM (`Win32_Battery`) is denied over SSH, `powercfg` and Windows Forms are not needed |
| Linux | `/sys/class/power_supply/*`: the first `type=Battery` without `scope=Device` (mice and keyboards report `Device`); `Mains`/`USB` `online` for the mains |
| macOS | `pmset -g batt` |

- **Shown:** battery icon, percent, state (charging, on mains but
  discharging, on battery, full, on mains not charging), the rate in W
  (+ charging, − discharging) and the time left or until full when the
  system gives it; a sparkline of the last 4 h (5-min buckets, the lowest
  value of each; kept in memory for 6 h, empty after a restart).
- **Colours** (`battery.level`): red below 20 %, amber below 40 % **or
  when the battery drains on mains** ("On mains but discharging (−12 W): the
  power supply is too weak for the load" – Weela's power supply cannot carry
  a full build plus VR); green otherwise. The same thresholds for the Quest.
- **Unreachable / stale:** a failed probe shows "unreachable – last value
  N min ago" (and the reason) with the last known values; no successful
  probe for 7 min shows "no fresh value". A machine that never showed a
  battery shows nothing.
- **Meta Quest** (read-only; nothing is started on the machine – no
  OculusDebugTool, no adb, no OpenXR session, which another app may hold –
  so a running VR app or the kiosk is never disturbed): the headset entry of
  the runtime's `DeviceCache.json` (its last battery level, `connectionState`,
  `isUsingAirLink`, `lastSeenAt`) and the last 1 MB of the newest
  `Service_*.txt` log (opened shared; the runtime keeps writing it). Its
  `[RemoteHeadset] HMD battery level update: from A to B` lines give the
  level while the headset is on Link and, from A → B, whether it is charging
  or discharging; `[winusb detector] … added/removed`, `Connected participant
  on transport winusb`, `Streaming session got invited` / `HMD Startup time
  first displayed frame` and `Received request to stop Link` /
  `didDisconnect` give USB and Link ("Link streaming (USB)", "on USB, Link
  not running", "not connected"); `Battery level for ovrControllerType_…`
  the Touch controllers. The newer of log and cache wins; when the headset
  is not on Link the level is shown with its age ("last report 20 min
  ago"). Whether the headset is **on the face is not available**: neither
  file has a proximity state, and reading it would need the headset (adb in
  developer mode) or an OpenXR session. Only derived values leave the
  parser, never raw log lines (they can hold device serials).

### Battery guard

`battery_guard.py` (1.8.0; user, 2026-11-18: "stop building on leela when
battery <20% and only start when >80%"): a laptop build machine stops taking
builds when its battery runs low and takes them again once it has
recharged. Per machine a **stop** and a **start** threshold (hysteresis):

- **Set:** `battery_stop` / `battery_start` in `config/build-machines.toml`;
  `python3 tools/build-dashboard/build_machines.py set leela
  --battery-guard 20:80` (`off` removes it); the card's *Battery guard…*
  button (with the token; `POST /api/machines {"machine", "battery_guard":
  "20:80" | "off"}`). 1 ≤ stop < start ≤ 99.
- **Below stop** in **two battery readings in a row** (about 4 min), and
  the machine is enabled: it is disabled for building with the reason
  "battery guard: 18 % (below 20 %) – building again above 80 %" and
  `disabled_by = "battery-guard"`. Running jobs finish (remote.sh refuses
  only new `run` / `sync`, as with any disable).
- **Above start** in two readings in a row: enabled again – **only when the
  guard disabled it**. Any other disable, or a new reason on a
  guard-disabled machine (the page, the CLI, the coordinator), sets
  `disabled_by` to who did it, and the guard never enables that machine;
  enabling by hand clears it. Between the thresholds nothing changes.
- **No flapping:** an unreachable probe or a reading without a percent
  changes nothing and breaks the streak; the same reading seen twice
  counts once; after an action the next one needs two fresh readings.
  The streaks live in memory (a restart starts them afresh); with
  `--no-battery` or `--no-machine-settings` the guard does nothing.
- **Shown:** "battery guard 20 % / 80 % · last: disabled building at
  18 %, 2026-11-18 21:04" on the card (amber edge while the guard holds the
  machine off, "1 of 2 readings below 20 %" while a streak runs), the
  thresholds in `--once` and `build_machines.py list`, `battery_guard` and
  `disabled_by` per machine in `/api/status`.
- **Logged:** each action is a line in `build-log/DAY/machines.jsonl`
  (`source` and `kind` `battery-guard`, `guard: {action, percent}`; the
  art project reads the build log) and in the dashboard's own log (stderr,
  the unit's journal).

## Coordinator (deb)

`coordinator.py`: a card for the machine the dashboard runs on (the
coordinator: Claude Code sessions and their agents, the art collector,
ffmpeg renders, git worktrees), added after deb ran out of memory on
2026-11-15 at 00:39. Read locally, without root and cheaply: `/proc` and
`/sys` every 10 s (one `/proc/PID/stat` read per process: name, parent and
RSS – never `cmdline` or `environ`, which can hold secrets and paths); the
few commands it starts are throttled and time-limited. Also in
`/api/status` (`coordinator`) and `--once`.

| Part | What | Source |
|---|---|---|
| Memory | total, available, used, swap; top 5 processes by RSS (name and RSS only); group sums: claude (also Claude Code's versioned binary, e.g. `2.1.325`), cargo/rustc, ffmpeg, python, qemu (VMs; `qemu-ga` is deb's own guest agent), browsers, other | `/proc/meminfo`, `/proc/PID/stat` |
| OOM kills | time and the killed unit or process, the count since boot | user journal (systemd's unit OOM message, `MESSAGE_ID=fe6faa94…`; every 5 min and at once when the counter grows), `/proc/vmstat` `oom_kill`; the kernel log (`journalctl -k`) and `dmesg` only when readable (group `adm` / `systemd-journal`, `kernel.dmesg_restrict=0`), else "not readable" |
| CPU | load against the cores; PSI some/full avg10/60/300 of cpu, memory, io | `/proc/loadavg`, `/proc/pressure/*` |
| Disks | `/`, `/home`, `/home/claude`, `/tmp`, each only when it is its own mount, deduplicated by device (tmpfs: "in RAM") | `/proc/mounts`, `statvfs` |
| Big directories | OCW's `target/`, `test-output/`, `.claude/worktrees/`; OCW-ART's `build-history/` and `.git` (with its Git LFS objects; next to the main checkout) | `nice ionice -c3 du -sx`, every 10 min, at most 60 s each, in its own thread |
| Activity | Claude Code sessions (claude processes without a claude parent) and their RSS, OCW's worktrees (`.git/worktrees/*/gitdir`, live and stale), ffmpeg, QEMU VMs, the art timer (state, next run), the dashboard's memory (its cgroup when it runs as the unit, else RSS) against `MemoryMax` | `/proc`, `systemctl --user show ocw-art-collect.timer` every 5 min, `/proc/self/cgroup`, the unit file |

**Alerts** (`coordinator.THRESHOLDS`, the one place for them; amber / red):

| Alert | Amber | Red |
|---|---|---|
| memory available | < 25 % or < 4 GiB | < 15 % or < 2 GiB |
| swap used | > 50 % | > 80 % |
| a disk (df's Use%) | > 85 % | > 90 % |
| OOM kill | in the last 7 days | in the last 24 h |
| memory pressure (some, avg60) | > 10 % | > 30 % |
| load per core (1 min) | > 1.5 | > 3 |
| the dashboard / its MemoryMax | > 75 % | > 90 % |
| cargo/rustc on the coordinator | any | – |

Red ones join the disks' red banner over the page, amber ones get an
amber banner; `--once` prints them as `ALERT` / `WARN` lines.

**History:** one sample a minute, as one JSON line in
`test-output/build-log/DAY/deb.jsonl` (the same build-log root as
`servers.jsonl`: `--record DIR`, none with `--no-record`; `servers.jsonl`
leaves the card out):

```json
{"time": "2026-11-15T14:35:00+01:00", "t": 1794749700.0,
 "memory": {"total": …, "available": …, "used": …, "free": …, "shmem": …, "swap_total": …, "swap_used": …,
            "available_pct": 82.3, "swap_pct": 95.1},
 "load": [0.5, 0.89, 0.75], "ncpu": 4, "psi": {"cpu": 0.4, "memory": 0.0, "io": 16.7},
 "disks": [{"mount": "/", "free": …, "pct": 94.0}, …],
 "groups": {"claude": …, "python": …}, "top": [["claude", 723456789], …],
 "claude_sessions": 1, "ffmpeg": 0, "qemu": 0, "oom_kill_since_boot": 2,
 "dashboard_rss": …, "alerts": ["bad swap", "bad disk", "bad oom"]}
```

Bytes everywhere; `psi` is "some" avg60 in %. The last 24 h are kept in
memory (read back from the day files on start, bad lines skipped); the
page draws sparklines of the last 6 h (memory available, 1-min load, root
disk free; inline SVG, the worst value of each bucket).

## The build log's status lines

`server_log.py`: the dashboard's masked status, once a minute, in
`test-output/build-log/DAY/servers.jsonl` for the art project. Written whole,
a line was about 800 KB (over 90 % of it the worlds' tiles, the same every
minute). Now:

| Key | Content |
|---|---|
| `time` | when the status was taken |
| `status` | on a **whole line** (the first of a day, the first after a start or a failed write) the whole status; else only what the log's readers use: `machines` with `name`, `online`, `error` and the disks' `name` and `pct` |
| `delta`, `n` | not on a whole line: what changed since the line before (the format is at the top of `server_log.py`), and the line's number since the last whole one |

OCW-ART's `incidents.py` and `journal.py` read `time` and those fields of
`status` from each line. A reader that needs more uses `server_log.rows(path)`
or the output of `server_log.py cat FILE`, which give every line with its whole
status, from old logs too. After a broken or missing line the deltas up to the
next whole line cannot be read; the readers' fields can.

**Old files** (whole lines only, up to 1.1 GB a day) are made small by hand:

```bash
python3 tools/build-dashboard/server_log.py shrink FILE…            # how much smaller; writes nothing
python3 tools/build-dashboard/server_log.py shrink --write FILE…    # FILE.small beside each file, compared with it
python3 tools/build-dashboard/server_log.py shrink --replace FILE…  # the same, then FILE.small takes FILE's place
```

The comparison takes every line's whole status and the readers' fields; one
difference, and the old file stays. A file written to within the last 10
minutes is left alone. It takes about 5 minutes per GB (3 without an option). The art project
keeps a copy of each file (`../OCW-ART/build-history/DAY/logs/build-log/`):
shrink both.

## Claude tasks

`claude_tasks.py`: the agents of the coordinator, next to its card (also
`claude_tasks` in `/api/status` and in `--once`). Refreshed every 30 s by
the coordinator thread; git at most every 2 min.

- **Tasks:** `test-output/build-log/DAY/agents.jsonl` of the main checkout
  (today and the two days before; written, masked, by OCW-ART's `diary.py
  agent-event`): one line per event (`time`, `agent_id_short`, `task`,
  `branch`, `event`, `commits`, `note`). The last event decides: `started`
  / `resumed` = running (with branch, start time, running time and last
  event); `interrupted` is listed with them; `reported`, `merged`,
  `abandoned` in the last 24 h behind the "finished" toggle. Lines whose
  `task` holds the agent id are understood too (the branch then names the
  task).
- **Workflow reviewers:** For branches such as `wf_abcde123-456-2` and
  `wip/wf_abcde123-456-2`, the diary's eight-character abbreviation loses
  the final reviewer number. The dashboard and `scripts/agent-slots.sh`
  use the numbered name for these entries. An explicit ordinary agent id
  still works. Activity requires an exact match for a numbered name, so
  reviewer 1 cannot pick up reviewer 10's activity. A worktree alone
  supplies no start or finish event.
- **Liveness:** Claude Code keeps each background task's transcript as
  `/tmp/claude-<uid>/<project>/<session>/tasks/<task id>.output` (found
  with the glob `/tmp/claude-*/*/*/tasks/`, so also for the `claude` user).
  Only the file's **mtime and size** are used (`os.stat`): "growing" /
  "active", "idle / waiting" when unchanged for over 20 min, "unknown"
  without a file. The files are full transcripts (prompts, tool output) and
  are **never opened**; session ids (directory names) are never shown.
- **Worktrees:** `git worktree list --porcelain` of OCW's main checkout and
  of OCW-ART, `for-each-ref` and `branch --merged main`: per branch the last
  commit (short hash, subject, age), the commits not in `main` (cached per
  branch and main commit), merged into `main`, pushed (`refs/remotes/
  origin/<branch>`, never fetched). Linked to a task by its branch or by
  `worktree-agent-<id>`. The page lists main, unmerged branches with
  commits and the tasks' worktrees; the rest are counts. Paths are shown as
  `~/…`, Claude Code's session directories as `/tmp/claude-…` (on deb
  `~/tmp/claude-…`). The list is open unless the viewer closes it; the choice
  is kept in the browser (refreshes, reloads, new versions).
- The cutover check of the coordinator's move (`docs/MIGRATE-DEB-USER.md`) is
  still in `/api/status` (`claude_tasks.cutover`) but no longer on the page
  (1.4.1; the move is done).

## Models

`job_models.py`: which Claude model each agent and job runs with, as a small
label on the page ("Opus 5.6", "Sonnet 5.6", "Fable 5.2", "Haiku 5.5"; an
unknown id as it is), `model` / `model_id` in `/api/status` and in `--once`.

- **An agent** (a Claude task; a job in its checkout): `message.model` of the
  latest assistant line of its transcript
  (`~/.claude/projects/*OCW*/*/subagents/agent-<id>.jsonl`), else the
  `model` of its `agent-<id>.meta.json` (an alias like `opus` shows as
  "Opus"; `inherit` as nothing). A short id that fits two agents: nothing.
- **A job's agent:** the agent worktree that has the job's branch (the remote
  checkout is named after it), or the agent id in the checkout's name. A
  branch checked out elsewhere (the merge queue's batches, a removed
  worktree) and `--no-coordinator` (no worktree list): nothing.
- **A job of the main checkout** (the coordinator's): the model of the main
  session's last line at or before the job's start, at most 30 min before it;
  two sessions with different models in that time: nothing. A run started in
  the main checkout by something else while a session is active gets the
  session's model too.
- Other checkouts (nightly, …) and main-checkout processes without a start:
  nothing.
- **Reading:** an agent's transcript from its last 256 KiB on first sight,
  then only what was appended, stat'ed at most every 5 s; the main sessions'
  lines come from the dashboard's transcript reader (`--once`: their last
  4 MiB). `--no-context` turns it off.

## Agents on the coordinator

How many agents (Claude Code subagents in worktrees) may run on the
coordinator at once – each holds memory on deb, which ran out of memory on
2026-11-15 with about ten agents plus VMs. The user sets the number on the
Coordinator card; the sessions read it before they start an agent.

- **Setting:** `[coordinator] max_agents` in `config/build-machines.toml`
  (the file of the machine settings below; the table comes before the
  machines, and `remote.sh`'s lookup skips it). Default **5** without the
  table or with a broken value; the page and the CLI set **1–16** (a hand
  edit may hold up to 64). `changed_by` / `changed_at` like a machine's.

  ```toml
  [coordinator]
  max_agents = 5
  changed_by = "dashboard"
  changed_at = "2026-11-16T15:00:00+01:00"
  ```
- **Page:** a line on the Coordinator card, "agents N of M" with the free
  slots and deb's available memory, and a − N + stepper (same token as the
  other controls; without it only the numbers); amber at the limit, red
  above it. The Claude tasks header has the same "agents N of M" badge.
- **Counting:** the running tasks of the Claude tasks section – the tasks of
  `agents.jsonl` whose last event is started / resumed (interrupted ones
  hold no slot). So an agent counts only when its session logs its
  `started` event (and frees its slot with `reported` / `merged` /
  `abandoned`) with OCW-ART's `diary.py agent-event`.
- **API:** `agents` in `/api/status`: `max_agents`, `source` (`dashboard` /
  `default`), `default`, `min`, `max`, `running` (null without the Claude
  tasks section), `free`, `level` (`ok`, `warn` at the limit, `bad` above
  it), `text` ("agents N of M"), `mem_available`, `mem_total`,
  `changed_by`, `changed_at`. `POST /api/coordinator {"max_agents", "by"?}`
  with the `X-OCW-Token` header (403 without it, 400 for anything but a
  JSON integer 1–16). Every change is a line in `machines.jsonl` with
  `"machine": "coordinator"`. `--once` prints an `Agents on the
  coordinator:` line.
- **For the sessions:** `scripts/agent-slots.sh` prints `limit M
  (dashboard|default)`, `running N`, `free F` and exits 0 when a slot is
  free, 3 when not (`-q`: no output; python3's standard library only,
  reads the two files, no network, works without the dashboard running).
  Wait for a slot with Monitor, e.g. `until scripts/agent-slots.sh -q; do
  sleep 60; done`. `OCW_AGENT_CONFIG` / `OCW_AGENT_LOG` point it at other
  files (tests).
- **CLI:** `python3 tools/build-dashboard/build_machines.py agents [N]`
  shows or sets the limit (logged with source `cli`).

## Open questions

`spec_questions.py` parses the bullets `- **Q<n> – Title:** text` of the
spec (mostly the "Open questions (for the user)" subsections of §14). The
phase comes from the nearest `### Phase N – …` heading, the section from
the nearest heading (`4L`), the status from the bold label (`decided` or
`postponed` = decided; everything else, also "research", is open), the
proposal from "Proposal: …", "(proposal: …)" or the option marked
"(proposal)" / "(recommended)". The dashboard re-reads the main checkout's
`SPECIFICATION.md` when its mtime changes (`--spec FILE` overrides); the
spec stays the only place where questions are written and decided.

Question numbers run through the whole phase, across subsections. Keep
decided numbers reserved. For example, the workshop in 4T continues at
`Phase 4 Q43` after Q42. Run `python3 tools/build-dashboard/spec_questions.py
lint SPECIFICATION.md` before refreshing Appendix C. A duplicate diagnostic
names both lines. Keep the older ID and renumber the new question and its
references. Saved answers are keyed by ID and stay in the log.

### Answering on the page

Every open question has an answer box and quick buttons: "Accept proposal"
when the spec names one, and the options the question lists ("A: …",
"B: …", from its "…, or …" alternatives); a button fills the box, "Send
answer" stores it. Large touch targets, real buttons (keyboard: Tab, Enter),
16 px text fields (no zoom on phones).

- **Storage:** append-only `test-output/answers/answers.jsonl` of the main
  checkout (git-ignored, collected by the art project): one JSON line per
  answer with the ISO time, the question id, title and **exact question
  text from the spec** (taken on the server, not from the browser), the
  answer, the chosen option, the spec version, and which earlier answer it
  supersedes. A new answer to the same question supersedes the old one (the
  page shows the latest; "Send new answer" edits).
- A duplicate ID disables the answer box and hides previous answers for
  that ID until the spec is fixed. A POST for an ambiguous or already
  decided question returns HTTP 409 and writes nothing.
- **The coordinator:** each answer is also one line in
  `test-output/answers/inbox.log` (`tail -f` it), and `GET
  /api/answers?since=<unix time>` lists the answers after that time. A
  question answered here shows "answered – waiting for the coordinator to
  record it in the spec" until the spec marks it decided; then it is
  decided (the answer stays visible with the decided ones).
- **Token:** writing needs the token in `config/dashboard-token` of the
  main checkout (git-ignored; created on the first start with a random
  value, mode 0600). The page asks for it once and keeps it in the
  browser's localStorage; it is sent as the `X-OCW-Token` header. A POST
  without it, or with a wrong one, gets 403 and nothing is stored. Reading
  (the page, `/api/status`, `/api/answers`) needs no token. The token is
  never logged, served or written to the answer files. `--no-answers`
  turns answering off.

## Build machines: enabled/disabled and build slots

Each machine card has an **Enabled/Disabled** toggle, a **slots stepper**
(− N +, 1–8) and a **Note…** button (a short free-text note shown on the
card, e.g. "Windows-related builds only"). Disabling asks for an optional
reason; a disabled card is greyed with a dashed border, names the reason
and since when, and its chip and the overview count it. Real buttons
(Tab, Enter, Space), 40 px touch targets, wraps at phone width. The
controls need the same token as the answers (asked once, kept in the
browser); without it they ask for it, and a POST without it gets 403.

- **Storage:** `config/build-machines.toml` of the main checkout
  (git-ignored, next to `machines.toml`, which stays untouched), in the
  same `[[machine]]` format, so `scripts/remote.sh` reads it with its
  `field` lookup:

  ```toml
  [[machine]]
  name = "leela"
  enabled = false
  slots = 2
  reason = "excluded by the user, 2026-11-13"
  note = "kiosk only (Tenerife)"
  changed_by = "dashboard"
  changed_at = "2026-11-14T00:08:32+01:00"
  ```

  No file, no entry or no `enabled` key: enabled. `#` in text is written
  as the TOML escape `\u0023` (remote.sh's lookup takes `#` for a
  comment). The file is re-read when it changes, so hand edits and the CLI
  apply at once.
- **API:** `POST /api/machines {"machine", "enabled"?, "slots"?, "reason"?,
  "note"?, "by"?}` with the `X-OCW-Token` header. The machine must be a
  name from `machines.toml` (nothing else reaches a path), `enabled` a
  JSON boolean, `slots` a JSON integer 1–8 (0 = no limit is only possible
  by hand in the file or with `OCW_REMOTE_SLOTS=0`, because an unlimited
  Bevy machine runs out of memory); text loses control characters and is
  cut at 200 characters, and is HTML-escaped on the page. Enabling clears
  the reason. A new entry starts with the machine's current slot count.
- **Log:** every change is a JSON line in
  `test-output/build-log/DAY/machines.jsonl` (time, machine, source
  `dashboard`/`cli`, by, the changed fields as `[old, new]`, the new
  state) for the art project.
- **Status:** each machine in `/api/status` has `enabled`,
  `disabled_reason`, `note`, the effective `slots`, `slots_source`
  (`dashboard`, `machines.toml`, `default`), `slots_config` (what
  machines.toml or the OS default says), `changed_by`, `changed_at`;
  `overview.disabled` counts disabled machines, and `slots_total` leaves
  their slots out. `--once` prints a `build:` line per machine.
- **remote.sh:** `run` and `sync` on a disabled machine fail at once with
  "MACHINE is disabled for building (reason) – enable it in the build
  dashboard", exit code 3, before anything is copied; `ssh`, `field`,
  `fetch`, `put` stay allowed, and so do deploys (`scripts/deploy-test.sh`
  sets `OCW_REMOTE_DEPLOY=1`, so kiosks on disabled machines still get new
  builds). `remote.sh MACHINE enabled` (exit 0 or 3) and `remote.sh
  MACHINE slots` (the effective count) need no ssh; the multiplayer test
  skips disabled bot machines. Slot precedence: `OCW_REMOTE_SLOTS` (one
  call) > `build-machines.toml` > `machines.toml` (machine, then
  `[defaults]`) > OS default. A changed count applies to runs started
  afterwards; a running run keeps its slot, also one above a lowered count
  (it finishes normally; the dashboard shows that slot until it ends).
- **Probes stay:** the dashboard's poll and the janitor still read
  disabled machines (read-only probes, and the janitor's cleanup when
  their disk fills up – its daily routine pass runs on enabled machines
  only); only builds are refused.
- **CLI:** `python3 tools/build-dashboard/build_machines.py list`, `set
  MACHINE [--enable|--disable] [--slots N] [--reason R] [--note N]
  [--battery-guard STOP:START|off] [--by WHO]` (logged with source `cli`). `--no-machine-settings` turns the page's
  controls off (read-only).

## Janitor (disk cleanup)

A thread of the dashboard; one machine per pass, at most one pass every
10 minutes. It applies the cleanup rules of `cleanup_rules.py` – the rule
set `scripts/remote-gc.sh` uses too (`remote_gc.py`; no second copy):

| Class (by the checkout's name) | Its `target/` goes when |
|---|---|
| main checkout, `<repo>-HEAD` (release / deploy builds), a directory with its own `.git` | never |
| any checkout a live task marker names (running or waiting) | never |
| any checkout used or synced within the last hour (`OCW_GC_TARGET_IDLE_H`, default 1; was 24 h) | never – except an agent checkout whose branch is gone |
| agent (`worktree-agent-*`) | branch gone → at once; merged into main and the local worktree removed; merged into main **with commits of its own** and not synced for 2 days (`OCW_GC_AGENT_DAYS`), even while the worktree exists; a branch without commits of its own (a new agent: it also looks merged) only after 14 days without a sync |
| merge (`merge-*`, branch `merge/…`) | branch gone or merged into main; or not synced for 3 days (`OCW_GC_MERGE_DAYS`) |
| release (`release-X.Y.Z`) | older than the newest release (highest version among the tags, Cargo.toml and the checkouts there; 0.2.10 > 0.2.9) and not synced for 7 days (`OCW_GC_RELEASE_DAYS`) |
| other (`fix-*`, `strava-*`, `agent-*`, …) | merged into main with commits of its own; no branch of that name (gone, or a name given by hand) or a branch without commits of its own: not synced for 14 days (`OCW_GC_OTHER_DAYS`); an open branch stays |
| loose: a folder `remote.sh` made next to the main checkout under another name (`swipe-before-HEAD`: a tree given with `OCW_REMOTE_TREE`); proof: its `.ocw-sync/`, no `.git`, no symlink, not `ocw-server*` | idle for 24 h (`OCW_GC_LOOSE_IDLE_H`), no task and no process uses it; on a full disk after 1 h like the others. **Only ever the `target/`**: the folder, its sources, `test-output/` and `data/` stay |

**The whole checkout directory** goes when its `target/` may go for a reason
that cannot end (branch gone or merged, no branch, an older release), it was
not synced for 30 days (`OCW_GC_CHECKOUT_DAYS`), no local worktree uses the
branch and it holds **no file under `test-output/` or `data/`** – output that
may never have been fetched keeps the checkout, and the plan says so. Also
removed: `target.ocw-gc.*` / `target.ocw-janitor.*` and `<checkout>.ocw-gc.*`
left by a failed deletion (older than 1 h, `OCW_GC_STRAY_H`); the browser
profiles our web tests leave in the temp directory (`ocw-chromium-*`, older
than 24 h, `OCW_GC_TEMP_H`, not named by a running process); release output
folders `~/ocw-release-X.Y.Z` older than the newest release and unchanged for
7 days, unless they hold world packages (a `world*` entry). Never: the
sources of a kept checkout, world data, the sccache cache (capped by
`sccache_size`, default 30G), task markers (`remote.sh` sweeps those of dead
processes on every run). "Last synced" is read on the machine: the newest of
the checkout's `.ocw-sync/` (rewritten by every sync), `.ocw-last-run`
(touched by every run) and cargo's directories in `target/`, else the
directory's own time; ages use the machine's clock.

When it runs:

| When | What goes |
|---|---|
| once a day per enabled, reachable machine (`OCW_JANITOR_ROUTINE_H`, default 24, 0 = never) | everything the rules allow |
| checkouts' disk > 75 % or < 40 GB free (`OCW_JANITOR_FREE_GB`): at once, at most once an hour per machine, the fullest first, also on machines disabled for building | the rules, and in the main checkout's `target/` the build units unused for 3 days that a newer unit of the same crate and kind replaced, and incremental session directories unused for 3 days |
| > 90 % | also `target/` of the least recently used agent, merge, other and loose checkouts idle for at least 1 h (`OCW_GC_TARGET_IDLE_H`), oldest first (largest first among equal age), until the disk is estimated below 85 % |
| > 92 % | red banner and a log line |

Branch states come from this checkout's git (`cleanup_rules.git_facts`: a
branch is "merged with commits of its own" when its tip is merged into main
but not on main's first-parent line). Kept always: the main checkout's
sources, `<repo>-HEAD`, checkouts with a running or waiting task (also
checked on the machine right before each deletion; a `target/` or checkout
is renamed first), the sccache cache, world data, a checkout's
`test-output/` and `data/`. Every deletion is logged as a JSON line in
`test-output/build-log/DAY/janitor.jsonl` (time, machine, path relative to
the checkouts' directory, bytes, kind, class, reason, threshold, mode);
dry-run logs each plan once as `would-delete`. The last pass per machine is
kept in `test-output/build-log/janitor-state.json`, so a restart does not
start the daily passes over. Mode: `--janitor off|dry-run|on`, default from
the environment's `OCW_JANITOR` (the kill switch), else on.
`scripts/remote-gc.sh` and `remote.sh`'s dev-profile cleanup write to the
same log. Windows: free space comes from `[System.IO.DriveInfo]`
(`Win32_LogicalDisk` is denied over ssh), and what `Remove-Item` leaves of
paths over 260 characters is removed with `rd` on the `\\?\` path;
`scripts/remote-gc.sh --selftest MACHINE` checks that on a machine.

The slot count of a machine is found like `scripts/remote.sh` does: its
`slots` in `build-machines.toml` (set on the page, above), else its `slots` key
in `machines.toml`, else `[defaults] slots`, else the OS default
(linux 2, windows 1, macos 1). A run started with another `OCW_REMOTE_SLOTS`
writes its count into its marker, and the dashboard then shows the larger
one.

## Job descriptions

Each job's description (`description` in the JSON, at most 140 characters;
`description_detail` is the tooltip) is built by rules, without any model
calls, as "<purpose> – <what> on <machine>":

- **What** comes from the command: it is split into its shell steps
  (pipes into grep/tail, echo, redirections, `cd`, env variables and the
  like are left out; PowerShell's `cmd /c "…"` is unwrapped; a command cut at
  200 characters drops its cut word). cargo fmt / clippy / test / check
  become one "Checking formatting, clippy and the tests of ocw-render" (crates
  from `-p`, `--workspace` = "all tests", test name filters, `--test`,
  `--no-run`, the voice feature), `--target wasm32…` and `make test-wasm`
  "Browser (wasm) build check"; release builds; `scripts/deploy-test.sh`
  (also its remote script) "Release build for the kiosk deployment"; world
  builds (`scripts/build-<region>.sh`, `world-builder package|graph|…`,
  `fetch-pilot.sh` / `fetch-imagery.sh <region>`) with the region name; scene
  renders (`render-scenes.sh --only`, `--scenes`, `--world`);
  `build-profile.sh` (label, `--commands`, `--steps clean`, sccache) and
  `world-profile.sh`; `measure.py --label`; run-ocw `drive.sh shot|video`
  (X11/Wayland); `make test-*`, `make art-*`, `collect-test-output.sh`, the
  dashboard's tests, `rm -rf` of old checkouts. A plain build before the
  real step (e.g. `cargo build -p world-builder; scripts/build-tenerife.sh`)
  and sccache statistics only count when nothing else is there.
- **Purpose:** in an agent checkout the agent's task description (from the
  Claude Code transcripts: the Agent call or the agent's
  `subagents/agent-<id>.meta.json`); in the main checkout, for checks,
  deployments and app builds, the subject of the newest commit (or merge) of
  the main checkout made before the job started (remote.sh copies that
  working tree). Other jobs have no purpose part.
- **Machine:** its config name (the OS name when the machine is named after
  it, e.g. "macOS").

Examples: "Merge wheels on the road – checking clippy and all tests on
macOS", "Profile and speed up builds – measuring a clean build with a cold
sccache (build profiling: macos-sccache-cold, build, test) on macOS",
"Building the Tenerife world package on marge".

The user's prompts are no longer shown. `--show-prompts` still adds the
prompt a job belongs to (`prompt`, `agent`) to the JSON (and so to the build
log), off by default; `--no-context` describes jobs from their commands only
(no transcripts, no git). Descriptions are masked like everything else.

## Task markers

`scripts/remote.sh run` writes a small JSON file on the machine for as long as
the command runs: `/tmp/ocw-tasks/PID-START.json` on Linux and macOS,
`%TEMP%\ocw-tasks\PID-START.json` on Windows (no admin rights needed). It
holds the checkout directory name, branch, command (one line, at most 200
characters), start time (UTC epoch, from the machine's clock), the PID of the
remote shell, the state (`waiting` for a build slot, `running` with the
slot number), the time of the last state change (`since`) and the machine's
slot count (`slots`). The run deletes it on exit (EXIT trap / `finally`). A
marker whose PID is gone, or belongs to a process started after the marker (PID
reused), is stale: the dashboard ignores it (and only counts it), the next
`remote.sh run` of the same account on that machine deletes it.

On Linux a second build account that may not write to `/tmp/ocw-tasks` has its
own folder `/tmp/ocw-tasks-UID`; all are read (`task_files.py`, which takes the
shell functions from `scripts/remote-tasks.sh`, the source `remote.sh` uses).

## Build slots

`scripts/remote.sh run` takes a build slot before it runs the command; when
all are taken it writes a `waiting` marker, prints "remote.sh: waiting for a
free build slot" and tries all slots again every second, taking whichever
slot frees first in order of arrival: while an older run (by its marker's
start, then PID) still waits, a waiting run leaves the free slot to it
(Linux and macOS, since v2.59; Windows takes the first free slot). A waiting run whose ssh
session ended (remote.sh interrupted) gives up on Linux and macOS.

- Linux: `flock -n` on `/tmp/ocw-build-slot-N.lock`, held on fd 9 by the run's
  shell; the kernel drops it when the shell dies. The file is opened for
  reading, so every build account of the machine can lock it.
- macOS (no flock): `mkdir /tmp/ocw-build-slot-N.d` (atomic) with the owner's
  PID in `pid`; the EXIT trap removes it (also after INT/TERM/HUP). A
  directory whose PID is gone, or that has no PID after a minute, is taken
  over by the next run (under a second `mkdir` lock, `N.d.take`).
- Windows: `%TEMP%\ocw-tasks\slot-N.lock` opened with `FileShare.None`; the
  OS closes it when the run's process dies, so a killed run frees its slot.
  A waiting run keeps waiting after its ssh session ended.

Platform notes: macOS per-process CPU is ps's decaying `%cpu`. Linux samples
per-process CPU from `/proc/*/stat` over the 0.5 s CPU interval.

## Windows permissions

Windows is read with `Get-Process`, .NET and two Win32 calls bound in memory
(no compiler, no files), because CIM/WMI, the registry's Perflib and
performance counters are denied to a non-admin build user over SSH:

- CPU busy % comes from `GetSystemTimes` and per-process CPU from
  `TotalProcessorTime`: no rights needed.
- The load-like value is the number of threads running or ready to run (from
  the process list), also without rights.
- The processor queue length (`\System\Processor Queue Length`, read with
  PDH's English counter name because `Get-Counter` only takes localized names)
  needs the group "Performance Monitor Users"; without it the page shows
  "n/a (add build user to Performance Monitor Users)". An admin adds the user
  once (in an elevated PowerShell), then restarts sshd so new logons get the
  group:

  ```powershell
  Add-LocalGroupMember -SID S-1-5-32-558 -Member <build user>
  Restart-Service sshd
  ```

- Processes cannot be assigned to a checkout unless they run from its
  `target\` directory (command lines and parents need CIM). When only one
  run is active, the unassigned processes started since it began are counted
  for it; the rest stay under "other".

## Security

- The server listens on all addresses by default, so it is reachable from
  the LAN: anyone there can see machine load and the build processes. Use
  `--host 127.0.0.1` to keep it local.
- It never shows host names, IP addresses, user names or keys: machines are
  identified by their config `name`, and all text from the machines or from
  ssh is masked (addresses, `user@host`, home directories, MAC addresses)
  before it is stored or served.
- The only write actions of the page are answering an open question and
  the machine settings (enabled, slots, note; above). Both need
  the token of `config/dashboard-token`; question, answer, reason and note text
  are always HTML-escaped. The poll snippets change nothing on
  the machines (no kills, no files written; stale task markers are cleaned
  up by `remote.sh`, not by the dashboard). The only changes it makes are
  the janitor's deletions (below: stale checkouts' `target/`, stale
  checkouts, leftovers, temp folders, old release output, old units in the
  main checkout's `target/`), off with `--janitor off` or `OCW_JANITOR=off`,
  only logged with `--janitor dry-run`.
- The coordinator card reads only process names, parents and RSS
  (`/proc/PID/stat`), never command lines or environments; the Claude
  tasks only the task files' mtime and size, never their content. Neither
  shows a token, a host from `machines.toml` or a session id.
- Task markers hold only the checkout directory name, branch, command, start
  time, PID and state, never hosts, users or keys; the dashboard masks them
  like all other text.
- It reads `config/machines.toml` and the keys in `config/ssh/`, which stay
  git-ignored.

## Run as a service

`make dashboard-install` installs `ocw-build-dashboard.service` as a systemd
**user** service (no root): it starts now and at every login, restarts on
failure, and serves http://localhost:8765/ (all addresses, read-only).
Logs: `journalctl --user -u ocw-build-dashboard`. To start it at boot without
a login, once: `sudo loginctl enable-linger $USER`. Remove it with
`make dashboard-uninstall`.

- **Restart and memory cap:** `Restart=on-failure` (after 10 s), and
  `MemoryHigh=768M` / `MemoryMax=1G` (it needs under 400 MB). This is the
  follow-up of the 2026-11-15 incident, when the OOM killer stopped the
  dashboard while deb ran out of memory (OCW-ART's `build-history/2026-11-15/incidents.md`).
  The OOM kill then took it down, and the systemd restart brought it back.
- **Restart button:** the page's header has a *Restart* button (with the
  token of `config/dashboard-token`, `POST /api/restart`): the dashboard
  replaces its process with a fresh start of the same command line
  (`os.execv`, the same PID, so the unit stays active) – e.g. after pulling
  a new version of the dashboard. Its tooltip says since when it runs; the
  page shows "restarting…" until the new process answers.
- **`machines.toml` is watched:** a change of `config/machines.toml` (checked
  every 2 s, acted on once the content stayed the same for one more check)
  restarts the dashboard with the new machines. A file that lists no
  machines, or is missing, keeps the machines it had and shows an amber
  alert until it is fixed. `build-machines.toml` (the dashboard's own
  settings) is not watched.
- **Changing the unit:** the running unit changes only after a reinstall:
  `make dashboard-install` (it copies the unit again, then daemon-reload and
  restart).
