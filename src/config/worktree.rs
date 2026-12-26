//! Give recipes the shared Git directory of a registered linked checkout.
//! Resolve once per config snapshot without running Git or exposing file IO to Lua.
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

fn marker(path: &Path) -> Option<String> {
    const LIMIT: u64 = 8192;
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return None;
    }
    let mut line = String::new();
    fs::File::open(path)
        .ok()?
        .take(LIMIT + 1)
        .read_to_string(&mut line)
        .ok()?;
    let value = line.trim_end_matches(['\r', '\n']);
    (line.len() <= LIMIT as usize && !value.is_empty() && !value.contains(['\r', '\n']))
        .then(|| value.to_owned())
}

fn registration(admin: &Path, name: &str) -> Option<PathBuf> {
    admin.join(marker(&admin.join(name))?).canonicalize().ok()
}

pub(super) fn linked_common_dir() -> Option<String> {
    let cwd = std::env::current_dir().ok()?;
    // Stop even at an inaccessible nested repository.
    let root = cwd.ancestors().find(|dir| {
        !matches!(dir.join(".git").symlink_metadata(), Err(e) if e.kind() == ErrorKind::NotFound)
    })?;
    let dotgit = root.join(".git");
    let pointer = marker(&dotgit)?;
    let admin = root
        .join(pointer.strip_prefix("gitdir: ")?)
        .canonicalize()
        .ok()?;
    // Never turn a checkout-controlled pointer into a grant for an arbitrary
    // directory. Require the standard layout and Git's reciprocal registration.
    let worktrees = admin.parent()?;
    let common = worktrees.parent()?;
    if worktrees.file_name()? != "worktrees"
        || common.file_name()? != ".git"
        || registration(&admin, "commondir")? != common
        || registration(&admin, "gitdir")? != dotgit
        || !common.join("objects").is_dir()
        || !common.join("HEAD").is_file()
    {
        return None;
    }
    Some(common.to_str()?.to_owned())
}
