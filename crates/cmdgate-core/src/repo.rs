//! Looks at a Git repository without starting `git`.

#![forbid(unsafe_code)]

use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

/// The folder with `.git` in it, for a path at or below it.
#[must_use]
pub fn root(folder: &Path) -> Option<&Path> {
    let mut above = folder.ancestors();
    above.find(|folder| folder.join(".git").symlink_metadata().is_ok())
}

/// The branch that is checked out. `None` outside of a repository and on a detached head.
pub(crate) fn branch(folder: &Path) -> Option<String> {
    let head = read_start(&git_folder(folder)?.join("HEAD"), 4096)?;
    let branch = head.strip_prefix("ref: refs/heads/")?;
    Some(branch.trim().to_owned())
}

/// Whether there is a local branch with this name.
pub(crate) fn has_branch(folder: &Path, name: &str) -> bool {
    if name.is_empty() || name.starts_with('/') || name.contains("..") {
        return false;
    }
    let Some(shared) = shared_folder(folder) else {
        return false;
    };
    let reference = format!("refs/heads/{name}");
    shared.join(&reference).is_file() || {
        let packed = read_start(&shared.join("packed-refs"), 1024 * 1024);
        let packed = packed.unwrap_or_default();
        packed
            .lines()
            .any(|line| line.split(' ').nth(1) == Some(&reference))
    }
}

/// Whether Git may know a remote with this name. Also true if nobody can tell.
pub(crate) fn may_have_remote(folder: &Path, name: &str) -> bool {
    let config = shared_folder(folder).map(|shared| shared.join("config"));
    let Some(config) = config.and_then(|config| read_start(&config, 1024 * 1024)) else {
        return true;
    };
    config.lines().any(|line| {
        let section = line.trim_start().to_ascii_lowercase();
        // What another file adds is anybody's guess.
        section.starts_with("[include") || (section.starts_with("[remote") && line.contains(name))
    })
}

/// Where branches and settings are. Worktrees share those of the main one.
fn shared_folder(folder: &Path) -> Option<PathBuf> {
    let git = git_folder(folder)?;
    let shared = read_start(&git.join("commondir"), 4096);
    Some(match shared {
        Some(shared) => git.join(shared.trim()),
        None => git,
    })
}

/// Where Git keeps the index and the state of this worktree.
pub(crate) fn git_folder(folder: &Path) -> Option<PathBuf> {
    let root = root(folder)?;
    let dot_git = root.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    // In a worktree, `.git` is a file that says where the rest is.
    let link = read_start(&dot_git, 4096)?;
    Some(root.join(link.strip_prefix("gitdir:")?.trim()))
}

fn read_start(path: &Path, limit: u64) -> Option<String> {
    let mut bytes = Vec::new();
    let is_file = path.metadata().is_ok_and(|meta| meta.is_file());
    let file = is_file.then(|| File::open(path).ok()).flatten()?;
    file.take(limit).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}
