//! The file system monitor that is a part of Git, `git fsmonitor--daemon`. It knows which files have
//! changed, so that `git status` does not have to look at all of them.
//!
//! If `core.fsmonitor` is `true`, Git asks it, and starts one if none is running. That one would stay
//! in our process group, to be killed each time, and would write into the repository. So it is only
//! asked if somebody has started it already, and in a way in which Git cannot start another one.

#![forbid(unsafe_code)]

use super::git::git;
use crate::repo;
use std::{
    fs::Metadata,
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    thread,
};

/// Turns it on for one run.
///
/// The value is spelled out instead of leaving it to the configuration, which could name a program
/// by the time Git reads it. The second setting is out of range, and only the command that would
/// start a monitor reads it. So that command fails before it does anything.
pub(super) const ON: [&str; 4] = ["-c", "core.fsmonitor=true", "-c", "fsmonitor.ipcThreads=0"];

const SOCKET: &str = "fsmonitor--daemon.ipc";
/// From this size of the index on, it is worth it. That is about 17,000 files. A monitor first waits
/// for the file system to report everything, and for fewer files, a look at each of them is faster.
const LARGE: u64 = 3 * 512 * 1024;
/// The value and the version of its protocol, which only matters if the value names a program.
const SETTINGS: &str = r"^core\.fsmonitor(hookversion)?$";

/// Whether to ask the monitor of this repository: it is large, the user has turned it on, it is
/// running, and Git has one of its own. Before 2.36, `true` was the name of a program.
///
/// Only on macOS, where this was tested.
pub(super) fn is_usable(root: &Path) -> bool {
    let Some(folder) = repo::git_folder(root).filter(|_| cfg!(target_os = "macos")) else {
        return false;
    };
    let is_large = folder.join("index").metadata();
    if !is_large.is_ok_and(|index| index.len() >= LARGE) {
        return false;
    }
    let Some(socket) = socket_in(&folder) else {
        return false;
    };
    // Last, because whoever listens there only hears from us if the user wants that. A socket that is
    // there proves nothing: it outlives a crash and a restart of the computer.
    is_wanted(root) && UnixStream::connect(socket).is_ok()
}

/// Whether the user has turned it on, and Git has one.
fn is_wanted(root: &Path) -> bool {
    thread::scope(|scope| {
        let has_one = scope.spawn(|| {
            let about = git(root, &[], &["version", "--build-options"], &[]);
            about.is_ok_and(|about| {
                let mut lines = about.split(|byte| *byte == b'\n');
                lines.any(|line| line == b"feature: fsmonitor--daemon")
            })
        });
        let settings = git(root, &[], &["config", "-z", "--get-regexp", SETTINGS], &[]);
        let is_on = settings.is_ok_and(|settings| is_on(&settings));
        has_one.join().unwrap_or(false) && is_on
    })
}

/// Reads records of a key, a line break and a value. Only the word `true` turns it on. Git knows more
/// words for that, but this one is beyond doubt.
fn is_on(settings: &[u8]) -> bool {
    let records = settings.split(|byte| *byte == 0);
    let mut values: Vec<&[u8]> = records.filter(|record| !record.is_empty()).collect();
    // The last one counts. But that is the one of our own command line, so look at the one before.
    let has_version = values
        .iter()
        .any(|v| v.starts_with(b"core.fsmonitorhookversion"));
    values.pop() == Some(b"core.fsmonitor\nfalse")
        && values.pop() == Some(b"core.fsmonitor\ntrue")
        && !has_version
}

/// The socket of a monitor that this user may have started, in this Git folder.
fn socket_in(folder: &Path) -> Option<PathBuf> {
    let socket = folder.join(SOCKET).symlink_metadata().ok()?;
    let folder = folder.metadata().ok()?;
    // Another path to the same folder. The address of a socket has room for about a hundred bytes,
    // which the folder of a linked worktree often exceeds, and macOS also finds a folder by its number.
    let short = || PathBuf::from(format!("/.vol/{}/{}", folder.dev(), folder.ino()));
    is_ours(&socket, &folder).then(|| short().join(SOCKET))
}

