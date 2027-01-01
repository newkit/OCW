# Branches, decisions and review

Follow the [shared rules](../../AGENTS.md). Use this guide for Git work,
questions in the spec and handoffs to the maintainer. See spec 11.2 for
the coordinator and 11.4 for checks.

## Start the work

1. Read the issue if there is one. Check the upstream default branch, the
   current branch, the working tree and any existing work on the same task.
   Leave unrelated changes alone. Use a separate worktree when needed.
2. Start the task branch from the latest upstream `main`. Include the
   issue number when available. Use the Git workflow configured for your
   tool. If a required helper fails, report the failure without bypassing it.
3. Before a remote build, check [the build guide](builds.md), including
   the Git LFS check. Test at the affected layer using [testing.md](testing.md).

On the coordinator, check `inbox.log` and `answers.jsonl` in `test-output/answers/`
for newer answers when working on open decisions. Follow incoming answers
during that work. Ask the user about a blocking choice and carry on with
independent parts of the request. Record the decision itself as the first
clause of the version row and commit message. The build diary uses it as
a title.

### Managed Codex checkouts

Only in a Codex session provisioned with the local Git helper, use
`~/.local/bin/codex-git start <slug>` to create `codex/<slug>` and
`~/.local/bin/codex-git pr "Title" "Summary and test results"` to publish a
reviewed branch and open its PR. The helper requires a clean working tree.
Keep local account setup and tool preferences outside the repository.

### When more agents are authorized

Check the scope of the approval before starting **or resuming** an agent.
On the coordinator, check `scripts/agent-slots.sh` first. Exit 3 means no
capacity. Wait for a slot and leave the dashboard limit alone. An available
slot by itself conveys no permission.

Give each agent a separate worktree, one bounded task, the checks and the
expected evidence. Record its start or resumption and its outcome with
`../OCW-ART/diary.py agent-event` in the coordinator environment. Return the
branch, commit, test results, open risks and media paths. Complete or cancel
your own queued jobs before handing off. Report unfinished work accurately.

## Record product changes

Use [SPECIFICATION.md](../../SPECIFICATION.md) for requirements and decisions.
Cite section numbers in discussion and commits. Omit the paragraph symbol in
the spec. Keep operational instructions in these guides.

- For a new decision or feature put a row beginning with `| next |` at the
  top of the version table. Leave the version header alone. Use `v-next` in
  the body when needed. The landing process assigns numbers.
- Write open questions as `- **QN (open) – Title:** …`. Continue numbering
  across subsections of a phase. A decided question keeps its number.
  Describe what the rider sees, include relevant numbers, list the options
  and finish with a proposal. Regenerate Appendix C after adding or answering
  a question and review the generated changes in the same commit.

```sh
python3 tools/build-dashboard/spec_questions.py overview --write SPECIFICATION.md
python3 tools/build-dashboard/spec_questions.py lint SPECIFICATION.md
python3 scripts/spec_version.py lint SPECIFICATION.md
```

The `ocw-spec` merge driver in [.gitattributes](../../.gitattributes)
combines the version rows and uses a normal three-way merge for the body.
Its setup command is `python3 scripts/spec_version.py install-driver` and
affects all worktrees of a clone. Resolve any conflicts deliberately.
Review the overview and check for leftover conflict markers.

## Prepare a PR

1. Inspect `git diff`, stage the intended paths, review `git diff --cached`
   and run `git diff --cached --check`. Commit with a descriptive message.
2. Inspect `scripts/merge-check.sh --plan`. Run `scripts/merge-check.sh` for
   the feature branch from the configured coordinator. Use `--base REF` for
   a previously checked comparison tree. See [check coverage](builds.md#check-coverage).
   Report the checks actually run and any unavailable checks.
3. Open a PR with the related issue, behavior, results, limitations and
   anything left for the reviewer. Never publish private logs or machine details.
4. For a visible change, show matched before and after shots and both
   originals to the user. For other changes show the relevant measurements,
   diff or checks. Ask for the maintainer's decision on the individual PR.
   A request for review ends here.

## What happens at integration

This section describes the maintainer's process. Queue submission can
publish to `main`. Leave it to the authorized operator. A successful check,
a review request and permission to prepare a branch confer no merge rights.

- Inspect `scripts/merge-queue.sh list` and the dashboard for the current
  queue. The coordinator batches up to six approved branches in queue order,
  making one merge commit per branch. It returns conflicts for resolution.
  One merge check runs at a time in the warm merge checkout.
- `scripts/merge-check.sh --merge` can write and commit the spec. It assigns
  numbers in queue order and checks the resulting tree with strict lint
  (`python3 scripts/spec_version.py lint --strict SPECIFICATION.md`).
  If upstream moved, recheck the integration on the new base. Preserve
  feature commits and never force a rejected push.
- The queue retries a failed check once. If it fails again, hold the batch.
  Use the failing diff or bisect the branches. Report the culprit and evidence
  to the operator for `bisect-done`. A machine failure (exit 75) needs a
  suitable builder. See [merge_queue.py](../../scripts/merge_queue.py).
- After integration the coordinator checks `scripts/ci-status.sh --since-landing SHA`
  and checks CI at least hourly while doing integration work. Distinguish
  success (0), failure (1), unreachable GitHub (2), pending (3) and no runner
  (4). Report failures promptly. Fixes follow the same branch and approval
  rules. Use the [Windows catch-up](builds.md#windows-and-periodic-checks)
  and preserve evidence before cleanup.
