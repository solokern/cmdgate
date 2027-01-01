//! Starts Git to ask about a repository.

#![forbid(unsafe_code)]

use crate::{proc, sanitize};
use std::{
    env,
    ffi::{OsStr, OsString},
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const GIT_LIMIT: Duration = Duration::from_secs(30);
/// More than a hundred thousand changed files.
pub(super) const GIT_OUTPUT: usize = 16 * 1024 * 1024;

/// On a Mac, this only looks for the real Git.
const STUB: &str = "/usr/bin/git";
/// Where it looks, unless `DEVELOPER_DIR` names another place.
const REAL: [&str; 2] = [
    "/var/db/xcode_select_link/usr/bin/git",
    "/Library/Developer/CommandLineTools/usr/bin/git",
];

/// Where Git is. To go through the stub takes longer than all the rest of an unchanged repository.
fn program() -> PathBuf {
    let real = || {
        let folders = env::var_os("PATH").unwrap_or_default();
        let chosen = env::var_os("DEVELOPER_DIR");
        let real = REAL.map(Path::new);
        behind(Path::new(STUB), &real, &folders, chosen.as_deref())
    };
    let real = cfg!(target_os = "macos").then(real).flatten();
    real.unwrap_or_else(|| "git".into())
}

/// The first of `real` that can run, if `stub` is the Git that these folders lead to. None if somebody
/// has chosen the tools for this run, because only the stub knows where those are.
fn behind(stub: &Path, real: &[&Path], folders: &OsStr, chosen: Option<&OsStr>) -> Option<PathBuf> {
    if chosen.is_some() {
        return None;
    }
    let can_run = |file: &Path| {
        let meta = file.metadata();
        meta.is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    };
    let mut found = env::split_paths(folders).map(|folder| folder.join("git"));
    let is_stub = found.find(|git| can_run(git)).as_deref() == Some(stub);
    let mut real = real.iter().filter(|git| is_stub && can_run(git));
    real.next().map(|git| git.to_path_buf())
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
    let names = env::vars_os().map(|(name, _)| name);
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn the_stub_is_only_left_out_for_a_git_that_can_run() {
        let top = env::temp_dir().join(format!("cmdgate-git-{}", std::process::id()));
        let git = |folder: &str, mode: u32| {
            let git = top.join(folder).join("git");
            fs::create_dir_all(git.parent().unwrap()).unwrap();
            fs::write(&git, "").unwrap();
            fs::set_permissions(&git, fs::Permissions::from_mode(mode)).unwrap();
            git
        };
        let (stub, other) = (git("stub", 0o755), git("other", 0o755));
        let (broken, good) = (git("broken", 0o644), git("good", 0o755));
        fs::create_dir_all(top.join("folder/git")).unwrap();
        let (folder, missing) = (top.join("folder/git"), top.join("missing/git"));
        let ask = |folders: &[&str], real: &[&PathBuf]| {
            let folders = env::join_paths(folders.iter().map(|folder| top.join(folder))).unwrap();
            let real: Vec<&Path> = real.iter().map(|git| git.as_path()).collect();
            let found = behind(&stub, &real, &folders, None);
            // `DEVELOPER_DIR` always wins.
            let chosen = Some(OsStr::new("/Applications/Xcode-beta.app"));
            assert_eq!(behind(&stub, &real, &folders, chosen), None);
            found
        };
        // What cannot run is passed over, in `PATH` and behind the stub.
        for folders in [&["stub", "other"][..], &["broken", "folder", "stub"]] {
            let real = [&missing, &folder, &broken, &good, &other];
            assert_eq!(ask(folders, &real).as_ref(), Some(&good), "{folders:?}");
            assert_eq!(ask(folders, &[&missing, &broken]), None, "{folders:?}");
        }
        // Another Git comes first, or there is none.
        for folders in [&["other", "stub"][..], &["broken"], &[]] {
            assert_eq!(ask(folders, &[&good]), None, "{folders:?}");
        }
        fs::remove_dir_all(top).unwrap();
    }
}
