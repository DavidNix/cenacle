# Configure a Cenacle roster

The [starter YAML](../assets/config.example.yaml) is the exact file installed
by `cenacle init`. It contains start, resume and isolated plan review recipes
for Codex, Claude Code, Antigravity and OpenCode. Use the copy packaged with
this skill when setting up a project without a home file.

## Choose a scope

1. Inspect `~/.config/cenacle/config.yaml` and the nearest `.cenacle.yaml` at
   or above the current directory. Stop at the Git root or the user's home.
   Cenacle checks `.yaml`, `.yml`, then legacy `.jsonc` at each location and
   takes the first match. Preserve settings unrelated to the request.
2. For new personal defaults run `cenacle init`. For a project-only setup,
   copy the relevant anchors and categories into the project's `.cenacle.yaml`.
   Keep only the participants the user wants. Check installed versions and
   flags with local help. Avoid paid calls during setup.
3. Project entries replace whole home entries by category and agent name.
   Other names survive. Remove a home participant from a category with
   `review: {claude: null}`. An empty category leaves inherited entries intact.
   YAML aliases can only reference earlier anchors in the same document.
   Copy the whole entry, including hooks and permissions, when overriding it.

## Define a harness once

Put reusable definitions under `harnesses`. The CLI never launches that section.
An alias like `*assistant` copies an entry. Use `<<: *assistant` to change
individual fields. For example, this hypothetical program accepts a JSON
object on stdin and emits JSON events on stdout.

```yaml
harnesses:
  assistant: &assistant
    command: example-cli run --read-only --json
    resume: example-cli continue --read-only --json {session_id}
    input: |
      return { question = prompt }
    output: |
      if event.failure then return { error = event.failure } end
      if event.started then return { session_id = event.started.id } end
      if event.done then return { answer = event.done.text } end

plan:
  assistant: *assistant
review:
  regressions:
    <<: *assistant
    instructions: Look for regressions in the supplied diff.
```

- Each top-level key except `harnesses` is a category accepted by `--type`.
  Use a mapping keyed by agent name, or a list of entries with optional
  `name` (defaults to the harness). Give variants distinct names. Names use
  ASCII letters, digits, underscores, dots and hyphens with no leading hyphen.
- Only `command` is required. Provide the executable, model, permissions and
  every other flag. Cenacle splits POSIX-quoted words and runs argv directly.
  Pipes, redirections and environment references are literal arguments.
  The prompt arrives on stdin. Keep credentials out of commands and hooks.
- Harness identity defaults to the executable filename. On a wrapper, set
  `harness` to the real harness ID so `--from` excludes every variant.
  An anchor or agent name can differ from this ID.
- `resume` is a complete command with exactly one standalone `{session_id}`
  argument. Keep the same model, permissions and output protocol as `command`.
  Remove flags that disable session storage. Never use a latest-session flag.
- Keep plan and review commands read-only. Use native headless plan mode
  where available. A write-capable command needs `writes: true` and must
  run alone. When overriding a command via a YAML merge, update its resume
  command too. Set `resume: null` to turn continuation off.
- Plan critiques reuse `plan` entries and run in fresh temporary directories.
  Supply a complete `review_command` for different permissions and keep the
  same input/output protocol. `review_files` maps plain filenames to text
  created only in that directory. See the starter's OpenCode policy.

## Write the Lua hooks

A hook is the body of a Lua chunk. Without hooks, stdin and stdout are plain
text. Only configured snippets execute. Input and output have separate VMs.

| Hook | Receives | Returns |
| --- | --- | --- |
| `input` | `prompt`, the full brief including instructions | A string sent verbatim or a table sent as one JSON line |
| `output` | `event`, one decoded JSON value at a time, in stdout order | `nil` to ignore, or a table with the fields below |

- Return `session_id` as a string wherever the harness supplies it. It can
  arrive separately from the answer. It must stay consistent across events
  and match the requested ID on resume. Use 1–256 ASCII letters, digits,
  underscores, dots or hyphens with no leading hyphen.
- Return `answer` for the final assistant message. Cenacle keeps the last
  answer string. If the harness provides only deltas, accumulate them in a
  Lua global and return the assembled string on the completion event.
- Return `error` for a failed turn. An error fails that agent even after an
  earlier answer. Optional `usage` passes through the latest JSON-compatible
  usage value. Cenacle does not route on it.
- A single JSON document and a stream of JSON events both work. Configure
  stdout to contain JSON only. The output VM lives for one agent response.
  JSON arrays are one-based in Lua, JSON null becomes nil and an empty
  returned table represents an object. Avoid sparse or mixed-key arrays.

The embedded environment exposes `assert`, `error`, `ipairs`, `next`, `pairs`,
`select`, `tonumber`, `tostring` and `type`. It has no filesystem, shell,
network, modules or dynamic loading. Each VM has a 32 MiB memory budget
and a two-million-instruction budget across calls. These limits apply to
the hooks. An agent has no execution deadline.

## Verify before a run

Preview each category and any continuation using the real caller.
For example, from Codex run

```sh
cenacle council --from codex --type plan --dry-run
cenacle council --from codex --type plan --resume claude=example-id --dry-run
cenacle council --from codex --review-plan --dry-run
cenacle council --from codex --type build --agent opencode --dry-run
```

Inspect argv, instructions, Lua hooks, scratch files, writer flags and
recipients. Preview checks Lua syntax without executing the hooks or
launching a harness. Check new schemas with recorded or synthetic events
in a disposable local stand-in before sending project material.
