//! The live and simulated tests use the same executable, config, prompts and assertions.
use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Instant;

use serde_json::Value;
use tempfile::TempDir;

pub const PANEL: [&str; 3] = ["helium", "luna", "nixlab"];
const COMMANDS: [&str; 3] = ["agy", "codex", "opencode"];
const DRIVER: &str = "inventory-test";
const SOURCE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/inventory");
#[path = "recipes.rs"]
mod recipes;
const ORACLE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/inventory/regression.test.js"
);

fn checked(cmd: &mut Command) -> String {
    let result = cmd
        .output()
        .unwrap_or_else(|e| panic!("running {cmd:?}: {e}"));
    assert!(result.status.success(), "{cmd:?}: {result:?}");
    String::from_utf8(result.stdout).unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    checked(
        Command::new("git")
            .current_dir(dir)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args([
                "-c",
                "user.name=Inventory Test",
                "-c",
                "user.email=inventory@example.invalid",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
            ])
            .args(args),
    )
}

fn stand_ins(root: &Path, node: &Path) -> PathBuf {
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    symlink(node, bin.join("node")).unwrap();
    for name in COMMANDS {
        let file = bin.join(name);
        fs::write(&file, include_str!("../fixtures/inventory/agent.cjs")).unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
    }
    bin
}

pub struct Inventory {
    root: TempDir,
    repo: PathBuf,
    head: String,
    node: PathBuf,
    fake_bin: Option<PathBuf>,
}