/// A link could lead to the socket of any other program, and Git would talk to that one. And what
/// somebody else has started, or has put into a folder of theirs, has no say in what has changed.
fn is_ours(socket: &Metadata, folder: &Metadata) -> bool {
    let user = crate::user_id();
    socket.file_type().is_socket() && socket.uid() == user && folder.uid() == user
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::{fs::symlink, net::UnixListener},
        process::Command,
    };

    #[test]
    fn only_a_socket_of_this_user_in_a_folder_of_this_user_counts() {
        // Short, because the name of a socket has to be.
        let path = std::env::temp_dir().join(format!("cmg-{}", std::process::id()));
        let _listener = UnixListener::bind(&path).unwrap();
        let link = path.with_extension("link");
        symlink(&path, &link).unwrap();
        let look = |path: &Path| path.symlink_metadata().unwrap();
        let (socket, linked) = (look(&path), look(&link));
        fs::remove_file(link).unwrap();
        fs::remove_file(&path).unwrap();
        let program = std::env::current_exe().unwrap();
        let folder = look(program.parent().unwrap());
        assert!(is_ours(&socket, &folder));
        assert!(!is_ours(&linked, &folder));
        assert!(!is_ours(&look(&program), &folder));
        // A folder that belongs to somebody else, unless it is root who runs the tests.
        let root = look(Path::new("/"));
        assert_eq!(is_ours(&socket, &root), crate::user_id() == root.uid());
    }

    #[test]
    fn only_the_word_true_turns_it_on() {
        for (settings, want) in [
            ("core.fsmonitor\ntrue\0", true),
            ("core.fsmonitor\n/tmp/evil\0core.fsmonitor\ntrue\0", true),
            ("core.fsmonitor\ntrue\0core.fsmonitor\n/tmp/evil\0", false),
            (
                "core.fsmonitor\ntrue\0core.fsmonitorhookversion\n2\0",
                false,
            ),
            (
                "core.fsmonitorhookversion\n2\0core.fsmonitor\ntrue\0",
                false,
            ),
            ("core.fsmonitor\ntrue\n/tmp/evil\0", false),
            ("core.fsmonitor\ntrue; /tmp/evil\0", false),
            ("core.fsmonitor\nsh -c true\0", false),
            ("core.fsmonitor\nTRUE\0", false),
            ("core.fsmonitor\n1\0", false),
            ("core.fsmonitor\n\0", false),
            ("core.fsmonitor\0", false),
            ("", false),
        ] {
            let all = format!("{settings}core.fsmonitor\nfalse\0");
            assert_eq!(is_on(all.as_bytes()), want, "{settings:?}");
            assert!(!is_on(settings.as_bytes()), "{settings:?}");
        }
    }

    /// A monitor can end between the look at its socket and the question. Even then, Git must not
    /// start another one.
    #[test]
    fn git_cannot_start_a_monitor_with_these_settings() {
        let name = format!("cmdgate-monitor-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(&folder).unwrap();
        let git = |args: &[&str]| {
            let mut git = Command::new("git");
            git.args(args).current_dir(&folder).output().unwrap()
        };
        let features = git(&["version", "--build-options"]).stdout;
        // For an older Git, `true` is a program, and `is_usable` keeps it from getting here.
        if String::from_utf8_lossy(&features).contains("feature: fsmonitor--daemon") {
            git(&["-c", "core.fsmonitor=false", "init", "--quiet"]);
            fs::write(folder.join("new.txt"), "x").unwrap();
            let done = git(&[&ON[..], &["status", "--porcelain"]].concat());
            assert!(done.status.success(), "{done:?}");
            assert_eq!(done.stdout, b"?? new.txt\n");
            let traces = ["fsmonitor--daemon.ipc", "fsmonitor--daemon"];
            let traces = traces.map(|trace| folder.join(".git").join(trace).exists());
            let is_watching = git(&["fsmonitor--daemon", "status"]).status.success();
            git(&["fsmonitor--daemon", "stop"]);
            assert_eq!((traces, is_watching), ([false; 2], false));
        }
        fs::remove_dir_all(folder).unwrap();
    }
}
