//! Puts all configuration together: built-in rules, the user's file, the repository, flags.
//!
//! Mistakes do not end the work. Everything that can be understood is in force, and the rest is a
//! list of problems, because of which nothing counts as allowed.

#![forbid(unsafe_code)]

use crate::{
    layer::{Entry, Layer},
    place::{Places, is_below, real, show},
    preset::Preset,
    problems::Problems,
};
use cmdgate_core::{Author, Policy, repo, sanitize, verify::Check};
use std::path::{Path, PathBuf};

/// The name of the file in a repository.
pub(crate) const REPOSITORY_FILE: &str = ".cmdgate.toml";

/// What the command line has to say about configuration.
#[derive(Debug, Default)]
pub(crate) struct Flags<'a> {
    pub(crate) rules: Option<&'a Path>,
    pub(crate) preset: Option<Preset>,
    /// Checks come from here and from nowhere else.
    pub(crate) checks: Option<&'a Path>,
    pub(crate) allow_repo_verify: bool,
}

#[derive(Debug)]
pub(crate) struct Config {
    pub(crate) policy: Policy,
    pub(crate) preset: Preset,
    pub(crate) allow: Vec<String>,
    pub(crate) checks: Vec<Check>,
    /// Commands from a repository that nobody has said to trust, safe to show.
    pub(crate) not_trusted: Vec<String>,
    pub(crate) problems: Problems,
    pub(crate) places: Places,
    /// The top folder of the repository.
    pub(crate) root: Option<PathBuf>,
    /// The files that were read.
    pub(crate) files: Vec<PathBuf>,
}

impl Config {
    /// Reads everything that matters for an agent that works in `cwd`.
    pub(crate) fn load(cwd: &Path, flags: &Flags<'_>) -> Self {
        let places = Places::find();
        // Links in this path would hide which repository it is in.
        let cwd = real(
            &cwd.to_str()
                .map_or(cwd.to_owned(), |cwd| places.expand(cwd)),
        );
        let home = places.home.as_deref().and_then(Path::to_str);
        let mut config = Self {
            policy: Policy::new(home),
            preset: Preset::default(),
            allow: Vec::new(),
            checks: Vec::new(),
            not_trusted: Vec::new(),
            problems: Problems::default(),
            root: repo::root(&cwd).map(Path::to_owned),
            files: Vec::new(),
            places,
        };
        let user = config.user_layer();
        let preset = flags.preset.or(user.preset).unwrap_or_default();
        config.preset = preset;
        preset.apply(&mut config.policy, &user.allow);
        config.allow(&user.allow);
        let trusts = |path: &String| {
            let root = config.root.as_deref();
            root.is_some_and(|root| config.places.is_in(root, path))
        };
        let is_trusted = flags.allow_repo_verify || user.trusted_repos.iter().any(trusts);
        let use_repository = user.repo_rules.unwrap_or(true);
        config.add(user, true);
        if let Some(file) = flags.rules {
            let layer = config.read(file, Author::User, true);
            config.add(layer, false);
        }
        if use_repository {
            let folder = config.root.clone().unwrap_or(cwd);
            let layer = config.read(&folder.join(REPOSITORY_FILE), Author::Anybody, false);
            config.add(layer, is_trusted);
        }
        if let Some(file) = flags.checks {
            // The file named on the command line replaces all others.
            config.checks.clear();
            config.not_trusted.clear();
            let layer = config.read(file, Author::User, true);
            config.add(layer, true);
        }
        let folders = [&config.places.config, &config.places.state];
        for folder in folders.into_iter().flatten() {
            for folder in [folder, &real(folder)] {
                if let Some(folder) = folder.to_str() {
                    config.policy.guard(folder);
                }
            }
        }
        config
    }

    fn user_layer(&mut self) -> Layer {
        let Some(file) = self.places.config_file() else {
            return Layer::default();
        };
        let before = real(&file);
        if self.is_foreign(&before) {
            let why = "leads into the repository, so it may not be the user's own. Keep it \
                       somewhere else, and see where XDG_CONFIG_HOME and links point to";
            self.problems.push(&format!("{} {why}", show(&file)));
            return Layer::default();
        }
        let layer = self.read(&file, Author::User, false);
        if real(&file) != before {
            let why = "was replaced while it was read";
            self.problems.push(&format!("{} {why}", show(&file)));
            return Layer::default();
        }
        layer
    }

    /// Whether a file, by its real path, came with the repository that is being worked on.
    /// An environment variable or a link could point there. Only somebody whose home folder is the
    /// repository keeps this file in one.
    fn is_foreign(&self, file: &Path) -> bool {
        let Some(root) = self.root.as_deref().filter(|root| is_below(file, root)) else {
            return false;
        };
        let home = self.places.home.as_deref().map(real);
        let is_root = |home: PathBuf| is_below(&home, root) && is_below(root, &home);
        !home.is_some_and(is_root)
    }

    fn read(&mut self, file: &Path, author: Author, is_required: bool) -> Layer {
        let name = match author {
            Author::User => show(file),
            Author::Anybody => REPOSITORY_FILE.to_owned(),
        };
        let text = match cmdgate_core::read_config(file, author) {
            Ok(Some(text)) => text,
            Ok(None) if is_required => {
                self.problems.push(&format!("{name} does not exist"));
                return Layer::default();
            }
            Ok(None) => return Layer::default(),
            Err(why) => {
                self.problems.push(&format!("{name} {why}"));
                return Layer::default();
            }
        };
        self.files.push(file.to_owned());
        Layer::parse(&text, &name, author, &mut self.problems)
    }

    fn allow(&mut self, ids: &[String]) {
        for id in ids {
            let is_strict = crate::preset::STRICT.iter().any(|extra| extra.id == id);
            if is_strict {
                self.allow.push(id.clone());
                continue;
            }
            match self.policy.allow(id) {
                Ok(()) => self.allow.push(id.clone()),
                Err(why) => self.problems.push(&format!("allow: {why}")),
            }
        }
    }

    /// Everything in a layer only ever adds something. What takes away has been dealt with before.
    fn add(&mut self, layer: Layer, runs_checks: bool) {
        let Layer {
            deny,
            protected_branches,
            not_secret,
            verify,
            ..
        } = layer;
        for rule in deny {
            self.policy.deny(rule);
        }
        for branch in protected_branches {
            self.policy.protect_branch(branch);
        }
        for pattern in &not_secret {
            self.policy.not_secret(pattern);
        }
        for Entry { repo, check } in verify {
            let is_here = repo.is_none_or(|repo| {
                let root = self.root.as_deref();
                root.is_some_and(|root| self.places.is_in(root, &repo))
            });
            if is_here && runs_checks {
                self.checks.push(check);
            } else if is_here {
                self.not_trusted.push(sanitize(check.command.as_str()));
            }
        }
    }
}
