# Cenacle

Cenacle lets your coding agent ask other headless CLIs for help. The parent
chooses the task, evaluates the answers and decides who to consult again.

```text
$cenacle plan the database migration
$cenacle ask the same planners to reconsider the rollback strategy
```

Each call starts a process per selected agent. The harness stores its own
conversation. The parent keeps the returned session IDs and can resume any
subset in another call. Cenacle has no session database, graph or automatic
routing. The project is inspired by [Jam Session](https://jamsession.jamon.dev/).

## Install

Build with Rust, Cargo, a C compiler and the development files for Lua
5.4 or 5.5. On macOS use `brew install lua`. On Debian or Ubuntu install
`build-essential liblua5.4-dev`. For a nonstandard prefix set `LUA_DIR`
to the directory containing `include` and `lib`. The CLI runs Lua in-process.

Install Node.js and npm to use the [Skills CLI](https://github.com/vercel-labs/skills).
From this checkout, install Cenacle and the [cenacle skill](skills/cenacle/SKILL.md)
for the parent agent.

```sh
cargo install --locked --path .
npx skills add . --list
npx skills add . --skill cenacle --agent codex -g
```

For Claude Code, replace `codex` with `claude-code`. For a single project,
omit `-g` and run `npx skills add /path/to/cenacle --skill cenacle --agent codex`
in the project. The skill invocation is `$cenacle` in Codex and `/cenacle` in
Claude Code. The CLI subcommand remains `cenacle council`.

## Configure the participants

Ask `$cenacle initialize my config` and specify the harnesses and models
you want. For manual setup, start with the
[configuration guide](skills/cenacle/references/create-config.md).

1. Run `cenacle init` for a new personal configuration. It creates
   `~/.config/cenacle/config.lua` with empty `plan`, `review` and `build`
   tables and a sibling `harnesses/` directory. No agents are enabled.
   It refuses to overwrite existing settings.
2. Copy the [recipes](skills/cenacle/references/harnesses.md) for your
   participants into `harnesses/`, or define commands inline. The skill
   includes examples for Codex, Antigravity, OpenCode and Claude Code.
   All harness names, model choices, flags and protocols live in config.
3. Edit `config.lua`, run `cenacle validate`, then preview the result with
   your actual caller. For example, run
   `cenacle council --from codex --type plan --dry-run`.

With the Codex and Antigravity modules installed, a roster can look like this.

```lua
local codex = require("harnesses.codex")
local agy = require("harnesses.agy")
local readonly = codex { model = "gpt-6-luna", effort = "low" }
local planner = agy { model = "gemini-helium-low" }

return {
  plan = { codex = readonly, agy = planner },
  review = { codex = readonly, agy = planner },
  build = { codex = codex { sandbox = "workspace-write" } },
  ["release-notes"] = { editor = planner },
}
```

Every top-level key is a task type. To add a new harness, supply a complete
command and any protocol hooks in Lua. For a plain-text program,
`return { review = { localcheck = { command = "my-agent --read-only" } } }`
works on its own. Cenacle splits POSIX-quoted words into arguments and launches
the program directly. Shell operators and environment variables stay literal.

### Concurrency

Agents default to `concurrency = "parallel"`. Set `concurrency = "exclusive"`
for any agent that must run alone, such as a checkout editor or a read-only
scanner that needs sole access to a shared index.

```lua
return {
  audit = {
    scanner = { command = "scanner --read-only", concurrency = "exclusive" },
    reviewer = { command = "reviewer --print" },
  },
}
```

After applying exclusions and selections, Cenacle rejects a group containing
an exclusive agent and any other agent before launching either. Select one
with `--agent scanner` or resume it separately. This applies within a single
council. Separate CLI invocations have no shared lock. Permissions come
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
replaces the whole home entry with the same type and name, including hooks,
permissions and resume settings. Omitted names survive. Use `false` to
remove an inherited agent. For example, this project drops one reviewer
and leaves all planners intact.

```lua
return { review = { agy = false } }
```

A project can import home modules or define its own in an adjacent
`harnesses/` directory. Local modules take priority for the project layer.
For an isolated roster, pass `--config FILE` to `cenacle council`. This loads
only that file and its adjacent modules. The harnesses keep their own account
settings. Existing YAML and JSONC users should
[migrate to Lua](skills/cenacle/references/create-config.md#migrating-yaml-or-jsonc).
Discovery reports legacy files that have no Lua replacement.

## Validate the configuration

```sh
cenacle validate
cenacle validate --config /path/to/config.lua
```

Validation needs no caller, task or brief. It loads the same Lua files as
`council`, validates entries and checks executable paths and permissions for
the merged roster, including resume and plan critique commands. No harness
process starts. The documented factories check names and types of options.
For example, passing `modle` in place of `model` reports an unknown option.

Cenacle calls input hooks with a test prompt and runs output hooks against
optional `sample_events` using the normal session decoder. The
[configuration guide](skills/cenacle/references/create-config.md) shows how
to supply samples. Without them, validation warns that the output hook
remains untested.

Read JSON on stdout even on exit 1. The report includes `valid`, loaded
`files`, agent names by task under `types`, `diagnostics` and `unchecked`.
Diagnostics identify severity, code and message, plus the file, type, agent
and field when available. Exit 0 permits warnings, including an empty
starter roster. Exit 1 indicates errors. A Lua evaluation error can prevent
a file from returning its entries. Fix that error and validate again.

Validation cannot establish live model availability, authentication,
harness flag support or actual response formats. Check installed CLI help
and model listings separately. Use `council --dry-run` to verify a particular
selection, including exclusions and exclusive agents.

## Run a council

**Treat project configurations as executable code.** A project can change the
commands and recipients. Preview evaluates the configuration in a restricted
Lua VM without starting processes or calling the selected input and output
functions. Inspect `argv`, hook flags, instructions and concurrency. Read
the actual functions in the source. Preview cannot verify authentication,
installation or whether a command honors its permissions.
Live calls can consume quota and send project material to external providers.

```sh
# Preview plan critique, excluding Codex and a Claude coauthor.
cenacle council --from codex,claude --review-plan --dry-run

# Critique the existing plan with those same exclusions.
cenacle council --from codex,claude --review-plan < PLAN.md

# Draft a new plan with the configured Antigravity planner.
cenacle council --from codex --type plan --agent agy 'Plan the migration.'

# Review code.
git diff | cenacle council --from codex --type review

# Use the custom type above.
cenacle council --from codex --type release-notes < changes.txt

# Let a single implementer edit the current checkout.
cenacle council --from claude --type build --agent codex \
  'Add a regression test for a missing config file and run it.'
```

List the caller first in `--from`. Repeat the flag, use commas, or set
`CENACLE_FROM=codex,claude`. Flags replace the environment list. Every listed
harness is excluded even when named via `--agent` or `--resume`. Harness IDs
default to executable filenames. Set `harness` on wrappers. Exclusions
match both the declared ID and the executable names. A caller can be
absent from the roster, so check spelling in the preview. Multiple harnesses
can still use the same underlying model. The default type is `review`. The older
`--role planner`, `--role reviewer` and `--role implementer` spellings also work.

Use a single brief argument or pipe text with `-` or no argument. No diff or
transcript is attached automatically. The CLI sets `CENACLE_CHILD=1` to reject
recursive councils that inherit the environment.

### Continue a planning session

```sh
cenacle council --from codex --type plan 'Plan the migration.'
# Replace the example IDs with agents.<name>.session_id from the first report.
cenacle council --from codex --type plan \
  --resume claude=abc-123 --resume agy=def-456 \
  'The maintenance window is now ten minutes. Revisit rollback.'
```

Each `--resume NAME=ID` selects one configured agent. Repeat it to continue
several conversations in parallel. Only those names run. Keep the same
project, type and account. The complete `resume` command must contain exactly
one standalone `{session_id}` argument. Exclusions and concurrency checks still
apply. Unknown names, unavailable resume commands and invalid IDs fail
before dispatch. Missing or changed IDs in a resumable response fail that
agent. A harness may create a new conversation for an unknown ID, so use
only IDs returned by that harness. Cenacle never guesses the latest ID.

### Plan critique

`--review-plan` reuses the `plan` agents. It supplies critique-only instructions
instead of the drafting instructions. Include the full plan and necessary
evidence in the brief. Each agent runs outside the checkout in its own
temporary directory. If present, `review_command` is the complete invocation
for that mode. Otherwise the same `command` runs. Critiques always start
fresh. They reject `--resume` and omit session IDs. Keep the selected command
read-only, including for an exclusive planner.

The example configuration uses native plan modes and the [Codex read-only sandbox](https://developers.openai.com/codex/noninteractive/).
The critique commands disable Claude tools, apply [Antigravity deny rules](https://antigravity.google/docs/permissions/?tab=cli),
and start a private OpenCode server. The `review_files` field supplies a temporary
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

Stdout contains a JSON report with the selected `type`, caller, exclusions,
and results keyed by agent name. For example, a successful code review might
return

```json
{
  "from": "codex",
  "excluded_harnesses": ["codex"],
  "type": "review",
  "role": "reviewer",
  "task": "review_code",
  "agents": {
    "claude": {
      "harness": "claude",
      "status": "ok",
      "session_id": "abc-123",
      "answer": "The migration drops the old table before verifying the copy."
    }
  }
}
```

Preview entries use `selected`. Failed agents have `status: "failed"` and an
`error` field. Exit 0 means all selected calls succeeded or a preview succeeded.
Exit 1 can include partial results, so read stdout even on failure. Setup errors
go to stderr without a report. Invalid CLI syntax exits 2.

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
[harness recipes](skills/cenacle/references/harnesses.md) first. The test
runner copies the three Lua modules from those Markdown examples beside
the test config in a temporary directory. Install and sign in to the
needed CLIs. The live suite uses just three model selections.

| Harness | Selection |
| --- | --- |
| agy | `gemini-helium-low` |
| Codex | `gpt-6-luna` with `--effort low` |
| OpenCode | `nixlab-large/nixlab/large1#low`, configured in your OpenCode profile |

The Rust driver is the caller, identified as `inventory-test`. The suite
uses `--config` so personal Cenacle settings cannot add recipients. Every
run previews the selected harnesses, models, sandbox and concurrency before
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

- **Planning.** Each planner receives a unique private reference with a
  multi-warehouse proposal request. The next prompt adds split fulfillment
  and compatibility constraints. Every follow-up must return the original
  session ID, the right reference and a nonempty reply beyond the reference. The optional
  fourth round includes excerpts from the three outage responses with
  references removed. No session history is supplied by the test runner.
- **Plan review.** Each agent critiques the [rollout](tests/fixtures/inventory/flawed-plan.md)
  outside the checkout. No session ID should be exposed.
- **Code review.** The [diff](tests/fixtures/inventory/changes.diff) introduces
  three of the six defects. The suite verifies that the diff matches the
  checkout and that all read-only scenarios leave the working tree clean.
- **Build.** The suite first reproduces all six known bad outcomes.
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
home and project with local stand-ins for the harnesses. They cover exact
arguments, custom types, config merging, exclusions, parallelism, plan
isolation, Lua limits, session continuity, signal cleanup and partial failures.
A fifth stand-in uses a protocol defined solely in Lua. Default tests need no
provider credentials, network access or paid model calls.
