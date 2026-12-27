# Cenacle

Cenacle is a Rust CLI for coordinating headless coding agents. The invoking
agent owns the conversation and synthesizes the results.

- Preserve progressive disclosure in one installable skill named `cenacle`.
  Keep everyday coordination in `SKILL.md`. Put setup, configuration and
  troubleshooting in `references/config.md` and complete CLI recipes in
  `references/commands.md`. Link to details where needed so users can
  install once and agents can load only what the task requires. Extend
  this skill without requiring users to install additional skills.
- Keep the skill workflow to Preview and Execute. Preview every dispatch,
  including resumes. Only the parent resolves named skills and prepares
  the brief. Keep task-level `skills` and `prompt` in the preview. Never
  automatically inject them into child commands or input.
- Keep `--dry-run` concise. Return the task type, selected agent names
  and optional parent guidance. Reserve execution details for
  `--dry-run --verbose`. Both formats must validate the same request.
- Use one task-first Lua configuration. Each task lists agents directly
  or under `agents` alongside optional parent guidance. Give each agent
  an explicit, stable `name`. Reuse that name across tasks even when the
  commands differ. Use `plan`, `review` and `build` as the starter types and
  allow custom types.
- Default to all configured agents for each task. Repeat `--agent` to select
  a subset or `--resume` to continue named sessions. Match exact agent
  names. Never require a caller identity or infer one from a program,
  module or model. Multiple agents may use the same CLI.
- For concurrent task types, qualify `--agent`, `--model` and `--resume`
  with `TYPE:NAME`. Validate all selections and briefs before dispatch.
  An exclusive agent must be the only call across the entire invocation.
  Keep briefs and results separate by task.
- Define launch, resume, input formatting and output parsing (including
  session ID extraction) in Lua. Adding a CLI must require only config
  changes. Run complete commands without injecting flags.
- Merge home and project configurations by task type and agent name.
  Keep `cenacle init` generic. It creates an empty roster and `commands/`
  for optional Lua modules. Keep the skill Markdown-only and exercise
  its recipes in offline tests.
- Use native headless plan mode for planners whenever available. Otherwise
  use a read-only sandbox with planning instructions.
- Creating a plan and reviewing an existing plan use the same planners.
  Plan reviews are critique-only and run outside the checkout. Code reviews
  start independent review sessions. Give each reviewer the diff or revision
  range, requirements and criteria. Leave out the parent conversation,
  conclusions and other reviewers' findings.
- Keep coordination to a single request and its responses. Persistent
  orchestration state and execution graphs are out of scope. The parent
  retains each native session ID and explicitly selects agents to resume.
- Exercise the CLI end to end with local stand-ins. Default tests must
  run without paid calls, credentials, or network access.
- Prefer `proptest` property tests where broad input coverage adds value.
  Keep them fast and offline.
- Before every push to `main`, bump Cenacle's package version in `Cargo.toml`
  and update `Cargo.lock`. Verify the new version is higher than the one on
  `origin/main`. Stay on `0.x.y` until a 1.0 release is explicitly requested.
- Before handing off code, run `cargo fmt --check`, `cargo clippy --all-targets
  -- -D warnings`, and `cargo test`. Document any checks that could not run.
