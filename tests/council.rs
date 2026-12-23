//! Drive the installed interface, including real pipes, process exits, and config lookup.
#![cfg(unix)]

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};
use tempfile::TempDir;

const HARNESSES: [&str; 4] = ["codex", "claude", "agy", "opencode"];

struct Fixture {
    home: TempDir,
    project: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let project = home.path().join("repo");
        fs::create_dir_all(project.join("src")).unwrap();
        fs::create_dir(home.path().join("bin")).unwrap();
        for id in HARNESSES {
            let path = home.path().join("bin").join(id);
            fs::write(&path, include_str!("harness.sh")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        Self { home, project }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cenacle"));
        cmd.env_clear()
            .env("HOME", self.home.path())
            .env("PATH", self.home.path().join("bin"))
            .current_dir(self.project.join("src"));
        cmd
    }

    fn init(&self) {
        let result = self.command().arg("init").output().unwrap();
        assert!(result.status.success(), "{result:?}");
    }

    fn configure(&self, config: &str) {
        fs::write(self.project.join(".cenacle.jsonc"), config).unwrap();
    }

    fn recorded(&self, id: &str, kind: &str) -> String {
        fs::read_to_string(self.home.path().join(format!("{id}.{kind}"))).unwrap()
    }

    fn no_calls(&self) {
        for id in HARNESSES {
            assert!(!self.home.path().join(format!("{id}.args")).exists());
        }
    }

    fn council(&self, args: &[&str], input: &str) -> Output {
        let mut child = self
            .command()
            .arg("council")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }
}

fn report(out: Output, code: i32) -> Value {
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

fn rejects(out: Output, message: &str) {
    assert!(!out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(message),
        "{out:?}"
    );
    assert!(out.stdout.is_empty(), "{out:?}");
}

#[test]
fn init_creates_a_previewable_starter_and_never_overwrites_the_user_file() {
    let f = Fixture::new();
    let path = f.home.path().join(".config/cenacle/config.jsonc");
    assert!(!path.exists());
    rejects(f.council(&["--from", "codex"], ""), "cenacle init");
    f.init();
    assert_eq!(
        fs::read(&path).unwrap(),
        include_bytes!("../config.example.jsonc")
    );
    let preview = report(
        f.council(&["--from", "codex", "--type", "review", "--dry-run"], ""),
        0,
    );
    assert_eq!(preview["agents"].as_object().unwrap().len(), 3);
    f.no_calls();
    fs::write(&path, "{}").unwrap();
    rejects(f.command().arg("init").output().unwrap(), "cannot create");
    assert_eq!(fs::read_to_string(path).unwrap(), "{}");
}

#[test]
fn multiple_callers_exclude_every_matching_agent_and_preserve_the_brief() {
    for args in [
        &["--from", "claude,codex", "Review this"][..],
        &["--from", "claude", "--from", "codex,claude", "Review this"],
    ] {
        let f = Fixture::new();
        f.init();
        f.configure(r#"{"review":{"other":{"command":"codex exec --model other"}}}"#);
        let result = report(f.council(args, ""), 0);
        assert_eq!(result["from"], "claude");
        assert_eq!(result["excluded_harnesses"], json!(["claude", "codex"]));
        assert_eq!(result["agents"].as_object().unwrap().len(), 2);
        for id in ["codex", "claude"] {
            assert!(!f.home.path().join(format!("{id}.args")).exists());
        }
        assert!(f.recorded("opencode", "stdin").ends_with("Review this"));
        assert_eq!(result["agents"]["agy"]["status"], "ok");
    }
}

#[test]
fn multi_harness_environment_and_explicit_override_work_in_preview() {
    let f = Fixture::new();
    f.init();
    let mut cmd = f.command();
    cmd.env("CENACLE_FROM", "codex,claude,agy")
        .args(["council", "--dry-run"]);
    let env = report(cmd.output().unwrap(), 0);
    assert_eq!(env["agents"].as_object().unwrap().len(), 1);
    assert_eq!(env["agents"]["opencode"]["status"], "selected");
    let explicit = report(cmd.args(["--from", "opencode,agy"]).output().unwrap(), 0);
    assert_eq!(explicit["excluded_harnesses"], json!(["opencode", "agy"]));
    assert_eq!(explicit["agents"].as_object().unwrap().len(), 2);
    f.no_calls();
}

#[test]
fn multiple_exclusions_fail_safely_for_invalid_and_empty_panels() {
    let f = Fixture::new();
    f.init();
    rejects(
        f.council(&["--from", "codex,unknown", "Review"], ""),
        "invalid value",
    );
    rejects(
        f.council(&["--from", "codex,claude,agy,opencode", "Review"], ""),
        "no eligible",
    );
    rejects(
        f.council(
            &["--from", "codex,claude", "--agent", "claude", "Review"],
            "",
        ),
        "no eligible",
    );
    f.no_calls();
}

#[test]
fn each_caller_gets_three_independent_code_reviews_with_the_same_multiline_diff() {
    for caller in HARNESSES {
        let f = Fixture::new();
        f.init();
        let brief = "Adversarial review\n+ try 'quotes' $(touch injected) 💡\n";
        let result = report(f.council(&["--from", caller, "-"], brief), 0);
        assert_eq!(result["task"], "review_code");
        assert_eq!(result["from"], caller);
        assert_eq!(result["agents"].as_object().unwrap().len(), 3);
        assert!(!f.home.path().join(format!("{caller}.args")).exists());
        for id in HARNESSES.into_iter().filter(|id| *id != caller) {
            let reply = &result["agents"][id];
            assert_eq!(
                reply["answer"].as_str().unwrap().trim(),
                format!("{id} reply")
            );
            assert_eq!(reply["status"], "ok");
            assert_eq!(result["role"], "reviewer");
            assert_eq!(reply["harness"], id);
            let cwd = PathBuf::from(f.recorded(id, "cwd").trim());
            assert_eq!(
                cwd.canonicalize().unwrap(),
                f.project.join("src").canonicalize().unwrap()
            );
            let args = f.recorded(id, "args");
            let input = f.recorded(id, "stdin");
            let prompt = match id {
                "agy" => {
                    assert!(
                        args.contains("--input-format\nstream-json\n--output-format\nstream-json")
                    );
                    assert!(args.contains("--mode\nplan"));
                    let event: Value = serde_json::from_str(&input).unwrap();
                    assert_eq!(event["event"], "user");
                    event["message"]["content"].as_str().unwrap().to_owned()
                }
                "claude" => {
                    assert!(args.contains("--print\n"));
                    assert!(args.contains("--permission-mode\nplan"));
                    assert!(args.contains("--tools\nRead,Glob,Grep"));
                    input
                }
                "codex" => {
                    assert!(args.starts_with("exec\n"));
                    assert!(args.contains("--sandbox\nread-only"));
                    input
                }
                _ => {
                    assert!(args.starts_with("run\n--agent\nplan"));
                    input
                }
            };
            assert!(!args.contains("Adversarial"));
            assert!(prompt.contains("adversarial reviewer"));
            assert!(prompt.contains("Review the code or diff"));
            assert!(prompt.contains("Do not edit"));
            assert!(prompt.ends_with(brief));
            assert!(!prompt.contains("reply"));
        }
    }
}

#[test]
fn project_override_replaces_by_name_removes_and_adds_without_losing_other_agents() {
    let f = Fixture::new();
    f.init();
    f.configure(
        r#"{
        // project policy
        "review": {
            "claude": { "command": "claude --print --output-format json --model 'team model'",
                "instructions": "Check https://localhost/*x*/" },
            "agy": null,
            "second-codex": {"command":"codex exec --model different"},
        },
        "plan": {"new": {"command":"agy --mode plan"}},
    }"#,
    );
    let result = report(f.council(&["--from", "codex", "Check this"], ""), 0);
    assert_eq!(result["type"], "review");
    let agents = result["agents"].as_object().unwrap();
    assert_eq!(agents.len(), 2);
    assert_eq!(agents["claude"]["answer"], "claude reply");
    assert_eq!(agents["opencode"]["status"], "ok");
    assert!(
        f.recorded("claude", "args")
            .ends_with("--model\nteam model\n")
    );
    assert!(
        f.recorded("claude", "stdin")
            .contains("Check https://localhost/*x*/")
    );
    assert!(!f.home.path().join("codex.args").exists());
    assert!(!f.home.path().join("agy.args").exists());
}

#[test]
fn preview_uses_environment_and_nearest_config_without_launching_anything() {
    let f = Fixture::new();
    f.init();
    f.configure("invalid parent config");
    fs::write(
        f.project.join("src/.cenacle.jsonc"),
        r#"{"plan":{"claude":null}}"#,
    )
    .unwrap();
    let result = report(
        f.command()
            .env("CENACLE_FROM", "agy,opencode")
            .args(["council", "--role", "planner", "--dry-run"])
            .output()
            .unwrap(),
        0,
    );
    assert_eq!(result["agents"].as_object().unwrap().len(), 1);
    assert_eq!(result["agents"]["codex"]["status"], "selected");
    assert_eq!(result["agents"]["codex"]["harness"], "codex");
    f.no_calls();
}

#[test]
fn git_boundary_blocks_parent_project_config() {
    let f = Fixture::new();
    f.init();
    fs::write(f.project.join(".git"), "gitdir: elsewhere").unwrap();
    fs::write(f.home.path().join(".cenacle.jsonc"), "invalid").unwrap();
    report(f.council(&["--from", "agy", "--dry-run"], ""), 0);
    f.no_calls();
}

#[test]
fn rejects_unknown_caller_empty_brief_wrong_role_recursion_and_self_selection() {
    let f = Fixture::new();
    f.init();
    rejects(f.council(&[], ""), "--from");
    rejects(f.council(&["--from", "other"], ""), "invalid value");
    rejects(f.council(&["--from", "codex"], "   "), "empty");
    for name in ["codex", "claude-plan", "unknown"] {
        rejects(
            f.council(&["--from", "codex", "--agent", name], ""),
            "no eligible",
        );
    }
    rejects(
        f.command()
            .env("CENACLE_CHILD", "1")
            .args(["council", "--from", "agy", "loop"])
            .output()
            .unwrap(),
        "nested",
    );
    f.no_calls();
}

#[test]
fn invalid_overrides_stop_before_any_process_starts() {
    let f = Fixture::new();
    f.init();
    for bad in [
        "/* unclosed",
        r#"{"invalid":1}"#,
        r#"{"bad type":{}}"#,
        r#"{"plan":{"a":{}}}"#,
        r#"{"plan":{"a":{"command":"  "}}}"#,
        r#"{"plan":{"a":{"command":"codex exec 'oops"}}}"#,
        r#"{"review":{"a":{"command":"claude --print","harness":"codex"}}}"#,
        r#"{"plan":{"a":{"command":"agy","review_command":"codex exec"}}}"#,
        r#"{"plan":{"a":{"command":"agy","model":"oops"}}}"#,
        r#"{"review":[{"command":"claude --print"},{"command":"claude --print"}]}"#,
    ] {
        f.configure(bad);
        rejects(
            f.council(&["--from", "claude", "review"], ""),
            ".cenacle.jsonc",
        );
    }
    f.no_calls();
}

#[test]
fn plan_review_reuses_planners_and_keeps_relative_writes_out_of_the_project() {
    let f = Fixture::new();
    f.init();
    let plan = f.project.join("src/PLAN.md");
    let original = "1. Delete the old schema.\n2. Verify data migration.\n";
    fs::write(&plan, original).unwrap();
    fs::write(f.home.path().join("attempt-write"), "").unwrap();
    let result = report(
        f.council(&["--from", "codex", "--review-plan", "-"], original),
        0,
    );
    assert_eq!(result["task"], "review_plan");
    assert_eq!(result["role"], "planner");
    assert_eq!(result["agents"].as_object().unwrap().len(), 3);
    assert!(!f.home.path().join("codex.args").exists());
    let second = report(
        f.council(
            &[
                "--from",
                "agy",
                "--role",
                "planner",
                "--review-plan",
                "--agent",
                "codex",
            ],
            original,
        ),
        0,
    );
    assert_eq!(second["agents"]["codex"]["status"], "ok");
    assert_eq!(fs::read_to_string(plan).unwrap(), original);
    for id in HARNESSES {
        let dir = PathBuf::from(f.recorded(id, "cwd").trim());
        assert!(
            !dir.exists(),
            "scratch directory was not cleaned up: {dir:?}"
        );
        let input = f.recorded(id, "stdin");
        let prompt = if id == "agy" {
            serde_json::from_str::<Value>(&input).unwrap()["message"]["content"]
                .as_str()
                .unwrap()
                .to_owned()
        } else {
            input
        };
        assert!(prompt.contains("Critique only"));
        assert!(prompt.contains("Do not rewrite"));
        assert!(!prompt.contains("Propose a sequence"));
        assert!(prompt.ends_with(original));
    }
    let codex = f.recorded("codex", "args");
    assert!(codex.contains("--sandbox\nread-only"));
    assert!(codex.contains("--skip-git-repo-check"));
    let claude = f.recorded("claude", "args");
    assert!(claude.contains("--permission-mode\nplan"));
    assert!(claude.contains("--strict-mcp-config\n--tools\n\n"));
    let agy = f.recorded("agy", "args");
    assert!(agy.contains("--mode\nplan"));
    let settings = agy
        .split_once("--settings\n")
        .unwrap()
        .1
        .lines()
        .next()
        .unwrap();
    let settings: Value = serde_json::from_str(settings).unwrap();
    for rule in ["write_file(*)", "command(*)", "mcp(*)"] {
        assert!(
            settings["permissions"]["deny"]
                .as_array()
                .unwrap()
                .contains(&json!(rule))
        );
    }
    let opencode = f.recorded("opencode", "args");
    assert!(opencode.contains("--agent\nplan\n--standalone"));
    let policy: Value = serde_json::from_str(&f.recorded("opencode", "policy")).unwrap();
    assert_eq!(
        policy["policies"][0],
        json!({"action":"tool.use","resource":"*","effect":"deny"})
    );
}

#[test]
fn preview_and_validation_never_fall_back_to_code_review_or_implementation() {
    let f = Fixture::new();
    f.init();
    let preview = report(
        f.council(
            &["--from", "codex,claude", "--review-plan", "--dry-run"],
            "",
        ),
        0,
    );
    assert_eq!(preview["task"], "review_plan");
    assert_eq!(preview["agents"].as_object().unwrap().len(), 2);
    assert_eq!(preview["agents"]["agy"]["status"], "selected");
    assert_eq!(preview["agents"]["opencode"]["status"], "selected");
    for role in ["implementer", "reviewer"] {
        rejects(
            f.council(
                &["--from", "codex", "--review-plan", "--role", role, "plan"],
                "",
            ),
            "planner role",
        );
    }
    rejects(
        f.council(
            &[
                "--from",
                "codex",
                "--review-plan",
                "--agent",
                "agy-review",
                "plan",
            ],
            "",
        ),
        "no eligible",
    );
    rejects(
        f.council(&["--from", "codex", "--review-plan"], ""),
        "empty",
    );
    f.no_calls();
}

#[test]
fn starter_planners_use_native_plan_modes_or_read_only_fallback() {
    let f = Fixture::new();
    f.init();
    for (id, flag, mode) in [
        ("agy", "--mode", "plan"),
        ("claude", "--permission-mode", "plan"),
        ("opencode", "--agent", "plan"),
        ("codex", "--sandbox", "read-only"),
    ] {
        let caller = if id == "codex" { "agy" } else { "codex" };
        let result = report(
            f.council(
                &[
                    "--from", caller, "--role", "planner", "--agent", id, "Plan it",
                ],
                "",
            ),
            0,
        );
        assert_eq!(result["agents"][id]["status"], "ok");
        assert_eq!(result["task"], "plan");
        let args = f.recorded(id, "args");
        let mut values = args.lines();
        assert!(values.any(|arg| arg == flag), "{id}: {args}");
        assert_eq!(values.next(), Some(mode), "{id}: {args}");
        let prompt = f.recorded(id, "stdin");
        assert!(prompt.contains("independent planner. Do not edit files."));
    }
}

#[test]
fn planners_start_together_and_take_one_argument_briefs() {
    let f = Fixture::new();
    f.configure(
        r#"{"plan":{
        "one":{"command":"codex exec --sandbox read-only --model barrier","instructions":"You are an independent planner."},
        "two":{"command":"claude --print --permission-mode plan --output-format json --model barrier","instructions":"You are an independent planner."}
    }}"#,
    );
    let result = report(
        f.council(&["--from", "opencode", "--role", "planner", "Plan it"], ""),
        0,
    );
    assert_eq!(result["agents"].as_object().unwrap().len(), 2);
    for id in ["claude", "codex"] {
        let text = f.recorded(id, "stdin");
        assert!(text.contains("independent planner"));
        assert!(text.ends_with("Plan it"));
    }
}

