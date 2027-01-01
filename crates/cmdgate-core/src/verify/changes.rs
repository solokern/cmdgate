//! What has changed in a repository, and a digest of it.

#![forbid(unsafe_code)]

use super::{
    Check,
    git::{GIT_OUTPUT, git},
    monitor,
};
use crate::{sha256::Sha256, sys};
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fs::{self, OpenOptions},
    io::Read,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::Path,
};

/// Of a larger file, only this much, its size and its time count.
const MAX_FILE: u64 = 8 * 1024 * 1024;
/// Once this much has been read, only size and time of the other files count.
const MAX_TOTAL: u64 = 256 * 1024 * 1024;
/// The bits of a mode that say what kind of file it is, `S_IFMT`. POSIX fixes the number, and
/// `libc` has it in a type that differs from system to system.
const KIND: u32 = 0o17_0000;

/// So many new folders fit into the arguments of one process.
const MAX_FOLDERS: usize = 200;

/// The state of a repository compared with a commit.
#[derive(Debug, Default)]
pub(super) struct Changes {
    /// The commit that is checked out. Empty before the first one.
    pub(super) head: String,
    /// The commit that everything is compared with.
    pub(super) base: String,
    /// Paths from the root, both committed since `base` and not committed yet.
    pub(super) files: BTreeSet<OsString>,
    /// Some of the files that were looked at differ from `head`.
    pub(super) is_dirty: bool,
    /// Nobody could list the files, so anything may have changed.
    pub(super) is_unknown: bool,
}

impl Changes {
    /// Asks Git. `base` is the commit that was checked last, if any. Only files in `scope` count, see
    /// [`super::scope`].
    pub(super) fn find(root: &Path, base: Option<&str>, scope: &[String]) -> Result<Self, String> {
        let scope: Vec<OsString> = scope.iter().map(OsString::from).collect();
        let mut changes = Self::default();
        // For a part of the repository, waiting for the monitor takes longer than the files.
        let is_ahead = if scope.is_empty() && monitor::is_usable(root) {
            changes.ask_monitor(root)?
        } else {
            changes.add_status(root, &[], "-uall", &scope)?
        };
        changes.is_dirty = changes.is_unknown || !changes.files.is_empty();
        changes.base = match base {
            Some(base) => base.to_owned(),
            // At the first look at a repository, commits that nobody has pushed count as new.
            None if is_ahead => git(root, &[], &["merge-base", "HEAD", "@{upstream}"], &[])
                .map(|oid| String::from_utf8_lossy(&oid).trim().to_owned())
                .unwrap_or_default(),
            None => changes.head.clone(),
        };
        if changes.base != changes.head {
            changes.add_commits(root, &scope);
        }
        Ok(changes)
    }

    /// Adds what is not committed. True if there are commits that upstream does not have.
    fn add_status(
        &mut self,
        root: &Path,
        settings: &[&str],
        untracked: &str,
        paths: &[OsString],
    ) -> Result<bool, String> {
        let status = ["status", "--porcelain=v2", "--branch", "-z", untracked];
        let status = git(root, settings, &status, paths)?;
        self.is_unknown |= status.len() >= GIT_OUTPUT;
        Ok(self.read_status(&status))
    }

    /// The same with the help of the monitor. What that knows about folders is only of use to Git if
    /// it may list a new folder as one entry. So the files in those are a second question.
    fn ask_monitor(&mut self, root: &Path) -> Result<bool, String> {
        let is_ahead = self.add_status(root, &monitor::ON, "-unormal", &[])?;
        let mut folders = Vec::new();
        self.files.retain(|file| {
            let is_folder = file.as_bytes().ends_with(b"/");
            if is_folder {
                let mut folder = OsString::from(":(top,literal)");
                folder.push(file);
                folders.push(folder);
            }
            !is_folder
        });
        if folders.len() > MAX_FOLDERS {
            folders.clear();
            self.add_status(root, &[], "-uall", &folders)?;
        } else if !folders.is_empty() {
            self.add_status(root, &[], "-uall", &folders)?;
        }
        Ok(is_ahead)
    }

    /// Reads the output of `git status`. True if there are commits that upstream does not have.
    fn read_status(&mut self, status: &[u8]) -> bool {
        let mut is_ahead = false;
        let mut entries = status.split(|byte| *byte == 0);
        while let Some(entry) = entries.next() {
            // How many fields come before the path.
            let fields = match entry.first() {
                Some(b'1') => 8,
                Some(b'2') => 9,
                Some(b'u') => 10,
                Some(b'?') => 1,
                Some(b'#') => {
                    let line = String::from_utf8_lossy(entry);
                    if let Some(oid) = line.strip_prefix("# branch.oid ") {
                        oid.trim_matches(['(', ')']).clone_into(&mut self.head);
                    }
                    let ahead = line.strip_prefix("# branch.ab +");
                    is_ahead |= ahead.is_some_and(|ahead| !ahead.starts_with("0 "));
                    continue;
                }
                _ => continue,
            };
            let path = entry.splitn(fields + 1, |byte| *byte == b' ').last();
            self.files.extend(path.map(to_path));
            if fields == 9 {
                // The old name of a renamed file.
                self.files.extend(entries.next().map(to_path));
            }
        }
        is_ahead
    }

