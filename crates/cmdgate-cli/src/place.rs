//! Where the user's files are.

#![forbid(unsafe_code)]

use cmdgate_core::sanitize;
use std::{
    env,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

/// Folders of the user, taken from the environment.
#[derive(Debug, Default)]
pub(crate) struct Places {
    pub(crate) home: Option<PathBuf>,
    /// `config.toml` is in here.
    pub(crate) config: Option<PathBuf>,
    /// What `verify` remembers.
    pub(crate) state: Option<PathBuf>,
}

impl Places {
    pub(crate) fn find() -> Self {
        // A relative path would depend on the folder that the agent happens to be in.
        let folder = |name| {
            let folder = env::var_os(name).map(PathBuf::from);
            folder.filter(|folder| folder.is_absolute())
        };
        let home = folder("HOME");
        let below = |path: &str| home.as_ref().map(|home| home.join(path));
        let (config, state) = if cfg!(target_os = "macos") {
            let support = "Library/Application Support";
            (below(support), below(support))
        } else {
            (below(".config"), below(".local/state"))
        };
        let config = folder("XDG_CONFIG_HOME").or(config);
        let state = folder("XDG_STATE_HOME").or(state);
        Self {
            config: config.map(|folder| folder.join("cmdgate")),
            state: state.map(|folder| folder.join("cmdgate/state")),
            home,
        }
    }

    pub(crate) fn config_file(&self) -> Option<PathBuf> {
        self.config
            .as_ref()
            .map(|folder| folder.join("config.toml"))
    }

    /// Fills in `~`.
    pub(crate) fn expand(&self, path: &str) -> PathBuf {
        match (path.strip_prefix('~'), &self.home) {
            (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
                home.join(rest.trim_start_matches('/'))
            }
            _ => PathBuf::from(path),
        }
    }

    /// Whether `folder` is what the user means by `path`, or below it.
    pub(crate) fn is_in(&self, folder: &Path, path: &str) -> bool {
        let meant = self.expand(path);
        meant.is_absolute() && is_below(&real(folder), &real(&meant))
    }
}

/// Where a path leads, without links and `..`, so that two of them can be compared. What does not
/// exist yet is counted from the nearest folder that does.
pub(crate) fn real(path: &Path) -> PathBuf {
    let existing = path.ancestors().find_map(|above| {
        let real = above.canonicalize().ok()?;
        Some((real, path.strip_prefix(above).ok()?))
    });
    let (mut real, rest) = existing.unwrap_or((PathBuf::new(), path));
    for part in rest.components() {
        match part {
            Component::ParentDir => {
                real.pop();
            }
            Component::CurDir => {}
            part => real.push(part),
        }
    }
    real
}

/// Whether a path is this folder or something in it. Both have to be [`real`]. A folder can still
/// have a second name, such as `/System/Volumes/Data/Users` on a Mac, but only one number.
pub(crate) fn is_below(path: &Path, folder: &Path) -> bool {
    let number = |path: &Path| {
        let meta = path.metadata().ok()?;
        Some((meta.dev(), meta.ino()))
    };
    path.starts_with(folder)
        || number(folder).is_some_and(|folder| {
            let mut above = path.ancestors();
            above.any(|above| number(above) == Some(folder))
        })
}

/// How messages show a path.
pub(crate) fn show(path: &Path) -> String {
    sanitize(&path.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_has_one_real_form() {
        let root = env::temp_dir().canonicalize().unwrap();
        let folder = root.join(format!("cmdgate-place-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("a/b")).unwrap();
        std::os::unix::fs::symlink("a/b", folder.join("link")).unwrap();
        std::os::unix::fs::symlink("nowhere", folder.join("dangling")).unwrap();
        let cases = [
            ("a/b", "a/b"),
            ("a/../a/./b/", "a/b"),
            ("link", "a/b"),
            // The kernel goes up from where the link leads.
            ("link/../x", "a/x"),
            ("a/new/../../y/z", "y/z"),
            ("link/new/file", "a/b/new/file"),
            ("dangling/x", "dangling/x"),
        ];
        let found = cases.map(|(path, _)| real(&folder.join(path)));
        std::fs::remove_dir_all(&folder).unwrap();
        for ((path, want), found) in cases.iter().zip(found) {
            assert_eq!(found, folder.join(want), "{path}");
        }
        assert_eq!(real(Path::new("/../no/../such")), Path::new("/such"));
    }
}
