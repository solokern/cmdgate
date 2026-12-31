//! Remembers what has been checked, one small file for each repository.

#![forbid(unsafe_code)]

use crate::{sha256::Sha256, sys};
use std::{
    fs::{self, DirBuilder, OpenOptions, Permissions},
    hash::{BuildHasher, RandomState},
    io::{self, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

/// The first line of each file. A new version of the format gets a new number.
const HEADER: &str = "cmdgate-state 1";
/// Three lines with a digest each are far below.
const MAX_SIZE: u64 = 4096;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct State {
    /// Everything up to this commit has passed.
    pub(super) base: Option<String>,
    /// The digest of the changes since then that have passed.
    pub(super) passed: Option<String>,
    /// The digest of the changes that have failed, and that the agent knows about.
    pub(super) failed: Option<String>,
}

pub(super) struct Store {
    file: PathBuf,
}

impl Store {
    pub(super) fn new(folder: &Path, root: &Path) -> Self {
        let mut digest = Sha256::new();
        digest.update(root.as_os_str().as_bytes());
        let name = digest.finish();
        let file = folder.join(name.get(..32).unwrap_or(&name));
        Self { file }
    }

    /// What is damaged or written by another user counts as nothing, so the checks run again.
    pub(super) fn load(&self) -> State {
        let mut state = State::default();
        let text = self.read().unwrap_or_default();
        let mut lines = text.lines();
        if lines.next() != Some(HEADER) {
            return state;
        }
        for (name, value) in lines.filter_map(|line| line.split_once(' ')) {
            let value = Some(value.to_owned());
            match name {
                "base" => state.base = value,
                "passed" => state.passed = value,
                "failed" => state.failed = value,
                _ => {}
            }
        }
        state
    }

    /// Looks at the open file and not at the path, which could lead to another file by now.
    fn read(&self) -> Option<String> {
        let mut options = OpenOptions::new();
        options
            .read(true)
            .custom_flags(sys::O_NOFOLLOW | sys::O_NONBLOCK);
        let file = options.open(&self.file).ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.uid() != crate::user_id() || meta.len() >= MAX_SIZE {
            return None;
        }
        let mut text = String::new();
        file.take(MAX_SIZE).read_to_string(&mut text).ok()?;
        Some(text)
    }

    /// Whoever reads at the same time sees the old state or the new one, never a part of it.
    pub(super) fn save(&self, state: &State) -> io::Result<()> {
        let folder = self.file.parent().unwrap_or(Path::new("."));
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
        if fs::metadata(folder)?.mode() & 0o777 != 0o700 {
            fs::set_permissions(folder, Permissions::from_mode(0o700))?;
        }
        let mut text = format!("{HEADER}\n");
        for (name, value) in [
            ("base", &state.base),
            ("passed", &state.passed),
            ("failed", &state.failed),
        ] {
            if let Some(value) = value {
                text.extend([name, " ", value, "\n"]);
            }
        }
        let unique = RandomState::new().hash_one(std::process::id());
        let draft = folder.join(format!(".draft-{unique:016x}"));
        let mut options = OpenOptions::new();
        let opened = options
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&draft);
        let written = opened
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .and_then(|()| fs::rename(&draft, &self.file));
        if written.is_err() {
            let _ = fs::remove_file(&draft);
        }
        written
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_a_private_file_and_ignores_a_damaged_one() {
        let folder = std::env::temp_dir().join(format!("cmdgate-state-{}", std::process::id()));
        let store = Store::new(&folder.join("a/b"), Path::new("/work"));
        assert_eq!(store.load(), State::default());
        let state = State {
            base: Some("abc".into()),
            passed: None,
            failed: Some("def".into()),
        };
        store.save(&state).unwrap();
        store.save(&state).unwrap();
        assert_eq!(store.load(), state);
        let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o777;
        assert_eq!(
            (mode(&store.file), mode(&folder.join("a/b"))),
            (0o600, 0o700)
        );
        assert_eq!(fs::read_dir(folder.join("a/b")).unwrap().count(), 1);
        for text in ["", "something else\nbase x\n", "cmdgate-state 2\nbase x\n"] {
            fs::write(&store.file, text).unwrap();
            assert_eq!(store.load(), State::default(), "{text}");
        }
        fs::remove_file(&store.file).unwrap();
        // A link does not count, even if it leads to a good file, and nobody waits for a pipe.
        store.save(&state).unwrap();
        fs::rename(&store.file, folder.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(folder.join("elsewhere"), &store.file).unwrap();
        assert_eq!(store.load(), State::default());
        fs::remove_file(&store.file).unwrap();
        let mut mkfifo = std::process::Command::new("mkfifo");
        assert!(mkfifo.arg(&store.file).status().unwrap().success());
        assert_eq!(store.load(), State::default());
        fs::remove_file(&store.file).unwrap();
        let big = format!("{HEADER}\nbase abc\n{}", "#".repeat(5000));
        fs::write(&store.file, big).unwrap();
        assert_eq!(store.load(), State::default());
        fs::remove_dir_all(folder).unwrap();
    }
}
