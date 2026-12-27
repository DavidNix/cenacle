# Codex (`codex`) harness notes

Use this guide when configuring or troubleshooting the [Codex recipe](../commands.md#codex).

## Sandbox modes

- `sandbox = "read-only"` (default): Use for planning, code review and security review. Keeps `concurrency = "parallel"`.
- `sandbox = "workspace-write"`: Use for `build` tasks. Defaults to `concurrency = "exclusive"`. Network access is disabled by default inside `workspace-write`, so plan offline verification or run networked commands in the parent.

## Flags and resume ordering

- Keep `--sandbox <mode>` **before** the `resume` subcommand:
  `codex exec --color never --sandbox <mode> resume --model {model} --json {session_id} -`
- Pass `effort` (for example `"low"`, `"medium"`, `"high"`, `"xhigh"`) only with levels supported by the selected model.
- `review_command` adds `--ephemeral` and `--skip-git-repo-check` with `--sandbox read-only` so plan critiques run outside any Git checkout without persisting a session.

## Approval and bypass trade-offs

- Default `codex exec` runs non-interactively within its configured `--sandbox` without extra approval bypass flags.
- Avoid `--dangerously-bypass-approvals-and-sandbox` unless running in a fully isolated environment; prefer `workspace-write` and letting the parent handle networked or external steps.
- Output parsing expects `--json` NDJSON events (`thread.started`, `item.completed` with `agent_message`, `turn.failed`, `turn.completed`).
