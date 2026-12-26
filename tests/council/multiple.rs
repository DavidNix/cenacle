//! One council, multiple tasks. Exercise the CLI through real processes.
use super::{CONFIG_GUIDE, Fixture, assert_gone, recipes, rejects, report, wait_until};
use serde_json::json;

const BOTH: &[&str] = &["--type", "review", "--type", "security"];
const BRIEFS: &str = r#"{"security":"Trace data flow.","review":"Check the logic."}"#;

#[test]
fn repeated_qualified_agent_selections_stay_within_their_tasks() {
    let f = Fixture::new();
    f.install_panel();
    let args = [
        "--type",
        "review",
        "--type",
        "plan",
        "--agent",
        "review:codex",
        "--agent",
        "plan:codex",
        "--agent",
        "review:agy",
        "--dry-run",
    ];
    assert_eq!(
        report(f.council(&args, ""), 0),
        json!({"tasks": {
            "plan": {"agents":["codex"]},
            "review": {"agents":["agy","codex"]}
        }})
    );
    f.no_calls();
}

#[test]
fn previews_scope_guidance_selection_and_overrides_to_each_type() {
    let f = Fixture::new();
    f.install_config(
        &["codex", "agy"],
        recipes::code_after(CONFIG_GUIDE, "## Concurrent tasks"),
    );
    let args = [
        "--agent",
        "review:neon",
        "--type",
        "review",
        "--model",
        "security:neon=provider/large:latest",
        "--type",
        "security",
        "--model",
        "review:neon=small",
    ];
    let compact = report(f.council(&[&args[..], &["--dry-run"]].concat(), ""), 0);
    assert_eq!(
        compact,
        json!({"tasks": {
            "review": {"skills":["code-review"], "agents":["neon"]},
            "security": {"skills":["security-review"], "agents":["astra","neon"]}
        }})
    );
    let debug = f.verbose_preview(&args);
    assert!(debug.get("from").is_none());
    assert!(debug.get("excluded_agents").is_none());
    for (task, model) in [("review", "small"), ("security", "provider/large:latest")] {
        let details = &debug["tasks"][task];
        assert_eq!(details["skills"], compact["tasks"][task]["skills"]);
        assert_eq!(details["agents"]["neon"]["argv"][2], model);
    }
    f.no_calls();
}

#[test]
fn same_name_runs_concurrently_with_separate_briefs_models_and_sessions() {
    let f = Fixture::new();
    // The existing stand-ins wait for each other's input before returning.
    f.install_config(
        &["codex", "claude"],
        r#"
        local codex = require("commands.codex")
        local claude = require("commands.claude")
        return {
            review = { prompt = "Parent only", agents = {
                codex { name="neon", model="default" }, {name="extra", command="agy"},
            } },
            security = { skills = {"security-review"}, agents = {
                claude { name="neon", model="default" }, {name="extra", command="opencode"},
            } },
        }
    "#,
    );
    let args = [
        BOTH,
        &[
            "--agent",
            "security:neon",
            "--agent",
            "review:neon",
            "--model",
            "review:neon=barrier-code",
            "--model",
            "security:neon=barrier-security",
        ],
    ]
    .concat();
    let result = report(f.council(&args, BRIEFS), 0);
    assert_eq!(f.recorded("codex", "stdin"), "Check the logic.");
    assert_eq!(f.recorded("claude", "stdin"), "Trace data flow.");
    for (kind, tool, model) in [
        ("review", "codex", "barrier-code"),
        ("security", "claude", "barrier-security"),
    ] {
        let task = &result["tasks"][kind];
        assert!(task.get("skills").is_none() && task.get("prompt").is_none());
        assert_eq!(task["agents"].as_object().unwrap().len(), 1);
        let agent = &task["agents"]["neon"];
        assert_eq!(agent["status"], "ok");
        assert_eq!(agent["session_id"], format!("{tool}-111"));
        assert_eq!(agent["answer"], format!("{tool} reply"));
        assert!(f.recorded(tool, "args").contains(model));
    }
    let follow_up = [
        BOTH,
        &[
            "--resume",
            "review:neon=codex-111",
            "--resume",
            "security:neon=claude-111",
            "--model",
            "security:neon=second",
            BRIEFS,
        ],
    ]
    .concat();
    let continued = report(f.council(&follow_up, ""), 0);
    for (kind, tool, model) in [
        ("review", "codex", "default"),
        ("security", "claude", "second"),
    ] {
        let args = f.recorded(tool, "args");
        assert!(args.contains(&format!("{tool}-111")));
        assert!(args.contains(model));
        assert_eq!(
            continued["tasks"][kind]["agents"],
            result["tasks"][kind]["agents"]
        );
    }
}

