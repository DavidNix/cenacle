use anyhow::{Context, Result};
use std::env;
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;

fn home_file() -> Result<PathBuf> {
    let home = env::home_dir().context("cannot determine home directory")?;
    Ok(home.join(".config/cenacle/config.jsonc"))
}

pub fn init() -> Result<()> {
    let path = home_file()?;
    fs::create_dir_all(path.parent().unwrap())?;
    let mut file =
        File::create_new(&path).with_context(|| format!("cannot create {}", path.display()))?;
    file.write_all(include_bytes!("../config.example.jsonc"))?;
    println!(
        "Created {}. Review the agent list before running council.",
        path.display()
    );
    Ok(())
}
