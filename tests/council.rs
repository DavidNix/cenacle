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
    rejects(
        f.council(&["--from", "codex", "--dry-run"], ""),
        "cenacle init",
    );
    f.init();
    assert_eq!(
        fs::read(&path).unwrap(),
        include_bytes!("../config.example.jsonc")
    );
    let preview = report(
        f.council(&["--from", "codex", "--type", "review", "--dry-run"], ""),
        0,
    );
    assert_eq!(preview["agents"].as_object().unwrap().len(), 2);
    f.no_calls();
    fs::write(&path, "{}").unwrap();
    rejects(f.command().arg("init").output().unwrap(), "cannot create");
    assert_eq!(fs::read_to_string(path).unwrap(), "{}");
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
        f.council(&["--from", "codex,unknown", "--dry-run"], ""),
        "invalid value",
    );
    rejects(
        f.council(&["--from", "codex,claude,agy,opencode", "--dry-run"], ""),
        "no eligible",
    );
    rejects(
        f.council(
            &["--from", "codex,claude", "--agent", "claude", "--dry-run"],
            "",
        ),
        "no eligible",
    );
    f.no_calls();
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
        r#"{"plan":{"a":{"command":"agy","model":"oops"}}}"#,
        r#"{"review":[{"command":"claude --print"},{"command":"claude --print"}]}"#,
    ] {
        f.configure(bad);
        rejects(
            f.council(&["--from", "claude", "--dry-run"], ""),
            ".cenacle.jsonc",
        );
    }
    f.no_calls();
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
    assert_eq!(plans.len(), 2);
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
