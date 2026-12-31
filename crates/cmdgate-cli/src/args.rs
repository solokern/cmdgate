//! The command line.

#![forbid(unsafe_code)]

use crate::{
    exit::{Failure, Result},
    init::Host,
    preset::Preset,
};
use cmdgate_core::sanitize;
use std::{
    ffi::{OsStr, OsString},
    path::PathBuf,
};

const DEFAULT_RUNS: usize = 200;
const MAX_RUNS: usize = 10_000;

/// What to do.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Pretool(Pretool),
    Verify(Verify),
    Init(Host),
    Test(Test),
    Bench { runs: usize, json: bool },
    Config { json: bool },
    Schema,
    AgentGuide,
    Help,
    Version,
}

/// `cmdgate pretool [options]`
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Pretool {
    pub(crate) json: bool,
    pub(crate) fail_closed: bool,
    /// Checks this line instead of the JSON on stdin.
    pub(crate) line: Option<String>,
    pub(crate) rules: Option<PathBuf>,
    pub(crate) preset: Option<Preset>,
}

/// `cmdgate verify [options]`
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Verify {
    pub(crate) json: bool,
    pub(crate) fail_closed: bool,
    pub(crate) trusts_repository: bool,
    pub(crate) config: Option<PathBuf>,
    /// Checks this folder instead of the one that the JSON on stdin names.
    pub(crate) root: Option<PathBuf>,
}

/// `cmdgate test --rule-file FILE --cmd LINE`
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Test {
    pub(crate) json: bool,
    pub(crate) rules: PathBuf,
    pub(crate) line: String,
}

/// Whether errors should be JSON too, decided before the rest is understood.
pub(crate) fn wants_json(args: &[OsString]) -> bool {
    args.iter().any(|arg| arg == "--json")
}

pub(crate) fn parse(args: Vec<OsString>) -> Result<Command> {
    let mut args = Args(args.into_iter().peekable());
    let Some(first) = args.0.next() else {
        return Ok(Command::Help);
    };
    match first.to_str() {
        Some("pretool" | "check") => pretool(args),
        Some("verify") => verify(args),
        Some("init") => init(args),
        Some("test") => test(args),
        Some("bench") => bench(args),
        Some("config") => config(args),
        Some("agent-guide") => only(args, Command::AgentGuide),
        Some("--schema") => only(args, Command::Schema),
        Some("help" | "--help" | "-h") => only(args, Command::Help),
        Some("--version" | "-V") => only(args, Command::Version),
        _ => Err(unknown(&first)),
    }
}

fn pretool(mut args: Args) -> Result<Command> {
    let mut options = Pretool::default();
    while let Some(arg) = args.0.next() {
        match arg.to_str() {
            Some("--json") => options.json = true,
            Some("--fail-closed") => options.fail_closed = true,
            _ => {
                if let Some(line) = args.value(&arg, "--cmd")? {
                    // A test has to see the same text as the hook would.
                    options.line = Some(line.to_string_lossy().into_owned());
                } else if let Some(file) = args.value(&arg, "--rules")? {
                    options.rules = Some(file.into());
                } else if let Some(name) = args.value(&arg, "--preset")? {
                    options.preset = Some(choice(&name, "--preset")?);
                } else {
                    return common(&arg);
                }
            }
        }
    }
    Ok(Command::Pretool(options))
}

fn verify(mut args: Args) -> Result<Command> {
    let mut options = Verify::default();
    while let Some(arg) = args.0.next() {
        match arg.to_str() {
            Some("--json") => options.json = true,
            Some("--fail-closed") => options.fail_closed = true,
            Some("--allow-repo-verify") => options.trusts_repository = true,
            _ => {
                if let Some(file) = args.value(&arg, "--config")? {
                    options.config = Some(file.into());
                } else if let Some(root) = args.value(&arg, "--root")? {
                    options.root = Some(root.into());
                } else {
                    return common(&arg);
                }
            }
        }
    }
    Ok(Command::Verify(options))
}

fn init(mut args: Args) -> Result<Command> {
    let mut host = Host::default();
    while let Some(arg) = args.0.next() {
        match args.value(&arg, "--host")? {
            Some(name) => host = choice(&name, "--host")?,
            None => return common(&arg),
        }
    }
    Ok(Command::Init(host))
}

fn test(mut args: Args) -> Result<Command> {
    let (mut json, mut rules, mut line) = (false, None, None);
    while let Some(arg) = args.0.next() {
        if arg == "--json" {
            json = true;
        } else if let Some(file) = args.value(&arg, "--rule-file")? {
            rules = Some(PathBuf::from(file));
        } else if let Some(text) = args.value(&arg, "--cmd")? {
            line = Some(text.to_string_lossy().into_owned());
        } else {
            return common(&arg);
        }
    }
    let (Some(rules), Some(line)) = (rules, line) else {
        let hint = "test needs both: cmdgate test --rule-file rules.toml --cmd 'npm publish'";
        return Err(Failure::usage(hint));
    };
    Ok(Command::Test(Test { json, rules, line }))
}