#[test]
fn a_single_exclusive_call_rejects_the_whole_request_after_selection() {
    let f = Fixture::new();
    f.configure(
        r#"return {
        review = { same = { command = "codex" } },
        security = {
            same = { command = "claude", concurrency = "exclusive",
                     resume = "claude --resume {session_id}", output = function() end },
            other = { command = "agy" },
        },
    }"#,
    );
    for flags in [
        ["--agent", "security:same"],
        ["--resume", "security:same=abc"],
    ] {
        for tail in [&[][..], &["--dry-run"], &["--dry-run", "--verbose"]] {
            rejects(
                f.council(&[BOTH, &flags, tail].concat(), BRIEFS),
                "exclusive",
            );
        }
    }
    f.no_calls();
    let allowed = f.verbose_preview(&[BOTH, &["--agent", "security:other"]].concat());
    assert_eq!(
        allowed["tasks"]["security"]["agents"]["other"]["concurrency"],
        "parallel"
    );
    f.configure(
        r#"
        local exclusive = { command = "codex", concurrency = "exclusive" }
        return { review = { a = exclusive }, security = { b = exclusive } }
    "#,
    );
    rejects(f.council(BOTH, BRIEFS), "exclusive");
    f.no_calls();
}

#[test]
fn ambiguous_conflicting_and_ineligible_targets_never_start_a_partial_council() {
    let f = Fixture::new();
    f.configure(
        r#"
        local team = {
            neon = { command = "codex {model}", model = "small",
                     resume = "codex {session_id}", output = function() end },
            astra = { command = "claude" },
        }
        return {review=team, security=team}
    "#,
    );
    for (flags, error) in [
        (vec!["--type", "review"], "duplicate --type"),
        (vec!["--type", "missing"], "unknown type"),
        (vec!["--agent", "neon"], "TYPE:NAME"),
        (vec!["--resume", "neon=id"], "TYPE:NAME"),
        (vec!["--model", "neon=x"], "TYPE:NAME"),
        (vec!["--agent", "plan:neon"], "plan"),
        (vec!["--agent", "review:neon:other"], "--agent"),
        (vec!["--agent", "security:"], "--agent"),
        (vec!["--model", "security:missing=x"], "--model"),
        (
            vec!["--agent", "security:neon", "--agent", "security:neon"],
            "--agent",
        ),
        (
            vec!["--resume", "review:neon=a", "--resume", "review:neon=b"],
            "duplicate",
        ),
        (
            vec!["--model", "security:neon=a", "--model", "security:neon=b"],
            "duplicate",
        ),
        (
            vec!["--agent", "review:astra", "--resume", "review:neon=id"],
            "cannot be used",
        ),
        (
            vec!["--agent", "security:astra", "--agent", "security:missing"],
            "no eligible",
        ),
        (vec!["--resume", "review:missing=id"], "no eligible"),
        (
            vec!["--agent", "review:astra", "--model", "review:neon=x"],
            "--model",
        ),
        (vec!["--review-plan"], "planner role"),
    ] {
        for tail in [&[][..], &["--dry-run"], &["--dry-run", "--verbose"]] {
            rejects(f.council(&[BOTH, &flags, tail].concat(), BRIEFS), error);
        }
    }
    f.no_calls();
}

#[test]
fn briefs_must_match_all_requested_types_exactly_and_only_once() {
    let f = Fixture::new();
    f.configure(
        r#"return {
        review = {a = {command = "codex"}}, security = {b = {command = "agy"}}
    }"#,
    );
    for invalid in [
        "a shared brief",
        "[]",
        "{}",
        r#"{"review":"r"}"#,
        r#"{"review":"r","security":"s","extra":"x"}"#,
        r#"{"review":"r","security":"  \n"}"#,
        r#"{"review":"r","security":null}"#,
        r#"{"review":"r","security":"s","review":"duplicate"}"#,
        r#"{"review":"r","security":"s"} trailing"#,
    ] {
        rejects(f.council(BOTH, invalid), "brief");
    }
    f.no_calls();
}

#[test]
fn partial_failure_keeps_other_tasks_and_single_task_output_is_unchanged() {
    let f = Fixture::new();
    f.configure(
        r#"return {
        review = {a = {command = "codex"}}, security = {a = {command = "agy --model offline"}}
    }"#,
    );
    let result = report(f.council(BOTH, BRIEFS), 1);
    assert_eq!(result["tasks"]["review"]["agents"]["a"]["status"], "ok");
    assert_eq!(
        result["tasks"]["security"]["agents"]["a"]["status"],
        "failed"
    );
    let single = report(f.council(&["--agent", "review:a"], BRIEFS), 0);
    assert_eq!(single["type"], "review");
    assert!(single.get("tasks").is_none());
    assert_eq!(single["agents"], result["tasks"]["review"]["agents"]);
    assert_eq!(f.recorded("codex", "stdin"), BRIEFS);
}

