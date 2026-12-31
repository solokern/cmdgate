//! Commands that would show, copy or upload credentials.
//!
//! It is the other way round from a list of programs that read files: a secret file must not be an
//! argument of anything, except where that is known to be harmless.

#![forbid(unsafe_code)]
#![allow(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "these names are in lower case already"
)]

use super::{Finding, SECRET_READ, SECRET_WRITE, Scene, Settings, Step, operands, protect, quote};
use crate::{
    path::{Paths, Place, glob},
    secret::Secret,
    shell::{Word, literals, options_end},
};
use std::path::Path;

/// They show names and dates, set permissions, load variables or delete, but show no content.
const HARMLESS: [&str; 45] = [
    "",
    ".",
    "[",
    "[[",
    "alias",
    "basename",
    "cd",
    "chflags",
    "chgrp",
    "chmod",
    "chown",
    "cmdgate",
    "direnv",
    "dirname",
    "du",
    "echo",
    "exa",
    "export",
    "eza",
    "fd",
    "find",
    "gfind",
    "ls",
    "mkcert",
    "mkdir",
    "printf",
    "pushd",
    "readlink",
    "realpath",
    "rm",
    "rmdir",
    "shred",
    "source",
    "ssh",
    "ssh-add",
    "ssh-copy-id",
    "ssh-keygen",
    "stat",
    "test",
    "touch",
    "tree",
    "unlink",
    "unset",
    "vercel",
    "wc",
];
/// They print the files in their arguments. None of their one-letter options takes a file that
/// would not be printed.
const PRINTERS: [&str; 34] = [
    "awk", "bat", "batcat", "cat", "cp", "cut", "diff", "egrep", "fgrep", "fold", "gawk", "ggrep",
    "grep", "gsed", "head", "hexdump", "jq", "less", "more", "mv", "nl", "od", "paste", "rev",
    "rg", "sed", "sort", "strings", "tac", "tail", "tr", "xxd", "yq", "zcat",
];
/// Their first argument is a pattern or a program.
const WITH_PATTERN: [&str; 14] = [
    "ack", "ag", "awk", "egrep", "fgrep", "gawk", "ggrep", "grep", "gsed", "jq", "perl", "rg",
    "sed", "yq",
];
/// The value of an option with such a name is used, not shown: `--env-file`, `--cacert`.
const HARMLESS_OPTIONS: [&str; 12] = [
    "env-file",
    "env-path",
    "dotenv",
    "exclude",
    "ignore",
    "cert",
    "key",
    "identity",
    "secret",
    "kubeconfig",
    "message",
    "netrc",
];
const HARMLESS_SHORT: [&str; 7] = ["-e", "-m", "-o", "-out", "-keyout", "--output", "-E"];
const HARMLESS_GIT: [&str; 14] = [
    "check-ignore",
    "checkout",
    "clean",
    "config",
    "fetch",
    "ls-files",
    "mv",
    "push",
    "reset",
    "restore",
    "rm",
    "sparse-checkout",
    "status",
    "update-index",
];
/// Subcommands of `openssl` that show nothing secret about a file.
const HARMLESS_OPENSSL: [&str; 6] = ["x509", "s_client", "verify", "crl", "req", "dhparam"];

/// `None` if the user says that a file only looks like a secret.
fn secret(place: &Place, paths: &Paths, settings: &Settings) -> Option<Secret> {
    let secret = paths.secret(place)?;
    if secret == Secret::File && !settings.not_secret.is_empty() {
        let path = format!("/{}", place.parts.join("/"));
        let is_meant = |own: &String| glob(own, &path) || glob(&format!("*/{own}"), &path);
        if settings.not_secret.iter().any(is_meant) {
            return None;
        }
    }
    Some(secret)
}

/// Checks a file that a tool wants to open.
pub(super) fn check_place(
    file: &str,
    place: &Place,
    is_write: bool,
    paths: &Paths,
    settings: &Settings,
) -> Option<Finding> {
    match secret(place, paths, settings)? {
        Secret::File if is_write => None,
        Secret::Store if is_write => Some(write(file)),
        _ => Some(read(file)),
    }
}

fn read(file: &str) -> Finding {
    Finding::new(&SECRET_READ, format!("{} holds credentials", quote(file)))
}

