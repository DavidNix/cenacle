# Antigravity (`agy`) harness notes

Use this guide when configuring or troubleshooting the [Antigravity recipe](../commands.md#antigravity).

## Modes and slash commands

- `mode = "plan"` (default): Use for planning, code review and security review. Keep slash commands enabled so `--mode plan` expands `/plan`.
- `mode = "auto"` or `"accept-edits"`: Reserve for `build` tasks with `concurrency = "exclusive"`. Pass `--disable-slash-commands` so user prompt text is not interpreted as a slash command.
- `review_command` runs `plan` in a scratch directory without `--settings` overrides.

## Why `auto` and `accept-edits` also need `--sandbox` and `--settings`

Without `--sandbox` and `--settings '{"toolPermission":"proceed-in-sandbox"...}'`:

- If `enableTerminalSandbox` is off in `~/.gemini/antigravity-cli/settings.json`, `--mode auto` silently falls back to `default`.
- If `toolPermission` is `"strict"` or `"request-review"` in `settings.json`, `init.permission_mode` stays restricted and headless tool calls can soft-deny.
- Passing `--sandbox` together with `{"toolPermission":"proceed-in-sandbox"}` keeps the terminal sandbox active and lets sandboxed commands execute headlessly without interfering with workspace edits.

## Linked Git worktrees

In a registered linked worktree, `workspace.git_common_dir` provides the verified absolute path to the shared `.git` directory. The recipe emits both grants:

```json
"permissions":{"allow":["read_file(.git)","read_file(<git_common_dir>)"]}
```

- `read_file(<git_common_dir>)` lets sandboxed `git diff`, `git status` and `git log` read shared Git objects and refs.
- `read_file(.git)` allows native `read_file` on the worktree's `.git` pointer file. Without it, `agy` headless runs soft-deny `read_file` on `.git` and abort the turn with an empty response and `denied_actions: [{"action":"read_file","display_name":"ReadFile"}]`.
- Ordinary checkouts leave `workspace.git_common_dir` nil and emit no `permissions` override, so spoofed or unregistered `.git` files never authorize a mount.

Check `--dry-run --verbose` inside a linked worktree to confirm both entries appear and that the absolute path matches `git rev-parse --path-format=absolute --git-common-dir`.

## Outside-workspace reads and edits (`agy` 1.5.14+)

- In `auto` mode, `agy` 1.5.14+ reads files outside the workspace (including `~/.agents/skills/` and external symlinks) without prompting.
- In `agy` 1.5.16+, `auto` mode also permits safe edits in other VCS repositories and additive writes outside the workspace. If you want builds strictly confined to the current checkout, include a short scope sentence in your brief or `instructions`.
- Writes to `.git` and access to protected files (such as `.env`, `hooks.json`, `settings.json` and `mcp_config.json`) still prompt and therefore soft-deny in headless mode.

## Permissions, `--add-dir` and bypass trade-offs

- **Headless soft-denials:** Any action that would ask for confirmation is soft-denied and listed in `result.denied_actions`. The recipe treats any `denied_actions` entry as an error even on exit code `0` with `status: "SUCCESS"`.
- **`permissions.allow`:** Prefer targeted allow rules in `settings.json` or `--settings`:
  - `read_file(<path>)` for extra read-only paths (also mounts them read-only in the sandbox).
  - `read_url(<domain>)` for package registries inside the sandbox.
  - `command(<pattern>)` for trusted commands that must leave the sandbox.
  - Note: supplying `"permissions"` in `--settings` overrides session permission lists rather than deep-merging every array from `settings.json`.
- **`--add-dir <path>`:** Adds a directory to the active workspace, making it *writable* in `auto` mode. Only use it when edits are intended there.
- **`--dangerously-skip-permissions`:** Drops the terminal sandbox and auto-approves everything except explicit `deny` rules and the system denylist. Reserve it for disposable environments where sandboxing is not desired.
- **Enterprise / Workspace accounts:** `auto` mode is unavailable on managed Workspace / Gemini Enterprise accounts (`--mode auto` falls back to `default`), and admin-required reviews still deny headlessly even with `--dangerously-skip-permissions`.

## Models and timeouts

- Orchestrator models (such as `gemini-pro-orchestrator-neon`) plan and then hand off via `exit_plan_mode` within the same headless turn; they work with `--mode auto --sandbox` and `proceed-in-sandbox`.
- Cenacle imposes no timeout of its own. If a turn ends with `TIMEOUT` or `TIMED_OUT`, check `agy`'s `--print-timeout` flag.
