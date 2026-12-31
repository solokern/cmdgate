//! Files that decide what an agent may do. If it could change them, no rule would mean anything.

#![forbid(unsafe_code)]

use super::{AGENT_SETTINGS, Finding, GUARD_CONFIG, Scene, Step, has_flag, operands, quote};
use crate::{
    path::{Paths, Place, glob, has_wildcard, matches_all},
    shell::{Word, literals},
};

/// The configuration in a repository.
const REPOSITORY_FILE: &str = ".cmdgate.toml";
/// These only look at the files in their arguments.
const READERS: [&str; 26] = [
    "[", "[[", "basename", "bat", "cat", "cd", "cksum", "cmdgate", "cmp", "cut", "diff", "dirname",
    "echo", "file", "grep", "head", "jq", "less", "ls", "printf", "rg", "shasum", "stat", "tail",
    "test", "wc",
];
const SETTINGS: [(&str, &str); 6] = [
    (".claude", "settings.json"),
    (".claude", "settings.local.json"),
    (".codex", "hooks.json"),
    (".codex", "config.toml"),
    (".cursor", "hooks.json"),
    (".gemini", "settings.json"),
];

/// The files of cmdgate itself: what it is told, and what it remembers.
pub(super) fn is_guard_file(paths: &Paths, place: &Place) -> bool {
    let name = place.name();
    let is_pattern = has_wildcard(name) && !matches_all(name) && name.starts_with('.');
    if name == REPOSITORY_FILE || (is_pattern && glob(name, REPOSITORY_FILE)) {
        return true;
    }
    let is_ours = |folder: &Vec<String>| place.parts.starts_with(folder);
    if paths.guarded.iter().any(is_ours) {
        return true;
    }
    let below = paths.below_home(&place.parts).unwrap_or_default();
    let below: Vec<&str> = below.iter().map(String::as_str).collect();
    matches!(
        below.as_slice(),
        [".config" | ".cache", "cmdgate", ..]
            | [".local", "state" | "share", "cmdgate", ..]
            | ["library", "application support" | "caches", "cmdgate", ..]
    )
}

fn is_settings(place: &Place) -> bool {
    let mut parts = place.parts.iter().rev();
    let (Some(name), Some(folder)) = (parts.next(), parts.next()) else {
        return false;
    };
    SETTINGS.iter().any(|(f, n)| f == folder && n == name)
}

/// The files that the command is known to write, move or delete.
pub(super) fn written(step: Step<'_>) -> Vec<&Word> {
    let args = step.command.args();
    let mut files: Vec<&Word> = step.command.writes().collect();
    let edits_in_place = || {
        let is_flag =
            |word: &Word| word.text.starts_with("-i") || word.text.starts_with("--in-place");
        args.iter().any(is_flag) || has_flag(args, &['i'], &[])
    };
    match step.program {
        "rm" | "rmdir" | "unlink" | "rimraf" | "shred" | "truncate" | "tee" | "mv" | "patch"
        | "vi" | "vim" | "nvim" | "nano" | "emacs" | "ed" | "ex" | "sponge" => {
            files.extend(operands(args, &["-s"]));
        }
        "cp" | "install" | "ln" | "rsync" | "scp" | "ditto" => {
            files.extend(operands(args, &["-m", "-o", "-g"]).last());
            let after = args.iter().skip(1);
            let folders = args
                .iter()
                .zip(after)
                .filter(|(option, _)| option.text == "-t");
            files.extend(folders.map(|(_, folder)| folder));
        }
        "sed" | "gsed" | "perl" | "ruby" if edits_in_place() => files.extend(operands(args, &[])),
        "curl" | "wget" => {
            let after = args.iter().skip(1);
            let is_output = |word: &Word| matches!(word.text.as_str(), "-o" | "-O" | "--output");
            let outputs = args
                .iter()
                .zip(after)
                .filter(|(option, _)| is_output(option));
            files.extend(outputs.map(|(_, file)| file));
        }
        _ => {}
    }
    files
}

pub(super) fn guard_config(scene: &Scene<'_>, step: Step<'_>) -> Option<Finding> {
    let is_ours = |text: &str| is_guard_file(scene.paths, &scene.place(step, text));
    let args = step.command.args();
    let is_known = step.command.is_wrapper
        || READERS.contains(&step.program)
        || match step.program {
            "cp" | "ln" | "install" | "rsync" | "scp" | "sed" => true,
            "git" => {
                let changes = ["checkout", "clean", "mv", "restore", "rm", "stash"];
                !args
                    .iter()
                    .any(|word| changes.contains(&word.text.as_str()))
            }
            _ => false,
        };
    // Nobody knows what other programs do with the files they are given.
    let others = if is_known { &[] } else { args };
    let mut files = written(step).into_iter().chain(others);
    let file = files.find(|word| is_ours(&word.text));
    let in_code = || {
        let mut texts = step.command.code.iter().flat_map(|code| literals(code));
        texts.find(|text| text.len() < 512 && is_ours(text))
    };
    let file = file.map(|word| word.text.as_str()).or_else(in_code)?;
    Some(guard(file))
}

fn guard(file: &str) -> Finding {
    Finding::new(
        &GUARD_CONFIG,
        format!("{} tells cmdgate what to do", quote(file)),
    )
}

pub(super) fn agent_settings(scene: &Scene<'_>, step: Step<'_>) -> Option<Finding> {
    let mut files = written(step).into_iter();
    let file = files.find(|word| is_settings(&scene.place(step, &word.text)))?;
    Some(settings(&file.text))
}

fn settings(file: &str) -> Finding {
    let why = format!("{} decides which hooks run, this one included", quote(file));
    Finding::new(&AGENT_SETTINGS, why)
}

/// The same for a tool that writes a file.
pub(super) fn check_place(file: &str, place: &Place, paths: &Paths) -> Option<Finding> {
    if is_guard_file(paths, place) {
        return Some(guard(file));
    }
    is_settings(place).then(|| settings(file))
}