#[test]
fn implementers_require_a_single_target_and_get_native_edit_modes() {
    let f = Fixture::new();
    f.init();
    rejects(
        f.council(&["--from", "agy", "--role", "implementer", "work"], ""),
        "multiple agents",
    );
    f.no_calls();
    for (id, command, mode) in [
        (
            "claude",
            "claude --print --permission-mode acceptEdits --output-format json",
            "acceptEdits",
        ),
        (
            "agy",
            "agy --input-format stream-json --output-format stream-json --mode accept-edits",
            "accept-edits",
        ),
        (
            "codex",
            "codex exec --sandbox workspace-write",
            "workspace-write",
        ),
        ("opencode", "opencode run --agent build", "build"),
    ] {
        f.configure(&json!({"implement":{"chosen":{"command":command,"writes":true,"instructions":"You are an implementer."}}}).to_string());
        let caller = if id == "codex" { "agy" } else { "codex" };
        let result = report(
            f.council(
                &[
                    "--from",
                    caller,
                    "--role",
                    "implementer",
                    "--agent",
                    "chosen",
                    "Fix it",
                ],
                "",
            ),
            0,
        );
        assert_eq!(result["agents"].as_object().unwrap().len(), 1);
        assert!(f.recorded(id, "args").lines().any(|arg| arg == mode));
        assert!(f.recorded(id, "stdin").contains("an implementer"));
    }
}

