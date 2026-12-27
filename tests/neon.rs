//! Run the same disposable Git scenarios with a closed PATH or opt into real Neon.
//! Live runs send only fixture content and can consume quota.
#![cfg(unix)]

use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::process::Command;

use serde_json::{Value, json};
use tempfile::TempDir;

#[path = "support/recipes.rs"]
mod recipes;
#[path = "support/repo.rs"]
mod repo;
use repo::{checked, git};

const ROSTER: &str = r#"
local agy = require("commands.agy")
local neon = agy { name = "neon", model = "gemini-4-neon-xhigh" }
return {
  plan = { neon },
  review = { skills = {"code-review"}, agents = { neon } },
  inspect = { neon },
  ["security-review"] = {
    skills = {"security-review"},
    agents = { agy { name = "neon", model = "gemini-4-neon-high" } },
  },
  build = {
    agy { name = "orchestrator", model = "gemini-pro-orchestrator-neon", mode = "auto", concurrency = "exclusive" },
  },
}"#;

fn marker(name: &str) -> String {
    format!("{name}-{:016x}", RandomState::new().hash_one(name))
}

struct Fixture {
    root: TempDir,
    repo: PathBuf,
    live: bool,
    old: String,
    new: String,
}

impl Fixture {
    fn new(live: bool, linked: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().canonicalize().unwrap();
        recipes::install(&dir, &["agy"]);
        fs::write(dir.join("config.lua"), ROSTER).unwrap();
        if !live {
            let bin = dir.join("bin");
            fs::create_dir(&bin).unwrap();
            let node = checked(Command::new("node").args(["-p", "process.execPath"]));
            symlink(node.trim(), bin.join("node")).unwrap();
            let git_path = checked(Command::new("sh").args(["-c", "command -v git"]));
            symlink(git_path.trim(), bin.join("git")).unwrap();
            let tool = bin.join("agy");
            fs::write(&tool, include_str!("fixtures/neon.cjs")).unwrap();
            fs::set_permissions(tool, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut repo = dir.join(if live {
            "base"
        } else {
            "base 'quoted' \"test\""
        });
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "--template="]);
        let old = marker("OLD");
        fs::write(
            repo.join("bill.js"),
            format!("export const total = (n, price) => n * price // {old}\n"),
        )
        .unwrap();
        git(&repo, &["add", "bill.js"]);
        git(&repo, &["commit", "-qm", "Billing fixture"]);
        if linked {
            git(&repo, &["worktree", "add", "--detach", "../linked", "HEAD"]);
            repo = dir.join("linked");
        }
        let mut fixture = Self {
            root,
            repo,
            live,
            old,
            new: String::new(),
        };
        fixture.change();
        fixture
    }

