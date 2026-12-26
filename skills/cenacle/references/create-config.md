# Configure Cenacle

## Before running `cenacle init`

1. Inspect `~/.config/cenacle/config.lua` and the nearest `.cenacle.lua` from
   the working directory through the Git root or home directory. Check the
   adjacent `commands/` directories. Preserve unrelated settings and modules.
   For existing installations, see [migration](#migration).
2. Identify the calling agent and the agents the user wants for each task.
   Choose stable names, models and permissions. Determine which tasks need
   follow-up turns. Check installed commands with local help. Avoid paid
   calls during setup.
3. For new personal defaults, run `cenacle init` once. It creates
   `~/.config/cenacle/config.lua` and `~/.config/cenacle/commands/` with no
   participants. It refuses to overwrite an existing config. For project-only
   setup, create `.cenacle.lua` directly in the project root and skip `init`.
4. Define complete commands inline or copy the chosen [command recipes](commands.md)
   into `commands/<cli>.lua` beside the config. Adapt the flags to installed
   versions. Put the task lists in the config, then run `cenacle validate` and
   preview the selections. Installing the skill leaves personal settings alone.

## Example config.lua

Use one array per task. Each element is an agent with a name and a complete
invocation. This example uses three command modules. Replace the illustrative
model IDs with available ones and omit any unrequested tasks or agents.

```lua
local opencode = require("commands.opencode")
local codex = require("commands.codex")
local agy = require("commands.agy")

local deepseek = opencode { name = "deepseek", model = "provider/deepseek" }
local helium = agy { name = "helium", model = "gemini-helium-low" }
local luna = codex { name = "luna", model = "gpt-6-luna" }

return {
  plan = { deepseek, helium, luna },
  review = { deepseek, helium, luna },
  build = {
    codex {
      name = "luna", model = "gpt-6-luna",
      sandbox = "workspace-write", concurrency = "exclusive",
    },
    opencode {
      name = "deepseek", model = "provider/deepseek",
      agent = "build", concurrency = "exclusive",
    },
  },
}
```

An agent can have different commands for each task. Here `luna` can write
only for `build`. The `agent = "build"` option sets OpenCode's native mode.
Cenacle identifies that builder as `deepseek`. With `--from helium` both
builders are eligible, so explicitly choose one with `--agent luna` or
`--agent deepseek`. With `--from deepseek` only `luna` remains.

Use the same name across tasks for the same agent. Give different models
on the same CLI distinct names. `--from` matches names exactly, even when
`--agent` or `--resume` is present. It never compares executable filenames,
module names or model IDs. List every agent you need to exclude.

Every top-level key is a task type. For a custom task with no modules,
use `return { research = { { name = "analyst", command = "my-agent --read-only" } } }`.
Keep each array dense and each name unique within its task. Names accept
ASCII letters, digits, underscores, dots and hyphens with no leading hyphen.

## Project overrides

Cenacle merges by task type and agent name, regardless of array position.
A project entry replaces the entire inherited entry, including hooks,
permissions and resume settings. Omitting an agent preserves it. An empty
table also preserves inherited agents. In `.cenacle.lua` the following
changes only Luna's planning command and removes Helium from code review.

```lua
local codex = require("commands.codex")
return {
  plan = { codex { name = "luna", model = "gpt-6-luna", effort = "low" } },
  review = { helium = false },
}
```

For removals, use a keyed table with `false`. Keyed entries such as
`review = { luna = codex { model = "gpt-6-luna" }, helium = false }` also
work. The key supplies the name. Omit `name` in that form. Use a single format per task in
each file. Mixing array entries with keyed entries causes an error.

Home configs load modules from their adjacent `commands/`. A project config
can use those modules or supply its own in the project's `commands/`.
Project modules win for project entries. They cannot change the modules
already used by home entries. With `--config FILE`, only that file and its
adjacent modules are visible.

## Entry fields

- `name` identifies the agent for selection, exclusion, session lookup and
  results. It is required in arrays, including for a task with one agent.
- `command` is the complete executable and all flags. Cenacle splits
  POSIX-quoted words and launches argv directly. Pipes, redirections and
  environment variables are literal arguments. Keep credentials out of
  commands and hooks.
- `instructions` optionally prefixes the brief. Keep planning and review
  read-only. Use native headless plan mode when available.
- `concurrency` defaults to `"parallel"`. Set `concurrency = "exclusive"` on
  any agent that needs to run alone, including a checkout editor or a
  read-only tool with a shared resource. If multiple agents remain after
  filtering and any is exclusive, Cenacle rejects the entire request.
  Use `--agent NAME` or one `--resume NAME=ID`. Separate CLI invocations
  are independent. Concurrency never changes command permissions.
  Replace legacy `writes = true` with `concurrency = "exclusive"` and
  remove `writes = false`.
- `resume` is a complete command with exactly one standalone `{session_id}`
  argument. Match the model, permissions and output protocol of `command`.
  Keep session storage enabled. Never guess the latest ID.
- `review_command` optionally replaces the command for a fresh plan critique
  outside the checkout. Keep the same input and output protocol. Use
  `review_files` to supply plain filenames and their text for that temporary
  directory. See the OpenCode policy in the recipes.

## Input and output functions

Without hooks, stdin and stdout are plain text. Use real Lua functions for
structured protocols. One agent's hooks share their captured variables for
one turn. Other agents have independent VMs.

| Hook | Receives | Returns |
| --- | --- | --- |
| `input(prompt)` | Full prompt including instructions | A string verbatim or a table sent as one JSON line |
| `output(event)` | Each decoded JSON value in stdout order | `nil` to ignore, or a table with fields below |

- Return `session_id` whenever the CLI supplies it. It must stay consistent
  across events and match the requested ID on resume. Use 1–256 ASCII letters,
  digits, underscores, dots or hyphens with no leading hyphen.
- Return `answer` for the final message. Cenacle keeps the last answer string.
  For deltas, accumulate them in a local variable captured by the hook and
  return the assembled string on completion.
- Return `error` for a failed turn. An error fails that agent even after an
  earlier answer. Optional `usage` passes through the latest usage value.
- Configure stdout to emit a single JSON document or a stream of JSON values.
  Arrays are one-based in Lua. JSON null becomes nil. An empty returned table
  represents an object. Avoid sparse or mixed-key arrays.

## Validate offline

Run `cenacle validate` for the merged configuration or `cenacle validate
--config FILE` for a standalone file. No `--from` or task selection is
required. Read `diagnostics` on stdout. Each issue has a severity, code and
message, with file, type, agent, one-based array `index` and field where
available. Exit 1 means errors. Exit 0 can include warnings. Fix Lua
evaluation errors first, then rerun to see issues in the resulting entries.

- The command checks the configured executables for launch, resume and
  plan review without running them. Use absolute paths or executables on
  PATH for critiques because they run in a temporary directory.
- For a new factory, call
  `check_options(opts, { name = "string", model = "string" })` with the full
  set of accepted keys and Lua types. It rejects unknown options
  and wrong types. Custom factories must opt in. Check allowed values
  with assertions in the factory.
- The validator passes `"Cenacle validation"` to each input function.
  Give output hooks a nonempty `sample_events` array containing one
  synthetic successful turn. The normal decoder must produce an answer
  and, for resumable agents, a stable ID. Omitted samples produce an
  `output_untested` warning. Live councils ignore the samples.

```lua
return {
  research = {
    {
      name = "helper",
      command = "my-agent start --json",
      resume = "my-agent continue --json {session_id}",
      output = function(event)
        if event.id then return { session_id = event.id } end
        if event.text then return { answer = event.text } end
      end,
      sample_events = { { id = "example-1" }, { text = "ok" } },
    },
  },
}
```

Read `unchecked` for what still needs verification. Check the installed
CLI help and model list for supported flags and model IDs. Offline
validation cannot confirm provider access or predict live output.

## Runtime and verification

Use deterministic Lua. Config evaluation runs during preview and repeats
from the same source snapshot for each agent with hooks. Available helpers
are `assert`, `error`, `ipairs`, `next`, `pairs`, `select`, `tonumber`,
`tostring`, `type`, `string.{byte,char,format,len,lower,sub,upper}` and
`table.{concat,insert,remove,unpack}`. The restricted `require` loads only
`commands.<name>` from regular Lua files. No symlinks, native packages,
arbitrary file access, shell, network or dynamic loading are available
inside Lua. Each layer including its modules is limited to 1 MiB and 256
modules. Each VM has 32 MiB and two million Lua instructions. Agent
processes have no execution deadline.

Preview each configured task and continuation with the actual caller.

```sh
cenacle council --from helium --type plan --dry-run
cenacle council --from helium --type plan --resume deepseek=example-id --dry-run
cenacle council --from helium --review-plan --dry-run
cenacle council --from helium --type review --dry-run
cenacle council --from helium --type build --agent luna --dry-run
```

Check the recipients, argv, instructions, scratch files, hook flags and
concurrency. Inspect the functions in the config or module source.
Preview evaluates the roster without invoking the configured hooks or
launching a process. The selected commands can run arbitrary programs on
a real call. Check new protocols against a local stand-in first.

## Migration

### Earlier Lua configs

Move reusable modules from `harnesses/` to `commands/` beside each config.
Change imports to `require("commands.<cli>")`. In each factory, accept
`name = "string"` in `check_options` and return `name = opts.name` alongside
the command. Preserve custom flags and hooks. Give each array entry a name
and remove any `harness` field. Keyed entries can keep their existing keys.

Review `--from`, `CENACLE_FROM`, `--agent` and `--resume` in scripts. Replace
old executable-based exclusions with the exact agent names. JSON consumers
should read `excluded_agents` in place of `excluded_harnesses` and use each
key under `agents` as the identity. The per-result `harness` field is gone.
Validate and preview from each project before dispatching.

### Migrating YAML or JSONC

Keep the originals as backups. Create the corresponding Lua file manually
before previewing. Replace anchors with local functions or modules, move
hook bodies into `function(prompt)` and `function(event)`, and replace
agent removals with `false`. Preserve models, flags and wrapper
commands. Assign stable agent names. Use `build` for implementation.
Check the home roster and every project override. If a legacy file is
present without its Lua replacement, automatic discovery stops and identifies
the file to migrate.
