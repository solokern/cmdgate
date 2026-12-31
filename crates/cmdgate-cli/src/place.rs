//! Where the user's files are.

#![forbid(unsafe_code)]

use std::{
    env,
    path::{Path, PathBuf},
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
        let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
        meant.is_absolute() && real(folder).starts_with(real(&meant))
    }
}

/// How messages show a path.
pub(crate) fn show(path: &Path) -> String {
    path.display().to_string()
}
