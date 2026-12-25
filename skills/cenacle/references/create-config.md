# Configure Cenacle

## Before running `cenacle init`

1. Inspect `~/.config/cenacle/config.lua` and the nearest `.cenacle.lua` from
   the working directory through the Git root or home directory. Check the
   adjacent `harnesses/` directories. Preserve unrelated settings and modules.
   If an older YAML or JSONC file exists, follow the migration steps below.
2. Identify the calling harness, the participants the user wants for each
   task, their models, permissions and whether they need follow-up turns.
   Check installed commands with local help. Avoid paid calls during setup.
3. Read the relevant [harness recipes](harnesses.md). For personal setup,
   run `cenacle init` once. It creates `~/.config/cenacle/config.lua` and
   `~/.config/cenacle/harnesses/` with no participants. It refuses to
   overwrite an existing config. For project-only setup, create
   `.cenacle.lua` directly in the project root and skip `init`.
4. Copy only the chosen recipes into `harnesses/<name>.lua` beside the
   configuration. Adapt them to the installed versions. Fill in the task
   table, then run `cenacle validate` and preview it from the target project. Installing the skill
   leaves the user's personal config unchanged.

## Example config.lua

This example assumes all four modules are installed. Remove unused imports
and entries. Set model and effort on the factory call when the user requests
them. Leave out `build` unless the user wants a writer.

```lua
local codex = require("harnesses.codex")
local agy = require("harnesses.agy")
local opencode = require("harnesses.opencode")
local claude = require("harnesses.claude")

local function panel(instructions)
  return {
    codex = codex { instructions = instructions },
    agy = agy { instructions = instructions },
    opencode = opencode { instructions = instructions },
    claude = claude { instructions = instructions },
  }
end

return {
  plan = panel("You are an independent planner. Do not edit files. Propose steps, risks and verification checks."),
  review = panel("Review the code or diff for bugs, regressions and missing tests. Do not edit files."),
  build = {
    codex = codex { sandbox = "workspace-write" },
    opencode = opencode { agent = "build" },
  },
}
```

Every top-level key names a task type. Agents can be keyed by name or
listed in a dense array. In arrays, `name` defaults to the harness ID.
Use distinct names for variants. Names accept ASCII letters, digits,
underscores, dots and hyphens with no leading hyphen. Inline entries work
without any modules, for example
`return { research = { analyst = { command = "my-agent --read-only" } } }`.

## Project overrides

Cenacle merges by task type and agent name. A new entry replaces the entire
inherited entry, including hooks, permissions and resume settings. Omitted
entries survive. Use `false` to remove one. An empty table leaves inherited
agents intact.

```lua
local codex = require("harnesses.codex")
return {
  plan = { codex = codex { model = "gpt-6-luna", effort = "low" } },
  review = { agy = false },
}
```

Home configs load modules from their adjacent `harnesses/`. A project config
can use those modules or supply its own in the project's `harnesses/`.
Project modules win for project entries. They cannot change the modules
already used by home entries. With `--config FILE`, only that file and its
adjacent modules are visible.

## Entry fields

- `command` is the only required field. Supply the executable and all flags.
  Cenacle splits POSIX-quoted words and launches argv directly. Pipes,
  redirections and environment variables are literal arguments. Keep
  credentials out of commands and hooks.
- `harness` defaults to the executable filename. For a wrapper, set it to
  the underlying harness ID. `--from` excludes both the declared ID and
  executable names across the entry's commands, even with `--agent`.
- `instructions` optionally prefixes the brief. Keep planning and review
  read-only. Use native headless plan mode when available.
- `concurrency` defaults to `"parallel"`. Set `concurrency = "exclusive"` on
  any agent that needs to run alone, including a checkout editor or a
  read-only tool with a shared resource. If multiple agents remain after
  filtering and any is exclusive, Cenacle rejects the entire request.
  Use `--agent NAME` or one `--resume NAME=ID`. Separate CLI invocations
  are independent. Concurrency never changes harness permissions.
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

- Return `session_id` whenever the harness supplies it. It must stay consistent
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
message, with file, type, agent and field where available. Exit 1 means
errors. Exit 0 can include warnings. Fix Lua evaluation errors first, then
rerun to see any issues in the resulting entries.

- The command checks the configured executables for launch, resume and
  plan review without running them. Use absolute paths or executables on
  PATH for critiques because they run in a temporary directory.
- For a new factory, call `check_options(opts, { model = "string" })` with
  the full set of accepted keys and Lua types. It rejects unknown options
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
    helper = {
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
harness help and model list for supported flags and model IDs. Offline
validation cannot confirm provider access or predict live output.

## Runtime and verification

Use deterministic Lua. Config evaluation runs during preview and repeats
from the same source snapshot for each agent with hooks. Available helpers
are `assert`, `error`, `ipairs`, `next`, `pairs`, `select`, `tonumber`,
`tostring`, `type`, `string.{byte,char,format,len,lower,sub,upper}` and
`table.{concat,insert,remove,unpack}`. The restricted `require` loads only
`harnesses.<name>` from regular Lua files. No symlinks, native packages,
arbitrary file access, shell, network or dynamic loading are available
inside Lua. Each layer including its modules is limited to 1 MiB and 256
modules. Each VM has 32 MiB and two million Lua instructions. Harness
processes have no execution deadline.

Preview each configured task and continuation with the actual caller.

```sh
cenacle council --from codex --type plan --dry-run
cenacle council --from codex --type plan --resume claude=example-id --dry-run
cenacle council --from codex --review-plan --dry-run
cenacle council --from codex --type review --dry-run
cenacle council --from codex --type build --agent opencode --dry-run
```

Check the recipients, argv, instructions, scratch files, hook flags and
concurrency. Inspect the functions in the config or module source.
Preview evaluates the roster without invoking the configured hooks or
launching a harness. The selected commands can run arbitrary programs on
a real call. Check new protocols against a local stand-in first.

## Migrating YAML or JSONC

Keep the originals as backups. Create the corresponding Lua file manually
before previewing. Replace anchors with local functions or modules, move
hook bodies into `function(prompt)` and `function(event)`, and replace
agent removals with `false`. Preserve every model, flag and wrapper ID.
Use `build` for implementation. Check the home roster and every project
override. If a legacy file is present without its Lua replacement, automatic
discovery stops and identifies the file to migrate.