fn bench(mut args: Args) -> Result<Command> {
    let (mut json, mut runs) = (false, DEFAULT_RUNS);
    while let Some(arg) = args.0.next() {
        if arg == "--json" {
            json = true;
        } else if let Some(count) = args.value(&arg, "--runs")? {
            let count = count.to_str().and_then(|count| count.parse().ok());
            let count = count.filter(|count| (1..=MAX_RUNS).contains(count));
            let message = || Failure::usage(format!("--runs takes a number from 1 to {MAX_RUNS}"));
            runs = count.ok_or_else(message)?;
        } else {
            return common(&arg);
        }
    }
    Ok(Command::Bench { runs, json })
}

fn config(args: Args) -> Result<Command> {
    let mut json = false;
    for arg in args.0 {
        match arg.to_str() {
            Some("--json") => json = true,
            Some("--show") => {}
            _ => return common(&arg),
        }
    }
    Ok(Command::Config { json })
}

/// For a command that takes nothing but the flags that every command has.
fn only(mut args: Args, command: Command) -> Result<Command> {
    args.0.next().map_or(Ok(command), |extra| common(&extra))
}

/// The flags that every command has.
fn common(arg: &OsStr) -> Result<Command> {
    match arg.to_str() {
        Some("-h" | "--help") => Ok(Command::Help),
        Some("-V" | "--version") => Ok(Command::Version),
        _ => Err(unknown(arg)),
    }
}

fn unknown(arg: &OsStr) -> Failure {
    let arg = sanitize(&arg.to_string_lossy());
    Failure::usage(format!("unexpected {arg:?}. See cmdgate --help"))
}

/// One of a few names.
fn choice<T: std::str::FromStr<Err = String>>(value: &OsStr, flag: &str) -> Result<T> {
    let value = value.to_string_lossy();
    value
        .parse()
        .map_err(|e| Failure::usage(format!("{flag}: {e}")))
}

struct Args(std::iter::Peekable<std::vec::IntoIter<OsString>>);

impl Args {
    /// The value of `--flag value` or `--flag=value`, if `arg` is that flag.
    fn value(&mut self, arg: &OsStr, flag: &str) -> Result<Option<OsString>> {
        use std::os::unix::ffi::OsStrExt;
        let Some(rest) = arg.as_bytes().strip_prefix(flag.as_bytes()) else {
            return Ok(None);
        };
        match rest {
            [] => {
                let value = self.0.next();
                let missing = || Failure::usage(format!("{flag} needs a value"));
                value.map(Some).ok_or_else(missing)
            }
            [b'=', value @ ..] => Ok(Some(OsStr::from_bytes(value).to_owned())),
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str]) -> Result<Command> {
        parse(args.iter().map(OsString::from).collect())
    }

    #[test]
    fn both_ways_to_give_a_value() {
        for args in [
            &["pretool", "--cmd", "ls -l", "--preset", "strict"][..],
            &["check", "--preset=strict", "--cmd=ls -l"],
        ] {
            let Command::Pretool(options) = read(args).unwrap() else {
                panic!("{args:?}");
            };
            assert_eq!(options.line.as_deref(), Some("ls -l"));
            assert_eq!(options.preset, Some(Preset::Strict));
        }
    }

    #[test]
    fn a_line_can_look_like_a_flag() {
        let Command::Pretool(options) = read(&["check", "--cmd", "--json"]).unwrap() else {
            panic!("no pretool");
        };
        assert_eq!(
            (options.line.as_deref(), options.json),
            (Some("--json"), false)
        );
    }

    #[test]
    fn mistakes_say_what_to_do() {
        for (args, want) in [
            (&["nope"][..], "unexpected \"nope\""),
            (&["pretool", "--yes"], "unexpected \"--yes\""),
            (&["pretool", "ls"], "unexpected \"ls\""),
            (&["pretool", "--cmd"], "--cmd needs a value"),
            (
                &["pretool", "--preset", "off"],
                "one of floor, default, strict",
            ),
            (&["verify", "--root"], "--root needs a value"),
            (&["init", "--host", "emacs"], "one of claude, codex"),
            (&["test", "--cmd", "x"], "needs both"),
            (&["bench", "--runs", "0"], "from 1 to"),
            (&["bench", "--runs", "x"], "from 1 to"),
            (&["config", "--all"], "unexpected"),
            (&["--schema", "x"], "unexpected"),
            (&["--version", "x"], "unexpected"),
        ] {
            let failure = read(args).unwrap_err();
            assert!(failure.message.contains(want), "{args:?}: {failure:?}");
            assert_eq!(failure.kind.code(), 64);
        }
    }

    #[test]
    fn every_command_has_help_and_a_version() {
        for command in [
            "pretool",
            "check",
            "verify",
            "init",
            "test",
            "bench",
            "config",
            "agent-guide",
            "--schema",
            "help",
        ] {
            assert_eq!(read(&[command, "-h"]), Ok(Command::Help), "{command}");
            assert_eq!(read(&[command, "--help"]), Ok(Command::Help), "{command}");
            assert_eq!(
                read(&[command, "--version"]),
                Ok(Command::Version),
                "{command}"
            );
        }
        assert_eq!(read(&[]), Ok(Command::Help));
        assert_eq!(read(&["-V"]), Ok(Command::Version));
    }
}
