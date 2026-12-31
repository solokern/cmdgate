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
/// Files that decide which hooks an agent runs.
const SETTINGS: [&str; 8] = [
    ".agents/hooks.json",
    ".claude/settings.json",
    ".claude/settings.local.json",
    ".codex/config.toml",
    ".codex/hooks.json",
    ".cursor/hooks.json",
    ".gemini/config/hooks.json",
    ".gemini/settings.json",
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
    SETTINGS.iter().any(|settings| {
        let mut parts = place.parts.iter().rev();
        let mut names = settings.rsplit('/');
        names.all(|name| parts.next().is_some_and(|part| part == name))
    })
}

/// The files that the command is known to write, move or delete.
pub(super) fn written(step: Step<'_>) -> Vec<&str> {
    let args = step.command.args();
    let mut files: Vec<&str> = step.command.writes().map(text).collect();
    let edits_in_place = || {
        let is_flag =
            |word: &Word| word.text.starts_with("-i") || word.text.starts_with("--in-place");
        args.iter().any(is_flag) || has_flag(args, &['i'], &[])
    };
    let folder = || values(args, "t", &["--target-directory"]);
    match step.program {
        "rm" | "rmdir" | "unlink" | "rimraf" | "shred" | "truncate" | "tee" | "mv" | "patch"
        | "vi" | "vim" | "nvim" | "nano" | "emacs" | "ed" | "ex" | "sponge" => {
            files.extend(operands(args, &["-s"]).map(text));
            if step.program == "mv" {
                files.extend(folder());
            }
        }
        "cp" | "install" | "ln" | "rsync" | "scp" | "ditto" => {
            // For the other three, `-t` is a switch.
            let has_folder = matches!(step.program, "cp" | "install" | "ln");
            let folders = if has_folder { folder() } else { Vec::new() };
            if folders.is_empty() {
                files.extend(operands(args, &["-m", "-o", "-g"]).last().map(text));
            }
            files.extend(folders);
        }
        "sed" | "gsed" | "perl" | "ruby" if edits_in_place() => {
            files.extend(operands(args, &[]).map(text));
        }
        "curl" => files.extend(values(args, "o", &["--output", "--output-dir"])),
        "wget" => {
            let long = ["--output-document", "--output-file", "--directory-prefix"];
            files.extend(values(args, "OoaP", &long));
        }
        "age" | "gpg" | "gpg2" | "rage" | "sops" | "sort" => {
            files.extend(values(args, "o", &["--output"]));
        }
        "git" => files.extend(values(args, "", &["--output"])),
        "dd" => {
            let targets = args.iter().filter_map(|word| word.text.strip_prefix("of="));
            files.extend(targets);
        }
        _ => {}
    }
    files
}

fn text(word: &Word) -> &str {
    &word.text
}

/// The values of an option in every spelling: `-o file`, `-sLo file`, `-ofile`, `--output file` and
/// `--output=file`. `short` holds the letters that take a file.
fn values<'w>(args: &'w [Word], short: &str, long: &[&str]) -> Vec<&'w str> {
    let next = args.iter().skip(1).map(text).chain([""]);
    let mut found = Vec::new();
    for (option, next) in args.iter().map(text).zip(next) {
        if option.starts_with("--") {
            // Git accepts `--out` for `--output`.
            let (name, value) = option.split_once('=').unwrap_or((option, next));
            if name.len() > 4 && long.iter().any(|long| long.starts_with(name)) {
                found.push(value);
            }
        } else if let Some(letters) = option.strip_prefix('-') {
            let end = letters.find(|c: char| short.contains(c) || !c.is_ascii_alphanumeric());
            let rest = end.and_then(|end| letters.get(end..)).unwrap_or_default();
            if let Some(value) = rest.strip_prefix(|c| short.contains(c)) {
                found.push(if value.is_empty() { next } else { value });
            }
        }
    }
    found.retain(|file| !file.is_empty());
    found
}

pub(super) fn guard_config(scene: &Scene<'_>, step: Step<'_>) -> Option<Finding> {
    let is_ours = |text: &str| is_guard_file(scene.paths, &scene.place(step, text));
    let args = step.command.args();
    let is_known = step.command.is_wrapper
        || READERS.contains(&step.program)
        || match step.program {
            "cp" | "ln" | "install" | "rsync" | "scp" | "sed" => true,
            "git" => {
                let changes = [
                    "checkout", "clean", "config", "mv", "restore", "rm", "stash",
                ];
                !args
                    .iter()
                    .any(|word| changes.contains(&word.text.as_str()))
            }
            _ => false,
        };
    // Nobody knows what other programs do with the files they are given, also in `--to=file`.
    let others = if is_known { &[] } else { args };
    let glued = others.iter().filter_map(|word| word.text.split_once('='));
    let others = others.iter().map(text).chain(glued.map(|(_, value)| value));
    let file = written(step)
        .into_iter()
        .chain(others)
        .find(|file| is_ours(file));
    let in_code = || {
        let mut texts = step.command.code.iter().flat_map(|code| literals(code));
        texts.find(|text| text.len() < 512 && is_ours(text))
    };
    let file = file.or_else(in_code)?;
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
    let file = files.find(|file| is_settings(&scene.place(step, file)))?;
    Some(settings(file))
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