fn write(file: &str) -> Finding {
    let why = format!("{} is a place for credentials", quote(file));
    Finding::new(&SECRET_WRITE, why)
}

pub(super) fn check(scene: &Scene<'_>, step: Step<'_>) -> Option<Finding> {
    let command = step.command;
    let is_secret = |text: &str| {
        let text = text.strip_prefix("file://").unwrap_or(text);
        secret(&scene.place(step, text), scene.paths, scene.settings)
    };
    if let Some(word) = command.reads().find(|word| is_secret(&word.text).is_some()) {
        return Some(read(&word.text));
    }
    let is_store = |word: &&Word| is_secret(&word.text) == Some(Secret::Store);
    if let Some(word) = protect::written(step).into_iter().find(is_store) {
        return Some(write(&word.text));
    }
    if command.is_wrapper {
        return None;
    }
    if let Some(why) = asks_keychain(step) {
        return Some(Finding::new(&SECRET_READ, why));
    }
    for text in command.code.iter().flat_map(|code| literals(code)) {
        // `t("button.key")` is no file.
        let is_name = text.ends_with(".key") && !text.contains('/');
        if !is_name && text.len() < 512 && is_secret(text).is_some() {
            return Some(read(text));
        }
    }
    let shown = shown(step);
    for word in &shown {
        if let Some(part) = parts(&word.text).find(|part| is_secret(part).is_some()) {
            return Some(read(part));
        }
    }
    shown.iter().find_map(|word| linked(scene, step, word))
}

/// The arguments whose content the program may show or send somewhere.
fn shown(step: Step<'_>) -> Vec<&Word> {
    let args = step.command.args();
    let first = args.first().map_or("", |word| word.text.as_str());
    let is_test = step.program.starts_with('-') || args.last().is_some_and(|w| w.text == "]]");
    if HARMLESS.contains(&step.program) || is_test || only_names(step) {
        return Vec::new();
    }
    let is_harmless = match step.program {
        "git" => {
            let verb = options_end(args, &["-C", "-c", "--git-dir", "--work-tree"], false);
            let rest = args.get(verb..).unwrap_or_default();
            let verb = rest.first().map_or("", |word| word.text.as_str());
            let shows = |word: &Word| matches!(word.text.as_str(), "-p" | "-u" | "--patch");
            HARMLESS_GIT.contains(&verb) || (verb == "log" && !rest.iter().any(shows))
        }
        "openssl" => HARMLESS_OPENSSL.contains(&first),
        _ => false,
    };
    if is_harmless {
        return Vec::new();
    }
    let is_printer = PRINTERS.contains(&step.program);
    let has_pattern = WITH_PATTERN.contains(&step.program) && !args.iter().any(gives_pattern);
    let mut patterns = usize::from(has_pattern);
    let mut skips_next = false;
    let mut shown = Vec::new();
    for word in args {
        let text = word.text.as_str();
        if std::mem::take(&mut skips_next) {
            continue;
        }
        if text.len() > 1 && text.starts_with('-') {
            let (name, value) = text.split_once('=').unwrap_or((text, ""));
            let is_harmless = is_harmless_option(step.program, name);
            if !is_harmless {
                shown.push(word);
            } else if value.is_empty() {
                skips_next = !is_printer || name.starts_with("--");
            }
            continue;
        }
        if patterns > 0 {
            patterns -= 1;
            continue;
        }
        // Text such as a commit message. A real path with spaces is rare, except for `cat`.
        let is_text = text.contains(char::is_whitespace) && !is_printer;
        // `make ENV_FILE=.env` passes a name on. `dd if=.env` and `-F file=@.env` do not.
        let is_setting = step.program != "dd"
            && text.split_once('=').is_some_and(|(name, value)| {
                let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
                name.chars().all(is_name) && !value.starts_with(['@', '<'])
            });
        if !is_text && !is_setting {
            shown.push(word);
        }
    }
    // `cp .env.example .env` writes the secret file, it does not read it.
    let copies = matches!(
        step.program,
        "cp" | "mv" | "ln" | "install" | "scp" | "rsync"
    );
    let has_folder = args
        .iter()
        .any(|w| w.text == "-t" || w.text.starts_with("--target"));
    if copies && !has_folder && shown.len() > 1 {
        shown.pop();
    }
    shown
}

