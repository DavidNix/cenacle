# Cenacle

Cenacle lets your coding agent ask other headless CLIs for help. The main
agent owns the conversation, verifies findings and recommends what to do.

```text
$council adversarial review the plan
```

With the starter configuration and Codex as the caller, the `council` skill
briefs Claude Code, Antigravity and OpenCode in parallel. Each planner critiques
the same plan independently. Codex checks their claims and reports disagreements.

Inspired by [Jam Session](https://jamsession.jamon.dev/), Cenacle runs one round
per invocation. It maintains no session database, graph or conversation history.
Individual harnesses may retain their own logs and sessions.

## Get started

Install Rust with Cargo and Node.js with npm. Sign in to the harnesses you
want to use. From the Cenacle checkout, install the CLI and the
[council skill](skills/council/SKILL.md) for Codex.

```sh
cargo install --locked --path .
npx skills add . --skill council --agent codex -g
```

For Claude Code, replace `codex` with `claude-code`. The `-g` flag installs
the skill for your user. To install it for a single project, run
`npx skills add /path/to/cenacle --skill council --agent codex` from that
project instead. Only the main agent needs the skill.

The [Skills CLI](https://github.com/vercel-labs/skills/blob/main/docs/creating-skills.md)
discovers `skills/council/SKILL.md` and copies its
[configuration reference](skills/council/references/create-config.md).
Check discovery from this checkout with `npx skills add . --list`.

### Initialize configuration

Start a fresh session and ask `$council initialize my config` in Codex or
`/council initialize my config` in Claude Code. The skill guides the main agent
through selecting participants, configuring headless commands and previewing
the result. For project-only setup, ask it to create `.cenacle.jsonc` in the
project root.

For manual setup, run `cenacle init`. This writes the
[starter configuration](config.example.jsonc) to
`~/.config/cenacle/config.jsonc` and refuses to overwrite an existing file.
Review the commands and remove unwanted recipients before sending a brief.
From your target project, preview the roster with
`cenacle council --from codex --type review --dry-run`, using your actual
caller in place of `codex`.

## Choose types and commands

Every top-level JSONC key defines a type. The starter uses `plan`, `review`
and `implement`. Add a type such as `release-notes` directly in JSONC.

```jsonc
{
  "plan": {
    "codex": {
      "command": "codex exec --ephemeral --sandbox read-only -",
      "review_command": "codex exec --ephemeral --sandbox read-only --skip-git-repo-check -",
      "instructions": "Propose steps, dependencies and checks. Do not edit files."
    }
  },
  "review": [
    {
      "name": "regressions",
      "command": "claude --print --permission-mode plan --strict-mcp-config --tools Read,Glob,Grep",
      "instructions": "Look for regressions in the supplied diff."
    }
  ],
  "release-notes": {
    "editor": {
      "command": "opencode run --agent plan",
      "instructions": "Draft release notes from the change list. Return text only."
    }
  }
}
```

**Each command is the entire invocation.** Include every flag, including model
and permissions. Cenacle splits POSIX-style quoted words and launches the
executable directly. No extra flags are added. Shell variables, pipes and
redirects are literal arguments. Use a trusted wrapper for other interfaces.

- Use a named object or a list for any type. List entries may specify `name`,
  which defaults to the harness ID. Use unique names for multiple models on
  the same harness. Identifiers use ASCII letters, digits, underscores,
  periods and hyphens and cannot start with a hyphen.
- Cenacle infers `harness` from the executable filename. On a wrapper, set
  `"harness": "codex"` or the corresponding ID so exclusions apply correctly.
- Normal calls receive the brief on stdin with optional `instructions` prepended.
  Cenacle reads text from stdout. It also understands Claude's JSON output
  and Antigravity's streaming JSON flags. For another CLI, choose headless
  text input and output.
- Use `"writes": true` for any command that can modify the checkout.
  If any selected agent declares writes, select exactly one agent. This
  controls scheduling. The command itself must set appropriate permissions.

### Project overrides

Cenacle loads the home file and then the nearest `.cenacle.jsonc` from the
working directory up through the Git root or home directory. Only one project
file applies. Both support line and block comments and trailing commas.

**Entries merge by type and name.** Matching project entries replace the
entire entry, including its command, instructions and write setting. Omitted
entries survive. Lists merge by name, independent of their order. A named
`null` removes an inherited agent from that type. For example, in a project
using the starter home config, this removes agy from code review and changes
the Claude review command while keeping all planners.

```jsonc
{
  "review": {
    "agy": null,
    "claude": {
      "command": "claude --print --model sonnet --permission-mode plan --strict-mcp-config --tools Read,Glob,Grep",
      "instructions": "Check data loss and failure recovery first."
    }
  }
}
```

To migrate from the older flat `agents` file, group entries under their type
and replace each model setting with an explicit flag in the full command.
Keep only the type groups at the top level. Preview the result before use.

## Run a council

**Treat project configurations as executable code.** A project can change the
commands and recipients. Inspect the preview's `argv`, instructions and writer
status. Previewing reads no brief and runs no programs. It cannot check
authentication, installation or whether a command honors its permissions.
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
cenacle council --from claude --type implement --agent codex \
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

### Plan critique

`--review-plan` reuses the `plan` agents. It supplies critique-only instructions
instead of the drafting instructions. Include the full plan and necessary
evidence in the brief. Each agent runs outside the checkout in its own
temporary directory. If present, `review_command` is the complete invocation
for that mode. Otherwise the same `command` runs. Writers are rejected.

The starter uses native plan modes and the [Codex read-only sandbox](https://developers.openai.com/codex/noninteractive/).
Its critique commands disable Claude tools, apply [Antigravity deny rules](https://antigravity.google/docs/permissions/?tab=cli),
and start a private OpenCode server. Cenacle sets a temporary [OpenCode tool policy](https://opencode.ai/docs/policies/)
for plan critiques. Use a version with `--standalone` and policy support.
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
      "answer": "The migration drops the old table before verifying the copy."
    }
  }
}
```

Preview entries use `selected`. Failed agents have `status: "failed"` and an
`error` field. Exit 0 means all selected calls succeeded or a preview succeeded.
Exit 1 can include partial results, so read stdout even on failure. Setup errors
go to stderr without a report. Invalid CLI syntax exits 2.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The Unix [end-to-end tests](tests/council.rs) run the binary in a temporary
home and project with local stand-ins for the harnesses. They cover exact
arguments, custom types, config merging, exclusions, parallelism, plan
isolation and partial failures without credentials or paid model calls.
