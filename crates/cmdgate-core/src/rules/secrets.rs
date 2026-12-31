//! Commands that would show, copy or upload credentials.
//!
//! It is the other way round from a list of programs that read files: a secret file must not be an
//! argument of anything, except where that is known to be harmless.

#![forbid(unsafe_code)]
#![allow(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "these names are in lower case already"
)]

use super::{
    Finding, SECRET_READ, SECRET_WRITE, Scene, Settings, Step, operands,
    options::{self, Value},
    protect, quote,
};
use crate::{
    path::{Paths, Place, file_address, glob, local_paths},
    secret::Secret,
    shell::{Command, Word, literals, options_end},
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
/// They print the files in their arguments.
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
        let own = |text: &str| secret(&scene.place(step, text), scene.paths, scene.settings);
        let Some(address) = file_address(text) else {
            return own(text);
        };
        let paths = local_paths(address);
        // To the AWS CLI, `file://a/b` is the path `a/b`, and `a` is no host.
        let after_scheme = address.split_once("//").map(|(_, path)| path);
        let whole = (address.len() < text.len()).then_some(text);
        let mut readings = paths.iter().map(String::as_str).chain(after_scheme);
        readings.find_map(own).or_else(|| own(whole?))
    };
    if let Some(word) = command.reads().find(|word| is_secret(&word.text).is_some()) {
        return Some(read(&word.text));
    }
    let is_store = |file: &&str| is_secret(file) == Some(Secret::Store);
    if let Some(file) = protect::written(step).into_iter().find(is_store) {
        return Some(write(file));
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
    let shown = shown(scene, step);
    // `cat` opens nothing on the web, but a folder can have the name `https:`.
    let has_addresses = !PRINTERS.contains(&step.program) || WITH_PATTERN.contains(&step.program);
    for word in &shown {
        if let Some(part) = parts(&word.text, has_addresses).find(|part| is_secret(part).is_some())
        {
            return Some(read(part));
        }
    }
    shown.iter().find_map(|word| linked(scene, step, word))
}

/// The arguments whose content the program may show or send somewhere.
fn shown<'w>(scene: &Scene<'_>, step: Step<'w>) -> Vec<&'w Word> {
    let args = step.command.args();
    let first = args.first().map_or("", |word| word.text.as_str());
    if HARMLESS.contains(&step.program) || is_test(scene, step) || only_names(step) {
        return Vec::new();
    }
    let mut verb = "";
    let is_harmless = match step.program {
        "git" => {
            let start = options_end(args, &["-C", "-c", "--git-dir", "--work-tree"], false);
            let rest = args.get(start..).unwrap_or_default();
            verb = rest.first().map_or("", |word| word.text.as_str());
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
    let mut only_operands = false;
    let mut shown = Vec::new();
    for word in args {
        let text = word.text.as_str();
        if std::mem::take(&mut skips_next) {
            continue;
        }
        if text == "--" && !only_operands {
            // `npm start -- --env-file .env` hands the rest to a script, options included.
            only_operands = !matches!(step.program, "bun" | "npm" | "pnpm" | "yarn");
            continue;
        }
        if text.len() > 1 && text.starts_with('-') && !only_operands {
            match options::value(step, verb, text) {
                Value::None => shown.push(word),
                Value::Inside => {}
                Value::Next => skips_next = true,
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

/// `[[ -e a && -r .env ]]` and `[[ $x || $y == .env ]]` arrive as two commands each. The second one
/// looks as if `-r` or the value of `$y` were a program.
fn is_test(scene: &Scene<'_>, step: Step<'_>) -> bool {
    if step.program.starts_with('-') {
        return true;
    }
    let compares = match step.command.args() {
        [sign, _, end] if end.text == "]]" => {
            let sign = sign.text.as_str();
            matches!(sign, "=" | "==" | "!=" | "=~" | "-ef" | "-nt" | "-ot")
        }
        _ => false,
    };
    let before = scene.script.commands.get(..step.index).unwrap_or_default();
    compares
        && !PRINTERS.contains(&step.program)
        && before.iter().rev().take(16).any(Command::opens_test)
}

fn gives_pattern(word: &Word) -> bool {
    let text = word.text.as_str();
    matches!(
        text,
        "-e" | "-f" | "--regexp" | "--file" | "--files" | "--expression"
    ) || text.starts_with("--regexp=")
        || text.starts_with("--file=")
}

/// `cut -s -d= -f1 .env` and `grep -q KEY .env` tell which names there are, but no values.
fn only_names(step: Step<'_>) -> bool {
    // After `--`, they would be files.
    let options = || {
        let words = step.command.args().iter();
        words
            .map(|word| word.text.as_str())
            .take_while(|text| *text != "--")
    };
    let has = |known: &[&str]| options().any(|text| known.contains(&text));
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
fn parts(text: &str, has_addresses: bool) -> impl Iterator<Item = &str> {
    let is_address = has_addresses && text.contains("://") && file_address(text).is_none();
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
    // Of two paths, the last one is what most programs open.
    let path = file_address(&word.text).and_then(|address| local_paths(address).pop());
    let text = path.as_deref().unwrap_or(&word.text);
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
