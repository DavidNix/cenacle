# Configuration

## Quick start

Run `cenacle validate` from the target project to see the files and agents
in use. It starts no agents. If no config exists, start with
[initialization](#initializing-configuration).

| Goal | Start here |
| --- | --- |
| Set up a new roster | [Example configuration](#example-configuration), [command recipes](commands.md) and per-CLI guides under `references/harnesses/` |
| Change a project without affecting others | [Locations](#configuration-locations-and-precedence) and [project overrides](#project-overrides) |
| Add a task or agent | [Task types](#task-types), [agent definitions](#defining-agents) and [agent selection](#agent-selection) |
| Use a skill or prompt for a task | [Parent guidance](#parent-guidance) |
| Run several tasks together | [Concurrent tasks](#concurrent-tasks) |
| Switch models for one request | [Model overrides](#model-overrides) |
| Configure execution | [Concurrency](#concurrency), [commands](#commands-and-arguments) and [modules](#reusable-command-modules) |
| Continue a conversation | [Sessions](#session-continuity) and [Lua hooks](#lua-input-and-output-hooks) |
| Run Cenacle from a restricted terminal | [Parent sandbox](#parent-sandbox) |
| Check or repair a setup | [Validation](#validation), [troubleshooting](#troubleshooting) and [migration](#migration) |

## Configuration locations and precedence

1. Cenacle loads personal defaults from `~/.config/cenacle/config.lua` when present.
2. Starting in the working directory, it looks for the nearest `.cenacle.lua`.
   The search includes the Git root or home directory and stops there.
   [Project overrides](#project-overrides) merge by task type and agent name.

Either file works alone. Pass `--config FILE` to `validate` or `council` to
load only that file and its adjacent `commands/` directory. This also
bypasses discovery of the home and project files.

## Initializing configuration

1. Inspect existing files and adjacent `commands/` directories. Preserve
   unrelated settings. For older formats, follow [migration](#migration).
2. Identify the requested tasks, participants, models,
   permissions and need for follow-up turns. Check installed CLI help and
   available model IDs. Avoid paid calls during setup.
3. For new personal defaults, run `cenacle init` once. It creates
   `~/.config/cenacle/config.lua` with empty `plan`, `review` and `build`
   tables plus an empty `commands/` directory. It refuses to overwrite an
   existing config. For project-only setup, create `.cenacle.lua` in the
   project root and skip `init`.
4. Write only the requested entries. Define complete commands inline or
   copy the required [command recipes](commands.md) into `commands/` beside
   the file. Check the matching guide under `references/harnesses/`
   ([agy](harnesses/agy.md), [codex](harnesses/codex.md),
   [opencode](harnesses/opencode.md), [claude](harnesses/claude.md)) and adapt
   flags to the installed versions.
5. [Validate and preview](#validation) from the target project.
   For setup-only requests, report the paths, validation findings and
   preview results, then stop before dispatching any agents.

## Example configuration

Save this in `config.lua` or `.cenacle.lua` after installing the three modules
used below. Substitute available model IDs and omit unrequested agents or tasks.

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

## Task types

Each top-level key defines a task. List its agents in a dense Lua array,
either directly or under `agents` when adding parent guidance.
`council` defaults to `review`. Use `--type plan` to draft a plan and
`--review-plan` to critique an existing one with the same planners.
Use `--type build` for requested edits. Custom keys work with `--type NAME`
without changes to Cenacle.

## Parent guidance

To reuse a skill, name it once on the task. This example uses the parent's
installed `code-review` skill whenever the user asks Cenacle for a code review.
No prompt is required.

```lua
local codex = require("commands.codex")
local agy = require("commands.agy")
local luna = codex { name = "luna" }
local helium = agy { name = "helium" }

return {
  plan = { luna, helium },
  review = {
    skills = { "code-review" },
    agents = { luna, helium },
  },
}
```

Use either or both optional fields alongside `agents`.

- `skills` is an ordered list of unique installed skill names. Use plain
  names such as `code-review` or qualified names such as `team:api-check`.
  Use names only. Paths and URLs are invalid.
- `prompt` is a nonempty string of additional guidance for the parent, such
  as `prompt = "Focus on concurrent reservations and failed payments."`.
  Use the same form for a task with a prompt alone.

The parent previews every dispatch, including continuations. The JSON shows
the selected task's guidance once at the top level. `--review-plan` selects
`plan` guidance and remains critique-only. The parent reads available skills
as references and includes the relevant criteria and response format in the
brief. Report unavailable skills. Verify project guidance fits the user's
request before acting on it.

Cenacle never looks up skills, sends these fields to children or includes
them in execution reports. A script that skips the preview supplies its own
complete brief. To prefix one agent's input directly, use `instructions`.

## Defining agents

Each array entry needs a `name` and a complete `command`. For a plain-text
CLI, an inline entry is enough. This adds a custom `research` task.

```lua
return {
  research = { { name = "analyst", command = "my-agent --read-only" } },
}
```

Reuse a local variable across tasks when the whole entry is identical.
For different permissions or commands, create a separate entry with the
same name. In the example, `luna` has write access only for `build`.
OpenCode's `agent = "build"` selects its native mode. The Cenacle agent
name remains `deepseek`.

## Agent selection

Names must be unique within each task in a file. Use ASCII letters, digits,
underscores, dots and hyphens with no leading hyphen. Give models that share
a CLI distinct names to select or resume them independently.

Each task starts with its full roster. The parent needs no agent name.
Cenacle matches exact names, even when the parent uses the same CLI or model.

| Selection | Example |
| --- | --- |
| All reviewers | `cenacle council --type review --dry-run` |
| Only Luna and Helium | `cenacle council --type review --agent luna --agent helium --dry-run` |
| Continue Helium's review | `cenacle council --type review --resume helium=ID --dry-run` |

To skip a reviewer, preview the full roster first. For example, to skip
DeepSeek in the [example configuration](#example-configuration), preview
and run with `--agent luna --agent helium`. If no names remain, stop.
Omitting `--agent` on a fresh request would select everyone again. Unknown
or duplicate targets fail the whole request before launch.

## Concurrent tasks

Define each task as usual. This example uses the same two agents for code
review and security review. Replace the example model IDs with available
ones. The named skills are optional instructions on the parent's machine.

```lua
local codex = require("commands.codex")
local agy = require("commands.agy")
local astra = codex { name = "astra", model = "gpt-6.3-astra" }
local neon = agy { name = "neon", model = "gemini-4-neon-xhigh" }

return {
  review = { skills = { "code-review" }, agents = { astra, neon } },
  security = { skills = { "security-review" }, agents = { astra, neon } },
}
```

Repeat `--type` once for each distinct task. Each reviewer gets a separate
session for each task, for a total of four calls in this example.

```sh
cenacle council --type review --type security --dry-run
```

```json
{
  "tasks": {
    "review": { "skills": ["code-review"], "agents": ["astra", "neon"] },
    "security": { "skills": ["security-review"], "agents": ["astra", "neon"] }
  }
}
```

Read each task's guidance separately. Send a JSON object on stdin with
exactly one nonempty string per requested type. Use a JSON encoder for
multiline briefs. Include the relevant evidence in each brief.

```sh
cenacle council --type review --type security - <<'JSON'
{
  "review": "Review this change for regressions. The cache now keys entries by user ID alone.",
  "security": "Check tenant isolation. The cache now keys entries by user ID alone, and IDs repeat across tenants."
}
JSON
```

With multiple types, qualify `--agent`, `--model` and `--resume` targets,
even unique names. Each type without an explicit selection uses its full roster.
The order of flags does not affect which task a target belongs to.

| Flag | Effect |
| --- | --- |
| `--agent review:neon` | Select only Neon for review. Other types keep their own selections. |
| `--model security:neon=MODEL` | Override only the selected security agent's model. |
| `--resume review:neon=ID` | Resume only the named sessions within review. Other types start fresh unless resumed. |

Repeat `--agent`, `--model` or `--resume` for distinct targets within a task.
Within a type, `--resume` conflicts with `--agent` and
plan critique. For a critique alongside other tasks, include `--type plan`
and `--review-plan`. Only the plan task runs in critique mode.

Read `tasks.<type>.agents.<name>` in the execution report, including on
exit 1. Store each returned ID with its type and name in the conversation.
Preview follow-ups with the original type and agent for each ID.

```sh
cenacle council --type review --type security \
  --resume review:neon=review-123 --resume security:neon=security-456 --dry-run
```

With one task, shorthand names still work. Supply plain text and read the
usual top-level `agents` field.

## Concurrency

Agents default to `concurrency = "parallel"`. Set `concurrency = "exclusive"`
for any agent that needs to run alone, including an editor or a read-only
tool with a shared resource. Each selected type and agent pair counts as one
call, even if another type uses the same agent. If any selected agent is
exclusive, it must be the only call in the entire invocation. Cenacle
rejects conflicts before starting any process.

In the example, `--type build` selects two exclusive builders and fails.
Use `--type build --agent luna` to choose one. Resume exclusive agents
individually. Separate CLI calls have no shared lock. Command flags
determine permissions.

## Commands and arguments

- `command` contains the executable and all flags. Cenacle splits POSIX-quoted
  words and launches argv directly. Pipes, redirections and environment
  variables stay literal. Keep credentials out of commands and hooks.
- `instructions` optionally prefixes the brief. Use native headless plan mode
  when available, otherwise a read-only sandbox with planning instructions.
  Keep code reviews read-only.
- `review_command` optionally replaces `command` for an isolated plan critique.
  Use the same input and output protocol. `review_files` maps simple filenames
  to text for the temporary directory. See the [OpenCode recipe](commands.md#opencode).
  The critique uses Cenacle's critique instructions in place of `instructions`.

## Model overrides

Pass `--model NAME=MODEL` once per selected agent you want to change.
Use an available model ID for that agent. For example, with the example
roster, preview a different model for DeepSeek while Luna keeps its default.

```sh
cenacle council --type review --model deepseek=provider/large --dry-run
```

Selection happens first. Unknown, unselected and duplicate names
fail before any agent starts. Keep the same flags for execution. Repeat
the override on each `--resume` to continue with that model. Check the
CLI's support for switching models mid-session.

The [command recipes](commands.md) enable overrides when you set `model`.
For a custom CLI, return the default and put `{model}` where the CLI takes
its model ID. Your CLI can use any flag or a positional argument.

```lua
return {
  review = {
    { name = "critic", model = "small", command = "my-agent --engine {model}" },
  },
}
```

Use one standalone `{model}` argument after the executable in each command
that supports switching, including `review_command` and `resume`. A command
without the placeholder stays fixed and rejects overrides. A placeholder
requires a default. Cenacle substitutes one argument after splitting the
command. Model IDs can contain `/`, `#` and internal spaces. Avoid leading
hyphens, surrounding whitespace, control characters and reserved placeholders.

For older modules, replace concatenation of `opts.model` into flags with
`" --model {model}"` and return `model = opts.model` alongside `name`.
Keep the flag conditional if the default is optional. Preserve custom flags
and hooks. Run `cenacle validate` and check `--dry-run --verbose` for the
resolved arguments. Neither command checks model availability.

## Session continuity

Make `command` start a new session. For code review, keep the launch
read-only and give reviewers the diff or revision range, requirements and
criteria. Omit the parent conversation and prior findings. Avoid commands
that pick up the latest conversation automatically.

Set `resume` to a complete command containing exactly one standalone
`{session_id}` argument. Match the launch model, permissions and output
protocol. Enable native session storage and supply an `output` hook that
returns the session ID.

Keep the returned ID with the project, task and agent name in the parent
conversation. Pass `--resume NAME=ID` for each returning agent. Only those
agents run. Use the exact ID from the previous response. A missing or
changed ID fails the turn. Plan critiques always start fresh, reject
`--resume` and omit session IDs.

## Lua input and output hooks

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

Here is a complete example for a hypothetical CLI that emits JSON events.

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

## Reusable command modules

Save a factory in `commands/<cli>.lua` beside the config. Import it with
`require("commands.<cli>")`. One factory can produce multiple named entries.
See [command recipes](commands.md) for complete implementations and guidance
on adding another CLI.

Call `check_options(opts, { name = "string", model = "string" })` with all
accepted keys and Lua types. It rejects unknown options and wrong types.
Custom factories must opt in. Check allowed values with Lua assertions.
Return `name = opts.name` alongside the complete command and hooks.

### Lua runtime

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

In a registered linked Git worktree, `workspace.git_common_dir` provides
the absolute path to the shared `.git` directory. Cenacle checks the nearest
`.git` file, the `worktrees/<name>` registration and its path back to the
checkout. The field is nil for ordinary checkouts, unsupported layouts or
invalid registrations. The path alone grants no access. Use it only in a
trusted recipe that needs to read shared Git metadata. Older binaries
without this field need updating for the linked-worktree recipe.

## Project overrides

Cenacle merges entries by task type and agent name, regardless of array
position. A project entry replaces the entire inherited entry, including
hooks, permissions and resume settings. Omitted names survive. An empty
table preserves all inherited agents.

This `.cenacle.lua` changes only Luna's planning command and removes Helium
from code review.

```lua
local codex = require("commands.codex")
return {
  plan = { codex { name = "luna", model = "gpt-6-luna", effort = "low" } },
  review = { helium = false },
}
```

To remove an agent, use a keyed table with `false`. To replace another agent
in that same task, use its name as the key too, for example
`review = { luna = codex { model = "gpt-6-luna" }, helium = false }`.
Omit `name` in the keyed form. Mixing array entries and string keys within
one task in a file causes an error.

A project can import home modules or supply its own in an adjacent
`commands/` directory. Local modules take precedence for project entries
only. Home entries keep their original commands and hooks.

Task guidance merges independently of the agents. Omitted fields retain
their home values. A project `skills` list replaces the entire home list.
Use `skills = {}` to clear it and `prompt = false` to clear the prompt.
To change only guidance, leave `agents` empty, for example
`return { review = { skills = { "code-review" }, agents = {} } }`.

## Validation

Run `cenacle validate` for the merged roster or `cenacle validate --config FILE`
for one isolated configuration. Read the JSON on stdout even on exit 1.
Check `files`, `types` and `diagnostics`. Each issue includes a severity, code
and message. The file, task type, agent, one-based array `index` and field
appear when available. Exit 1 means errors. Exit 0 can include warnings.

Validation checks executable paths and permissions without launching agents.
It passes `"Cenacle validation"` to input hooks. Give each output hook a
nonempty `sample_events` array for one synthetic successful turn. The decoder
must produce an answer and, for resumable agents, a stable ID. Live councils
ignore the samples. Check `unchecked` for flags, model availability,
authentication and responses that need separate verification.
When a task references skills, `unchecked` also lists `skill_availability`.
Only the parent can verify which skills it can access.

### Request validation

Preview each task and continuation with the intended selections. Both preview
formats check config structure, selection, model overrides, concurrency, resume
support and session ID syntax. They skip executable checks and hook calls.
They cannot confirm that a session exists. Try these checks with the example roster.

```sh
cenacle council --type plan --dry-run
cenacle council --type plan --resume deepseek=example-id --dry-run
cenacle council --review-plan --dry-run
cenacle council --type review --dry-run
cenacle council --type build --agent luna --dry-run
```

For one type the default JSON contains `type`, a list of selected names in
`agents` and any [parent guidance](#parent-guidance). With [concurrent
tasks](#concurrent-tasks), check `agents` and guidance under each type in
`tasks`. If selection fails, read stderr and fix the request before dispatching.

For setup and debugging, add `--verbose` to the preview.

```sh
cenacle council --type plan --dry-run --verbose
```

This returns the detailed report with `agents` keyed by name. Inspect the
resolved argv, instructions, scratch files, hook flags and concurrency.
Check the Lua functions in the source. Actual commands can run arbitrary
programs. Test new protocols with a local stand-in.

## Troubleshooting

### Parent sandbox

If preview cannot read `~/.config/cenacle/config.lua` or `commands/`, check
the parent terminal's file access, including symlink targets in a dotfiles
checkout. A successful preview starts no children. If several CLIs then
fail to read credentials, save sessions, bind a local listener or reach
their providers, check the parent's restrictions before changing child flags.

Run `cenacle council` directly so the parent's approval rules can match it.
Before granting persistent access, inspect [project overrides](#project-overrides)
and `--dry-run --verbose`. Even a familiar name can launch a different
program. Only change user settings when requested.

- **Antigravity** — In `~/.gemini/antigravity-cli/settings.json`,
  `permissions.allow` can include `command(cenacle)` and
  `read_file(/absolute/path/to/.config/cenacle/*)`. Substitute the actual
  home path. In `~/.gemini/config/GEMINI.md`, remind the parent to use
  `BypassSandbox: true` for every `cenacle council` call, including dry runs.
- **Codex** — A file such as `~/.codex/rules/shared.rules` can contain
  `prefix_rule(pattern=["cenacle"], decision="allow")`. This covers all
  Cenacle subcommands. For narrower access use `["cenacle", "council"]`.

Command approval alone does not authorize sharing project data. If Codex
automatic review blocks a brief, check the user's `[auto_review]` policy in
`~/.codex/config.toml`. For a trusted roster, the user can add guidance like
the following while preserving existing protections. Confirm the scope of
trust before extending it to future roster changes.

> When I request Cenacle, the agents, models and providers selected for that
> task may receive the minimum project context needed to complete it. Keep
> credentials, secrets, private customer data and sensitive personal data
> out of briefs. Evaluate other destinations and side effects separately.

For a tool denial inside a running child, check [failed calls](#failed-calls)
and the child's [agy](harnesses/agy.md) or [Codex](harnesses/codex.md) settings.

### Configuration errors

| Symptom | What to check |
| --- | --- |
| `config_discovery` | Check the working directory, any explicit `--config` path and legacy files. Initialize only when the desired config is missing. |
| `no_agents` | Check `files` and populate the empty task lists created by `init`. |
| `invalid_config` | Fix the first Lua or factory error and validate again. Check module paths, spelling and option types. |
| `invalid_task` | Check the named task field. Put the roster under `agents`, use a list of distinct names for `skills` and a string for `prompt`. |
| `invalid_entry` | Inspect the reported task and index. Check unique names, full commands and supported fields. |
| `executable_unavailable` | Check execute permissions and `PATH`. Isolated critiques need an absolute path or a program on an absolute `PATH` entry. |
| `output_untested` or `invalid_output` | Add or correct `sample_events` and verify the answer and session ID against the CLI's event format. |
| No eligible agents | Check `types` in `cenacle validate` for the exact task and agent names. Confirm the roster has entries. |
| Several agents selected with an exclusive agent | Choose one with `--agent NAME` or resume it separately. |

### Failed calls

On exit 1, read each failed agent's `error` and `diagnostics`. Keep successful
siblings. If there is no report, check Cenacle's own stderr.

- `stage` identifies setup, input, process launch or supervision, exit, or
  output decoding. Check `program`, optional `model`, `elapsed_ms`, `isolated`
  and `resumed` against the intended call. Preview the same selection with
  `--dry-run --verbose` to inspect arguments.
- After a completed process, compare `exit_code` (null for a signal),
  `stdout_bytes` and `stderr_bytes`. An exit code of zero can still mean a
  failed turn. `stderr_tail` keeps up to 12 nonempty lines from the last
  4 KiB. Check `stderr_truncated` before assuming those lines tell the whole
  story. Redaction is best effort. Keep secrets and private logs out of reports.

| Symptom | Next check |
| --- | --- |
| `Antigravity denied command (Bash)` | Headless calls cannot approve prompts. Check the [recipe](commands.md#antigravity), [harnesses/agy.md](harnesses/agy.md), sandbox availability and shared Git path. Keep plan critiques tool-free. |
| Timeout or exit 124 | Check the agent's deadline (such as `agy --print-timeout`) and any outer wrapper. Cenacle waits indefinitely. Confirm whether the previous turn finished before retrying. |
| Empty response or no answer from the output hook | Check stderr, denied tools, the final event and the recipe's output format. An incomplete review cannot establish that there are no findings. |
| `listen tcp ... bind: operation not permitted` | The CLI could not start its local listener. Check the host's loopback permissions before investigating authentication or model access. |

## Migration

Remove `--from` and `CENACLE_FROM` from scripts. Preview the full roster
and repeat `--agent NAME` for the agents you want. Reports identify
participants by the keys under `agents`.

Replace legacy `writes = true` with `concurrency = "exclusive"` and remove
`writes = false`. Check permissions in the command itself.

### Earlier Lua configs

Move reusable modules from `harnesses/` to `commands/` beside each config.
Change imports to `require("commands.<cli>")`. In each factory, accept
`name = "string"` in `check_options` and return `name = opts.name` alongside
the command. Preserve custom flags and hooks. Give each array entry a name
and remove any `harness` field. Keyed entries can keep their existing keys.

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