impl Inventory {
    pub fn new(live: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        recipes::install(root.path(), &COMMANDS);
        fs::write(root.path().join("live.lua"), include_str!("../live.lua")).unwrap();
        let repo = root.path().join("inventory");
        fs::create_dir(&repo).unwrap();
        let repo = repo.canonicalize().unwrap();
        // Copy only reviewed fixture inputs. Never include local .env files,
        // agent configs, dependency trees, test oracles or enclosing history.
        for dir in ["src", "test"] {
            fs::create_dir(repo.join(dir)).unwrap();
        }
        for file in [
            "package.json",
            "README.md",
            "PLAN.md",
            "src/checkout.js",
            "src/inventory.js",
            "src/store.js",
            "src/reservations.js",
            "src/events.js",
            "src/payments.js",
            "test/shop.js",
            "test/inventory.test.js",
            "test/reservations.test.js",
            "test/checkout.test.js",
        ] {
            fs::copy(Path::new(SOURCE).join(file), repo.join(file)).unwrap();
        }
        git(&repo, &["init", "-q", "--template="]);
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "Initial inventory service"]);
        let head = git(&repo, &["rev-parse", "HEAD"]);
        let node =
            PathBuf::from(checked(Command::new("node").args(["-p", "process.execPath"])).trim());
        let fake_bin = (!live).then(|| stand_ins(root.path(), &node));
        Self {
            root,
            repo,
            head,
            node,
            fake_bin,
        }
    }

    pub fn status(&self) -> String {
        assert_eq!(
            git(&self.repo, &["rev-parse", "HEAD"]),
            self.head,
            "unexpected commit"
        );
        git(
            &self.repo,
            &[
                "status",
                "--porcelain",
                "--untracked-files=all",
                "--ignored",
            ],
        )
    }

    pub fn verify_diff(&self) {
        git(
            &self.repo,
            &[
                "apply",
                "--reverse",
                "--check",
                concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/inventory/changes.diff"
                ),
            ],
        );
    }

    fn node(&self) -> Command {
        let mut node = Command::new(&self.node);
        node.current_dir(&self.repo)
            .env_clear()
            .args(["--permission", "--allow-fs-read=."]);
        node
    }

    pub fn public_tests(&self) {
        let out = checked(self.node().args([
            "--test",
            "--experimental-test-isolation=none",
            "--test-reporter=tap",
            "test/checkout.test.js",
            "test/inventory.test.js",
            "test/reservations.test.js",
        ]));
        assert!(out.contains("# pass 10"), "{out}");
    }

    pub fn regressions(&self, baseline: bool) {
        let mut node = self.node();
        node.env("CENACLE_INVENTORY", &self.repo)
            .arg(format!("--allow-fs-read={ORACLE}"))
            .arg("--test-reporter=tap");
        if baseline {
            node.env("CENACLE_EXPECT_BASELINE", "1");
        } else {
            node.arg("--test-name-pattern=^B1 ");
        }
        let out = checked(node.arg(ORACLE));
        assert!(
            out.contains(if baseline { "# pass 6" } else { "# pass 1" }),
            "{out}"
        );
    }

    fn invoke(&self, from: &str, args: &[&str], prompt: &str) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cenacle"));
        if let Some(bin) = &self.fake_bin {
            // No fallback to a real executable, even if a stand-in is missing.
            cmd.env_clear()
                .env("HOME", self.root.path())
                .env("PATH", bin)
                .env("FAKE_SESSIONS", self.root.path());
        }
        let mut child = cmd
            .current_dir(&self.repo)
            .env("PWD", &self.repo)
            .env_remove("CARGO_MANIFEST_DIR")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .args(["council", "--config"])
            .arg(self.root.path().join("live.lua"))
            .args(["--from", from])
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
            .write_all(prompt.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    pub fn preview_panel(&self) {
        for args in [
            &["--type", "plan"][..],
            &["--type", "review"],
            &["--review-plan"],
            &["--type", "build"],
        ] {
            let expected = if args.contains(&"build") {
                &["luna"][..]
            } else {
                &PANEL
            };
            let entries = self.preview(args, expected);
            println!(
                "{args:?} {}",
                serde_json::to_string_pretty(&entries).unwrap()
            );
        }
    }

    pub fn excluded(&self) {
        let args = ["--type", "plan", "--agent", "helium", "--dry-run"];
        let out = self.invoke("inventory-test,helium,luna", &args, "");
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("no eligible"));
        let out = self.invoke(
            "inventory-test,helium,luna",
            &["--type", "plan", "--dry-run"],
            "",
        );
        assert!(out.status.success(), "{out:?}");
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["agents"].as_object().unwrap().len(), 1);
        assert_eq!(report["agents"]["nixlab"]["status"], "selected");
    }

    fn run(&self, args: &[&str], expected: &[&str], prompt: &str) -> Value {
        let out = self.invoke(DRIVER, args, prompt);
        assert!(out.status.success(), "{out:?}");
        let mut report: Value = serde_json::from_slice(&out.stdout).unwrap();
        let agents = report["agents"].as_object().unwrap();
        assert_eq!(
            agents.keys().map(String::as_str).collect::<BTreeSet<_>>(),
            expected.iter().copied().collect()
        );
        for name in expected {
            assert!(agents[*name].get("harness").is_none());
        }
        report["agents"].take()
    }

    fn preview(&self, args: &[&str], expected: &[&str]) -> Value {
        let mut preview = args.to_vec();
        preview.push("--dry-run");
        let agents = self.run(&preview, expected, "");
        for name in expected {
            let reply = &agents[*name];
            assert_eq!(reply["status"], "selected");
            let argv = reply["argv"].as_array().unwrap();
            let (program, model) = match *name {
                "helium" => ("agy", "gemini-helium-low"),
                "luna" => ("codex", "gpt-6-luna"),
                "nixlab" => ("opencode", "nixlab-large/nixlab/large1#low"),
                _ => panic!("unexpected recipient"),
            };
            assert_eq!(argv[0], program);
            assert!(argv.windows(2).any(|a| a[0] == "--model" && a[1] == model));
            let building = args.contains(&"build");
            assert_eq!(
                reply["concurrency"],
                if building { "exclusive" } else { "parallel" }
            );
            if program == "codex" {
                assert!(argv.windows(2).any(|a| a[0] == "--effort" && a[1] == "low"));
                let sandbox = if building {
                    "workspace-write"
                } else {
                    "read-only"
                };
                assert!(
                    argv.windows(2)
                        .any(|a| a[0] == "--sandbox" && a[1] == sandbox)
                );
            }
        }
        agents
    }

    pub fn call(&self, args: &[&str], expected: &[&str], prompt: &str) -> Value {
        self.preview(args, expected);
        let start = Instant::now();
        let replies = self.run(args, expected, prompt);
        if !args.contains(&"build") {
            assert_eq!(
                self.status(),
                "",
                "read-only call modified the inventory checkout"
            );
        }
        for name in expected {
            let reply = &replies[*name];
            assert_eq!(reply["status"], "ok");
            let answer = reply["answer"].as_str().unwrap();
            assert!(!answer.trim().is_empty());
            if args.contains(&"--review-plan") {
                assert!(reply.get("session_id").is_none());
            } else {
                assert!(!reply["session_id"].as_str().unwrap().is_empty());
            }
            println!("\n[{name}] usage={}\n{answer}", reply["usage"]);
        }
        println!("Round elapsed: {:.1?}", start.elapsed());
        replies
    }
}