    fn add_commits(&mut self, root: &Path, scope: &[OsString]) {
        let is_commit = |oid: &str| oid.len() >= 40 && oid.bytes().all(|b| b.is_ascii_hexdigit());
        if !is_commit(&self.base) || !is_commit(&self.head) {
            self.is_unknown = true;
            return;
        }
        let options = ["diff-tree", "-r", "--name-only", "--no-renames", "-z"];
        let args = [options.as_slice(), &[&self.base, &self.head]].concat();
        match git(root, &[], &args, scope) {
            Ok(names) if names.len() < GIT_OUTPUT => {
                let names = names
                    .split(|byte| *byte == 0)
                    .filter(|name| !name.is_empty());
                self.files.extend(names.map(to_path));
            }
            // The commit is gone after a rebase, or there is too much to list.
            _ => self.is_unknown = true,
        }
    }

    /// Whether the check has to run for these changes.
    pub(super) fn concern(&self, check: &Check) -> bool {
        let mut patterns = check.paths.iter();
        let covers = |p: &String| self.files.iter().any(|file| covers(p, file));
        let any = !self.files.is_empty() && check.paths.is_empty();
        self.is_unknown || any || patterns.any(covers)
    }

    /// A digest of all changed files. The second value is false if it does not cover everything.
    pub(super) fn digest(&self, root: &Path, mut digest: Sha256) -> (String, bool) {
        let mut is_complete = !self.is_unknown;
        let mut left = MAX_TOTAL;
        digest.update(self.base.as_bytes());
        if self.is_unknown {
            digest.update(self.head.as_bytes());
        }
        for name in &self.files {
            digest.update(&(name.len() as u64).to_be_bytes());
            digest.update(name.as_bytes());
            is_complete &= add_file(&mut digest, &root.join(name), &mut left);
        }
        (digest.finish(), is_complete)
    }
}

fn to_path(bytes: &[u8]) -> OsString {
    OsString::from_vec(bytes.to_vec())
}

/// Adds what a file is and what is in it. Never follows a link, waits for a pipe or reads without
/// a limit. False for a folder, which is a repository of its own.
fn add_file(digest: &mut Sha256, path: &Path, left: &mut u64) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        digest.update(b"gone");
        return true;
    };
    let kind = meta.mode() & (KIND | 0o111);
    digest.update(&kind.to_be_bytes());
    digest.update(&meta.len().to_be_bytes());
    if meta.is_symlink() {
        // Git tracks where a link leads, not what is there.
        let target = fs::read_link(path).unwrap_or_default();
        digest.update(target.as_os_str().as_bytes());
        return true;
    }
    let is_read = meta.is_file() && *left > 0;
    if is_read {
        let flags = sys::O_NOFOLLOW | sys::O_NONBLOCK;
        let file = OpenOptions::new().read(true).custom_flags(flags).open(path);
        let mut bytes = Vec::new();
        let read = file.and_then(|file| file.take(MAX_FILE).read_to_end(&mut bytes));
        digest.update(if read.is_ok() { &bytes } else { b"unreadable" });
        *left = left.saturating_sub(bytes.len() as u64);
    }
    if !is_read || meta.len() > MAX_FILE {
        digest.update(&meta.mtime().to_be_bytes());
        digest.update(&meta.mtime_nsec().to_be_bytes());
    }
    !meta.is_dir()
}

/// Whether a file belongs to `pattern`: a folder, a file, or something with `*` in it.
pub(super) fn covers(pattern: &str, file: &OsStr) -> bool {
    let file = file.to_string_lossy();
    let folder = pattern.trim_end_matches('/');
    let below = file.strip_prefix(folder);
    below.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        || crate::path::glob(pattern, &file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_all_kinds_of_entries() {
        let status = "# branch.oid 1234\0# branch.head main\0# branch.upstream o/main\0\
            # branch.ab +2 -0\0\
            1 .M N... 100644 100644 100644 aa bb a b\"c.rs\0\
            2 R. N... 100644 100644 100644 aa bb R100 n\u{e9}w.rs\0old name.rs\0\
            u UU N... 100644 100644 100644 100644 aa bb cc both.rs\0\
            ? new file\n.txt\0";
        let mut changes = Changes::default();
        assert!(changes.read_status(status.as_bytes()));
        assert_eq!(changes.head, "1234");
        let files: Vec<_> = changes
            .files
            .iter()
            .map(|file| file.to_str().unwrap())
            .collect();
        assert_eq!(
            files,
            [
                "a b\"c.rs",
                "both.rs",
                "new file\n.txt",
                "n\u{e9}w.rs",
                "old name.rs"
            ]
        );
        assert!(!changes.read_status(b"# branch.oid (initial)\0# branch.ab +0 -3\0"));
        assert_eq!(changes.head, "initial");
    }

    #[test]
    fn patterns_cover_folders_files_and_endings() {
        for (pattern, file, want) in [
            ("src", "src/a.rs", true),
            ("src/", "src/a.rs", true),
            ("src", "src2/a.rs", false),
            ("Cargo.toml", "Cargo.toml", true),
            ("*.rs", "src/deep/a.rs", true),
            ("web/*.ts", "web/src/a.ts", true),
            ("*.rs", "a.rs.txt", false),
        ] {
            assert_eq!(covers(pattern, file.as_ref()), want, "{pattern} {file}");
        }
    }
}
