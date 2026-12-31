//! Programs that start the command in their arguments: `sudo`, `env`, `xargs`, `timeout`.

#![forbid(unsafe_code)]

use super::{
    Command, Word,
    find::found,
    lexer,
    nested::{fed_by, settle},
    state::State,
};
use std::ops::Range;

/// `sudo env nice timeout 5 ...`. Real ones have two or three.
pub(super) const MAX_LAYERS: usize = 16;
/// `echo a b c | xargs`: how many words.
const MAX_FED: usize = 1024;

/// A program that starts the command in its arguments.
struct Launcher {
    name: &'static str,
    /// The word that must come first: `pnpm exec`.
    verb: &'static str,
    /// Options whose value is the next word.
    options: &'static [&'static str],
    /// Words between the options and the command, such as the time of `timeout`.
    skip: usize,
}

const fn launcher(name: &'static str, options: &'static [&'static str], skip: usize) -> Launcher {
    Launcher {
        name,
        verb: "",
        options,
        skip,
    }
}

const fn runner(name: &'static str, verb: &'static str) -> Launcher {
    Launcher {
        name,
        verb,
        options: &[
            "-p",
            "--package",
            "-c",
            "--filter",
            "-F",
            "--with",
            "--env-file",
        ],
        skip: 0,
    }
}

const LAUNCHERS: &[Launcher] = &[
    launcher(
        "sudo",
        &[
            "-u", "-g", "-h", "-p", "-C", "-T", "-U", "-D", "-R", "-r", "-t", "--user", "--group",
            "--host", "--prompt", "--chdir", "--chroot",
        ],
        0,
    ),
    launcher("doas", &["-u", "-C"], 0),
    launcher("pkexec", &["--user"], 0),
    launcher("env", &["-u", "-C", "-P", "--unset", "--chdir"], 0),
    launcher("nice", &["-n"], 0),
    launcher("nohup", &[], 0),
    launcher("time", &["-f", "-o"], 0),
    launcher("gtime", &["-f", "-o"], 0),
    launcher("timeout", &["-s", "-k", "--signal", "--kill-after"], 1),
    launcher("gtimeout", &["-s", "-k", "--signal", "--kill-after"], 1),
    launcher("command", &[], 0),
    launcher("builtin", &[], 0),
    launcher("exec", &["-a"], 0),
    launcher(
        "xargs",
        &[
            "-I", "-n", "-P", "-L", "-s", "-d", "-E", "-a", "-J", "-R", "-S",
        ],
        0,
    ),
    launcher("parallel", &["-j", "-n", "-N", "--jobs"], 0),
    launcher("stdbuf", &["-i", "-o", "-e"], 0),
    launcher("setsid", &[], 0),
    launcher("ionice", &["-c", "-n"], 0),
    launcher("taskset", &["-c"], 1),
    launcher("caffeinate", &["-t", "-w"], 0),
    launcher("flock", &["-w", "-E"], 1),
    launcher("chroot", &[], 1),
    launcher("busybox", &[], 0),
    launcher("toybox", &[], 0),
    launcher("watch", &["-n", "--interval"], 0),
    launcher("unbuffer", &[], 0),
    launcher("screen", &["-S", "-dmS", "-c", "-t"], 0),
    launcher("strace", &["-o", "-e", "-p", "-s"], 0),
    launcher("arch", &[], 0),
    launcher("xcrun", &["--sdk", "-sdk", "--toolchain", "-toolchain"], 0),
    launcher("npx", &["-p", "--package"], 0),
    launcher("bunx", &["-p", "--package"], 0),
    launcher("pnpx", &["-p", "--package"], 0),
    launcher("uvx", &["--from", "--with", "-p"], 0),
    runner("pnpm", "exec"),
    runner("pnpm", "dlx"),
    runner("yarn", "exec"),
    runner("yarn", "dlx"),
    runner("npm", "exec"),
    runner("bundle", "exec"),
    runner("uv", "run"),
    runner("poetry", "run"),
    runner("pipenv", "run"),
];

/// Programs that run what comes after `--`.
const AFTER_DASHES: [&str; 15] = [
    "aws-vault",
    "chamber",
    "devbox",
    "direnv",
    "doppler",
    "dotenv",
    "dotenv-cli",
    "dotenvx",
    "env-cmd",
    "infisical",
    "kubectl",
    "mise",
    "nix",
    "op",
    "runtee",
];

/// Adds a command and everything that it runs in turn.
pub(super) fn launch(state: &mut State, mut command: Command) {
    command.cwd.clone_from(&state.cwd);
    for _ in 0..MAX_LAYERS {
        let start = inner(&command);
        command.is_wrapper = start.is_some();
        let next = start.map(|start| {
            let mut words = command.words.get(start..).unwrap_or_default().to_vec();
            if command.program() == "xargs" {
                let texts = command
                    .stdin
                    .iter()
                    .flat_map(|text| text.split_whitespace());
                words.extend(texts.take(MAX_FED).map(Word::plain));
                words.extend(fed_words(state, &command.input));
            }
            Command {
                words,
                input: command.input.clone(),
                stdin: command.stdin.clone(),
                cwd: command.cwd.clone(),
                ..Command::default()
            }
        });
        let Some(next) = next else {
            return settle(state, command);
        };
        state.commands.push(command);
        command = next;
        // `watch 'rm -rf /'` and `env -S 'rm -rf /'` split the text themselves.
        let first = command.words.first();
        if first.is_some_and(|word| word.text.contains(char::is_whitespace)) {
            return lexer::read(&command.text(), state, command.input);
        }
    }
    state.give_up();
}

/// Where the command that this one starts begins.
fn inner(command: &Command) -> Option<usize> {
    let program = command.program();
    let args = command.args();
    if AFTER_DASHES.contains(&program.as_str()) {
        let dashes = args.iter().position(|word| word.text == "--")?;
        return (dashes + 1 < args.len()).then_some(dashes + 2);
    }
    let verb = args.first().map_or("", |word| word.text.as_str());
    let mut known = LAUNCHERS.iter();
    let launcher = known.find(|l| l.name == program && (l.verb.is_empty() || l.verb == verb))?;
    if program == "command" && args.iter().any(|w| matches!(w.text.as_str(), "-v" | "-V")) {
        return None;
    }
    let verbs = usize::from(!launcher.verb.is_empty());
    let options = options_end(args.get(verbs..)?, launcher.options, true);
    let start = verbs + options + launcher.skip;
    (start < args.len()).then_some(start + 1)
}

/// How many words are options, their values and, with `variables`, assignments.
pub(crate) fn options_end(args: &[Word], with_value: &[&str], variables: bool) -> usize {
    let mut at = 0;
    while let Some(word) = args.get(at) {
        let text = word.text.as_str();
        if text == "--" {
            return at + 1;
        }
        let is_option = text.len() > 1 && text.starts_with('-');
        let is_variable = variables && word.assigns.is_some();
        if !is_option && !is_variable {
            break;
        }
        at += 1 + usize::from(is_option && with_value.contains(&text));
    }
    at.min(args.len())
}

/// `echo / | xargs rm -rf`: the text becomes arguments.
fn fed_words(state: &mut State, input: &Range<usize>) -> Vec<Word> {
    let mut words = Vec::new();
    let commands = fed_by(state, input);
    for command in commands {
        match command.program().as_str() {
            "echo" | "printf" => {
                let text = command.args_text().replace("\\n", " ");
                words.extend(text.split_whitespace().map(Word::plain));
            }
            "find" | "gfind" => words.extend(found(command)),
            _ => {}
        }
    }
    if words.len() > MAX_FED {
        state.give_up();
    }
    words
}
