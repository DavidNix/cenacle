# Command recipes

Copy each chosen block into the indicated file next to the [configuration](create-config.md).
Each module returns a Lua function. Calling it with an options table produces
one complete agent entry. The examples use read-only or planning modes by
default. Use trusted model identifiers and verify flags with the installed
CLI. Check both the initial and resumed argv after any change. In a task
array, pass `name` to each factory. The factory returns the name with the
command and hooks so the same module can supply multiple agents.

Each factory accepts `concurrency = "exclusive"` or `"parallel"`. The
Codex workspace-write and OpenCode build examples default to exclusive.
The other examples default to parallel. Each factory calls
`check_options(opts, schema)` before building its command. Keep the schema in
sync when adding options. Use Lua assertions for supported values or model
allowlists that you maintain locally. Each `sample_events` list represents
one synthetic successful response for `cenacle validate`. Keep these examples
free of secrets and real session IDs.

## commands/codex.lua

```lua
return function(opts)
  check_options(opts, {
    name = "string", model = "string", effort = "string", sandbox = "string",
    instructions = "string", concurrency = "string",
  })
  local sandbox = opts.sandbox or "read-only"
  assert(sandbox == "read-only" or sandbox == "workspace-write")
  local flags = (opts.model and " --model " .. opts.model or "")
             .. (opts.effort and " --effort " .. opts.effort or "")
  local base = "codex exec --color never --sandbox " .. sandbox
  return {
    name = opts.name,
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

## commands/agy.lua

```lua
return function(opts)
  check_options(opts, { name = "string", model = "string", instructions = "string", concurrency = "string" })
  local base = "agy" .. (opts.model and " --model " .. opts.model or "")
    .. " --input-format stream-json --output-format stream-json --disable-slash-commands --mode plan"
  local policy = [[ --settings '{"permissions":{"deny":["write_file(*)","command(*)","execute_url(*)","mcp(*)"]}}']]
  return {
    name = opts.name,
    command = base,
    resume = base .. " --conversation {session_id}",
    review_command = base .. policy,
    concurrency = opts.concurrency,
    instructions = opts.instructions,
    input = function(prompt)
      return { event = "user", message = { content = prompt } }
    end,
    sample_events = {
      { event = "init", conversation_id = "test-1" },
      { event = "result", result = { status = "SUCCESS", response = "ok" } },
    },
    output = function(event)
      if event.event == "init" then
        return { session_id = event.conversation_id }
      elseif event.event == "result" then
        local result = event.result
        if result.status ~= "SUCCESS" then
          return { error = result.error or "Antigravity failed" }
        end
        return { session_id = result.conversation_id, answer = result.response, usage = result.usage }
      end
    end,
  }
end
```

[Antigravity](https://antigravity.google/docs/cli/headless/) takes one JSON
user event and emits a stream. The critique command adds deny rules.

## commands/opencode.lua

```lua
return function(opts)
  check_options(opts, {
    name = "string", model = "string", agent = "string", standalone = "boolean",
    instructions = "string", concurrency = "string",
  })
  local mode = opts.agent or "plan"
  assert(mode == "plan" or mode == "build")
  local flags = " --format json" .. (opts.model and " --model '" .. opts.model .. "'" or "")
  local base = "opencode run --agent " .. mode .. (opts.standalone and " --standalone" or "") .. flags
  return {
    name = opts.name,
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
`build` mode. Use `name` to identify the agent in Cenacle.

## commands/claude.lua

```lua
return function(opts)
  check_options(opts, { name = "string", model = "string", instructions = "string", concurrency = "string" })
  local base = "claude --print --output-format json --permission-mode plan"
    .. (opts.model and " --model " .. opts.model or "")
  local command = base .. " --strict-mcp-config --tools Read,Glob,Grep"
  return {
    name = opts.name,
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

## Add another command

Start from the provider's local headless help. Check how to read stdin, disable
edits, select a model, start a persistent turn and resume a specific ID. Collect
a small synthetic or recorded success, failure and follow-up. Test the hooks
against a local stand-in. For a hypothetical JSON protocol, save the following
as `commands/notes.lua` and use `require("commands.notes"){ name = "editor", model = "small" }`.

```lua
return function(opts)
  check_options(opts, { name = "string", model = "string", concurrency = "string" })
  local base = string.format("notes --read-only --json --model %s", opts.model)
  return {
    name = opts.name,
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
