# Cenacle

Cenacle is a Rust CLI for coordinating headless coding agents. The invoking
agent owns the conversation and synthesizes the results.

- Keep one skill named `cenacle`.
- Adding a new headless harness must require only configuration changes.
  Define launch and resume commands, input formatting, and output parsing
  (including session ID extraction) in configuration. Keep the Rust CLI
  generic so new harnesses work without recompiling Cenacle.
- Use `review`, `plan`, and `build` as the starter task types. Exclude all harnesses
  listed in `--from` for every role, even when an agent is named explicitly.
- Use native headless plan mode for planners whenever available. Otherwise
  use a read-only sandbox with planning instructions.
- Creating a plan and reviewing an existing plan use the same planner role.
  Plan reviews are critique-only and run outside the checkout. Code reviews
  use the reviewer role.
- Use Lua for the home and project configurations. Merge entries by task
  type and agent name. Run complete commands without injecting flags.
- Keep `cenacle init` harness-neutral. It creates an empty configuration and
  a module directory. Keep the single skill to Markdown with setup and
  harness references. Exercise the documented recipes in offline tests.
- Keep coordination to a single request and its responses. Persistent
  orchestration state and execution graphs are out of scope. The parent
  retains each native session ID and explicitly selects agents to resume.
- Exercise the CLI end to end with local stand-ins for the harnesses. Default
  tests must run without paid calls, credentials, or network access.
- Before handing off code, run `cargo fmt --check`, `cargo clippy --all-targets
  -- -D warnings`, and `cargo test`. Document any checks that could not run.
