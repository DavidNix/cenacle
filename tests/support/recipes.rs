//! Install the exact Markdown examples that a parent agent would copy.
use std::fs;
use std::path::Path;

pub fn code_after<'a>(reference: &'a str, heading: &str) -> &'a str {
    reference
        .split_once(heading)
        .unwrap()
        .1
        .split_once("```lua\n")
        .unwrap()
        .1
        .split_once("\n```")
        .unwrap()
        .0
}

pub fn install(dir: &Path, ids: &[&str]) {
    let reference = include_str!("../../skills/cenacle/references/commands.md");
    let modules = dir.join("commands");
    fs::create_dir_all(&modules).unwrap();
    for id in ids {
        let code = code_after(reference, &format!("## commands/{id}.lua"));
        fs::write(modules.join(format!("{id}.lua")), code).unwrap();
    }
}
