//! Code that nobody could read before it runs.

#![forbid(unsafe_code)]

use super::{Finding, PIPE_TO_SHELL, Scene, Step, operands, quote};
use crate::shell::{Command, SHELLS, Word, is_interpreter, options_end, runs_stdin};

const DOWNLOADERS: [&str; 8] = [
    "curl", "wget", "http", "https", "xh", "aria2c", "lynx", "fetch",
];
/// More files than this on one line are not followed.
const MAX_FILES: usize = 32;

/// It prints text that is not in the command line: downloaded, or encoded so that nobody can tell.
pub(super) fn is_source(command: &Command, program: &str) -> bool {
    let has = |options: &[&str]| {
        let mut args = command.args().iter();
        args.any(|word| options.contains(&word.text.as_str()))
    };
    match program {
        "base64" | "gbase64" | "base32" => has(&["-d", "-D", "--decode", "-di"]),
        "xxd" => has(&["-r", "-rp", "-pr"]),
        "openssl" => has(&["-d"]),
        "uudecode" => true,
        _ => DOWNLOADERS.contains(&program),
    }
}

pub(super) fn pipe_to_shell(scene: &Scene<'_>, step: Step<'_>) -> Option<Finding> {
    let Step {
        command,
        program,
        index,
    } = step;
    let found = |why: &str| Some(Finding::new(&PIPE_TO_SHELL, why));
    let is_download = |text: &str| scene.downloads.borrow().contains(&scene.place(step, text));
    if runs_stdin(command) {
        let mut files = command.reads();
        if scene.has_source(&command.input)
            || files.any(|word| scene.has_source(&word.runs) || is_download(&word.text))
        {
            return found("It runs downloaded or decoded text that nobody has read");
        }
    }
    let brings = |word: &Word| {
        // `x=$(curl ...); eval "$x"`
        let is_set = word.unknown.iter().any(|variable| variable.is_set);
        scene.has_source(&word.runs) || (is_set && scene.has_source(&(0..index)))
    };
    if command
        .words
        .first()
        .is_some_and(|word| scene.has_source(&word.runs))
    {
        return found("It runs whatever the download says");
    }
    let args = command.args();
    let is_eval = program == "eval";
    let is_runner = is_eval
        || matches!(program, "source" | ".")
        || SHELLS.contains(&program)
        || is_interpreter(program);
    let mut own = None;
    if is_runner {
        // Up to the script. What follows are its arguments, and those may come from anywhere.
        let script = options_end(args, &["-o", "-O", "--rcfile", "--init-file", "-W"], false);
        let code = if is_eval {
            args
        } else {
            args.get(..=script).unwrap_or(args)
        };
        if code.iter().any(brings) {
            return found("It runs downloaded or decoded text that nobody has read");
        }
        own = args.get(script);
    } else if program.is_empty() || command.is_wrapper {
        return None;
    } else if command
        .words
        .first()
        .is_some_and(|word| word.text.contains('/'))
    {
        own = command.words.first();
    }
    if let Some(script) = own.filter(|script| is_download(&script.text)) {
        let why = format!("It runs {} right after downloading it", quote(&script.text));
        return found(&why);
    }
    remember_files(scene, step);
    None
}

/// Notes which files a download goes to, for the commands after it.
fn remember_files(scene: &Scene<'_>, step: Step<'_>) {
    let Step {
        command, program, ..
    } = step;
    let is_source = is_source(command, program);
    let keeps_download = program == "tee" && scene.has_source(&command.input);
    if !is_source && !keeps_download {
        return;
    }
    let args = command.args();
    let mut names: Vec<&str> = command.writes().map(|word| word.text.as_str()).collect();
    let file_option = if program == "wget" { "-O" } else { "-o" };
    let glued = args.iter().filter_map(|word| word.text.split_once('='));
    let is_output = |option: &str| matches!(option, "--output" | "--output-document" | "--out");
    names.extend(glued.filter(|(o, _)| is_output(o)).map(|(_, file)| file));
    for pair in args.windows(2) {
        if let [option, file] = pair {
            let option = option.text.as_str();
            let is_short = !option.starts_with("--") && option.starts_with('-');
            let glued = is_short && option.ends_with(file_option.trim_start_matches('-'));
            if glued || is_output(option) {
                names.push(&file.text);
            }
        }
    }
    if program == "tee" {
        names.extend(operands(args, &[]).map(|word| word.text.as_str()));
    }
    // `wget URL` and `curl -O URL` take the name from the address, which may lack `https://`.
    let is_address = |word: &&Word| {
        word.text.contains("://") || (word.text.contains('/') && !word.text.starts_with(['-', '/']))
    };
    let addresses = args.iter().filter(is_address);
    let of_address = |word: &'_ Word| -> Option<String> {
        let path = word.text.split(['?', '#']).next()?;
        path.rsplit('/').next().map(str::to_owned)
    };
    let from_addresses: Vec<String> = addresses.filter_map(of_address).collect();
    names.extend(from_addresses.iter().map(String::as_str));
    let mut files = scene.downloads.borrow_mut();
    for name in names.into_iter().filter(|name| !name.is_empty()) {
        if files.len() < MAX_FILES {
            files.push(scene.place(step, name));
        }
    }
}
