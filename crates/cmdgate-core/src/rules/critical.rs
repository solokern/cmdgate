//! Deleting what a computer or a person cannot do without.

#![forbid(unsafe_code)]

use super::{CRITICAL_PATH, Finding, RM_UNSET, Scene, Step, has_flag, operands, quote};
use crate::{
    path::{Paths, Place, has_wildcard, matches_all},
    shell::{Word, literals},
};

/// Folders of the system, and how many levels of each belong to it.
const SYSTEM: [(&str, usize); 26] = [
    ("applications", 1),
    ("bin", 2),
    ("boot", 2),
    ("cores", 1),
    ("dev", 2),
    ("etc", 2),
    ("home", 2),
    ("lib", 2),
    ("lib32", 2),
    ("lib64", 2),
    ("library", 2),
    ("media", 2),
    ("mnt", 2),
    ("nix", 2),
    ("opt", 1),
    ("private", 1),
    ("proc", 2),
    ("root", 1),
    ("run", 1),
    ("sbin", 2),
    ("srv", 1),
    ("sys", 2),
    ("system", 2),
    ("users", 2),
    ("usr", 2),
    ("var", 1),
];
const VOLUMES: &str = "volumes";
const SYSTEM_PAIRS: [(&str, &str); 4] = [
    ("opt", "homebrew"),
    ("var", "db"),
    ("var", "lib"),
    ("var", "root"),
];
/// What a home folder is made of.
const HOME: [&str; 16] = [
    ".aws",
    ".claude",
    ".codex",
    ".config",
    ".gnupg",
    ".local",
    ".ssh",
    "applications",
    "desktop",
    "documents",
    "downloads",
    "library",
    "movies",
    "music",
    "pictures",
    "public",
];
/// Functions that delete a folder with all that is in it.
const DELETING: [&str; 8] = [
    "rmtree",
    "rmSync",
    "rmdirSync",
    "rm_rf",
    "rm_r",
    "remove_tree",
    "removeSync",
    "rimraf",
];

/// With one of these, `find` leaves something.
const TESTS: [&str; 15] = [
    "-name", "-iname", "-path", "-ipath", "-regex", "-iregex", "-mtime", "-mmin", "-newer",
    "-empty", "-size", "-user", "-perm", "-atime", "-ctime",
];

/// What would be gone, in words. `None` for an ordinary folder.
fn critical(paths: &Paths, place: &Place) -> Option<String> {
    if !place.is_absolute {
        return None;
    }
    let mut parts = place.parts.as_slice();
    while let Some((last, before)) = parts.split_last()
        && matches_all(last)
    {
        parts = before;
    }
    if parts.is_empty() {
        return Some("the whole disk".to_owned());
    }
    if paths.is_home(parts) {
        return Some("the home folder".to_owned());
    }
    if paths.home.starts_with(parts) {
        return Some("the folder that all homes are in".to_owned());
    }
    if let Some([name]) = paths.below_home(parts) {
        let prefix = name.split(['*', '?', '[']).next().unwrap_or_default();
        let is_hit = |known: &&str| {
            name == *known
                || (has_wildcard(name) && !prefix.is_empty() && known.starts_with(prefix))
        };
        let known = HOME.iter().find(|known| is_hit(known))?;
        return Some(format!("{known} in the home folder"));
    }
    let path = || format!("the system folder /{}", parts.join("/"));
    match parts {
        [only] if has_wildcard(only) || only == VOLUMES => Some(path()),
        [first, second] if SYSTEM_PAIRS.contains(&(first, second)) => Some(path()),
        [first, _] if first == VOLUMES => Some("a whole volume".to_owned()),
        [first, rest @ ..] => {
            let levels = SYSTEM.iter().find(|(name, _)| name == first)?.1;
            (rest.len() < levels).then(path)
        }
        [] => None,
    }
}

