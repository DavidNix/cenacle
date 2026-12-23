#![cfg(unix)]
use std::fs;
use std::process::Command;

#[test]
fn init_creates_the_starter_and_never_overwrites_the_user_file() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join(".config/cenacle/config.jsonc");
    let init = || {
        Command::new(env!("CARGO_BIN_EXE_cenacle"))
            .env_clear()
            .env("HOME", home.path())
            .arg("init")
            .output()
            .unwrap()
    };
    assert!(init().status.success());
    assert_eq!(
        fs::read(&path).unwrap(),
        include_bytes!("../config.example.jsonc")
    );
    fs::write(&path, "{}").unwrap();
    assert!(!init().status.success());
    assert_eq!(fs::read_to_string(path).unwrap(), "{}");
}
