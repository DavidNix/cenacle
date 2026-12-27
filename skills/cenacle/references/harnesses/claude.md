# Claude Code (`claude`) harness notes

Use this guide when configuring or troubleshooting the [Claude Code recipe](../commands.md#claude-code).

## Read-only defaults and plan critiques

- The starter recipe uses `--print --output-format json --permission-mode plan --strict-mcp-config --tools Read,Glob,Grep` for planning and reviews.
- `--strict-mcp-config` prevents unintended MCP servers from loading during headless runs.
- `review_command` adds `--no-session-persistence` and `--tools ''` so plan critiques run without tools or saved sessions in the scratch directory.

## Build-mode options

The starter recipe is read-only. If you add a `build` variant in your own Lua module or config:

- Choose a permission mode that matches your trust boundary:
  - `--permission-mode acceptEdits` for workspace edits with explicit tool allowlists.
  - `--permission-mode auto` where supported by your account and CLI version; pass `--add-dir <path>` only for directories the builder should access (note that outside-workspace reads may still prompt without it).
  - `--dangerously-skip-permissions` only when you intentionally want full bypass in an isolated environment.
- Set `concurrency = "exclusive"` on any builder that edits the checkout.

## Sessions and output

- `output` reads a single JSON document (`session_id`, `result`, `is_error`, `usage`).
- Resume uses `--resume {session_id}` with the exact ID returned by the initial call.