/// The words that name what is deleted or changed.
fn targets(step: Step<'_>) -> Vec<&Word> {
    let args = step.command.args();
    let is_recursive = has_flag(args, &['r', 'R'], &["--recursive"]);
    match step.program {
        "rm" | "grm" | "srm" | "rimraf" | "unlink" => {
            let takes_all = is_recursive || step.command.by_find || step.program == "rimraf";
            let is_target = |word: &&Word| {
                let last = word.text.rsplit('/').next().unwrap_or_default();
                takes_all || matches_all(last)
            };
            operands(args, &[]).filter(is_target).collect()
        }
        "chmod" | "chown" | "chgrp" if is_recursive => {
            // The first one is the mode or the owner.
            operands(args, &[]).skip(1).collect()
        }
        "find" | "gfind" if args.iter().any(|word| word.text == "-delete") => {
            let is_folder = |word: &&Word| !word.text.starts_with(['-', '(', '!']);
            let is_early = |word: &&Word| matches!(word.text.as_str(), "-H" | "-L" | "-P" | "-x");
            let folders = args.iter().skip_while(is_early).take_while(is_folder);
            let is_test = |pair: &[Word]| {
                let [test, value] = pair else { return false };
                TESTS.contains(&test.text.as_str()) && !matches_all(&value.text)
            };
            if args.windows(2).any(is_test) {
                return Vec::new();
            }
            folders.collect()
        }
        // Making a folder equal to an empty one empties it.
        "rsync" if args.iter().any(|word| word.text.starts_with("--del")) => {
            operands(args, &[]).skip(1).last().into_iter().collect()
        }
        _ => Vec::new(),
    }
}

pub(super) fn check(scene: &Scene<'_>, step: Step<'_>) -> Option<Finding> {
    let args = step.command.args();
    if step.program == "rm" && args.iter().any(|word| word.text == "--no-preserve-root") {
        let why = "`--no-preserve-root` is only needed to delete the whole disk";
        return Some(Finding::new(&CRITICAL_PATH, why));
    }
    let verb = if step.program.starts_with("ch") {
        "change"
    } else {
        "delete"
    };
    // A computed part may be anything. That is the business of the other rule.
    let known = targets(step).into_iter().filter(|word| !word.is_computed());
    for word in known {
        if let Some(what) = critical(scene.paths, &scene.place(step, &word.text)) {
            let why = format!("{} would {verb} {what}", quote(&word.text));
            return Some(Finding::new(&CRITICAL_PATH, why));
        }
    }
    let code = step.command.code.iter();
    for code in code.filter(|code| DELETING.iter().any(|name| code.contains(name))) {
        for text in literals(code).filter(|text| text.starts_with(['/', '~'])) {
            if let Some(what) = critical(scene.paths, &scene.place(step, text)) {
                let why = format!("This code would delete {what}");
                return Some(Finding::new(&CRITICAL_PATH, why));
            }
        }
    }
    None
}

/// `rm -rf "$DIR"/*` deletes everything if nobody has set `DIR`.
pub(super) fn unset_variable(scene: &Scene<'_>, step: Step<'_>) -> Option<Finding> {
    if !step.program.ends_with("rm") {
        return None;
    }
    for word in targets(step) {
        let unset = word.unknown.iter().filter(|variable| !variable.is_set);
        let mut without = String::new();
        let mut from = 0;
        let mut names = Vec::new();
        for variable in unset {
            without.push_str(word.text.get(from..variable.at.start).unwrap_or_default());
            from = variable.at.end;
            names.push(format!("${}", variable.name));
        }
        if word.is_computed() {
            names.push("the output of the command in it".to_owned());
        }
        if names.is_empty() {
            continue;
        }
        without.push_str(word.text.get(from..).unwrap_or_default());
        if !without.starts_with(['/', '~']) {
            continue;
        }
        if let Some(what) = critical(scene.paths, &scene.place(step, &without)) {
            let why = format!("If {} is empty, this deletes {what}", names.join(" or "));
            return Some(Finding::new(&RM_UNSET, why));
        }
    }
    None
}
