# OpenCode (`opencode`) harness notes

Use this guide when configuring or troubleshooting the [OpenCode recipe](../commands.md#opencode).

## Modes and concurrency

- `agent = "plan"` (default): Use for planning, code review and security review. Keeps `concurrency = "parallel"`.
- `agent = "build"`: Reserve for implementation tasks. Defaults to `concurrency = "exclusive"`.
- The Cenacle `name` is independent of OpenCode's `agent` mode name.

## Standalone mode and plan critiques

- Set `standalone = true` when you want each launch to run an isolated OpenCode server instead of sharing an existing daemon.
- `review_command` always uses `--agent plan --standalone` together with `review_files`:
  ```json
  {"policies":[{"action":"tool.use","resource":"*","effect":"deny"}]}
  ```
  Cenacle writes this temporary `opencode.json` in the critique's scratch directory to deny all tool use. Ensure your installed OpenCode version supports both `--standalone` and `policies`.

## Models and sessions

- Pass provider-qualified model IDs (and optional variant suffixes supported by your OpenCode config, such as `provider/model#low`) through `model`.
- Follow-ups resume with `--session {session_id}` using the `sessionID` emitted on `type = "text"` JSON events.
- Check stderr for `listen tcp ... bind: operation not permitted` if a host blocks local loopback binding for the standalone server.
