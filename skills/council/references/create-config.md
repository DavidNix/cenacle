# Create or update a Cenacle configuration

Use this reference when the user wants to set up a council, add a type,
choose models, or change which agents participate. It belongs to the single
`council` skill. Run `cenacle init` to create the starter home configuration.

## Choose the file and participants

1. Read the existing home file at `~/.config/cenacle/config.jsonc` and the
   nearest `.cenacle.jsonc` in the project. Look upward only through the Git
   root or home directory. Preserve unrelated entries and comments.
2. Use the home file for personal defaults. Use the project file for local
   changes. A project may stand alone. `cenacle init` writes a complete starter
   home file only when none exists. Review the recipients before the first run.
3. Use the harnesses and models the user wants. Inspect the installed CLI's
   help for headless flags. Never start a paid session to check configuration.
   Keep credentials out of commands. A preview prints commands verbatim.
4. Treat project config as executable code. Review the actual program, arguments,
   instructions and recipients before launching. Run only trusted commands.

## Write the full invocation

Each top-level key names a type you can pass to `--type`. New types need no
Rust changes. Use a map keyed by agent name or a list of entries.

```jsonc
{
  "plan": {
    "codex": {
      "command": "codex exec --ephemeral --color never --sandbox read-only -",
      "review_command": "codex exec --ephemeral --color never --sandbox read-only --skip-git-repo-check -",
      "instructions": "Propose a plan with risks and verification steps. Do not edit files."
    }
  },
  "review": [
    {
      "name": "regressions",
      "command": "claude --print --permission-mode plan --strict-mcp-config --tools Read,Glob,Grep",
      "instructions": "Inspect the diff for regressions. Cite the changed lines."
    }
  ],
  "release-notes": {
    "editor": { "command": "opencode run --agent plan" }
  }
}
```

- `command` is required. Include the executable, subcommand, model, mode and
  all flags. Cenacle splits POSIX-style quoted words and executes them
  directly. Single quotes group one argument. `''` passes an empty argument.
  JSON double quotes inside a command must be escaped. No shell expansion,
  pipelines, redirection, prompt placeholders or automatic flags. Use an
  absolute path or an executable on PATH. A trusted wrapper can adapt a CLI
  that cannot accept stdin.
- `harness` defaults to the executable's filename. Set it explicitly on wrappers
  so `--from` excludes the actual host. Multiple agents can share a harness.
  In lists, `name` defaults to the harness. Give each variant a distinct name.
  Use letters, digits, periods, underscores and hyphens in identifiers, with
  no initial hyphen.
- `instructions` adds context before the brief. Without it, normal calls
  receive the original brief. Put role expectations and evidence requirements
  in the instructions or the brief. Put model flags in the command.
- Mark every command that can edit the checkout with `"writes": true`.
  Cenacle requires a single selected agent for those runs. This field controls
  scheduling. The executable and its flags determine actual file access.
- `--review-plan` selects the same `plan` entries and uses critique-only
  instructions in a temporary directory per agent. Use `review_command`
  for a complete replacement invocation when that context needs different
  flags. Otherwise Cenacle uses `command`. Keep both invocations on the same
  harness and pin the same model in both if requested. Writers are rejected.
  Supply the entire plan and necessary evidence on stdin.

## Harness command recipes

Use these as starting points. Check each installed CLI before changing flags.
Keep plan and code review commands read-only. Only enable edits for an
explicit implementation request. Never add a permission bypass.

### Codex

Check `codex exec --help`. Use the final dash to read the brief from stdin.
Headless Codex uses a read-only sandbox for planning. Put `--model MODEL`
before the dash if requested.

```jsonc
{
  "command": "codex exec --ephemeral --color never --sandbox read-only -",
  "review_command": "codex exec --ephemeral --color never --sandbox read-only --skip-git-repo-check -"
}
```

The plan critique runs outside Git. For implementation, use
`codex exec --ephemeral --color never --sandbox workspace-write -`.

### Claude Code

Check `claude --help`. Use print mode and native plan permissions.
Cenacle extracts the result when `--output-format json` is present. Plain
text works too. The empty tool list in the second command is intentional.

```jsonc
{
  "command": "claude --print --no-session-persistence --output-format json --permission-mode plan --strict-mcp-config --tools Read,Glob,Grep",
  "review_command": "claude --print --no-session-persistence --output-format json --permission-mode plan --strict-mcp-config --tools ''"
}
```

For implementation use
`claude --print --no-session-persistence --output-format json --permission-mode acceptEdits`.

### Antigravity

Check `agy --help`. Keep both streaming flags. Cenacle sends one JSON user
event over stdin and extracts the final successful result. Use native plan
mode. The quoted settings object is a single argument.

```jsonc
{
  "command": "agy --input-format stream-json --output-format stream-json --disable-slash-commands --mode plan",
  "review_command": "agy --input-format stream-json --output-format stream-json --disable-slash-commands --mode plan --settings '{\"permissions\":{\"deny\":[\"write_file(*)\",\"command(*)\",\"execute_url(*)\",\"mcp(*)\"]}}'"
}
```

For implementation use
`agy --input-format stream-json --output-format stream-json --disable-slash-commands --mode accept-edits`.

### OpenCode

Check `opencode run --help`. Use the plan agent and default text output.
For plan critique use a version supporting `--standalone` and tool policies.
Cenacle writes a temporary tool-deny policy in the isolated directory.

```jsonc
{
  "command": "opencode run --agent plan",
  "review_command": "opencode run --agent plan --standalone"
}
```

For implementation use `opencode run --agent build`. Models use
`--model provider/model`.

## Merge and verify

A project entry replaces the full home entry with the same type and name.
Other names survive. Lists merge by name, never by position. Use the map form
to remove an inherited entry, for example `{"review":{"regressions":null}}`.
An empty group adds nothing. To migrate an older flat roster, group the entries
by type and put each complete invocation and any model options in `command`.

Preview each affected type from the target project using the actual host
as `--from`. For example, when called from Codex, use

```sh
cenacle council --from codex --type review --dry-run
cenacle council --from codex --type release-notes --dry-run
cenacle council --from codex --review-plan --dry-run
```

Inspect `argv`, harness identity, writer status and instructions. A type with
only excluded agents will report no eligible participants. Keep the exclusion.
A preview validates the config and selection without launching any programs.