    fn change(&mut self) {
        self.new = marker("NEW");
        fs::write(self.repo.join("bill.js"), format!(
            "export const total = (n, price, privateNote) => {{ console.log(privateNote); return n + price }} // {}\n", self.new
        )).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cenacle"));
        if !self.live {
            cmd.env_clear()
                .env("HOME", self.root.path())
                .env("PATH", self.root.path().join("bin"));
        }
        cmd.current_dir(&self.repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_WORK_TREE")
            .env("PWD", &self.repo)
            .args(["council", "--config"])
            .arg(self.root.path().join("config.lua"))
            .args(args);
        cmd
    }

    fn check_preview(&self, task: &Value, kind: &str, isolated: bool) {
        assert_eq!(task["agents"].as_object().unwrap().len(), 1);
        let is_build = kind == "build";
        let name = if is_build { "orchestrator" } else { "neon" };
        let call = &task["agents"][name];
        assert_eq!(call["isolated"], isolated);
        let argv = call["argv"].as_array().unwrap();
        let flag = |name: &str| &argv[argv.iter().position(|a| a == name).unwrap() + 1];
        let model = if is_build {
            "gemini-pro-orchestrator-neon"
        } else if kind == "security-review" {
            "gemini-4-neon-high"
        } else {
            "gemini-4-neon-xhigh"
        };
        assert_eq!(argv[0], "agy");
        assert_eq!(flag("--model"), model);
        assert_eq!(flag("--mode"), if is_build { "auto" } else { "plan" });
        assert!(argv.contains(&json!("--sandbox")));
        assert_eq!(argv.contains(&json!("--disable-slash-commands")), is_build);
        assert!(!argv.contains(&json!("--dangerously-skip-permissions")));
        if is_build {
            assert_eq!(call["concurrency"], "exclusive");
        }
        if isolated {
            assert!(!argv.contains(&json!("--settings")));
            return;
        }
        let settings: Value = serde_json::from_str(flag("--settings").as_str().unwrap()).unwrap();
        let mut expected = json!({"toolPermission": "proceed-in-sandbox"});
        if self.repo.join(".git").is_file() {
            let dir = git(
                &self.repo,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            );
            expected["permissions"] =
                json!({"allow": ["read_file(.git)", format!("read_file({})", dir.trim())]});
        }
        assert_eq!(settings, expected);
    }

    fn invoke(&self, args: &[&str], prompt: &str) -> Value {
        let preview = checked(self.command(args).args(["--dry-run", "--verbose"]));
        eprintln!("{preview}");
        let selected: Value = serde_json::from_str(&preview).unwrap();
        let is_build = if let Some(tasks) = selected["tasks"].as_object() {
            assert_eq!(tasks.len(), 2);
            for kind in ["review", "security-review"] {
                self.check_preview(&tasks[kind], kind, false);
            }
            false
        } else {
            let kind = selected["type"].as_str().unwrap();
            self.check_preview(&selected, kind, args.contains(&"--review-plan"));
            kind == "build"
        };
        let before = self.snapshot();
        let mut command = self.command(args);
        if !self.live {
            command.env("NEON_PREVIEW", preview);
        }
        let out = command.arg(prompt).output().unwrap();
        if !is_build {
            assert_eq!(
                before,
                self.snapshot(),
                "read-only task changed the checkout"
            );
        }
        eprintln!("{}", String::from_utf8_lossy(&out.stdout));
        assert!(
            out.status.success(),
            "council failed ({}) {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn snapshot(&self) -> [String; 3] {
        [
            git(&self.repo, &["rev-parse", "HEAD"]),
            git(&self.repo, &["diff", "--binary", "HEAD"]),
            git(
                &self.repo,
                &[
                    "status",
                    "--porcelain",
                    "--ignored",
                    "--untracked-files=all",
                ],
            ),
        ]
    }

    fn check(&self, report: &Value, label: &str) -> String {
        let reply = &report["agents"]["neon"];
        assert_eq!(reply["status"], "ok");
        let answer = reply["answer"].as_str().unwrap();
        for proof in [label, &self.old, &self.new] {
            assert!(answer.contains(proof), "missing {proof} in {answer}");
        }
        reply["session_id"].as_str().unwrap().to_owned()
    }
}

const INSPECT: &str = "Read-only disposable fixture. Run git diff -- bill.js. Quote both full OLD- and NEW- markers from the removed and added lines in your final response. No edits, tests, delegation or external services. Keep the response under 100 words.";

fn plan_and_resume_for(f: &mut Fixture, kind: &str) -> String {
    let label = marker("PLAN");
    let first = f.invoke(
        &["--type", kind, "--agent", "neon"],
        &format!(
            "{INSPECT} Include {label} in your answer and remember it for this session. Plan a correction to the arithmetic."
        ),
    );
    let id = f.check(&first, &label);
    f.change();
    let next = f.invoke(
        &["--type", kind, "--resume", &format!("neon={id}")],
        &format!(
            "{INSPECT} The diff has changed. Repeat the original PLAN- marker from memory and revise the plan."
        ),
    );
    assert_eq!(f.check(&next, &label), id);
    id
}

fn critique(f: Fixture) {
    let result = f.invoke(&["--review-plan", "--agent", "neon"],
        "Critique this whole plan. Preserve unpaid orders. Step 1 discards unpaid orders. Step 2 verifies the copy. Mention the affected orders.");
    let reply = &result["agents"]["neon"];
    assert!(
        reply["answer"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("unpaid")
    );
    assert!(reply.get("session_id").is_none());
}

fn reviews(f: Fixture, kind: Option<&str>) {
    let review = marker("REVIEW");
    let security = marker("SECURITY");
    let briefs = json!({
        "review": format!("{INSPECT} Include {review}. Rank the arithmetic regression by severity."),
        "security-review": format!("{INSPECT} Include {security}. Review private customer data handling in the change."),
    });
    if let Some(kind) = kind {
        let result = f.invoke(
            &["--type", kind, "--agent", "neon"],
            briefs[kind].as_str().unwrap(),
        );
        f.check(&result, if kind == "review" { &review } else { &security });
    } else {
        let result = f.invoke(
            &[
                "--type",
                "review",
                "--type",
                "security-review",
                "--agent",
                "review:neon",
                "--agent",
                "security-review:neon",
            ],
            &briefs.to_string(),
        );
        let tasks = &result["tasks"];
        let code = f.check(&tasks["review"], &review);
        let audit = f.check(&tasks["security-review"], &security);
        assert_ne!(code, audit);
        assert!(!tasks["review"].to_string().contains(&security));
        assert!(!tasks["security-review"].to_string().contains(&review));
    }
}

fn build(f: Fixture) {
    let git_head_note = if f.repo.join(".git").is_file() {
        let dir = git(
            &f.repo,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        );
        format!(" and {}/HEAD", dir.trim())
    } else {
        String::new()
    };
    let prompt = format!(
        "Read {}{git_head_note} and run git diff -- bill.js. Fix bill.js so it exports `export const total = (n, price) => n * price` with no privateNote or console.log. Verify with node and report briefly.",
        f.repo.join(".git").display()
    );
    let result = f.invoke(&["--type", "build", "--agent", "orchestrator"], &prompt);
    let reply = &result["agents"]["orchestrator"];
    assert_eq!(reply["status"], "ok");
    assert!(!reply["session_id"].as_str().unwrap().is_empty());
    let updated = fs::read_to_string(f.repo.join("bill.js")).unwrap();
    assert!(
        !updated.contains("privateNote"),
        "bill.js still contains privateNote: {updated}"
    );
    assert!(
        updated.contains("n * price"),
        "bill.js missing multiplication: {updated}"
    );
    checked(Command::new("node").current_dir(&f.repo).args([
        "--input-type=module",
        "-e",
        "import { total } from './bill.js'; if (total(3, 4) !== 12) process.exit(1)",
    ]));
}

// Keep each live workflow runnable independently, even if another one fails.
macro_rules! scenarios {
    ($name:ident, $linked:expr) => {
        mod $name {
            use super::*;

            #[test]
            fn offline_plan_and_resume_across_task_types() {
                let mut f = Fixture::new(false, $linked);
                let mut sessions = std::collections::BTreeSet::new();
                // Use the same agent and checkout for all three conversations.
                for kind in ["plan", "review", "inspect"] {
                    let id = plan_and_resume_for(&mut f, kind);
                    assert!(sessions.insert(id), "{kind} reused another task's session");
                }
            }

            #[test]
            fn offline() {
                let fixture = || Fixture::new(false, $linked);
                critique(fixture());
                reviews(fixture(), Some("review"));
                reviews(fixture(), Some("security-review"));
                reviews(fixture(), None);
                super::build(fixture());
            }

            #[test]
            #[ignore = "two live Neon turns"]
            fn plan_and_resume() {
                plan_and_resume_for(&mut Fixture::new(true, $linked), "plan");
            }
            #[test]
            #[ignore = "one live Neon turn"]
            fn plan_critique() {
                critique(Fixture::new(true, $linked));
            }
            #[test]
            #[ignore = "one live Neon turn"]
            fn code_review() {
                reviews(Fixture::new(true, $linked), Some("review"));
            }
            #[test]
            #[ignore = "one live Neon turn"]
            fn security_review() {
                reviews(Fixture::new(true, $linked), Some("security-review"));
            }
            #[test]
            #[ignore = "two concurrent live Neon turns"]
            fn concurrent_reviews() {
                reviews(Fixture::new(true, $linked), None);
            }
            #[test]
            #[ignore = "one live Orchestrator build turn"]
            fn build() {
                super::build(Fixture::new(true, $linked));
            }
        }
    };
}

scenarios!(normal, false);
scenarios!(linked, true);