fn gives_pattern(word: &Word) -> bool {
    let text = word.text.as_str();
    matches!(
        text,
        "-e" | "-f" | "--regexp" | "--file" | "--files" | "--expression"
    ) || text.starts_with("--regexp=")
        || text.starts_with("--file=")
}

fn is_harmless_option(program: &str, name: &str) -> bool {
    if matches!(name, "-i" | "-F") {
        return matches!(
            program,
            "scp" | "sftp" | "rsync" | "ansible" | "ansible-playbook" | "mosh"
        );
    }
    if HARMLESS_SHORT.contains(&name) {
        return true;
    }
    let long = name.trim_start_matches('-').to_ascii_lowercase();
    long.len() > 2
        && (long.starts_with("ca") || HARMLESS_OPTIONS.iter().any(|known| long.contains(known)))
        && long != "cat"
}

/// `cut -s -d= -f1 .env` and `grep -q KEY .env` tell which names there are, but no values.
fn only_names(step: Step<'_>) -> bool {
    let args = step.command.args();
    let has = |options: &[&str]| {
        args.iter()
            .any(|word| options.contains(&word.text.as_str()))
    };
    match step.program {
        "cut" => has(&["-s"]) && has(&["-f1", "-f 1"]) && has(&["-d=", "-d ="]),
        "grep" | "egrep" | "fgrep" | "rg" => has(&[
            "-q",
            "-c",
            "-l",
            "--quiet",
            "--count",
            "-qE",
            "-qF",
            "-cE",
            "--files-with-matches",
        ]),
        _ => false,
    }
}

/// The pieces of `user@host:~/.ssh/id_rsa`, `file=@.env` and `HEAD:.env`, and the whole word.
fn parts(text: &str) -> impl Iterator<Item = &str> {
    let is_address = text.contains("://") && !text.starts_with("file://");
    let whole = (!is_address).then_some(text);
    let pieces = if is_address { "" } else { text };
    let pieces = pieces
        .split(['=', '@', ':', ','])
        .filter(move |part| part.len() < text.len());
    whole
        .into_iter()
        .chain(pieces.filter(|part| !part.is_empty()))
}

/// A link with a harmless name in a repository can lead to a secret file.
fn linked(scene: &Scene<'_>, step: Step<'_>, word: &Word) -> Option<Finding> {
    let text = word.text.as_str();
    if text.starts_with('-') || text.len() > 512 || !scene.may_look() {
        return None;
    }
    let path = scene.paths.on_disk(text, step.command.cwd.as_deref())?;
    let real = real_path(&path)?;
    let place = scene.paths.place(&real, None);
    secret(&place, scene.paths, scene.settings)?;
    let why = format!(
        "{} leads to {}, which holds credentials",
        quote(text),
        quote(&real)
    );
    Some(Finding::new(&SECRET_READ, why))
}

/// Where a path leads after all links. `None` if it does not exist or needs no second look.
pub(crate) fn real_path(path: &Path) -> Option<String> {
    let real = path.canonicalize().ok()?;
    (real != *path).then(|| real.to_string_lossy().into_owned())
}

/// Programs that hold the credentials themselves.
fn asks_keychain(step: Step<'_>) -> Option<String> {
    let args = step.command.args();
    let has = |options: &[&str]| {
        args.iter()
            .any(|word| options.contains(&word.text.as_str()))
    };
    let verb = operands(args, &[])
        .next()
        .map_or("", |word| word.text.as_str());
    let shows = match step.program {
        "security" => match verb {
            "dump-keychain" | "export" => true,
            "find-generic-password" | "find-internet-password" => args.iter().any(|word| {
                let text = word.text.as_str();
                text.starts_with('-') && !text.starts_with("--") && text.contains(['w', 'g'])
            }),
            _ => false,
        },
        "secret-tool" => matches!(verb, "lookup" | "search"),
        "gpg" | "gpg2" => has(&["--export-secret-keys", "--export-secret-subkeys"]),
        "pass" => verb == "show",
        _ => false,
    };
    shows.then(|| format!("{} prints credentials", quote(&step.command.text())))
}