#[test]
fn missing_harness_nonzero_and_malformed_output_preserve_successful_sibling() {
    let f = Fixture::new();
    f.configure(
        r#"{"review":{
        "good":{"command":"codex exec"},
        "broken":{"command":"agy --input-format stream-json --output-format stream-json --model corrupt"},
        "missing":{"command":"claude --print"},
        "offline":{"command":"agy --input-format stream-json --output-format stream-json --model offline"}
    }}"#,
    );
    fs::remove_file(f.home.path().join("bin/claude")).unwrap();
    let result = report(f.council(&["--from", "opencode", "Review"], ""), 1);
    let agents = &result["agents"];
    assert_eq!(agents["good"]["answer"], "codex reply");
    for (name, msg) in [
        ("broken", "invalid agy JSON"),
        ("missing", "starting claude"),
        ("offline", "model unavailable"),
    ] {
        assert_eq!(agents[name]["status"], "failed");
        assert!(
            agents[name]["error"].as_str().unwrap().contains(msg),
            "{agents}"
        );
    }
}

#[test]
fn empty_answers_fail_even_when_the_harness_exits_successfully() {
    let f = Fixture::new();
    f.configure(r#"{"review":{"blank":{"command":"codex exec --model empty"}}}"#);
    let result = report(f.council(&["--from", "claude", "Review"], ""), 1);
    assert_eq!(result["agents"]["blank"]["error"], "empty answer");
}

#[test]
fn large_briefs_and_stderr_do_not_deadlock_or_leak_into_the_report() {
    let f = Fixture::new();
    f.configure(
        r#"{"review":{
        "busy":{"command":"codex exec --model busy"}
    }}"#,
    );
    let brief = "plan\n".repeat(100000);
    let result = report(f.council(&["--from", "agy"], &brief), 0);
    assert_eq!(result["agents"]["busy"]["answer"], "codex reply");
    assert!(f.recorded("codex", "stdin").ends_with(&brief));
}

