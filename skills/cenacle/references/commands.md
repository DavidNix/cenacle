# Command recipes

Copy only the modules you need into `commands/` beside the
[configuration](config.md#reusable-command-modules). Check the installed
CLI's help and model list. Run `cenacle validate`, then [preview](config.md#request-validation)
both launch and resume commands with `--dry-run --verbose`. Each module
returns a function that produces a complete agent entry. Pass a stable `name`
for each array entry. Use trusted model IDs and keep credentials out of
commands and sample events.

- [Codex](#codex)
- [Antigravity](#antigravity)
- [OpenCode](#opencode)
- [Claude Code](#claude-code)
- [Adding a new CLI](#adding-a-new-cli)

The examples default to read-only or planning modes. Codex workspace writes,
Antigravity builds and OpenCode builds default to exclusive execution. Pass `concurrency` to
override a recipe's default.

Set `model` in the factory options to enable [per-call overrides](config.md#model-overrides).
The factory returns the default separately and puts `{model}` in each
supported command. Keep the flag spelling specific to the CLI.

## Codex

Save as `commands/codex.lua`.

```lua
return function(opts)
  check_options(opts, {
    name = "string", model = "string", effort = "string", sandbox = "string",
    instructions = "string", concurrency = "string",
  })
  local sandbox = opts.sandbox or "read-only"
  assert(sandbox == "read-only" or sandbox == "workspace-write")
  local flags = (opts.model and " --model {model}" or "")
             .. (opts.effort and " --effort " .. opts.effort or "")
  local base = "codex exec --color never --sandbox " .. sandbox
  return {
    name = opts.name,
    model = opts.model,
    command = base .. flags .. " --json -",
    resume = base .. " resume" .. flags .. " --json {session_id} -",
    review_command = "codex exec" .. flags
      .. " --ephemeral --json --color never --sandbox read-only --skip-git-repo-check -",
    concurrency = opts.concurrency or (sandbox == "workspace-write" and "exclusive" or "parallel"),
    instructions = opts.instructions,
    sample_events = {
      { type = "thread.started", thread_id = "test-1" },
      { type = "item.completed", item = { type = "agent_message", text = "ok" } },
    },
    output = function(event)
      if event.type == "thread.started" then
        return { session_id = event.thread_id }
      elseif event.type == "item.completed" and event.item.type == "agent_message" then
        return { answer = event.item.text }
      elseif event.type == "turn.failed" then
        return { error = event.error and event.error.message or "Codex turn failed" }
      elseif event.type == "turn.completed" then
        return { usage = event.usage }
      end
    end,
  }
end
```

[Codex](https://developers.openai.com/codex/noninteractive/) uses a read-only
sandbox for planning. Keep the sandbox option before the resume subcommand.
See [harnesses/codex.md](harnesses/codex.md) for sandbox, effort and network hints.

## Antigravity

Save as `commands/agy.lua`.

```lua
-- Encode a path inside both JSON and a single-quoted command argument.
local function git_permission()
  local dir = workspace and workspace.git_common_dir
  if not dir then return "" end
  local bytes = {}
  for i = 1, #dir do
    local b = dir:byte(i)
    assert(b >= 32 and b ~= 127 and b ~= 42, "unsafe Git directory for read_file")
    if b == 34 or b == 39 or b == 92 then
      bytes[i] = string.format("\\u%04x", b)
    else
      bytes[i] = dir:sub(i, i)
    end
  end
  return ',"permissions":{"allow":["read_file(.git)","read_file(' .. table.concat(bytes) .. ')"]}'
end

local function output(event)
  if type(event) ~= "table" then return { error = "Malformed Antigravity event" } end
  if event.event == "init" and event.conversation_id and event.conversation_id ~= "" then
    return { session_id = event.conversation_id }
  end
  if event.event ~= "result" then return end
  local r = event.result
  if type(r) ~= "table" then return { error = "Antigravity sent a malformed result" } end

  -- Headless approval requests can fail even on SUCCESS with exit code 0.
  local status = r.status or "unknown status"
  local reason = r.error
  if type(reason) == "table" then reason = reason.message end
  if type(reason) ~= "string" or reason == "" then reason = nil end
  local denied = {}
  for _, item in ipairs(r.denied_actions or {}) do
    if #denied == 4 then
      table.insert(denied, "and " .. (#r.denied_actions - 4) .. " more")
      break
    end
    local action = item.action or "tool"
    if item.display_name then action = action .. " (" .. item.display_name .. ")" end
    table.insert(denied, action)
  end
  if #denied > 0 then
    local message = "Antigravity denied " .. table.concat(denied, ", ")
    if status ~= "SUCCESS" then message = message .. " (" .. status .. ")" end
    return { error = message .. (reason and ": " .. reason or "") }
  end
  if status ~= "SUCCESS" then
    if status == "WAITING" then reason = reason or "headless runs cannot answer approval prompts" end
    if status == "TIMEOUT" or status == "TIMED_OUT" then
      reason = reason or "check the CLI's --print-timeout and retry the turn"
    end
    return { error = "Antigravity " .. status .. (reason and ": " .. reason or "") }
  end
  if not r.response or r.response == "" then
    return { error = "Antigravity returned an empty response (SUCCESS). "
      .. (reason or "Check stderr and headless tool permissions.") }
  end
  local id = r.conversation_id
  if id == "" then id = nil end
  return { session_id = id, answer = r.response, usage = r.usage }
end

return function(opts)
  check_options(opts, {
    name = "string", model = "string", mode = "string",
    instructions = "string", concurrency = "string",
  })
  local mode = opts.mode or "plan"
  assert(mode == "plan" or mode == "auto" or mode == "accept-edits")
  local base = "agy" .. (opts.model and " --model {model}" or "")
    .. " --input-format stream-json --output-format stream-json"
  local plan = base .. " --mode plan --sandbox"
  local settings = [[ --settings '{"toolPermission":"proceed-in-sandbox"]] .. git_permission() .. "}'"
  local command
  if mode == "plan" then
    command = plan .. settings
  else
    command = base .. " --disable-slash-commands --mode " .. mode .. " --sandbox" .. settings
  end
  return {
    name = opts.name,
    model = opts.model,
    command = command,
    resume = command .. " --conversation {session_id}",
    review_command = plan,
    concurrency = opts.concurrency or (mode == "plan" and "parallel" or "exclusive"),
    instructions = opts.instructions,
    input = function(prompt)
      return { event = "user", message = { content = prompt } }
    end,
    sample_events = {
      { event = "init", conversation_id = "test-1" },
      { event = "result", result = { status = "SUCCESS", response = "ok" } },
    },
    output = output,
  }
end
```

Use the default [plan mode](https://antigravity.google/docs/cli/modes/) for
planning, code review and security review. It expands `/plan`, so keep slash
commands enabled. Reserve `mode = "auto"` or `"accept-edits"` for builds.

- Launch and resume for `plan`, `auto` and `accept-edits` run with `--sandbox`
  and `proceed-in-sandbox` so `git diff` and sandboxed commands can run without
  an interactive approval. For read-only tasks, ask agents to leave files
  unchanged in the brief. The [terminal sandbox](https://antigravity.google/docs/sandbox/)
  can allow writes inside the checkout.
- In a linked worktree, verify that `--dry-run --verbose` shows both
  `read_file(.git)` and `read_file(.../.git)` matching
  `git rev-parse --path-format=absolute --git-common-dir`.
  [Workspace metadata](config.md#lua-runtime) supplies this path. Ordinary
  checkouts need no extra grant.
- `--review-plan` runs in a scratch directory with critique-only instructions
  and no `--settings` overrides.
- [Headless mode](https://antigravity.google/docs/cli/headless/) takes one
  JSON user event and emits a stream. Denied actions fail the turn even
  when the process exits 0 with `SUCCESS` or a partial answer. Check the
  [failure report](config.md#failed-calls) before deciding whether to retry.
- See [harnesses/agy.md](harnesses/agy.md) for mode trade-offs, permissions,
  linked-worktree details and troubleshooting.

## OpenCode

Save as `commands/opencode.lua`.

```lua
return function(opts)
  check_options(opts, {
    name = "string", model = "string", agent = "string", standalone = "boolean",
    instructions = "string", concurrency = "string",
  })
  local mode = opts.agent or "plan"
  assert(mode == "plan" or mode == "build")
  local flags = " --format json" .. (opts.model and " --model {model}" or "")
  local base = "opencode run --agent " .. mode .. (opts.standalone and " --standalone" or "") .. flags
  return {
    name = opts.name,
    model = opts.model,
    command = base,
    resume = base .. " --session {session_id}",
    review_command = "opencode run --agent plan --standalone" .. flags,
    review_files = {
      ["opencode.json"] = [[{"policies":[{"action":"tool.use","resource":"*","effect":"deny"}]}]],
    },
    concurrency = opts.concurrency or (mode == "build" and "exclusive" or "parallel"),
    instructions = opts.instructions,
    sample_events = {
      { type = "text", sessionID = "test-1", part = { text = "ok" } },
    },
    output = function(event)
      if event.type == "error" then
        local data = event.error and event.error.data
        return { error = data and data.message or "OpenCode failed" }
      elseif event.type == "text" then
        return { session_id = event.sessionID, answer = event.part.text }
      end
    end,
  }
end
```

Use an [OpenCode](https://opencode.ai/docs/cli/) version with standalone mode
and policy support. The temporary policy denies tool use during plan critiques.
The `agent` option below the task level selects OpenCode's native `plan` or
`build` mode. Use `name` to identify the agent in Cenacle. See
[harnesses/opencode.md](harnesses/opencode.md) for standalone, policy and model hints.

## Claude Code

Save as `commands/claude.lua`.

```lua
return function(opts)
  check_options(opts, { name = "string", model = "string", instructions = "string", concurrency = "string" })
  local base = "claude --print --output-format json --permission-mode plan"
    .. (opts.model and " --model {model}" or "")
  local command = base .. " --strict-mcp-config --tools Read,Glob,Grep"
  return {
    name = opts.name,
    model = opts.model,
    command = command,
    concurrency = opts.concurrency,
    resume = command .. " --resume {session_id}",
    review_command = base .. " --no-session-persistence --strict-mcp-config --tools ''",
    instructions = opts.instructions,
    sample_events = {
      { session_id = "test-1", result = "ok" },
    },
    output = function(event)
      if event.is_error then return { error = event.result or "Claude failed" } end
      return { session_id = event.session_id, answer = event.result, usage = event.usage }
    end,
  }
end
```

[Claude Code](https://code.claude.com/docs/en/cli-reference) returns a
single JSON result here. The critique command turns off tools and persistence.
See [harnesses/claude.md](harnesses/claude.md) for permission-mode and build hints.

## Adding a new CLI

Start from the provider's local headless help. Check how to read stdin, disable
edits, select a model, start a persistent turn and resume a specific ID. Collect
a synthetic success, failure and follow-up. Keep the option schema in sync
with the flags. Use synthetic session IDs in `sample_events`. Test input and
output hooks against a local stand-in.

For this hypothetical JSON protocol, save the module as `commands/notes.lua`.
Use `require("commands.notes"){ name = "editor", model = "small" }` in a task
array.

```lua
return function(opts)
  check_options(opts, { name = "string", model = "string", concurrency = "string" })
  local base = "notes --read-only --json --model {model}"
  return {
    name = opts.name,
    model = opts.model,
    command = base .. " start",
    concurrency = opts.concurrency,
    resume = base .. " reopen {session_id}",
    input = function(prompt) return { question = prompt } end,
    sample_events = {
      { started = { id = "test-1" } },
      { done = { text = "ok" } },
    },
    output = function(event)
      if event.failure then return { error = event.failure } end
      if event.started then return { session_id = event.started.id } end
      if event.done then return { answer = event.done.text } end
    end,
  }
end
```

For a text-only tool, return `{ name = "editor", command = "notes --print --read-only" }`.
Leave out `resume` until the tool returns a stable ID and can reopen it.
