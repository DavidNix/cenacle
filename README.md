# Cenacle

**Give your agent a second, or third, opinion.**

Cenacle lets your agent ask other coding agents to challenge a plan, review a
diff, or implement a change. Your agent compares their answers and brings the
findings back to the conversation you're already in.

> [!WARNING]
> Cenacle hasn't reached a stable release yet. Expect frequent breaking changes
> to CLI commands, configuration, and output formats.

```text
$cenacle review this migration plan. How could we lose data?
$cenacle ask the same planners how they'd roll back after the first write.
```

You choose which agents to call for each task. Mix Codex, Antigravity,
OpenCode, and Claude Code, or add another CLI through configuration alone.

## Why Cenacle?

A *cenacle* is an old word. It's a small circle of people who share an interest, especially
writers. A writer might share a draft with a few trusted readers to find out
what they missed. Cenacle gives your coding agent that same circle.

The project was inspired by [Jam Session](https://jamsession.jamon.dev/).

## Get started

From this checkout, [install the prerequisites](GUIDE.md#install), then run
these commands for Codex.

```sh
cargo install --locked --path .
npx skills add . --skill cenacle --agent codex -g
```

If you use Mise, [`mise run install`](GUIDE.md#install-the-cli) runs the
Cargo step with the project's pinned Rust toolchain.

In Codex, ask `$cenacle initialize my config` and tell it which agents to use
for planning, review, and implementation.

See the [user guide](GUIDE.md) for other setups, CLI usage, and examples.

## Design

Cenacle embeds Lua so you can teach it a new CLI without rebuilding the
binary. In [`config.lua`](skills/cenacle/references/config.md), you choose
which agents handle each task. Reusable Lua modules define how to start an
agent, format its input, read its replies, and resume a session.

For example, if a CLI streams JSON, a Lua function can pick the session ID
out of the first event and the answer out of the last. Rust validates the
configuration, runs the processes, and cleans them up. Your agent decides
what to do with the answers.

## License

[MIT + No Capture (MITNC-1.1)](LICENSE)
