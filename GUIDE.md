# Cenacle user guide

Cenacle lets your coding agent ask other headless CLIs for help. The parent
chooses the task, evaluates the answers and decides who to consult again.

```text
$cenacle plan the database migration
$cenacle ask the same planners to reconsider the rollback strategy
```

Each selected task and agent pair runs in its own process. Each CLI stores its own
conversation. The parent keeps the returned session IDs and can resume any
subset in another call. Cenacle has no session database, graph or automatic
routing. The project is inspired by [Jam Session](https://jamsession.jamon.dev/).

## Install

Build with Rust, Cargo, a C compiler and the development files for Lua
5.4 or 5.5. On macOS use `brew install lua`. On Debian or Ubuntu install
`build-essential liblua5.4-dev`. For a nonstandard prefix set `LUA_DIR`
to the directory containing `include` and `lib`. The CLI runs Lua in-process.

### Install the CLI

With [Mise](https://mise.jdx.dev/), run these commands from the checkout.
`mise install` sets up the Rust and Node.js versions pinned in
[`mise.toml`](mise.toml) and [`mise.lock`](mise.lock). The separate
`install` task builds Cenacle and installs it in Cargo's bin directory.

```sh
mise trust
mise install
mise run install
cenacle --version
```

Make sure Cargo's bin directory (usually `~/.cargo/bin`) is on your `PATH`.
Without Mise, run `cargo install --locked --path .` and install Node.js
and npm separately.

### Install the skill

Use the [Skills CLI](https://github.com/vercel-labs/skills) to install the
[cenacle skill](skills/cenacle/SKILL.md) for the parent agent.

```sh
npx skills add . --list
npx skills add . --skill cenacle --agent codex -g
```

For Claude Code, replace `codex` with `claude-code`. For a single project,
omit `-g` and run `npx skills add /path/to/cenacle --skill cenacle --agent codex`
in the project. The skill invocation is `$cenacle` in Codex and `/cenacle` in
Claude Code. The CLI subcommand remains `cenacle council`.

## Configure the participants

Ask `$cenacle initialize my config` and specify the agents, tasks and models
you want. For manual setup, follow the
[configuration guide](skills/cenacle/references/config.md).

1. Run `cenacle init` for new personal settings. It creates
   `~/.config/cenacle/config.lua` with empty `plan`, `review` and `build`
   tables and an empty `commands/` directory. It refuses to overwrite an
   existing configuration.
2. Define commands inline or copy the [command recipes](skills/cenacle/references/commands.md)
   you need into `commands/`. The skill includes examples for Codex,
   Antigravity, OpenCode and Claude Code. All CLI choices, flags and output
   formats live in Lua. You can add another CLI through configuration alone.
3. List the agents for each task in `config.lua`. Run `cenacle validate`
   and preview the participants with `cenacle council --type plan --dry-run`.

Here `deepseek` and `local_model` both use OpenCode. Each has a separate
name, model and conversation. Replace the example model IDs with ones
available in your environment.

```lua
local opencode = require("commands.opencode")
local codex = require("commands.codex")
local agy = require("commands.agy")

local deepseek = opencode { name = "deepseek", model = "provider/deepseek" }
local local_model = opencode { name = "local_model", model = "local/local-model" }
local helium = agy { name = "helium", model = "gemini-helium-low" }
local luna = codex { name = "luna", model = "gpt-6-luna" }

return {
  plan = { deepseek, helium, luna },
  review = { deepseek, local_model, helium, luna },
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
  ["release-notes"] = { helium },
}
```

Every top-level key is a task type. Each array entry needs a `name` and a
complete `command`. Keep the same name across tasks when an agent needs
different settings. In this example `luna` uses a read-only sandbox for
planning and review and can edit files for `build`. OpenCode's `agent = "build"`
selects its native mode. Cenacle still calls that agent `deepseek`.

For a plain-text program, a single file is enough.

```lua
return {
  review = { { name = "localcheck", command = "my-agent --read-only" } },
}
```

Cenacle splits POSIX-quoted words into arguments and launches the program
directly. Shell operators and environment variables stay literal.

### Use a skill for a task

To have the parent use its own `code-review` skill whenever you ask
`/cenacle review the changes`, replace the `review` entry above with this one.

```lua
review = {
  skills = { "code-review" },
  agents = { deepseek, local_model, helium, luna },
},
```

The Cenacle skill previews each request with `--dry-run`. The parent reads
the named skills and puts the relevant criteria and output format in the
brief. Only the parent needs access to those skills.

For extra guidance, optionally add
`prompt = "Focus on inventory races."` alongside `agents`. Both `skills`
and `prompt` are optional and appear at the top level of preview JSON only.
The CLI leaves skill lookup and brief preparation to the caller. Per-agent
`instructions` still prefix child input directly. See
[parent guidance](skills/cenacle/references/config.md#parent-guidance)
for a complete example and [project overrides](skills/cenacle/references/config.md#project-overrides)
for inheritance and removal.

### Concurrency

Agents default to `concurrency = "parallel"`. Set `concurrency = "exclusive"`
for any agent that must run alone, such as a checkout editor or a read-only
scanner that needs sole access to a shared index.

```lua
return {
  audit = {
    { name = "scanner", command = "scanner --read-only", concurrency = "exclusive" },
    { name = "reviewer", command = "reviewer --print" },
  },
}
```

After selecting agents, Cenacle checks concurrency across
all requested types. If an exclusive agent would run alongside any other
call, Cenacle rejects the entire request before launching any process. Select
that agent alone with `--agent scanner` or resume it separately.
Separate CLI invocations have no shared lock. Permissions come
from the command itself. In existing configurations replace `writes = true`
with `concurrency = "exclusive"` and remove `writes = false`.

By default Cenacle sends the prompt on stdin and returns stdout as text.
Optional `input(prompt)` and `output(event)` functions handle structured
protocols. Each JSON value on stdout goes to the output function. It can
return a session ID and an answer in separate events. Returning `nil`
ignores an event. Each agent has an isolated Lua environment for the turn.

### Project overrides

Cenacle loads the home config and the nearest `.cenacle.lua` from the current
directory up through the Git root or home directory. Each project entry
replaces the whole home entry with the same task type and agent name,
including hooks, permissions and resume settings. Array position has no
effect. Omitted names survive. Use a keyed `false` to remove an inherited
agent. This project drops one reviewer and keeps all planners.

```lua
return { review = { helium = false } }
```

A project can import home modules or define its own in an adjacent
`commands/` directory. Local modules take priority for the project layer.
For an isolated roster, pass `--config FILE` to `cenacle council`. This loads
only that file and its adjacent modules. Each CLI keeps its own account
settings.

For an existing installation, see the [migration guide](skills/cenacle/references/config.md#migration).
Older Lua configs need the new `commands/` imports and explicit agent names.
Discovery reports legacy YAML and JSONC files with no Lua replacement.

## Validate the configuration

```sh
cenacle validate
cenacle validate --config /path/to/config.lua
```

Validation needs no task or brief. It loads the same Lua files as
`council`, validates entries and checks executable paths and permissions for
the merged roster, including resume and plan critique commands. No agent
process starts. The documented factories check names and types of options.
For example, passing `modle` in place of `model` reports an unknown option.

Cenacle calls input hooks with a test prompt and runs output hooks against
optional `sample_events` using the normal session decoder. The
[configuration guide](skills/cenacle/references/config.md) shows how
to supply samples. Without them, validation warns that the output hook
remains untested.

Read JSON on stdout even on exit 1. The report includes `valid`, loaded
`files`, agent names by task under `types`, `diagnostics` and `unchecked`.
Diagnostics identify severity, code and message, plus the file, type, agent,
array index and field when available. Exit 0 permits warnings, including an empty
starter roster. Exit 1 indicates errors. A Lua evaluation error can prevent
a file from returning its entries. Fix that error and validate again.

Use `cenacle validate` during setup and `cenacle council --dry-run` before
each request. Both check the Lua configuration and launch no agents.

| Check | `validate` | `council --dry-run` |
| --- | --- | --- |
| Configuration structure and command syntax | Yes | Yes |
| Executable availability and sample hook responses | Yes | No |
| Agent selection and exclusive access | No | Yes |
| Requested resume IDs and resume support | No | Yes |

Resume checks cover ID syntax and command preparation. Neither command
confirms session existence, authentication, model availability, CLI flag
support or live response formats.

### Preview a request

With the [review skill example](#use-a-skill-for-a-task), run
`cenacle council --type review --dry-run` to see the recipients
and guidance for the parent.

```json
{
  "type": "review",
  "skills": ["code-review"],
  "agents": ["deepseek", "helium", "local_model", "luna"]
}
```

The parent consults the listed `skills` locally and uses any `prompt` to
prepare the brief. Unconfigured fields are omitted. The agent list contains
only eligible names, sorted alphabetically.

For debugging, run `cenacle council --type review --dry-run --verbose`.
This runs the same checks and returns an `agents` object
keyed by name with the resolved execution details. Scripts
that read `agents.<name>.argv` from previews should add `--verbose`.
The flag requires `--dry-run`.

## Run a council

**Treat project configurations as executable code.** A project can change the
commands and recipients. A preview evaluates the configuration in a restricted
Lua VM without launching agents or calling the selected input and output
functions. For unfamiliar configurations, inspect `--dry-run --verbose`
and the Lua source before dispatch. A preview cannot verify whether a
command honors its permissions.
Live calls can consume quota and send project material to external providers.

By default, Cenacle asks every configured agent in the task. The parent needs
no roster entry. A reviewer can use the same CLI and model as the parent
in a fresh session. The parent supplies the diff or revision range,
requirements and review criteria, leaving out its conversation and prior
conclusions. It verifies and consolidates the replies.

```sh
# Preview all configured reviewers, then send a diff.
cenacle council --type review --dry-run
git diff | cenacle council --type review

# Pick exactly two reviewers.
cenacle council --type review --agent luna --agent helium --dry-run
git diff | cenacle council --type review --agent luna --agent helium

# Ask DeepSeek to critique a plan written by Luna and Helium.
cenacle council --review-plan --agent deepseek --dry-run
cenacle council --review-plan --agent deepseek < PLAN.md

# Ask helium for a draft.
cenacle council --type plan --agent helium 'Plan the migration.'

# Use the custom type above.
cenacle council --type release-notes < changes.txt

# Choose one of the two exclusive builders.
cenacle council --type build --agent luna \
  'Add a regression test for a missing config file and run it.'
```

Repeat `--agent NAME` to choose exactly who runs. To skip someone, preview
the roster and specify the remaining names. Preview the final selection
before dispatch. Names match exactly, so `--agent local_model` runs only
that agent even though `deepseek` also uses OpenCode. Unknown or duplicate
targets stop the whole request before launch.

The default type is `review`. The older `--role planner`, `--role reviewer`
and `--role implementer` spellings also work.

For one task, supply a brief argument or pipe text with `-` or no argument. No diff or
transcript is attached automatically. The CLI sets `CENACLE_CHILD=1` to reject
recursive councils that inherit the environment.

### Run code and security reviews together

With the [two-task example](skills/cenacle/references/config.md#concurrent-tasks),
repeat `--type` to start both reviews in one council. Astra and Neon each
run twice with separate briefs and sessions.

```sh
cenacle council --type review --type security --dry-run

cenacle council --type review --type security - <<'JSON'
{
  "review": "Check for regressions. The cache key changed from (tenant, user) to user.",
  "security": "Check for data leaks. The cache uses user ID alone and IDs repeat across tenants."
}
JSON
```

Use one nonempty string per type in the JSON object. Missing, extra or
duplicate keys fail before launch. Previews skip the brief and return
each task's participants and optional guidance under `tasks`.

With several types, qualify targets as `TYPE:NAME`. For example,
`--agent review:neon` narrows only the code review. An override such as
`--model security:neon=MODEL` changes only the security call.
Read results under `tasks.review.agents.neon` and
`tasks.security.agents.neon`, then use the corresponding session IDs
for follow-ups.

```sh
cenacle council --type review --type security \
  --resume review:neon=review-123 --resume security:neon=security-456 --dry-run
```

One type keeps the original text input and top-level `agents` output.

### Switch models for one call

Keep the same agents and choose a different model for one or more of them.
Substitute IDs available to each CLI.

```sh
git diff | cenacle council --type review \
  --model deepseek=provider/large --model local_model=local/small
```

Helium and Luna keep their default models. Each override applies only to
this call. To keep it on a follow-up, repeat the flag with `--resume`.
Use `--dry-run --verbose` to inspect the resolved arguments. See
[model overrides](skills/cenacle/references/config.md#model-overrides) to
update existing Lua modules.

### Continue a planning session

```sh
cenacle council --type plan 'Plan the migration.'
# Replace the example IDs with agents.<name>.session_id from the first report.
cenacle council --type plan \
  --resume deepseek=abc-123 --resume helium=def-456 \
  'The maintenance window is now ten minutes. Revisit rollback.'
```

Each `--resume NAME=ID` selects one configured agent. Repeat it to continue
several conversations in parallel. Only those names run. Keep the same
project, type and account. The complete `resume` command must contain exactly
one standalone `{session_id}` argument. Concurrency checks still
apply. Unknown names, unavailable resume commands and invalid IDs fail
before dispatch. Missing or changed IDs in a resumable response fail that
agent. A CLI may create a new conversation for an unknown ID, so pair each
ID with the agent that returned it. Cenacle never guesses the latest ID.

### Plan critique

`--review-plan` reuses the `plan` agents. It supplies critique-only instructions
instead of the drafting instructions. Include the full plan and necessary
evidence in the brief. Each agent runs outside the checkout in its own
temporary directory. If present, `review_command` is the complete invocation
for that mode. Otherwise the same `command` runs. Critiques always start
fresh. They reject `--resume` and omit session IDs. Keep the selected command
read-only, including for an exclusive planner.

The command recipes use native plan modes and the [Codex read-only sandbox](https://developers.openai.com/codex/noninteractive/).
Antigravity runs in plan mode with `--sandbox` and the critique-only brief.
The other critique commands disable Claude tools and start a private OpenCode
server. The `review_files` field supplies a temporary
[OpenCode tool policy](https://opencode.ai/docs/policies/) for plan critiques. Use a version with `--standalone` and policy support.
Temporary directories protect against routine relative writes. They cannot
confine arbitrary executables, plugins or absolute paths.

## Results

Cenacle waits without a time limit. On Unix, Ctrl+C, SIGTERM and SIGHUP
cancel all agent process groups. Cenacle sends SIGTERM, gives each launcher
up to one second to exit, then kills remaining group members and reaps the
launcher. It also cleans up helpers when their launcher exits normally.
Detached services outside the group and remote jobs are outside its control.
Killing Cenacle itself with SIGKILL prevents cleanup. Inspect the
working tree before retrying an interrupted implementation. Cenacle caps each
output stream at 8 MiB per agent and never automatically retries.

For one task, stdout contains a JSON report with the selected `type`
and results keyed by agent name. Here is a successful
code review with `--agent helium`.

```json
{
  "type": "review",
  "role": "reviewer",
  "task": "review_code",
  "agents": {
    "helium": {
      "status": "ok",
      "session_id": "abc-123",
      "answer": "The migration drops the old table before verifying the copy."
    }
  }
}
```

Verbose preview entries use `selected`. Failed agents have `status: "failed"`,
an `error` and [diagnostics](skills/cenacle/references/config.md#failed-calls).
These identify the program, optional model, failure stage, elapsed time and
session context. Completed processes also report exit code, stream sizes
and a bounded stderr excerpt when available. Treat logs as sensitive.

Exit 0 means all selected calls succeeded or a preview succeeded.
Exit 1 can include partial results, so read stdout even on failure. Setup errors
go to stderr without a report. Invalid CLI syntax exits 2.

## Antigravity E2E suite

The [Neon tests](tests/neon.rs) exercise the published Lua recipe in a
temporary repository and a linked worktree. Planning and reviews must
quote unique markers on both sides of a real Git diff. A resumed planner
must recall its previous marker and read a changed diff under the same
session ID. The suite also checks isolated plan critique, independent and
concurrent code and security reviews, Orchestrator `build` runs
(`normal::build` and `linked::build`), and unchanged checkout contents
for read-only tasks.

```sh
# Offline with Node and Git. The stand-in checks the permission settings.
cargo test --test neon

# Live with an authenticated agy and access to both Neon models.
# Runs up to 16 billable turns. Each call gets a verbose preview first.
cargo test --test neon -- --ignored --nocapture --test-threads=1
```

To run one live case, add a name such as `linked::plan_and_resume` before
the `--`. The live suite sends only disposable fixture prompts. The offline
stand-in cannot verify OS sandbox enforcement or provider session storage.

## Inventory E2E suite

[Inventory](examples/inventory/README.md) is a dependency-free JavaScript shop
with an asynchronous store, expiring holds, payments and fulfillment events.
Its ten public tests pass with six deliberately seeded defects. The
[inventory runner](tests/live.rs) copies only the application, public tests
and briefs into a fresh temporary Git repository for each scenario. The
scoring key and regression tests stay outside it. A temporary checkout
isolates ordinary edits, but does not sandbox arbitrary agent commands.

Use Git and Node.js 22.13 or newer. No npm install is needed.

```sh
# Free. Runs all four planning rounds, both reviews and a simulated fix.
npm --prefix examples/inventory test
cargo test --test live

# Preview the exact participant list without starting providers.
cargo test --test live preview_panel -- --nocapture
```

### Live runs

**These commands send example material to providers and can consume credits.**
Review [tests/live.lua](tests/live.lua) and the
[command recipes](skills/cenacle/references/commands.md) first. The test
runner copies the three Lua modules from those Markdown examples beside
the test config in a temporary directory. Install and sign in to the
needed CLIs. The live suite uses just three model selections.

| Agent | CLI | Model |
| --- | --- | --- |
| `helium` | agy | `gemini-helium-low` |
| `luna` | Codex | `gpt-6-luna` with `--effort low` |
| `nixlab` | OpenCode | `nixlab-large/nixlab/large1#low`, configured in your OpenCode profile |

The suite uses `--config` so personal Cenacle settings cannot add recipients. Every
run previews the selected agents, commands, models and concurrency before
dispatch. Start with one scenario. Only the build scenario edits a checkout.

```sh
# Six turns, three initial plans and three resumed answers.
cargo test --test live continuous_planning -- --ignored --nocapture

# Twelve turns, adding an outage and a final comparison across agents.
CENACLE_LIVE_ROUNDS=4 cargo test --test live continuous_planning -- --ignored --nocapture

# Three turns each.
cargo test --test live plan_review -- --ignored --nocapture
cargo test --test live code_review -- --ignored --nocapture

# One Codex turn.
cargo test --test live build -- --ignored --nocapture

# All four live scenarios, 13 turns at the default two planning rounds.
cargo test --test live -- --ignored --nocapture --test-threads=1
```

### What to look for

- **Planning** — Each planner receives a unique private reference with a
  multi-warehouse proposal request. The next prompt adds split fulfillment
  and compatibility constraints. Every follow-up must return the original
  session ID, the right reference and a nonempty reply beyond the reference. The optional
  fourth round includes excerpts from the three outage responses with
  references removed. No session history is supplied by the test runner.
- **Plan review** — Each agent critiques the [rollout](tests/fixtures/inventory/flawed-plan.md)
  outside the checkout. No session ID should be exposed.
- **Code review** — The [diff](tests/fixtures/inventory/changes.diff) introduces
  three of the six defects. The suite verifies that the diff matches the
  checkout and that all read-only scenarios leave the working tree clean.
- **Build** — The suite first reproduces all six known bad outcomes.
  Codex must fix negative quantities by editing only `src/inventory.js`.
  The runner checks the public tests and the external B1 regression.
  The other five bugs are deliberately outside this task.

Use `--nocapture` to see answers, round duration and any usage the provider
reports. Compare each review with the [private rubric](tests/fixtures/inventory/ground-truth.yaml).
Record supported findings per agent, false positives and the union of
findings. These are manual quality measurements. The automated checks
cover execution, response shape, recall, isolation and the requested fix.
The demo's original files are never used as the writer's working tree.

## Development

The full offline suite requires Git and Node.js 22.13 or newer.

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The Unix [end-to-end tests](tests/council.rs) run the binary in a temporary
home and project with local stand-ins for the commands. They cover exact
arguments, custom types, config merging, agent selection, parallelism, plan
isolation, Lua limits, session continuity, signal cleanup and partial failures.
A fifth stand-in uses a protocol defined solely in Lua. Default tests need no
provider credentials, network access or paid model calls.
