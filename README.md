# Cenacle

**Give your agent a second, or third, opinion.**

Cenacle lets your agent ask other coding agents to challenge a plan, review a
diff, or implement a change. Your agent compares their answers and brings the
findings back to the conversation you're already in.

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

In Codex, ask `$cenacle initialize my config` and tell it which agents to use
for planning, review, and implementation.

See the [user guide](GUIDE.md) for other setups, CLI usage, and examples.

## License

[MIT + No Capture (MITNC-1.1)](LICENSE)
