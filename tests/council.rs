//! Drive the installed interface, including real pipes, process exits, and config lookup.
#![cfg(unix)]

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};
use tempfile::TempDir;

#[path = "support/recipes.rs"]
mod recipes;

#[path = "council/multiple.rs"]
mod multiple;

const CONFIG_GUIDE: &str = include_str!("../skills/cenacle/references/config.md");
const COMMANDS: [&str; 4] = ["codex", "claude", "agy", "opencode"];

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
        for id in COMMANDS {
            let path = home.path().join("bin").join(id);
            fs::write(&path, include_str!("stand-in.sh")).unwrap();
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

    fn install_config(&self, commands: &[&str], config: &str) {
        self.init();
        let dir = self.home.path().join(".config/cenacle");
        recipes::install(&dir, commands);
        fs::write(dir.join("config.lua"), config).unwrap();
    }

    fn install_panel(&self) {
        self.install_config(&COMMANDS, include_str!("fixtures/roster.lua"));
    }

    fn install_documented(&self) {
        self.install_config(
            &["codex", "agy", "opencode"],
            recipes::code_after(CONFIG_GUIDE, "## Example configuration"),
        );
    }

    fn configure(&self, config: &str) {
        fs::write(self.project.join(".cenacle.lua"), config).unwrap();
    }

    fn recorded(&self, id: &str, kind: &str) -> String {
        fs::read_to_string(self.home.path().join(format!("{id}.{kind}"))).unwrap()
    }

    fn no_calls(&self) {
        for id in COMMANDS {
            assert!(!self.home.path().join(format!("{id}.args")).exists());
        }
    }

    fn verbose_preview(&self, args: &[&str]) -> Value {
        let flags = [args, &["--dry-run", "--verbose"]].concat();
        report(self.council(&flags, ""), 0)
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
fn init_creates_empty_tasks_and_a_commands_directory_and_never_overwrites_the_user_file() {
    let f = Fixture::new();
    let dir = f.home.path().join(".config/cenacle");
    let path = dir.join("config.lua");
    rejects(f.council(&[], ""), "cenacle init");
    f.init();
    let source = fs::read_to_string(&path).unwrap();
    for name in COMMANDS {
        assert!(!source.contains(name));
    }
    assert_eq!(fs::read_dir(dir.join("commands")).unwrap().count(), 0);
    for kind in ["plan", "build", "review"] {
        rejects(f.council(&["--type", kind, "--dry-run"], ""), "no eligible");
    }
    fs::write(&path, "return {}").unwrap();
    rejects(f.command().arg("init").output().unwrap(), "cannot create");
    assert_eq!(fs::read_to_string(path).unwrap(), "return {}");
    f.no_calls();
}

#[test]
fn review_ignores_legacy_environment_and_rejects_removed_flags() {
    let f = Fixture::new();
    f.install_panel();
    let preview = report(
        f.command()
            .env("CENACLE_FROM", "codex")
            .env("CENACLE_EXCLUDE", "agy,claude")
            .args(["council", "--dry-run"])
            .output()
            .unwrap(),
        0,
    );
    assert_eq!(
        preview,
        json!({"type":"review", "agents":["agy", "claude", "codex", "opencode"]})
    );
    for flag in ["--from", "--exclude"] {
        let out = f.council(&[flag, "codex", "--dry-run"], "");
        assert_eq!(out.status.code(), Some(2));
        rejects(out, flag);
    }
    f.no_calls();
}

#[test]
fn repeated_agent_selects_exactly_that_subset_for_preview_and_dispatch() {
    let f = Fixture::new();
    f.install_panel();
    let args = ["--agent", "codex", "--agent", "agy"];
    let preview = report(f.council(&[&args[..], &["--dry-run"]].concat(), ""), 0);
    assert_eq!(preview, json!({"type":"review", "agents":["agy","codex"]}));
    f.no_calls();
    let result = report(f.council(&args, "Review only the diff."), 0);
    assert_eq!(result["agents"].as_object().unwrap().len(), 2);
    for id in ["agy", "codex"] {
        assert_eq!(result["agents"][id]["status"], "ok");
    }
    for id in ["claude", "opencode"] {
        assert!(!f.home.path().join(format!("{id}.args")).exists());
    }
}

#[test]
fn any_unavailable_target_rejects_the_whole_selection_before_launch() {
    let f = Fixture::new();
    f.install_panel();
    for name in ["missing", "invalid/name"] {
        let args = ["--agent", "codex", "--agent", name];
        for mode in [&[][..], &["--dry-run"], &["--dry-run", "--verbose"]] {
            rejects(f.council(&[&args[..], mode].concat(), "Review"), name);
        }
    }
    f.no_calls();
}

#[test]
fn compact_and_debug_previews_apply_the_same_checks_without_running_hooks() {
    let f = Fixture::new();
    f.configure(
        r#"return {
            audit = {
                skills = { "audit" },
                agents = {
                    { name = "one", command = "missing-tool", input = function() error("hook called") end },
                    { name = "two", command = "codex", concurrency = "exclusive" },
                },
            },
        }"#,
    );
    let args = ["--type", "audit", "--dry-run"];
    for extra in [&[][..], &["--verbose"]] {
        let flags = [&args[..], extra].concat();
        rejects(f.council(&flags, ""), "exclusive");
        rejects(
            f.council(&[&flags[..], &["--resume", "one=id"]].concat(), ""),
            "no session configured",
        );
        let preview = report(
            f.council(&[&flags[..], &["--agent", "one"]].concat(), ""),
            0,
        );
        if extra.is_empty() {
            assert_eq!(
                preview,
                json!({"type":"audit","skills":["audit"],"agents":["one"]})
            );
        } else {
            assert_eq!(preview["agents"]["one"]["argv"], json!(["missing-tool"]));
        }
    }
    let config = report(f.command().arg("validate").output().unwrap(), 1);
    assert_eq!(config["diagnostics"][0]["code"], "executable_unavailable");
    assert_eq!(config["diagnostics"][1]["code"], "invalid_input");
    f.no_calls();
}

#[test]
fn verbose_requires_a_dry_run() {
    let f = Fixture::new();
    f.configure(r#"return {review = {{name = "one", command = "codex"}}}"#);
    let out = f.council(&["--verbose", "review"], "");
    assert_eq!(out.status.code(), Some(2));
    rejects(out, "--dry-run");
    f.no_calls();
}

#[test]
fn antigravity_reports_headless_permission_denials() {
    let f = Fixture::new();
    f.install_config(
        &["agy"],
        r#"local agy = require("commands.agy")
        local neon = agy { name = "neon", model = "denied" }
        return { plan = { neon }, review = { neon }, inspect = { neon } }"#,
    );
    for (flag, target) in [("--agent", "neon"), ("--resume", "neon=agy-111")] {
        let [plan, review, inspect] = ["plan", "review", "inspect"].map(|kind| {
            let args = ["--type", kind, flag, target, "-"];
            let result = report(f.council(&args, "Inspect the diff"), 1);
            assert_eq!(result["type"], kind);
            let neon = &result["agents"]["neon"];
            assert_eq!(neon["status"], "failed");
            assert_eq!(
                neon["error"],
                "agent error: Antigravity denied command (Bash)"
            );
            let details = &neon["diagnostics"];
            assert_eq!(details["program"], "agy");
            assert_eq!(details["stage"], "output");
            assert_eq!(details["exit_code"], 0);
            assert_eq!(details["resumed"], flag == "--resume");
            assert!(details["elapsed_ms"].is_number());
            assert!(details["stdout_bytes"].as_u64().unwrap() > 0);
            assert!(
                details["stderr_tail"]
                    .as_str()
                    .unwrap()
                    .contains("requires approval")
            );
            (f.recorded("agy", "args"), f.recorded("agy", "stdin"))
        });
        // Changing just the task name must not change the child invocation.
        assert_eq!(plan, review);
        assert_eq!(plan, inspect);
    }
}

#[test]
fn antigravity_reports_partial_denials_empty_turns_and_timeouts() {
    let f = Fixture::new();
    f.install_documented();
    for (model, reason, exit) in [
        ("partial", "denied read_file, command (Bash)", 0),
        ("blank", "empty response (SUCCESS)", 0),
        ("no-result", "no answer", 0),
        ("timeout", "--print-timeout", 124),
        ("deadline", "print timeout exceeded", 1),
        ("waiting", "headless runs cannot answer", 0),
        ("badexit", "upstream error", 17),
        ("noisy", "authentication expired", 1),
    ] {
        let result = report(
            f.council(
                &["--agent", "helium", "--model", &format!("helium={model}")],
                "sensitive-brief\nprivate second line",
            ),
            1,
        );
        let reply = &result["agents"]["helium"];
        let details = &reply["diagnostics"];
        assert_eq!(reply["status"], "failed");
        assert!(reply["error"].as_str().unwrap().contains(reason), "{reply}");
        assert_eq!(details["exit_code"], exit);
        assert_eq!(details["model"], model);
        let text = result.to_string();
        assert!(!text.contains("private partial output"));
        assert!(!text.contains("sensitive-brief"));
        assert!(!text.contains("private second line"));
        assert!(!text.contains("do-not-print-this"));
        if model == "timeout" {
            assert_eq!(details["stage"], "exit");
            assert!(text.contains("deadline exceeded"));
            assert!(text.contains("closing session"));
        }
        if model == "noisy" {
            assert!(text.len() < 5000);
            assert_eq!(details["stderr_truncated"], true);
            assert!(text.contains("Retry after signing in"));
        }
    }
}

#[test]
fn antigravity_runs_git_in_the_sandbox_for_reviews_and_resumes() {
    let f = Fixture::new();
    f.install_panel();
    for flag in [["--agent", "agy"], ["--resume", "agy=agy-111"]] {
        let result = report(f.council(&flag, "Review the diff"), 0);
        assert_eq!(result["agents"]["agy"]["status"], "ok");
        let args = f.recorded("agy", "args");
        assert!(args.lines().any(|arg| arg == "--sandbox"));
        assert!(args.contains("--mode\nplan"));
        assert!(!args.contains("--disable-slash-commands"));
        assert!(!args.contains("--dangerously-skip-permissions"));
        let mut argv = args.lines();
        assert!(argv.any(|arg| arg == "--settings"));
        let settings: Value = serde_json::from_str(argv.next().unwrap()).unwrap();
        assert_eq!(settings, json!({"toolPermission": "proceed-in-sandbox"}));
    }
}

#[test]
fn antigravity_only_grants_registered_worktrees_read_access_to_their_common_dir() {
    let f = Fixture::new();
    f.install_panel();
    let common = f.home.path().join("shared/.git");
    let admin = common.join("worktrees/repo");
    fs::create_dir_all(&admin).unwrap();
    fs::create_dir(common.join("objects")).unwrap();
    fs::write(common.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    let marker = f.project.join(".git");
    fs::write(&marker, "gitdir: ../shared/.git/worktrees/repo\n").unwrap();
    fs::write(admin.join("commondir"), "../..\n").unwrap();
    let permission = |flags: &[&str]| {
        let plan = f.verbose_preview(flags);
        let args = plan["agents"]["agy"]["argv"].as_array().unwrap();
        let settings = args.iter().position(|a| a == "--settings").unwrap() + 1;
        let rules: Value = serde_json::from_str(args[settings].as_str().unwrap()).unwrap();
        rules["permissions"]["allow"].clone()
    };
    let args = ["--agent", "agy"];
    // A checkout-controlled .git file alone must never authorize a mount.
    assert!(permission(&args).is_null());
    fs::write(admin.join("gitdir"), "../../HEAD\n").unwrap();
    assert!(permission(&args).is_null());
    fs::write(admin.join("gitdir"), "../../../../repo/.git\n").unwrap();
    let path = common.canonicalize().unwrap();
    let expected = json!(["read_file(.git)", format!("read_file({})", path.display())]);
    assert_eq!(permission(&args), expected);
    assert_eq!(
        permission(&["--type", "plan", "--resume", "agy=id"]),
        expected
    );
    let critique = f.verbose_preview(&["--review-plan", "--agent", "agy"]);
    assert!(
        !critique["agents"]["agy"]["command"]
            .as_str()
            .unwrap()
            .contains("--settings")
    );
    fs::write(admin.join("commondir"), "../../..\n").unwrap();
    assert!(permission(&args).is_null());
    fs::write(admin.join("commondir"), "../..\n").unwrap();
    fs::rename(&marker, f.project.join("pointer")).unwrap();
    std::os::unix::fs::symlink("pointer", &marker).unwrap();
    assert!(permission(&args).is_null());
    f.no_calls();
}

#[test]
fn antigravity_preserves_an_explicit_auto_builder() {
    let f = Fixture::new();
    f.install_config(&["agy"], r#"local agy = require("commands.agy")
        return { build = { agy { name = "orchestrator", mode = "auto", concurrency = "exclusive" } } }"#);
    let check = || {
        let preview = f.verbose_preview(&["--type", "build", "--agent", "orchestrator"]);
        let call = &preview["agents"]["orchestrator"];
        assert_eq!(call["concurrency"], "exclusive");
        let args = call["argv"].as_array().unwrap();
        assert!(args.contains(&json!("--sandbox")));
        assert!(args.contains(&json!("--disable-slash-commands")));
        let mode_idx = args.iter().position(|a| a == "--mode").unwrap() + 1;
        assert_eq!(args[mode_idx], "auto");
        let settings_idx = args.iter().position(|a| a == "--settings").unwrap() + 1;
        serde_json::from_str::<Value>(args[settings_idx].as_str().unwrap()).unwrap()
    };
    assert_eq!(check(), json!({"toolPermission": "proceed-in-sandbox"}));
    let common = f.home.path().join("shared/.git");
    let admin = common.join("worktrees/repo");
    fs::create_dir_all(&admin).unwrap();
    fs::create_dir(common.join("objects")).unwrap();
    fs::write(common.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(
        f.project.join(".git"),
        "gitdir: ../shared/.git/worktrees/repo\n",
    )
    .unwrap();
    fs::write(admin.join("commondir"), "../..\n").unwrap();
    fs::write(admin.join("gitdir"), "../../../../repo/.git\n").unwrap();
    let path = common.canonicalize().unwrap();
    assert_eq!(
        check(),
        json!({
            "toolPermission": "proceed-in-sandbox",
            "permissions": { "allow": ["read_file(.git)", format!("read_file({})", path.display())] },
        })
    );
    f.no_calls();
}

#[test]
fn default_review_starts_a_fresh_session_for_every_reviewer_with_the_same_diff() {
    let f = Fixture::new();
    f.install_panel();
    let brief = "Adversarial review\n+ try 'quotes' $(touch injected) 💡\n";
    let result = report(f.council(&["-"], brief), 0);
    assert_eq!(result["task"], "review_code");
    assert!(result.get("from").is_none());
    assert!(result.get("excluded_agents").is_none());
    assert_eq!(result["agents"].as_object().unwrap().len(), COMMANDS.len());
    for id in COMMANDS {
        let reply = &result["agents"][id];
        assert_eq!(
            reply["answer"].as_str().unwrap().trim(),
            format!("{id} reply")
        );
        assert_eq!(reply["status"], "ok");
        assert_eq!(result["role"], "reviewer");
        assert!(reply.get("harness").is_none());
        let cwd = PathBuf::from(f.recorded(id, "cwd").trim());
        assert_eq!(
            cwd.canonicalize().unwrap(),
            f.project.join("src").canonicalize().unwrap()
        );
        let args = f.recorded(id, "args");
        let input = f.recorded(id, "stdin");
        let prompt = match id {
            "agy" => {
                assert!(args.contains("--input-format\nstream-json\n--output-format\nstream-json"));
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
        assert!(!args.lines().any(|arg| matches!(
            arg,
            "resume" | "--resume" | "--session" | "--conversation" | "--continue" | "--last"
        )));
        assert!(!args.contains("Adversarial"));
        assert!(prompt.contains("Review the code or diff"));
        assert!(prompt.contains("Do not edit"));
        assert!(prompt.ends_with(brief));
        assert!(!prompt.contains("reply"));
    }
}

#[test]
fn project_override_replaces_by_name_removes_and_adds_without_losing_other_agents() {
    let f = Fixture::new();
    f.install_panel();
    f.configure(
        r#"return {
    review = {
        claude = {
            command = "claude --print --output-format json --model 'team model'",
            output = function(event) return {answer=event.result} end,
            instructions = "Check https://localhost/*x*/",
        },
        agy = false,
        codex = false,
        ["second-codex"] = { command = "codex exec --model different" },
    },
    plan = { new = { command = "agy --mode plan" } },
}"#,
    );
    let result = report(f.council(&["Check this"], ""), 0);
    assert_eq!(result["type"], "review");
    let agents = result["agents"].as_object().unwrap();
    assert_eq!(agents.len(), 3);
    assert!(agents.get("codex").is_none());
    assert_eq!(agents["second-codex"]["answer"], "codex reply");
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
    assert!(f.recorded("codex", "args").contains("--model\ndifferent"));
    assert!(!f.home.path().join("agy.args").exists());
}

#[test]
fn preview_uses_nearest_config_without_launching_anything() {
    let f = Fixture::new();
    f.install_panel();
    f.configure("invalid parent config");
    fs::write(
        f.project.join("src/.cenacle.lua"),
        r#"return { plan = { claude = false } }"#,
    )
    .unwrap();
    let result = f.verbose_preview(&["--role", "planner"]);
    assert_eq!(result["agents"].as_object().unwrap().len(), 3);
    assert!(result["agents"].get("claude").is_none());
    assert_eq!(result["agents"]["codex"]["status"], "selected");
    assert_eq!(result["agents"]["codex"]["argv"][0], "codex");
    f.no_calls();
}

#[test]
fn git_boundary_blocks_parent_project_config() {
    let f = Fixture::new();
    f.install_panel();
    fs::write(f.project.join(".git"), "gitdir: elsewhere").unwrap();
    fs::write(f.home.path().join(".cenacle.lua"), "invalid").unwrap();
    report(f.council(&["--dry-run"], ""), 0);
    f.no_calls();
}

#[test]
fn rejects_empty_briefs_unavailable_targets_and_recursion() {
    let f = Fixture::new();
    f.install_panel();
    rejects(f.council(&[], "   "), "empty");
    rejects(f.council(&["--agent", "unknown"], ""), "no eligible");
    rejects(
        f.command()
            .env("CENACLE_CHILD", "1")
            .args(["council", "loop"])
            .output()
            .unwrap(),
        "nested",
    );
    f.no_calls();
}

#[test]
fn invalid_overrides_stop_before_any_process_starts() {
    let f = Fixture::new();
    f.install_panel();
    for bad in [
        "--[[ unclosed",
        r#"return { invalid = 1 }"#,
        r#"return { ["bad type"] = {  } }"#,
        r#"return { plan = { a = {  } } }"#,
        r#"return { plan = { a = { command = "  " } } }"#,
        r#"return { plan = { a = { command = "codex exec 'oops" } } }"#,
        r#"return { review = { a = { command = "claude --print", harness = "codex" } } }"#,
        r#"return { plan = { a = { command = "agy", review_command = "  " } } }"#,
        r#"return { plan = { a = { command = "agy", model = "oops" } } }"#,
        r#"return { review = { { command = "claude --print" } } }"#,
        r#"return { review = { { name = "a", command = "claude" }, { name = "a", command = "codex" } } }"#,
    ] {
        f.configure(bad);
        rejects(f.council(&["review"], ""), ".cenacle.lua");
    }
    f.no_calls();
}

#[test]
fn plan_review_reuses_planners_and_keeps_relative_writes_out_of_the_project() {
    let f = Fixture::new();
    f.install_panel();
    let plan = f.project.join("src/PLAN.md");
    let original = "1. Delete the old schema.\n2. Verify data migration.\n";
    fs::write(&plan, original).unwrap();
    fs::write(f.home.path().join("attempt-write"), "").unwrap();
    let result = report(f.council(&["--review-plan", "-"], original), 0);
    assert_eq!(result["task"], "review_plan");
    assert_eq!(result["role"], "planner");
    assert_eq!(result["agents"].as_object().unwrap().len(), COMMANDS.len());
    assert_eq!(fs::read_to_string(plan).unwrap(), original);
    for id in COMMANDS {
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
    assert!(agy.contains("--sandbox"));
    assert!(!agy.contains("--settings"));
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
    f.install_panel();
    let preview = f.verbose_preview(&["--review-plan", "--agent", "agy", "--agent", "opencode"]);
    assert_eq!(preview["task"], "review_plan");
    assert_eq!(preview["agents"].as_object().unwrap().len(), 2);
    assert_eq!(preview["agents"]["agy"]["status"], "selected");
    assert_eq!(preview["agents"]["opencode"]["status"], "selected");
    for role in ["implementer", "reviewer"] {
        rejects(
            f.council(&["--review-plan", "--role", role, "plan"], ""),
            "planner role",
        );
    }
    rejects(
        f.council(&["--review-plan", "--agent", "agy-review", "plan"], ""),
        "no eligible",
    );
    rejects(f.council(&["--review-plan"], ""), "empty");
    f.no_calls();
}

#[test]
fn example_planners_use_native_plan_modes_or_read_only_fallback() {
    let f = Fixture::new();
    f.install_panel();
    for (id, flag, mode) in [
        ("agy", "--mode", "plan"),
        ("claude", "--permission-mode", "plan"),
        ("opencode", "--agent", "plan"),
        ("codex", "--sandbox", "read-only"),
    ] {
        let result = report(
            f.council(&["--role", "planner", "--agent", id, "Plan it"], ""),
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
        r#"return {
    plan = {
        one = {
            command = "codex exec --sandbox read-only --model barrier",
            instructions = "You are an independent planner.",
        },
        two = {
            command = "claude --print --permission-mode plan --output-format json --model barrier",
            concurrency = "parallel",
            instructions = "You are an independent planner.",
        },
    },
}"#,
    );
    let result = report(f.council(&["--role", "planner", "Plan it"], ""), 0);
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
    f.install_panel();
    rejects(
        f.council(&["--role", "implementer", "work"], ""),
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
        f.configure(&format!(r#"return {{ build = {{ chosen = {{ command = {command:?}, concurrency = "exclusive", instructions = "You are an implementer." }} }} }}"#));
        let result = report(
            f.council(
                &["--role", "implementer", "--agent", "chosen", "Fix it"],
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
fn missing_command_nonzero_and_malformed_output_preserve_successful_sibling() {
    let f = Fixture::new();
    f.configure(
        r#"return {
    review = {
        good = { command = "codex exec" },
        broken = {
            command = "agy --input-format stream-json --output-format stream-json --model corrupt",
            output = function(event) return {answer=event.response} end,
        },
        missing = { command = "claude --print" },
        offline = { command = "agy --input-format stream-json --output-format stream-json --model offline" },
    },
}"#,
    );
    fs::remove_file(f.home.path().join("bin/claude")).unwrap();
    let result = report(f.council(&["Review"], ""), 1);
    let agents = &result["agents"];
    assert_eq!(agents["good"]["answer"], "codex reply");
    for (name, msg) in [
        ("broken", "invalid JSON"),
        ("missing", "starting claude"),
        ("offline", "model unavailable"),
    ] {
        assert_eq!(agents[name]["status"], "failed");
        assert!(agents[name].get("harness").is_none());
        assert!(
            agents[name]["error"].as_str().unwrap().contains(msg),
            "{agents}"
        );
    }
    assert_eq!(agents["broken"]["diagnostics"]["stage"], "output");
    assert_eq!(agents["missing"]["diagnostics"]["stage"], "process");
    assert!(agents["missing"]["diagnostics"].get("exit_code").is_none());
    assert_eq!(agents["offline"]["diagnostics"]["exit_code"], 17);
    assert!(agents["good"].get("diagnostics").is_none());
}

#[test]
fn empty_answers_fail_even_when_the_agent_exits_successfully() {
    let f = Fixture::new();
    f.configure(r#"return { review = { blank = { command = "codex exec --model empty" } } }"#);
    let result = report(f.council(&["Review"], ""), 1);
    assert_eq!(result["agents"]["blank"]["error"], "empty answer");
}

#[test]
fn large_briefs_and_stderr_do_not_deadlock_or_leak_into_the_report() {
    let f = Fixture::new();
    f.configure(r#"return { review = { busy = { command = "codex exec --model busy" } } }"#);
    let brief = "plan\n".repeat(100000);
    let result = report(f.council(&[], &brief), 0);
    assert_eq!(result["agents"]["busy"]["answer"], "codex reply");
    assert!(f.recorded("codex", "stdin").ends_with(&brief));
}

#[test]
fn custom_type_runs_exact_argv_as_previewed_with_no_shell_or_hidden_flags() {
    let f = Fixture::new();
    let command = r#"codex custom --flag 'two words' "" '$HOME' ';' '--model=something' "#;
    f.configure(&format!(
        r#"return {{ ["threat-model"] = {{ skeptic = {{ command = {command:?} }} }} }}"#
    ));
    let options = ["--type", "threat-model", "--agent", "skeptic"];
    let selected = f.verbose_preview(&options);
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
    assert!(call.get("harness").is_none());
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
fn wrappers_and_executable_names_do_not_affect_selection() {
    let f = Fixture::new();
    let tool = f.home.path().join("bin/newtool");
    fs::write(&tool, "#!/bin/sh\n/bin/cat\n").unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    f.configure(
        r#"return {
    design = {
        { name = "local", command = "newtool --print" },
        { name = "via-wrapper", command = "newtool --provider codex" },
        { name = "second", command = "newtool --other" },
    },
}"#,
    );
    let result = report(
        f.council(
            &[
                "--type", "design", "--agent", "local", "--agent", "second", "hello",
            ],
            "",
        ),
        0,
    );
    assert_eq!(result["agents"].as_object().unwrap().len(), 2);
    assert_eq!(result["agents"]["local"]["answer"], "hello");
    assert_eq!(result["agents"]["second"]["answer"], "hello");
    for name in ["newtool", "codex"] {
        rejects(
            f.council(&["--type", "design", "--agent", name, "hello"], ""),
            "no eligible",
        );
    }
    let other = report(f.council(&["--type", "design", "hello"], ""), 0);
    assert_eq!(other["agents"].as_object().unwrap().len(), 3);
    assert_eq!(other["agents"]["via-wrapper"]["answer"], "hello");
    rejects(
        f.council(&["--type", "unknown", "--dry-run"], ""),
        "unknown type",
    );
}

#[test]
fn merge_is_scoped_to_the_type_and_replaces_whole_invocations() {
    let f = Fixture::new();
    f.install_panel();
    f.configure(r#"return {
    plan = { { name = "claude", command = "claude -p --permission-mode plan --model 'team model'" } },
    review = { claude = false, external = { command = "claude --print" } },
    qa = { claude = { command = "claude -p" } },
}"#);
    let preview = |kind| f.verbose_preview(&["--type", kind]);
    let drafting = preview("plan");
    let plans = drafting["agents"].as_object().unwrap();
    assert_eq!(plans.len(), COMMANDS.len());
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
    let critique = f.verbose_preview(&["--review-plan"]);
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
    assert_eq!(
        f.verbose_preview(&["--type", "build", "--agent", "opencode"])["agents"]["opencode"]["concurrency"],
        "exclusive"
    );
    f.no_calls();
}

#[test]
fn exclusive_agent_must_run_alone_after_selection_in_any_task_type() {
    let f = Fixture::new();
    f.configure(
        r#"return {
    audit = {
        scanner = { command = "codex exec --sandbox read-only", concurrency = "exclusive" },
        other = { command = "claude --print" },
    },
}"#,
    );
    for tail in ["--dry-run", "work"] {
        rejects(f.council(&["--type", "audit", tail], ""), "scanner");
    }
    f.no_calls();
    let single = f.verbose_preview(&["--type", "audit", "--agent", "scanner"]);
    let scanner = &single["agents"]["scanner"];
    assert_eq!(scanner["concurrency"], "exclusive");
    assert!(scanner.get("writes").is_none());
    let other = f.verbose_preview(&["--type", "audit", "--agent", "other"]);
    assert_eq!(other["agents"]["other"]["concurrency"], "parallel");
    let run = report(
        f.council(&["--type", "audit", "--agent", "scanner", "work"], ""),
        0,
    );
    assert_eq!(run["agents"]["scanner"]["status"], "ok");
    assert_eq!(f.recorded("codex", "stdin"), "work");
}

#[test]
fn exclusive_planner_can_critique_with_read_only_settings_in_isolation() {
    let f = Fixture::new();
    f.install_panel();
    f.configure(
        r#"
        local codex = require("commands.codex")
        return { plan = { codex { name = "analyst", concurrency = "exclusive" } } }
    "#,
    );
    let args = ["--review-plan", "--agent", "analyst"];
    let preview = f.verbose_preview(&args);
    let agent = &preview["agents"]["analyst"];
    assert_eq!(agent["concurrency"], "exclusive");
    assert_eq!(agent["isolated"], true);
    assert!(agent.get("resume").is_none());
    let reply = report(f.council(&args, "Plan to critique"), 0);
    assert!(reply["agents"]["analyst"].get("session_id").is_none());
    assert!(f.recorded("codex", "args").contains("--sandbox\nread-only"));
    assert!(f.recorded("codex", "stdin").contains("Critique only"));
    assert!(!PathBuf::from(f.recorded("codex", "cwd").trim()).exists());
}

#[test]
fn invalid_concurrency_and_obsolete_writes_are_rejected_before_dispatch() {
    let f = Fixture::new();
    for field in [
        r#"concurrency = "sometimes""#,
        "concurrency = true",
        "writes = true",
    ] {
        f.configure(&format!(
            r#"return {{review = {{
            good = {{command = "codex"}},
            bad = {{command = "claude", {field}}}
        }} }}"#
        ));
        rejects(
            f.council(&["--agent", "good", "go"], ""),
            "invalid entry review.bad",
        );
    }
    f.no_calls();
}

#[test]
fn plain_text_commands_need_no_hooks() {
    let f = Fixture::new();
    let claude = f.home.path().join("bin/claude");
    fs::write(claude, "#!/bin/sh\n/bin/cat\n").unwrap();
    f.configure(r#"return { review = { focus = { command = "claude --print" } } }"#);
    let result = report(f.council(&["hello"], ""), 0);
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
    f.configure(r#"return { review = { one = { command = "claude --model orphan" } } }"#);
    let mut child = f
        .command()
        .args(["council", "hello"])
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
        f.configure(r#"return { plan = { one = { command = "claude --model hanging" }, two = { command = "codex --model hanging" } } }"#);
        let mut child = f
            .command()
            .args(["council", "--review-plan", "hello"])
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

#[test]
fn custom_type_and_command_control_both_turns_and_session_extraction() {
    let f = Fixture::new();
    let tool = f.home.path().join("bin/notes");
    fs::write(
        &tool,
        r#"#!/bin/sh
/bin/cat > "$HOME/notes.stdin"
printf '%s\n' "$@" > "$HOME/notes.args"
echo '{"metadata":{"key":"story-123"}}'
echo '{"kind":"answer","body":"first draft"}'
echo '{"kind":"progress","body":"ignore"}'
echo '{"kind":"answer","body":"final draft"}'
"#,
    )
    .unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    f.configure(
        r#"
local notes = {
  command = "notes start",
  resume = "notes reopen 'two words' {session_id} --quiet",
  input = function(prompt)
    return { prompt = prompt, extra = { "a", "b" } }
  end,
  output = function(event)
    if event.metadata then return { session_id = event.metadata.key } end
    if event.kind == "answer" then return { answer = event.body } end
  end,
}
return { writing = { editor = notes, other = { command = "codex exec" } } }
"#,
    );
    let first = report(
        f.council(&["--type", "writing", "--agent", "editor", "draft"], ""),
        0,
    );
    let editor = &first["agents"]["editor"];
    assert_eq!(editor["session_id"], "story-123");
    assert_eq!(editor["answer"], "final draft");
    assert_eq!(f.recorded("notes", "args"), "start\n");
    let args = ["--type", "writing", "--resume", "editor=story-123"];
    let preview = f.verbose_preview(&args);
    assert_eq!(
        preview["agents"]["editor"]["argv"],
        json!(["notes", "reopen", "two words", "story-123", "--quiet"])
    );
    assert_eq!(f.recorded("notes", "args"), "start\n");
    let second = report(f.council(&args, "reconsider"), 0);
    assert_eq!(second["agents"]["editor"], *editor);
    assert_eq!(
        f.recorded("notes", "args"),
        "reopen\ntwo words\nstory-123\n--quiet\n"
    );
    assert_eq!(
        serde_json::from_str::<Value>(&f.recorded("notes", "stdin")).unwrap(),
        json!({"prompt":"reconsider","extra":["a","b"]})
    );
    f.no_calls();
    let err = report(
        f.council(&["--type", "writing", "--resume", "editor=other"], "test"),
        1,
    );
    assert!(
        err["agents"]["editor"]["error"]
            .as_str()
            .unwrap()
            .contains("different session ID")
    );
}

#[test]
fn invalid_continuations_never_start_a_fresh_session_or_partial_panel() {
    let f = Fixture::new();
    f.configure(
        r#"return {
    plan = {
        one = {
            command = "codex exec",
            resume = "codex resume {session_id}",
            output = function(event) return {session_id=event.key,answer=event.text} end,
        },
        other = { command = "claude -p" },
    },
}"#,
    );
    for (args, error) in [
        (vec!["--resume", "one=--model"], "invalid session ID"),
        (vec!["--resume", "one=foo bar"], "invalid session ID"),
        (vec!["--resume", "one=a", "--resume", "one=b"], "duplicate"),
        (
            vec!["--resume", "one=a", "--resume", "other=b"],
            "no session configured",
        ),
        (
            vec!["--resume", "one=a", "--resume", "missing=b"],
            "no eligible",
        ),
        (vec!["--resume", "one=a", "--review-plan"], "cannot be used"),
        (
            vec!["--resume", "one=a", "--agent", "one"],
            "cannot be used",
        ),
    ] {
        rejects(
            f.council(&[&args[..], &["--type", "plan", "draft"]].concat(), ""),
            error,
        );
    }
    for bad in [
        "codex --last",
        "codex {session_id} {session_id}",
        "{session_id} --resume",
        "codex --id={session_id}",
    ] {
        f.configure(&format!(
            r#"return {{ review = {{ one = {{
          command = "codex exec", resume = {bad:?},
          output = function(event) return {{session_id=event.key,answer=event.text}} end
        }} }} }}"#
        ));
        rejects(f.council(&["draft"], ""), "invalid config");
    }
    f.no_calls();
}

#[test]
fn every_example_planner_reports_its_id_and_resumes_only_when_named() {
    let f = Fixture::new();
    f.install_panel();
    let base = ["--type", "plan"];
    let first = report(f.council(&base, "Plan the rollout."), 0);
    for id in COMMANDS {
        let agent = &first["agents"][id];
        assert_eq!(agent["session_id"], format!("{id}-111"));
        assert_eq!(agent["answer"], format!("{id} reply"));
        let initial = f.recorded(id, "args");
        assert!(!initial.contains("--ephemeral"));
        assert!(!initial.contains("--no-session-persistence"));
    }
    assert_eq!(first["agents"]["codex"]["usage"]["input_tokens"], 123);

    // Continue two sessions at a time. The other planners must stay idle.
    for batch in COMMANDS.chunks(2) {
        let pairs: Vec<_> = batch
            .iter()
            .map(|id| {
                format!(
                    "{id}={}",
                    first["agents"][*id]["session_id"].as_str().unwrap()
                )
            })
            .collect();
        let mut args = base.to_vec();
        for pair in &pairs {
            args.extend(["--resume", pair]);
        }
        let second = report(f.council(&args, "Reconsider step two."), 0);
        assert_eq!(second["agents"].as_object().unwrap().len(), pairs.len());
        if batch.contains(&"codex") {
            assert!(
                f.recorded("opencode", "stdin")
                    .ends_with("Plan the rollout.")
            );
        }
        for pair in pairs {
            let (id, sid) = pair.split_once('=').unwrap();
            let flag = match id {
                "codex" => "resume\n--json",
                "claude" => "--resume",
                "agy" => "--conversation",
                _ => "--session",
            };
            assert!(f.recorded(id, "args").contains(&format!("{flag}\n{sid}\n")));
            assert!(f.recorded(id, "stdin").contains("Reconsider step two."));
            assert_eq!(second["agents"][id]["session_id"], sid);
        }
    }
}

#[test]
fn build_uses_both_overridden_commands_and_inherits_the_output_hook() {
    let f = Fixture::new();
    f.install_panel();
    let base = ["--type", "build"];
    let first = report(
        f.council(
            &[&base[..], &["--agent", "codex"]].concat(),
            "Fix the typo.",
        ),
        0,
    );
    assert_eq!(first["type"], "build");
    assert_eq!(first["agents"]["codex"]["session_id"], "codex-111");
    assert!(
        f.recorded("codex", "args")
            .contains("--sandbox\nworkspace-write")
    );
    let second = report(
        f.council(
            &[&base[..], &["--resume", "codex=codex-111"]].concat(),
            "Verify it.",
        ),
        0,
    );
    assert_eq!(second["agents"]["codex"]["answer"], "codex reply");
    assert!(
        f.recorded("codex", "args")
            .contains("--sandbox\nworkspace-write\nresume\n--json\ncodex-111")
    );
    rejects(
        f.council(
            &[
                &base[..],
                &[
                    "--resume",
                    "codex=codex-111",
                    "--resume",
                    "opencode=opencode-111",
                ],
            ]
            .concat(),
            "go",
        ),
        "multiple agents",
    );
}

#[test]
fn lua_factories_are_local_and_project_overrides_replace_whole_entries() {
    let f = Fixture::new();
    f.install_panel();
    f.configure(
        r#"
local function custom(text)
  return { command = "codex exec --model 'local only'", instructions = text or "preserve # quotes" }
end
return {
  review = { claude = false, codex = custom([[Review data loss.
Flag untested assumptions.]]) },
  notes = { writer = custom() },
}
"#,
    );
    let preview = |kind| f.verbose_preview(&["--type", kind]);
    let review = preview("review");
    assert!(review["agents"].get("claude").is_none());
    assert_eq!(
        review["agents"]["codex"]["argv"],
        json!(["codex", "exec", "--model", "local only"])
    );
    assert_eq!(
        review["agents"]["codex"]["instructions"],
        "Review data loss.\nFlag untested assumptions."
    );
    assert!(review["agents"]["codex"].get("resume").is_none());
    assert!(review["agents"]["opencode"]["resume"].is_string());
    assert!(preview("plan")["agents"]["codex"]["resume"].is_string());
    assert_eq!(
        preview("notes")["agents"]["writer"]["instructions"],
        "preserve # quotes"
    );
    rejects(
        f.council(&["--type", "commands", "--dry-run"], ""),
        "unknown type",
    );
    f.configure("return {review = {claude = claude{} }}");
    rejects(f.council(&["--dry-run"], ""), "nil value");
    f.no_calls();
}

#[test]
fn dry_run_validates_configuration_without_calling_hooks() {
    let f = Fixture::new();
    for (config, error) in [
        (
            r#"return {review = {one = {command = "codex", input = function() if then end}}}"#,
            ".cenacle.lua",
        ),
        (
            r#"return {review = {one = {command = "codex", input = "return prompt"}}}"#,
            "input must be a function",
        ),
        (
            r#"return {review = {one = {command = "codex", output = true}}}"#,
            "output must be a function",
        ),
        (
            r#"return {review = {{name = "luna", command = "codex", input = false}}}"#,
            "review[1] (luna).input must be a function",
        ),
        (
            r#"return {plan = {one = {command = "codex", review_files = {["../outside"] = "unsafe"}}}}"#,
            "simple filename",
        ),
        (
            r#"return {review = {one = {command = "codex", resume = "codex exec resume {session_id}"}}}"#,
            "requires a Lua output",
        ),
    ] {
        f.configure(config);
        rejects(f.council(&["--dry-run"], ""), error);
    }
    f.configure(
        r#"return {review = {one = {
        command = "codex",
        input = function() error("ran input") end,
        output = function() error("ran output") end,
    }}}"#,
    );
    let preview = f.verbose_preview(&[]);
    assert_eq!(preview["agents"]["one"]["input"], true);
    assert_eq!(preview["agents"]["one"]["output"], true);
    let result = report(f.council(&["hello"], ""), 1);
    assert!(
        result["agents"]["one"]["error"]
            .as_str()
            .unwrap()
            .contains("ran input")
    );
    f.no_calls();
}

#[test]
fn lua_failures_are_local_and_never_mistaken_for_answers() {
    let f = Fixture::new();
    f.configure(
        r#"
local function agent(output)
  return { command = "codex exec --json", resume = "codex exec resume {session_id}", output = output }
end
return {review = {
  valid = agent(function(event)
    if event.thread_id then return {session_id=event.thread_id} end
    if event.item then return {answer=event.item.text} end
  end),
  ignored = agent(function() return nil end),
  missing = agent(function() return {answer="no id"} end),
  inconsistent = agent(function(event) return {answer="answer",session_id=event.thread_id or "different"} end),
  invalid = agent(function() return {session_id="--last",answer="answer"} end),
  failed = agent(function() return {error="quota exhausted"} end),
  forbidden = agent(function() return os.getenv("HOME") end),
  spin = agent(function() while true do end end),
  unsupported = agent(function() return {typo="answer"} end),
}}
"#,
    );
    let result = report(f.council(&["hi"], ""), 1);
    let agents = &result["agents"];
    assert_eq!(agents["valid"]["answer"], "codex reply");
    for (name, msg) in [
        ("ignored", "empty answer"),
        ("missing", "missing session ID"),
        ("inconsistent", "conflicting session IDs"),
        ("invalid", "invalid session ID"),
        ("failed", "quota exhausted"),
        ("forbidden", "nil value"),
        ("spin", "instruction limit"),
        ("unsupported", "unknown field"),
    ] {
        assert_eq!(agents[name]["status"], "failed");
        assert!(agents[name].get("harness").is_none());
        assert!(
            agents[name]["error"].as_str().unwrap().contains(msg),
            "{agents}"
        );
    }
}

#[test]
fn no_resume_or_session_leak_from_an_isolated_plan_review() {
    let f = Fixture::new();
    f.install_panel();
    let preview = f.verbose_preview(&["--review-plan"]);
    let result = report(f.council(&["--review-plan"], "Full plan"), 0);
    for name in COMMANDS {
        assert!(preview["agents"][name].get("resume").is_none());
        assert!(result["agents"][name].get("session_id").is_none());
    }
}

#[test]
fn explicit_config_bypasses_both_rosters_and_never_falls_back() {
    let f = Fixture::new();
    f.install_panel();
    f.configure("invalid project [");
    fs::write(
        f.project.join("isolated.lua"),
        r#"return {review = {only = {command = "codex exec"}}}"#,
    )
    .unwrap();
    let preview = |file| f.council(&["--config", file, "--dry-run", "--verbose"], "");
    let result = report(preview("../isolated.lua"), 0);
    assert_eq!(result["agents"].as_object().unwrap().len(), 1);
    assert_eq!(result["agents"]["only"]["argv"][0], "codex");
    rejects(preview("../missing.lua"), "no configuration at");
    f.no_calls();
}

#[test]
fn task_guidance_only_reaches_the_parent_in_preview() {
    let f = Fixture::new();
    f.install_config(
        &["codex"],
        r#"
        local codex = require("commands.codex")
        local luna = codex { name = "luna", instructions = "Keep it short." }
        return {
            review = {
                skills = { "code-review", "team:api-check" },
                prompt = [[Check failed reservations.
Use file references.]],
                agents = { luna, { name = "other", command = "claude" } },
            },
            plan = { luna },
        }
        "#,
    );
    let validation = report(f.command().arg("validate").output().unwrap(), 0);
    assert_eq!(validation["types"]["review"], json!(["luna", "other"]));
    assert_eq!(validation["diagnostics"], json!([]));
    assert!(
        validation["unchecked"]
            .as_array()
            .unwrap()
            .contains(&json!("skill_availability"))
    );
    let fresh = ["--agent", "luna"];
    let resume = ["--resume", "luna=codex-111"];
    for args in [fresh, resume] {
        let summary = report(f.council(&[&args[..], &["--dry-run"]].concat(), ""), 0);
        assert_eq!(
            summary,
            json!({
                "type": "review",
                "skills": ["code-review", "team:api-check"],
                "prompt": "Check failed reservations.\nUse file references.",
                "agents": ["luna"]
            })
        );
        let preview = f.verbose_preview(&args);
        assert_eq!(preview["skills"], summary["skills"]);
        assert_eq!(
            preview["prompt"],
            "Check failed reservations.\nUse file references."
        );
        assert_eq!(preview["agents"].as_object().unwrap().len(), 1);
        assert_eq!(preview["agents"]["luna"]["instructions"], "Keep it short.");
        assert!(preview["agents"]["luna"].get("prompt").is_none());
        assert!(preview["agents"]["luna"].get("skills").is_none());
    }
    let plan = report(f.council(&["--type", "plan", "--dry-run"], ""), 0);
    assert_eq!(plan, json!({"type":"plan", "agents":["luna"]}));
    let critique = report(f.council(&["--review-plan", "--dry-run"], ""), 0);
    assert_eq!(critique, plan);
    f.no_calls();

    for args in [fresh, resume] {
        let result = report(f.council(&args, "Prepared review brief"), 0);
        assert!(result.get("prompt").is_none() && result.get("skills").is_none());
        assert_eq!(result["agents"]["luna"]["session_id"], "codex-111");
        let input = f.recorded("codex", "stdin");
        assert!(input.starts_with("Keep it short."));
        assert!(input.ends_with("Prepared review brief"));
        for stream in [input, f.recorded("codex", "args")] {
            assert!(!stream.contains("code-review"));
            assert!(!stream.contains("failed reservations"));
        }
    }
}

#[test]
fn task_guidance_merges_by_field_and_can_be_cleared_without_changing_agents() {
    let f = Fixture::new();
    f.install_config(
        &[],
        r#"return {
            audit = {
                prompt = "Check ledger ordering.",
                skills = { "ledger" },
                agents = { {name = "one", command = "agy"} },
            },
        }"#,
    );
    let preview = || report(f.council(&["--type", "audit", "--dry-run"], ""), 0);
    f.configure(r#"return { audit = { {name = "two", command = "claude"} } }"#);
    let inherited = preview();
    assert_eq!(inherited["agents"], json!(["one", "two"]));
    assert_eq!(inherited["prompt"], "Check ledger ordering.");
    assert_eq!(inherited["skills"], json!(["ledger"]));

    f.configure(r#"return { audit = { skills = {"payments"}, agents = {} } }"#);
    let changed = preview();
    assert_eq!(changed["skills"], json!(["payments"]));
    assert_eq!(changed["prompt"], inherited["prompt"]);
    assert_eq!(changed["agents"], json!(["one"]));
    f.configure(r#"return { audit = { prompt = "Check refunds.", skills = {}, agents = {} } }"#);
    let prompt_only = preview();
    assert!(prompt_only.get("skills").is_none());
    assert_eq!(prompt_only["prompt"], "Check refunds.");
    f.configure(r#"return { audit = { prompt = false, agents = {} } }"#);
    let skills_only = preview();
    assert!(skills_only.get("prompt").is_none());
    assert_eq!(skills_only["skills"], json!(["ledger"]));
    f.no_calls();
}

#[test]
fn invalid_task_guidance_is_reported_before_any_dispatch() {
    let f = Fixture::new();
    for (key, value) in [
        ("prompt", "true"),
        ("prompt", r#""   ""#),
        ("prompt", r#"{ "something" }"#),
        ("skills", r#""code-review""#),
        ("skills", r#"{ name = "code-review" }"#),
        ("skills", r#"{ "code-review", 3 }"#),
        ("skills", r#"{ "code-review", "code-review" }"#),
        ("skills", r#"{ "" }"#),
        ("skills", r#"{ "../private" }"#),
        ("skills", r#"{ "team:" }"#),
        ("skills", r#"{ "team:.." }"#),
        ("skils", r#"{ "typo" }"#),
    ] {
        f.configure(&format!(
            r#"return {{
            review = {{ {key} = {value}, agents = {{ {{name = "one", command = "codex"}} }} }},
            plan = {{ {{name = "two", command = "agy"}} }},
        }}"#
        ));
        let validation = report(f.command().arg("validate").output().unwrap(), 1);
        let error = &validation["diagnostics"][0];
        assert_eq!(error["code"], "invalid_task");
        assert_eq!(error["type"], "review");
        assert_eq!(error["field"], key);
        assert!(error.get("agent").is_none());
        rejects(
            f.council(&["--type", "plan"], "skip"),
            &format!("review.{key}"),
        );
    }
    f.no_calls();
}

#[test]
fn legacy_agent_keys_are_still_unambiguous_in_a_task() {
    let f = Fixture::new();
    f.configure(
        r#"return {review = {
        agents = {command = "codex"},
        prompt = {command = "agy"},
        skills = {command = "opencode"},
    }}"#,
    );
    let preview = f.verbose_preview(&[]);
    assert!(preview.get("prompt").is_none() && preview.get("skills").is_none());
    assert_eq!(preview["agents"]["agents"]["argv"][0], "codex");
    assert_eq!(preview["agents"]["prompt"]["argv"][0], "agy");
    assert_eq!(preview["agents"]["skills"]["argv"][0], "opencode");
    f.no_calls();
}

#[test]
fn expanded_tasks_preserve_selection_overrides_and_lua_hooks() {
    let f = Fixture::new();
    f.install_config(
        &["codex", "agy"],
        r#"
        local codex = require("commands.codex")
        local agy = require("commands.agy")
        local luna = codex { name = "luna" }
        local helium = agy { name = "helium" }
        return {
            plan = { skills = { "planning" }, agents = { luna, helium } },
            review = { helium, luna },
        }
        "#,
    );
    f.configure(
        r#"
        local codex = require("commands.codex")
        return { review = { agents = {
            helium = false, luna = codex { model = "local" }
        } } }
        "#,
    );
    let result = report(f.command().arg("validate").output().unwrap(), 0);
    assert_eq!(
        result["types"],
        json!({"plan":["helium","luna"],"review":["luna"]})
    );
    assert_eq!(result["diagnostics"], json!([]));
    let preview = f.verbose_preview(&[]);
    assert!(
        preview["agents"]["luna"]["command"]
            .as_str()
            .unwrap()
            .contains("--model local")
    );
    let critique = f.verbose_preview(&["--review-plan", "--agent", "helium"]);
    assert_eq!(critique["skills"], json!(["planning"]));
    assert_eq!(critique["agents"]["helium"]["isolated"], true);
    f.no_calls();
    let review = report(f.council(&[], "check"), 0);
    assert_eq!(review["agents"]["luna"]["answer"], "codex reply");
    let plan = report(
        f.council(&["--type", "plan", "--agent", "helium"], "draft"),
        0,
    );
    assert_eq!(plan["agents"]["helium"]["session_id"], "agy-111");
    assert!(plan["agents"].get("luna").is_none());
}

#[test]
fn documented_skills_need_no_prompt_or_child_installation() {
    let f = Fixture::new();
    f.install_config(
        &["codex", "agy"],
        recipes::code_after(CONFIG_GUIDE, "## Parent guidance"),
    );
    let preview = report(f.council(&["--dry-run"], ""), 0);
    assert_eq!(
        preview,
        json!({"type":"review","skills":["code-review"],"agents":["helium","luna"]})
    );
    f.no_calls();

    let brief = "Check correctness and completeness. Rank issues by severity.";
    let result = report(f.council(&["-"], brief), 0);
    assert_eq!(result["agents"]["luna"]["answer"], "codex reply");
    assert_eq!(f.recorded("codex", "stdin"), brief);
    let event: Value = serde_json::from_str(&f.recorded("agy", "stdin")).unwrap();
    assert_eq!(event["message"]["content"], brief);
    assert!(result.get("skills").is_none());
}

#[test]
fn documented_config_requires_one_of_two_exclusive_builders() {
    let f = Fixture::new();
    f.install_documented();
    let validation = report(f.command().arg("validate").output().unwrap(), 0);
    assert_eq!(validation["diagnostics"], json!([]));
    assert_eq!(
        validation["types"],
        json!({
            "plan": ["deepseek", "helium", "luna"],
            "review": ["deepseek", "helium", "luna"],
            "build": ["deepseek", "luna"],
        })
    );
    let preview = |extra: &[&str]| {
        f.council(
            &[&["--type", "build", "--dry-run", "--verbose"][..], extra].concat(),
            "",
        )
    };
    rejects(preview(&[]), "choose one with --agent");
    rejects(
        preview(&["--agent", "luna", "--agent", "deepseek"]),
        "exclusive",
    );
    let explicit = report(preview(&["--agent", "luna"]), 0);
    let luna = &explicit["agents"]["luna"];
    assert_eq!(luna["concurrency"], "exclusive");
    assert!(
        luna["command"]
            .as_str()
            .unwrap()
            .contains("--sandbox workspace-write")
    );
    let other = report(preview(&["--agent", "deepseek"]), 0);
    let deepseek = &other["agents"]["deepseek"];
    assert_eq!(deepseek["concurrency"], "exclusive");
    assert!(
        deepseek["command"]
            .as_str()
            .unwrap()
            .starts_with("opencode run --agent build ")
    );
    f.no_calls();
}

#[test]
fn documented_project_override_reuses_home_modules_and_can_shadow_them_locally() {
    let f = Fixture::new();
    f.install_documented();
    f.configure(recipes::code_after(CONFIG_GUIDE, "## Project overrides"));
    let preview = |kind| f.verbose_preview(&["--type", kind]);
    let plan = preview("plan");
    assert!(
        plan["agents"]["luna"]["command"]
            .as_str()
            .unwrap()
            .contains("--model gpt-6-luna --effort low")
    );
    assert!(
        plan["agents"]["luna"]["resume"]
            .as_str()
            .unwrap()
            .contains("--model gpt-6-luna --effort low")
    );
    assert!(preview("review")["agents"].get("helium").is_none());

    let modules = f.project.join("commands");
    fs::create_dir(&modules).unwrap();
    fs::write(
        modules.join("codex.lua"),
        r#"
        return function(opts)
          return {name = opts.name, command = string.format("codex project --model %s", opts.model)}
        end
    "#,
    )
    .unwrap();
    assert_eq!(
        preview("plan")["agents"]["luna"]["command"],
        "codex project --model gpt-6-luna"
    );
    assert!(
        preview("review")["agents"]["luna"]["command"]
            .as_str()
            .unwrap()
            .starts_with("codex exec ")
    );
    f.no_calls();
}

#[test]
fn module_loading_is_restricted_to_regular_lua_files_and_scoped_to_the_config() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    f.install_panel();
    f.configure(r#"return {review = {one = require("commands.codex"){} }}"#);
    let preview = || f.council(&["--dry-run", "--config", "../.cenacle.lua"], "");
    rejects(preview(), "unknown command module");
    let modules = f.project.join("commands");
    symlink(f.home.path().join(".config/cenacle/commands"), &modules).unwrap();
    rejects(preview(), "real directory");
    fs::remove_file(&modules).unwrap();
    fs::create_dir(&modules).unwrap();
    let file = modules.join("codex.lua");
    symlink(
        f.home.path().join(".config/cenacle/commands/codex.lua"),
        &file,
    )
    .unwrap();
    rejects(preview(), "regular module");
    fs::remove_file(&file).unwrap();
    for (source, message) in [
        ("return require('commands.codex')", "circular require"),
        ("return require('../outside')", "unknown command module"),
        ("return require('os')", "unknown command module"),
        ("return os.execute('codex')", "nil value"),
        ("return load('return 1')", "nil value"),
        ("while true do end", "instruction limit"),
        ("return function(", "commands.codex"),
        ("\x1bLua", "binary chunk"),
    ] {
        fs::write(&file, source).unwrap();
        rejects(preview(), message);
    }
    fs::write(&file, vec![b' '; 1024 * 1024]).unwrap();
    rejects(preview(), "exceed 1 MiB");
    f.no_calls();
}

#[test]
fn input_and_output_share_closures_only_within_one_agent_turn() {
    let f = Fixture::new();
    let modules = f.project.join("commands");
    fs::create_dir(&modules).unwrap();
    fs::write(
        modules.join("echo.lua"),
        r#"
        local count = 0
        return {
          input = function(prompt)
            count = count + 1
            return { text = prompt, count = count }
          end,
          output = function(event)
            return { answer = table.concat({ event.text, count, event.count }, "-") }
          end,
        }
    "#,
    )
    .unwrap();
    f.configure(r#"
        local helpers = require("commands.echo")
        assert(helpers == require("commands.echo"))
        local function echo(name)
          return { name = name, command = "/bin/cat", input = helpers.input, output = helpers.output }
        end
        return { ["custom-type"] = {echo("first"), echo("second")} }
    "#);
    let report = report(f.council(&["--type", "custom-type"], "hello"), 0);
    for id in ["first", "second"] {
        assert_eq!(report["agents"][id]["answer"], "hello-1-1");
    }
}

#[test]
fn legacy_configs_require_explicit_migration_before_dispatch() {
    for ext in ["yaml", "yml", "jsonc"] {
        let f = Fixture::new();
        let dir = f.home.path().join(".config/cenacle");
        fs::create_dir_all(&dir).unwrap();
        let legacy = dir.join(format!("config.{ext}"));
        fs::write(&legacy, "old roster").unwrap();
        rejects(f.command().arg("init").output().unwrap(), "migrate");
        assert_eq!(fs::read_to_string(&legacy).unwrap(), "old roster");
        assert!(!dir.join("config.lua").exists());
        rejects(f.council(&["review"], ""), "migrate");
        fs::write(
            dir.join("config.lua"),
            r#"return { review = { one = { command = "codex" } } }"#,
        )
        .unwrap();
        fs::write(f.project.join(format!(".cenacle.{ext}")), "old override").unwrap();
        rejects(f.council(&["review"], ""), "migrate");
        f.configure("return {}");
        report(f.council(&["--dry-run"], ""), 0);
        f.no_calls();
    }
}

#[test]
fn documented_factories_reject_unknown_and_mistyped_options() {
    let f = Fixture::new();
    f.install_panel();
    for id in COMMANDS {
        for (opts, expected) in [
            (r#"modle = "small""#, "unknown option modle"),
            ("name = false", "option name must be a string"),
            ("model = true", "option model must be a string"),
            ("concurrency = false", "option concurrency must be a string"),
        ] {
            f.configure(&format!(
                r#"
                local create = require("commands.{id}")
                return {{ review = {{ test = create {{ {opts} }} }} }}
            "#
            ));
            rejects(f.council(&["--dry-run"], ""), expected);
        }
    }
    f.no_calls();
}

#[test]
fn validate_checks_documented_modules_across_all_types_without_launching_agents() {
    let f = Fixture::new();
    f.install_panel();
    let result = report(f.command().arg("validate").output().unwrap(), 0);
    assert_eq!(result["valid"], true);
    assert_eq!(result["diagnostics"], json!([]));
    assert_eq!(result["types"]["build"], json!(["codex", "opencode"]));
    assert_eq!(result["types"]["plan"].as_array().unwrap().len(), 4);
    assert!(
        result["unchecked"]
            .as_array()
            .unwrap()
            .contains(&json!("model_availability"))
    );
    f.no_calls();
}

#[test]
fn validate_reports_discovery_lua_and_factory_errors_as_json() {
    let f = Fixture::new();
    let validate = || report(f.command().arg("validate").output().unwrap(), 1);
    assert_eq!(validate()["diagnostics"][0]["code"], "config_discovery");
    f.init();
    let empty = report(f.command().arg("validate").output().unwrap(), 0);
    assert_eq!(empty["valid"], true);
    assert_eq!(empty["diagnostics"][0]["code"], "no_agents");
    f.configure("return {");
    let invalid = validate();
    assert_eq!(invalid["valid"], false);
    assert_eq!(invalid["diagnostics"][0]["code"], "invalid_config");
    assert!(
        invalid["diagnostics"][0]["file"]
            .as_str()
            .unwrap()
            .ends_with(".cenacle.lua")
    );
    recipes::install(&f.project, &["codex"]);
    f.configure(r#"return {plan = {one = require("commands.codex"){modle = "oops"}}}"#);
    let error = validate();
    assert!(
        error["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("unknown option modle")
    );
    f.no_calls();
}

#[test]
fn validate_checks_executables_after_project_overrides_and_honors_explicit_config() {
    let f = Fixture::new();
    f.init();
    fs::write(
        f.home.path().join(".config/cenacle/config.lua"),
        r#"
        return {test = {stale = {command = "missing"}, override = {command = "also-missing"}}}
    "#,
    )
    .unwrap();
    f.configure(r#"return {test = {stale = false, override = {command = "codex"}}}"#);
    let result = report(f.command().arg("validate").output().unwrap(), 0);
    assert_eq!(result["files"].as_array().unwrap().len(), 2);
    assert_eq!(result["types"], json!({"test":["override"]}));
    assert_eq!(result["diagnostics"], json!([]));
    f.configure("error('project config must not run')");
    fs::write(
        f.project.join("src/only.lua"),
        r#"return {other = { {name = "echo", command = "/bin/cat"} }}"#,
    )
    .unwrap();
    let result = report(
        f.command()
            .args(["validate", "--config", "only.lua"])
            .output()
            .unwrap(),
        0,
    );
    assert_eq!(result["files"], json!(["only.lua"]));
    assert_eq!(result["types"], json!({"other":["echo"]}));
    f.no_calls();
}

#[test]
fn validate_collects_schema_and_executable_errors_across_tasks() {
    let f = Fixture::new();
    fs::write(f.home.path().join("bin/noexec"), "not executable").unwrap();
    f.configure(
        r#"return {
        build = { broken = { command = "codex", concurrency = "sometimes" } },
        plan = {
            no_command = {sandbox = "invalid"},
            tools = {
                command = "noexec", resume = "missing-resume {session_id}",
                review_command = "missing-critique",
                output = function(event) return event end,
                sample_events = {{ answer = "ok", session_id = "test" }},
            },
        },
        check = { present = {command = "claude"} },
    }"#,
    );
    let result = report(f.command().arg("validate").output().unwrap(), 1);
    let diagnostics = result["diagnostics"].as_array().unwrap();
    assert_eq!(diagnostics.len(), 5, "{result}");
    assert_eq!(diagnostics[0]["code"], "invalid_entry");
    assert_eq!(diagnostics[0]["type"], "build");
    assert_eq!(diagnostics[0]["agent"], "broken");
    assert_eq!(diagnostics[1]["agent"], "no_command");
    for (issue, field) in diagnostics[2..]
        .iter()
        .zip(["command", "review_command", "resume"])
    {
        assert_eq!(issue["code"], "executable_unavailable");
        assert_eq!(issue["severity"], "error");
        assert_eq!(issue["type"], "plan");
        assert_eq!(issue["agent"], "tools");
        assert_eq!(issue["field"], field);
        assert!(issue["file"].as_str().unwrap().ends_with(".cenacle.lua"));
    }
    f.no_calls();
}

#[test]
fn array_overrides_resolve_each_hook_in_its_own_layer_and_task() {
    let f = Fixture::new();
    f.init();
    let home = f.home.path().join(".config/cenacle");
    fs::write(
        home.join("commands/echo.lua"),
        r#"return function(name, layer)
            local id = layer .. "-" .. name
            return {
                name = name, command = "/bin/cat",
                input = function(prompt) return { text = id .. " " .. prompt } end,
                output = function(event) return { answer = event.text .. " " .. id } end,
            }
        end"#,
    )
    .unwrap();
    fs::write(
        home.join("config.lua"),
        r#"local echo = require("commands.echo")
        local luna, helium = echo("luna", "home"), echo("helium", "home")
        return { plan = { luna, helium }, review = { helium, luna } }"#,
    )
    .unwrap();
    f.configure(
        r#"local echo = require("commands.echo")
        return { review = { echo("luna", "project"), echo("local_model", "project") } }"#,
    );
    let run = |kind| report(f.council(&["--type", kind], "hi"), 0);
    let review = run("review");
    assert_eq!(review["agents"].as_object().unwrap().len(), 3);
    for (name, layer) in [
        ("luna", "project"),
        ("local_model", "project"),
        ("helium", "home"),
    ] {
        let id = format!("{layer}-{name}");
        assert_eq!(review["agents"][name]["answer"], format!("{id} hi {id}"));
    }
    let plan = run("plan");
    assert_eq!(plan["agents"].as_object().unwrap().len(), 2);
    assert_eq!(plan["agents"]["luna"]["answer"], "home-luna hi home-luna");
}

#[test]
fn validate_locates_bad_array_entries_without_inventing_agent_names() {
    let f = Fixture::new();
    f.init();
    fs::write(
        f.home.path().join(".config/cenacle/config.lua"),
        r#"return {review = {{name = "luna", command = "stale-command"}}}"#,
    )
    .unwrap();
    f.configure(
        r#"return {
            plan = {{name = "helium", command = "agy"}},
            review = {
                {command = "codex"},
                {name = "luna", command = "codex", harness = "codex"},
                {name = "helium", command = "agy"},
                {name = "helium", command = "codex"},
                {name = "bad name", command = "claude"},
                {name = 5, command = "codex"},
            },
        }"#,
    );
    let validation = report(f.command().arg("validate").output().unwrap(), 1);
    let issues = validation["diagnostics"].as_array().unwrap();
    assert_eq!(issues.len(), 5, "{validation}");
    for (issue, index) in issues.iter().zip([1, 2, 4, 5, 6]) {
        assert_eq!(issue["type"], "review");
        assert_eq!(issue["code"], "invalid_entry");
        assert_eq!(issue["index"], index);
    }
    assert!(issues[0].get("agent").is_none());
    assert!(issues[0]["message"].as_str().unwrap().contains("review[1]"));
    assert_eq!(issues[1]["agent"], "luna");
    assert!(issues[1]["message"].as_str().unwrap().contains("harness"));
    assert!(
        issues[2]["message"]
            .as_str()
            .unwrap()
            .contains("duplicate agent")
    );
    assert!(issues[4].get("agent").is_none());
    assert_eq!(validation["types"]["plan"], json!(["helium"]));
    assert!(
        !validation["types"]["review"]
            .as_array()
            .unwrap()
            .contains(&json!("luna"))
    );
    rejects(f.council(&["--type", "plan"], "skip"), "review[1]");
    f.no_calls();
}

#[test]
fn validate_exercises_input_and_sample_streams_with_the_real_session_decoder() {
    let f = Fixture::new();
    f.configure(r#"return {audit = {
        bad_input = {command = "codex", input = function() return 1 end},
        bad_output = {command = "agy", output = function() return {anser = "typo"} end, sample_events = {{}}},
        no_id = {
            command = "claude", resume = "claude --resume {session_id}",
            output = function(event) return {answer = event.text} end,
            sample_events = {{text = "ok"}},
        },
        unchecked = {command = "opencode", output = function() error("do not invent events") end},
    }}"#);
    let result = report(f.command().arg("validate").output().unwrap(), 1);
    let diagnostics = result["diagnostics"].as_array().unwrap();
    assert_eq!(diagnostics.len(), 4, "{result}");
    assert_eq!(diagnostics[0]["code"], "invalid_input");
    assert_eq!(diagnostics[1]["code"], "invalid_output");
    assert!(
        diagnostics[1]["message"]
            .as_str()
            .unwrap()
            .contains("unknown field")
    );
    assert!(
        diagnostics[2]["message"]
            .as_str()
            .unwrap()
            .contains("missing session ID")
    );
    assert_eq!(diagnostics[3]["code"], "output_untested");
    assert_eq!(diagnostics[3]["severity"], "warning");
    f.configure(
        r#"return {audit = {one = {command = "codex", output = function() return nil end}}}"#,
    );
    let result = report(f.command().arg("validate").output().unwrap(), 0);
    assert_eq!(result["diagnostics"][0]["code"], "output_untested");
    assert_eq!(result["valid"], true);
    f.no_calls();
}

#[test]
fn two_models_on_one_cli_remain_independent_by_name_across_turns() {
    let f = Fixture::new();
    recipes::install(&f.project, &["opencode"]);
    f.configure(
        r#"
        local opencode = require("commands.opencode")
        local deepseek = opencode { name = "deepseek", model = "provider/deepseek" }
        local other = opencode { name = "local_model", model = "local/local-model" }
        return { plan = { deepseek, other }, review = { other, deepseek } }
    "#,
    );
    // One executable, separate native conversations. Refuse a swapped ID.
    fs::write(
        f.home.path().join("bin/opencode"),
        r#"#!/bin/sh
set -eu
model="" session=""
while test "$#" -gt 0; do
    case "$1" in
        --model) shift; model=$1 ;;
        --session) shift; session=$1 ;;
    esac
    shift
done
case "$model" in
    provider/deepseek) id=remote-10 ;;
    local/local-model) id=local-20 ;;
    *) exit 3 ;;
esac
if test -n "$session"; then
    test "$session" = "$id" && test -f "$HOME/$id" || exit 4
    turn=continued
else
    turn=new
fi
/bin/cat > "$HOME/$id"
printf '{"type":"text","sessionID":"%s","part":{"text":"%s %s"}}\n' "$id" "$turn" "$model"
"#,
    )
    .unwrap();

    let local = ["--agent", "local_model"];
    let preview = f.verbose_preview(&local);
    assert_eq!(preview["agents"].as_object().unwrap().len(), 1);
    assert_eq!(preview["agents"]["local_model"]["argv"][0], "opencode");
    let first = report(f.council(&local, "read this"), 0);
    assert_eq!(
        first["agents"],
        json!({
            "local_model": {"status": "ok", "session_id": "local-20", "answer": "new local/local-model"}
        })
    );
    assert!(!f.home.path().join("remote-10").exists());

    let plan = ["--type", "plan"];
    let initial = report(f.council(&plan, "draft"), 0);
    let agents = &initial["agents"];
    assert_eq!(agents["deepseek"]["session_id"], "remote-10");
    assert_eq!(agents["local_model"]["session_id"], "local-20");
    let resume = [
        "--resume",
        "local_model=local-20",
        "--resume",
        "deepseek=remote-10",
    ];
    rejects(
        f.council(
            &[&plan[..], &["--resume", "opencode=remote-10"], &resume].concat(),
            "skip",
        ),
        "no eligible",
    );
    for id in ["remote-10", "local-20"] {
        assert_eq!(fs::read_to_string(f.home.path().join(id)).unwrap(), "draft");
    }
    let next = report(f.council(&[&plan[..], &resume].concat(), "revisit"), 0);
    assert_eq!(
        next["agents"]["local_model"]["answer"],
        "continued local/local-model"
    );
    assert_eq!(
        next["agents"]["deepseek"]["answer"],
        "continued provider/deepseek"
    );
}

#[test]
fn model_overrides_are_per_agent_per_request_and_stay_one_argument() {
    let f = Fixture::new();
    f.install_documented();
    let args = [
        "--model",
        "luna=large",
        "--model",
        "deepseek=provider/local#low --another-flag",
    ];
    let preview = report(f.council(&[&args[..], &["--dry-run"]].concat(), ""), 0);
    assert_eq!(
        preview,
        json!({"type":"review","agents":["deepseek","helium","luna"]})
    );
    let verbose = f.verbose_preview(&args);
    f.no_calls();
    let result = report(f.council(&args, "Review"), 0);
    for (name, bin, model) in [
        ("luna", "codex", "large"),
        ("helium", "agy", "gemini-helium-low"),
        ("deepseek", "opencode", "provider/local#low --another-flag"),
    ] {
        let call = &verbose["agents"][name];
        let argv = shlex::split(call["command"].as_str().unwrap()).unwrap();
        assert_eq!(call["argv"], json!(argv));
        assert!(argv.windows(2).any(|a| a == ["--model", model]));
        assert_eq!(f.recorded(bin, "args"), argv[1..].join("\n") + "\n");
        assert_eq!(result["agents"][name]["status"], "ok");
    }
    let defaults = f.verbose_preview(&[]);
    assert!(
        defaults["agents"]["luna"]["command"]
            .as_str()
            .unwrap()
            .contains("--model gpt-6-luna")
    );
}

#[test]
fn model_overrides_work_on_resume_and_isolated_critique() {
    let f = Fixture::new();
    f.install_config(
        &["claude"],
        r#"
        local claude = require("commands.claude")
        return { plan = { claude { name = "writer", model = "small" } } }
    "#,
    );
    for extra in [
        &["--review-plan"][..],
        &["--type", "plan", "--resume", "writer=claude-111"],
    ] {
        let args = [&["--model", "writer=large"][..], extra].concat();
        let preview = f.verbose_preview(&args);
        let call = &preview["agents"]["writer"];
        assert!(call["command"].as_str().unwrap().contains("--model large"));
        report(f.council(&args, "Plan"), 0);
        let argv = f.recorded("claude", "args");
        assert!(argv.contains("--model\nlarge\n"));
        if extra[0] == "--review-plan" {
            assert!(argv.contains("--no-session-persistence"));
        } else {
            assert!(argv.contains("--resume\nclaude-111\n"));
            assert!(call["resume"].as_str().unwrap().contains("--model large"));
        }
    }
}

#[test]
fn bad_model_overrides_fail_before_dispatch_in_both_previews_and_execution() {
    let f = Fixture::new();
    f.install_documented();
    f.configure(r#"return { review = { fixed = { command = "claude --model fixed" } } }"#);
    for args in [
        vec!["--model", "luna"],
        vec!["--model", "luna="],
        vec!["--model", "luna=--help"],
        vec!["--model", "luna=large", "--model", "luna=small"],
        vec!["--model", "unknown=large"],
        vec![
            "--agent",
            "deepseek",
            "--agent",
            "luna",
            "--model",
            "helium=small",
        ],
        vec!["--model", "fixed=small"],
        vec!["--agent", "luna", "--model", "deepseek=small"],
        vec!["--resume", "luna=codex-111", "--model", "deepseek=small"],
    ] {
        for mode in [&[][..], &["--dry-run"], &["--dry-run", "--verbose"]] {
            let flags = [&args[..], mode].concat();
            rejects(f.council(&flags, "Review"), "--model");
        }
    }
    f.no_calls();
}

#[test]
fn only_the_selected_command_needs_to_support_the_requested_override() {
    let f = Fixture::new();
    f.configure(
        r#"
        local agent = {
            name = "critic", model = "small", command = "codex --engine {model}",
            review_command = "codex --fixed",
            resume = "codex continue {session_id}",
            output = function(event) return {answer = event.text} end,
        }
        return { audit = { agent }, plan = { agent } }
    "#,
    );
    let args = ["--model", "critic=local/large#low"];
    for mode in [
        &["--review-plan"][..],
        &["--type", "plan", "--resume", "critic=test-1"],
    ] {
        rejects(f.council(&[&args[..], mode].concat(), "Check"), "--model");
    }
    f.no_calls();
    let audit = f.verbose_preview(&[&args[..], &["--type", "audit"]].concat());
    assert_eq!(
        audit["agents"]["critic"]["argv"],
        json!(["codex", "--engine", "local/large#low"])
    );
    let fixed = f.verbose_preview(&["--review-plan"]);
    assert_eq!(
        fixed["agents"]["critic"]["argv"],
        json!(["codex", "--fixed"])
    );
}

#[test]
fn validate_checks_model_defaults_and_slots_in_every_command() {
    let f = Fixture::new();
    for fields in [
        r#"command = "codex {model}""#,
        r#"model = "", command = "codex {model}""#,
        r#"model = "x", command = "{model} exec""#,
        r#"model = "x", command = "codex --model={model}""#,
        r#"model = "x", command = "codex {model} {model}""#,
        r#"model = "x", command = "codex {model}", review_command = "codex prefix{model}""#,
        r#"model = "x", command = "codex {model}", resume = "codex {model} {session_id} {model}", output = function() end"#,
    ] {
        f.configure(&format!("return {{ plan = {{ a = {{ {fields} }} }} }}"));
        let validation = report(f.command().arg("validate").output().unwrap(), 1);
        assert_eq!(validation["diagnostics"][0]["code"], "invalid_entry");
        assert!(
            validation["diagnostics"][0]["message"]
                .as_str()
                .unwrap()
                .contains("model")
        );
    }
    f.no_calls();
}
