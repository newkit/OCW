# Build machines

Use the [shared rules](../../AGENTS.md) and spec 11.2. The coordinator
dispatches builds and tests. Run them on the enabled builders. Deploy hosts
never accept builds, tests or cleanup. Keep the coordinator's private
configuration and the identities of the machines out of reports.

## Before the first build

- Read [config/README.md](../../config/README.md) for setup. Machine roles
  and capabilities come from the private copy of
  [machines.example.toml](../../config/machines.example.toml). Use
  [remote.sh](../../scripts/remote.sh) with its configured identities and
  host verification. Never print or copy private configuration into the repo.
- Use `git lfs pull` in a new agent worktree before its first remote build.
  Check that `head -c 4 artwork/3dmodels/riders/rider-body.glb` prints
  `glTF`. A pointer file breaks the asset tests and browser build.
- Rustup uses [rust-toolchain.toml](../../rust-toolchain.toml). If the
  system Cargo wins on Linux, source `~/.cargo/env` first. Use `make help`
  and the [testing guide](testing.md) for individual targets.
- On the coordinator, keep scratch data in the disk-backed `$TMPDIR` or
  a private directory in the checkout. Avoid its memory-backed `/tmp`.
  Run heavy coordinator work such as media processing through
  `scripts/capped.sh -- CMD` (default 6 GiB). Render diary videos on a
  builder. Temporary paths inside remote scripts belong to the builder.

## Choose a machine

Check user reservations first. The dashboard controls enabled machines,
priority and slots. Respect its limits even if a machine is reachable.
`scripts/remote.sh MACHINE enabled` checks eligibility. A disabled builder
refuses a run or sync with exit 3. If the dashboard is unreachable the
picker can return its first candidate, so verify availability.

| Work | Selection |
| --- | --- |
| Linux builds and tests | `scripts/pick-machine.sh -v` selects by running and queued jobs. Use the returned eligible machine. |
| Large regions or CPU-heavy builds | Add `--heavy`. Respect the memory and free disk checks. |
| Renders, performance, soaks and captures | Add `--long`. For bulk output also use `--no-slow-link`. Exclude machines with `no_gpu`. |
| Portable checks | Use the Mac when enabled, online and free for formatting, lint, Wasm and pure crate tests. Otherwise use the Linux picker. |
| Specific data or hardware | Use the eligible host with that data, trainer, headset, kiosk or service. Reserve Windows builders for Windows work. |

- Keep the dashboard's battery guards. The Linux laptop stops taking jobs
  below 20% and resumes above 80%. Stop assigning the Windows VR laptop work
  if its battery drains on mains or drops below 40%. A VR run needs an
  active desktop session. Leave kiosk state alone.
- Use `scripts/remote.sh MACHINE run 'COMMAND'` even on the user's Mac.
  Check `scripts/remote.sh MACHINE priority`. Respect the dashboard setting.
  Watch for unmatched globs with zsh. Use PowerShell commands on Windows
  and keep `OCW_REMOTE_JOBS=2` there to limit linker memory.
- A run syncs a snapshot, including uncommitted changes. Check its contents
  first. Use independent checkouts for independent jobs. Sync can remove
  stale source files. Keep unsaved work off remote build checkouts.
- Run long jobs in the background with the client alive. Wait for the
  completion notification or the specific process ID. Avoid repeated log
  polls and process-name matching. Stop only your own jobs by ID.
  The Linux memory guard can end a wait with exit 75 before work starts.
  An exit of 137 can indicate an enforced memory limit. Check the log and
  choose a suitable machine instead of raising limits.
- For build performance see `make build-profile MACHINE=…`. The machines
  share cached compilations through sccache. Check the cost before changing
  cache or checkout settings.

## Check coverage

Run [merge-check.sh](../../scripts/merge-check.sh) in the worktree being
checked. Use `--plan` to see why it runs or skips work. Check records under
`test-output/checks/` are keyed by tree. A previously passing tree can be
reused. If only top-level Markdown and `docs/` changed since a checked tree,
only spec lint runs. For other changes the planner uses crate fingerprints,
dependency inputs and platform-specific pass records. `--force` runs the full
check. See [the planner](../../scripts/merge_check.py) for the actual split.

The normal parts cover formatting, Clippy with and without voice, spec lint,
Wasm, browser builds and both halves of the Rust tests. Where available,
nextest runs alongside Cargo doc tests. A free Mac can take lint and Wasm.
The [integration queue](workflow.md#what-happens-at-integration) uses one
merge slot and warm checkouts. Long jobs wait without taking a build slot.
Do not start a competing merge check.

## Windows and periodic checks

- The coordinator records relevant integrated commits with
  `scripts/windows-catchup.sh add SHA`. Inspect `status` and use `run` once
  daily or at the end of the batch to cover outstanding merges at upstream
  `main`. Recheck after a Windows-specific fix.
- The coordinator runs `make check-nightly` daily without skipping and
  `make check-trace` weekly to detect undeclared inputs. A failure previously
  marked as passing needs investigation in `test-output/checks/skip-bugs.jsonl`.
  Review missing inputs in [test-inputs.toml](../../tools/checks/test-inputs.toml)
  on a branch and check `python3 scripts/check_fingerprints.py lint-inputs`.
  These duties do not authorize installing timers.

## Storage and cleanup

Fetch and [archive evidence](testing.md#evidence-and-the-build-diary) before
removing a worktree. Check `scripts/remote-gc.sh --help` and run the dry run
`scripts/remote-gc.sh --branch BRANCH` first. The operator's `GC=1` mode can
delete whole checkouts. Confirm the branch is finished, the copy succeeded
and no user data or active jobs are at risk. Report retained data for review.

The [dashboard janitor](../../tools/build-dashboard/cleanup_rules.py) handles
idle targets, disk pressure and stale checkouts. Finished targets can go
after one idle hour. Retrieve results promptly, well before the 30-day
cleanup window. Warm merge, nightly and trace checkouts disable incremental
compilation and sweep unused artifacts. Treat remote storage as temporary.
