//! Starts Git to ask about a repository.

#![forbid(unsafe_code)]

use crate::{proc, sanitize};
use std::{
    ffi::OsString,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const GIT_LIMIT: Duration = Duration::from_secs(30);
/// More than a hundred thousand changed files.
pub(super) const GIT_OUTPUT: usize = 16 * 1024 * 1024;

/// Where Git is. On a Mac, `/usr/bin/git` only looks for the real one, and that takes longer than
/// all the rest of an unchanged repository.
fn program() -> PathBuf {
    let folders = std::env::var_os("PATH").unwrap_or_default();
    let mut found = std::env::split_paths(&folders).map(|folder| folder.join("git"));
    let is_stub = cfg!(target_os = "macos")
        && found.find(|git| git.is_file()).as_deref() == Some(Path::new("/usr/bin/git"));
    let tools = [
        "/var/db/xcode_select_link/usr/bin/git",
        "/Library/Developer/CommandLineTools/usr/bin/git",
    ];
    let mut real = tools.iter().map(PathBuf::from);
    let real = real.find(|git| is_stub && git.is_file());
    real.unwrap_or_else(|| "git".into())
}

/// The output of a Git command. `settings` come before it, and `paths` at the end, where none of them
/// is taken for an option.
pub(super) fn git(
    root: &Path,
    settings: &[&str],
    args: &[&str],
    paths: &[OsString],
) -> Result<Vec<u8>, String> {
    let mut command = Command::new(program());
    // The value may be a program, and the file watcher of Git itself would be a daemon in our process
    // group, to be killed each time. `monitor` has the one exception.
    command.args(["-c", "core.fsmonitor=false"]).args(settings);
    command.args(args).current_dir(root);
    if !paths.is_empty() {
        command.arg("--").args(paths);
    }
    // Whoever calls from a Git hook has these set, maybe for another repository.
    let names = std::env::vars_os().map(|(name, _)| name);
    let is_git = |name: &OsString| name.as_bytes().starts_with(b"GIT_");
    names.filter(is_git).for_each(|name| {
        command.env_remove(name);
    });
    // Reading must not get in the way of a `git commit` at the same time.
    command.env("GIT_OPTIONAL_LOCKS", "0");
    let verb = args.first().copied().unwrap_or_default();
    match proc::run(&mut command, GIT_LIMIT, GIT_OUTPUT) {
        Ok(Some(done)) if done.code == 0 => Ok(done.stdout),
        Ok(Some(done)) => {
            let why = sanitize(&String::from_utf8_lossy(&done.stderr));
            Err(format!("`git {verb}` failed: {}", why.trim()))
        }
        Ok(None) => Err(format!(
            "`git {verb}` took longer than {} s",
            GIT_LIMIT.as_secs()
        )),
        Err(e) => Err(format!("cannot run git: {e}")),
    }
}