#[test]
fn custom_type_runs_exact_argv_as_previewed_with_no_shell_or_hidden_flags() {
    let f = Fixture::new();
    let command = r#"codex custom --flag 'two words' "" '$HOME' ';' '--model=something' "#;
    f.configure(&json!({"threat-model":{"skeptic":{"command":command}}}).to_string());
    let options = [
        "--from",
        "claude",
        "--type",
        "threat-model",
        "--agent",
        "skeptic",
    ];
    let mut preview = options.to_vec();
    preview.push("--dry-run");
    let selected = report(f.council(&preview, ""), 0);
    assert_eq!(selected["type"], "threat-model");
    let call = &selected["agents"]["skeptic"];
    assert_eq!(call["command"], command);
    assert_eq!(
        call["argv"],
        json!([
            "codex",
            "custom",
            "--flag",
            "two words",
            "",
            "$HOME",
            ";",
            "--model=something"
        ])
    );
    assert_eq!(call["harness"], "codex");
    f.no_calls();
    let brief = "Keep \"quotes\" and $(whoami)\nsecond line";
    let run = report(f.council(&options, brief), 0);
    assert_eq!(run["agents"]["skeptic"]["answer"], "codex reply");
    assert_eq!(
        f.recorded("codex", "args"),
        "custom\n--flag\ntwo words\n\n$HOME\n;\n--model=something\n"
    );
    assert_eq!(f.recorded("codex", "stdin"), brief);
    assert!(run["agents"]["skeptic"].get("command").is_none());
}

