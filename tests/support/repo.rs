//! Isolate fixture repositories from the user's hooks and Git configuration.
use std::path::Path;
use std::process::Command;

pub fn checked(cmd: &mut Command) -> String {
    let result = cmd
        .output()
        .unwrap_or_else(|e| panic!("running {cmd:?}: {e}"));
    assert!(result.status.success(), "{cmd:?}: {result:?}");
    String::from_utf8(result.stdout).unwrap()
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    checked(
        Command::new("git")
            .current_dir(dir)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args([
                "-c",
                "user.name=Cenacle Test",
                "-c",
                "user.email=cenacle@example.invalid",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
            ])
            .args(args),
    )
}