#[test]
fn shared_agent_has_independent_lua_hooks_and_results_per_task() {
    let f = Fixture::new();
    f.configure(
        r#"
        local last_brief
        local shared = {
            name = "neon", model = "default", command = "echo-agent {model}",
            input = function(prompt)
                assert(last_brief == nil)
                last_brief = prompt
                return prompt
            end,
            output = function(event)
                assert(event.brief == last_brief)
                return { answer = event.model .. " " .. last_brief, session_id = event.brief }
            end,
        }
        local team = { shared, { name = "astra", command = "codex" } }
        return { review = team, security = team, audit = team }
    "#,
    );
    // Repeat the same executable and agent name across three tasks.
    let tool = f.home.path().join("bin/echo-agent");
    std::fs::copy(f.home.path().join("bin/codex"), &tool).unwrap();
    std::fs::write(
        &tool,
        r#"#!/bin/sh
printf '{"brief":"%s","model":"%s"}\n' "$(/bin/cat)" "$1"
"#,
    )
    .unwrap();
    let args = [
        "--agent",
        "security:neon",
        "--agent",
        "review:neon",
        "--agent",
        "audit:neon",
        "--type",
        "security",
        "--type",
        "audit",
        "--type",
        "review",
        "--model",
        "security:neon=large",
        "--model",
        "review:neon=small",
    ];
    let reply = report(
        f.council(
            &args,
            r#"{"review":"one","security":"two","audit":"three"}"#,
        ),
        0,
    );
    for (kind, answer, id) in [
        ("review", "small one", "one"),
        ("security", "large two", "two"),
        ("audit", "default three", "three"),
    ] {
        assert_eq!(
            reply["tasks"][kind]["agents"],
            json!({"neon":{"status":"ok","answer":answer,"session_id":id}})
        );
    }
    f.no_calls(); // Only the selected echo-agent ran.
}

#[test]
fn critique_isolation_and_resumption_are_scoped_to_their_own_tasks() {
    let f = Fixture::new();
    f.install_panel();
    let args = [
        "--type",
        "plan",
        "--type",
        "review",
        "--review-plan",
        "--agent",
        "plan:codex",
        "--resume",
        "review:claude=claude-111",
    ];
    let preview = f.verbose_preview(&args);
    assert_eq!(preview["tasks"]["plan"]["task"], "review_plan");
    assert_eq!(
        preview["tasks"]["plan"]["agents"]["codex"]["isolated"],
        true
    );
    assert_eq!(
        preview["tasks"]["review"]["agents"]["claude"]["isolated"],
        false
    );
    f.no_calls();
    let result = report(
        f.council(&args, r#"{"review":"diff","plan":"plan text"}"#),
        0,
    );
    assert!(
        result["tasks"]["plan"]["agents"]["codex"]
            .get("session_id")
            .is_none()
    );
    assert_eq!(
        result["tasks"]["review"]["agents"]["claude"]["session_id"],
        "claude-111"
    );
    assert!(!std::path::Path::new(f.recorded("codex", "cwd").trim()).exists());
    assert!(f.recorded("codex", "stdin").ends_with("plan text"));
    assert!(f.recorded("claude", "stdin").ends_with("diff"));
    assert!(
        f.recorded("claude", "args")
            .contains("--resume\nclaude-111\n")
    );
}

#[test]
fn cli_conflicts_still_exit_two_and_unknown_types_list_the_whole_roster() {
    let f = Fixture::new();
    f.install_panel();
    for args in [
        &["--agent", "codex", "--agent", "review:codex"][..],
        &["--resume", "codex=id", "--agent", "codex"],
        &["--resume", "codex=id", "--review-plan"],
        &["--type", "review", "--type", "review"],
    ] {
        let out = f.council(&[&["--dry-run"][..], args].concat(), "");
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        rejects(out, "error:");
    }
    rejects(
        f.council(&["--type", "review", "--type", "unknown", "--dry-run"], ""),
        "Configured types: build, plan, review",
    );
    f.no_calls();
}

#[test]
fn cancelling_a_council_cleans_up_processes_across_tasks() {
    use rustix::process::{Pid, Signal, kill_process};
    let f = Fixture::new();
    f.configure(
        r#"return {
        review = { neon = { command = "codex --model hanging" } },
        security = { neon = { command = "claude --model hanging" } },
    }"#,
    );
    let mut child = f
        .command()
        .arg("council")
        .args(BOTH)
        .arg(BRIEFS)
        .spawn()
        .unwrap();
    wait_until(|| {
        ["codex", "claude"].iter().all(|tool| {
            std::fs::metadata(f.home.path().join(format!("{tool}.helper")))
                .is_ok_and(|file| file.len() > 0)
        })
    });
    kill_process(Pid::from_raw(child.id() as i32).unwrap(), Signal::TERM).unwrap();
    wait_until(|| child.try_wait().unwrap().is_some());
    assert_eq!(child.wait().unwrap().code(), Some(143));
    for tool in ["codex", "claude"] {
        assert_gone(&f, tool);
    }
}