#[test]
fn wrappers_and_new_harnesses_respect_exclusions_and_receive_plain_text() {
    let f = Fixture::new();
    let tool = f.home.path().join("bin/newtool");
    fs::write(&tool, "#!/bin/sh\n/bin/cat\n").unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    f.configure(
        r#"{"design":[
        {"name":"local","command":"newtool --print"},
        {"name":"via-wrapper","harness":"codex","command":"newtool --provider codex"},
        {"name":"second","command":"newtool --other"}
    ]}"#,
    );
    let result = report(
        f.council(&["--from", "codex", "--type", "design", "hello"], ""),
        0,
    );
    assert_eq!(result["agents"].as_object().unwrap().len(), 2);
    assert_eq!(result["agents"]["local"]["answer"], "hello");
    assert_eq!(result["agents"]["second"]["harness"], "newtool");
    rejects(
        f.council(
            &[
                "--from",
                "codex",
                "--type",
                "design",
                "--agent",
                "via-wrapper",
            ],
            "",
        ),
        "no eligible",
    );
    let other = report(
        f.council(&["--from", "newtool", "--type", "design", "hello"], ""),
        0,
    );
    assert_eq!(other["agents"].as_object().unwrap().len(), 1);
    assert_eq!(other["agents"]["via-wrapper"]["harness"], "codex");
    rejects(
        f.council(&["--from", "agy", "--type", "unknown", "--dry-run"], ""),
        "unknown type",
    );
}

