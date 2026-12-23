# Cenacle

Cenacle lets your coding agent ask other headless CLIs for help. The main
agent owns the conversation, verifies findings and recommends what to do.


## Get started

Install the binary from the repository root with `cargo install --locked --path .`.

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
and permissions. Cenacle splits POSIX-style quoted words and shows the
resolved arguments in the preview. No extra flags are added. Shell variables, pipes and
redirects are literal arguments. Use a trusted wrapper for other interfaces.

- Use a named object or a list for any type. List entries may specify `name`,
  which defaults to the harness ID. Use unique names for multiple models on
  the same harness. Identifiers use ASCII letters, digits, underscores,
  periods and hyphens and cannot start with a hyphen.
- Cenacle infers `harness` from the executable filename. On a wrapper, set
  `"harness": "codex"` or the corresponding ID so exclusions apply correctly.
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
using the starter home config, this removes OpenCode from code review and changes
the Claude review command while keeping all planners.

```jsonc
{
  "review": {
    "opencode": null,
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
