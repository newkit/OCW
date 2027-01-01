@AGENTS.md

# Claude Code in OCW

The shared file above contains the project rules and links to the task guides.
Keep only Claude Code integration details here.

- For desktop captures, use the [run-ocw skill](.claude/skills/run-ocw/SKILL.md).
  In the user-facing session, use `SendUserFile` when available to deliver
  the reviewed app captures. A delegated task reports the file paths.
- Use `run_in_background` and the completion notification for long builds
  when available. On the coordinator, keep `CLAUDE_CODE_TMPDIR` and `TMPDIR`
  on disk as described in the [build guide](docs/engineering/builds.md).