#[test]
fn merge_is_scoped_to_the_type_and_replaces_whole_invocations() {
    let f = Fixture::new();
    f.init();
    f.configure(r#"{
        "plan":[{"name":"claude","command":"claude -p --permission-mode plan --model 'team model'"}],
        "review":{"claude":null,"external":{"command":"claude --print"}},
        "qa":{"claude":{"command":"claude -p"}}
    }"#);
    let preview = |kind| {
        report(
            f.council(&["--from", "codex", "--type", kind, "--dry-run"], ""),
            0,
        )
    };
    let drafting = preview("plan");
    let plans = drafting["agents"].as_object().unwrap();
    assert_eq!(plans.len(), 3);
    assert_eq!(
        plans["claude"]["argv"],
        json!([
            "claude",
            "-p",
            "--permission-mode",
            "plan",
            "--model",
            "team model"
        ])
    );
    assert!(plans["claude"].get("instructions").is_none());
    let critique = report(
        f.council(&["--from", "codex", "--review-plan", "--dry-run"], ""),
        0,
    );
    assert_eq!(
        critique["agents"]["claude"]["argv"],
        plans["claude"]["argv"]
    );
    assert_eq!(critique["agents"]["claude"]["isolated"], true);
    let review = preview("review");
    assert!(review["agents"].get("claude").is_none());
    assert_eq!(
        review["agents"]["external"]["argv"],
        json!(["claude", "--print"])
    );
    assert_eq!(preview("qa")["agents"]["claude"]["command"], "claude -p");
    assert_eq!(preview("implement")["agents"]["opencode"]["writes"], true);
    f.no_calls();
}

