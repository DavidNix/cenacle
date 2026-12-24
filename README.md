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

Build with Rust, Cargo, a C compiler and the development files for LibYAML
and Lua 5.4 or 5.5. On macOS use `brew install libyaml lua`. On Debian or Ubuntu
install `build-essential libyaml-dev liblua5.4-dev`. For nonstandard prefixes
set `LIBYAML_DIR` and `LUA_DIR` to the directories containing `include` and
`lib`. The CLI embeds Lua and runs snippets in-process.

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

Ask `$cenacle initialize my config` or run `cenacle init`. This creates
`~/.config/cenacle/config.yaml` using the [starter YAML](config.example.yaml).
It refuses to overwrite existing settings. Keep only the harnesses you
want to use, sign in to them, and inspect the preview before a live run.

```sh
cenacle council --from codex --type plan --dry-run
```

In YAML, `harnesses` holds shared definitions. Every other top-level key is
a task type. The starter has `plan`, `review` and `build`. Add your own types
and harnesses entirely in configuration. This example reuses one definition
for three types and changes only the instructions for code review.

```yaml
harnesses:
  claude: &claude
    command: claude -p --permission-mode plan --output-format json
    resume: claude -p --permission-mode plan --output-format json --resume {session_id}
    output: |
      if event.is_error then return { error = event.result } end
      return { session_id = event.session_id, answer = event.result }

plan:
  claude: *claude
review:
  regressions:
    <<: *claude
    instructions: Look for regressions in the supplied diff.
release-notes:
  editor: *claude
```

Only `command` is required. Cenacle splits POSIX-quoted words into arguments
and launches the program directly. Include every flag. Shell operators and
environment variables stay literal. Harness identity defaults to the executable
filename. Set `harness` explicitly on wrappers to preserve exclusions.

Plain text passes through unchanged. Optional `input` Lua receives `prompt`.
Optional `output` Lua receives each decoded JSON event. A hook can return a
session ID in one event and the final answer in another. Returning nil ignores
a progress event. See the [configuration guide](skills/cenacle/references/create-config.md)
for the hook contract, resource limits and a new harness example. The starter
includes [Codex](https://developers.openai.com/codex/noninteractive/),
[Claude Code](https://code.claude.com/docs/en/cli-reference),
[Antigravity](https://antigravity.google/docs/cli/headless/) and
[OpenCode](https://opencode.ai/docs/cli/).

Set `writes: true` for an agent that may edit the checkout. Such an agent
must run alone. The actual command determines its permissions.

For an isolated roster, pass `--config FILE` to `cenacle council`. This loads
only that file and fails if it is missing. It leaves the harnesses' own
account settings intact.

### Project overrides

Cenacle reads the home file and the nearest `.cenacle.yaml` from the current
directory up through the Git root or home directory. It takes one file per
location in the order `.yaml`, `.yml`, `.jsonc`. Existing JSONC files remain
readable. When migrating, add explicit hooks for structured input and output,
rename the starter `implement` category to `build` and review persistence flags.

Entries merge by type and agent name. A project entry replaces the whole
home entry, including hooks, command, permissions and resume settings.
Lists merge by name too. Omitted names survive. Use `null` to remove one.
Anchors and `<<` merges are local to a single file. For example, the following
project removes one reviewer while keeping all planners.

```yaml
review:
  agy: null
```

## Run a council

**Treat project configurations as executable code.** A project can change the
commands and recipients. Inspect the preview's `argv`, hooks, instructions
and writer status. Preview checks Lua syntax without running snippets or
harnesses. It cannot check authentication, installation or whether a command
honors its permissions.
Live calls can consume quota and send project material to external providers.

```sh
# Preview plan critique, excluding Codex and a Claude coauthor.
cenacle council --from codex,claude --review-plan --dry-run

# Critique the existing plan with those same exclusions.
cenacle council --from codex,claude --review-plan < PLAN.md

# Draft a new plan with the starter Antigravity planner.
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
harness is excluded even when named via `--agent`. Multiple harnesses can
still use the same underlying model. The default type is `review`. The older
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
one standalone `{session_id}` argument. Exclusions and writer checks still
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
fresh. They reject writers and `--resume` and omit session IDs.

The starter uses native plan modes and the [Codex read-only sandbox](https://developers.openai.com/codex/noninteractive/).
Its critique commands disable Claude tools, apply [Antigravity deny rules](https://antigravity.google/docs/permissions/?tab=cli),
and start a private OpenCode server. The YAML `review_files` field supplies a
temporary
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
cargo run -- council --config tests/live.yaml --from inventory-test --type plan --dry-run
```

### Live runs

**These commands send example material to providers and can consume credits.**
Review [tests/live.yaml](tests/live.yaml) first. Install and sign in to the
needed CLIs. The live suite uses just three model selections.

| Harness | Selection |
| --- | --- |
| agy | `gemini-helium-low` |
| Codex | `gpt-6-luna` with `--effort low` |
| OpenCode | `nixlab-large/nixlab/large1#low`, configured in your OpenCode profile |

The Rust driver is the caller, identified as `inventory-test`. The suite
uses `--config` so personal Cenacle settings cannot add recipients. Every
run previews the selected harnesses, models and write permissions before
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
A fifth stand-in uses a protocol defined solely in YAML. Default tests need no
provider credentials, network access or paid model calls.