#[test]
fn arbitrary_writing_types_are_single_agent_and_cannot_review_a_plan() {
    let f = Fixture::new();
    f.configure(r#"{
        "fix":{"one":{"command":"codex exec","writes":true},"two":{"command":"opencode run","writes":true}},
        "plan":{"one":{"command":"codex exec","writes":true}}
    }"#);
    rejects(
        f.council(&["--from", "agy", "--type", "fix", "work"], ""),
        "multiple agents",
    );
    rejects(
        f.council(&["--from", "agy", "--review-plan", "work"], ""),
        "cannot use a writer",
    );
    f.no_calls();
}

#[test]
fn a_plain_text_command_for_a_known_harness_uses_plain_streams() {
    let f = Fixture::new();
    let claude = f.home.path().join("bin/claude");
    fs::write(claude, "#!/bin/sh\n/bin/cat\n").unwrap();
    f.configure(r#"{"review":{"focus":{"command":"claude --print"}}}"#);
    let result = report(f.council(&["--from", "codex", "hello"], ""), 0);
    assert_eq!(result["agents"]["focus"]["answer"], "hello");
}

fn wait_until(mut done: impl FnMut() -> bool) {
    for _ in 0..250 {
        if done() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("process did not reach the expected state");
}

#[test]
fn launcher_exit_closes_inherited_pipes_and_removes_helpers() {
    let f = Fixture::new();
    f.configure(r#"{"review":{"one":{"command":"claude --model orphan"}}}"#);
    let mut child = f
        .command()
        .args(["council", "--from", "codex", "hello"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    wait_until(|| child.try_wait().unwrap().is_some());
    let result = report(child.wait_with_output().unwrap(), 0);
    assert_eq!(result["agents"]["one"]["answer"], "finished");
    assert_gone(&f, "claude");
}

fn assert_gone(f: &Fixture, name: &str) {
    let pid =
        rustix::process::Pid::from_raw(f.recorded(name, "helper").trim().parse().unwrap()).unwrap();
    wait_until(|| rustix::process::test_kill_process(pid) == Err(rustix::io::Errno::SRCH));
}

#[test]
fn signals_clean_up_all_agent_groups_and_isolated_directories() {
    use rustix::process::{Pid, Signal, kill_process};
    for (signal, code) in [(Signal::TERM, 143), (Signal::INT, 130), (Signal::HUP, 129)] {
        let f = Fixture::new();
        f.configure(r#"{"plan":{"one":{"command":"claude --model hanging"},"two":{"command":"codex --model hanging"}}}"#);
        let mut child = f
            .command()
            .args(["council", "--from", "agy", "--review-plan", "hello"])
            .spawn()
            .unwrap();
        wait_until(|| {
            ["claude", "codex"]
                .iter()
                .all(|id| f.home.path().join(format!("{id}.helper")).exists())
        });
        kill_process(Pid::from_raw(child.id() as i32).unwrap(), signal).unwrap();
        wait_until(|| child.try_wait().unwrap().is_some());
        assert_eq!(child.wait().unwrap().code(), Some(code));
        for id in ["claude", "codex"] {
            assert_gone(&f, id);
            assert!(!PathBuf::from(f.recorded(id, "cwd").trim()).exists());
        }
    }
}
