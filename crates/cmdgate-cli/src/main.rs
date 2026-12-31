//! `cmdgate pretool`: asks the rules before an agent does something.

#![forbid(unsafe_code)]

mod args;
mod bench;
mod config;
mod dialect;
mod exit;
mod init;
mod json;
mod layer;
mod output;
mod payload;
mod place;
mod preset;
mod pretool;
mod problems;
mod show;
mod verify;

use args::Command;
use dialect::Dialect;
use exit::ALLOWED;
use std::process::ExitCode;

const HELP: &str = include_str!("../assets/help.txt");
const AGENT_GUIDE: &str = include_str!("../assets/agent-guide.md");
const SCHEMA: &str = include_str!("../assets/v1.output.schema.json");
const VERSION: &str = concat!("cmdgate ", env!("CARGO_PKG_VERSION"), "\n");

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let wants_json = args::wants_json(&args);
    let command = match args::parse(args) {
        Ok(command) => command,
        Err(failure) => {
            // Never 2, whatever the flags say: a typing mistake is not a verdict.
            output::warn(&failure.message);
            if wants_json {
                output::print(&json::failure(&failure, failure.kind.code()));
            }
            return ExitCode::from(failure.kind.code());
        }
    };
    let fail_closed = match &command {
        Command::Pretool(options) => options.fail_closed,
        Command::Verify(options) => options.fail_closed,
        _ => false,
    };
    let is_stop = matches!(&command, Command::Verify(_));
    // The release build cannot unwind. This makes sure that a bug here lets nothing through.
    #[allow(
        clippy::exit,
        reason = "after a panic, `main` does not get to pick the code"
    )]
    std::panic::set_hook(Box::new(move |info| {
        let why = format!("this is a bug in cmdgate: {info}");
        output::warn(&why);
        let code = exit::undecided(fail_closed);
        let code = if wants_json {
            code
        } else {
            Dialect::answer_failure(is_stop, &why, code)
        };
        std::process::exit(code.into());
    }));
    let result = match command {
        Command::Pretool(options) => pretool::run(options),
        Command::Verify(options) => verify::run(&options),
        Command::Test(options) => Ok(pretool::test(&options)),
        Command::Bench { runs, json } => bench::run(runs, json),
        Command::Config { json } => Ok(show::run(json)),
        Command::Init(host) => {
            let (snippet, note) = init::snippet(host);
            output::print(&snippet);
            output::warn(note);
            Ok(ALLOWED)
        }
        Command::Schema => Ok(say(SCHEMA)),
        Command::AgentGuide => Ok(say(AGENT_GUIDE)),
        Command::Help => Ok(say(HELP)),
        Command::Version => Ok(say(VERSION)),
    };
    let code = result.unwrap_or_else(|failure| {
        let code = exit::undecided(fail_closed);
        output::warn(&failure.message);
        if wants_json {
            output::print(&json::failure(&failure, code));
            return code;
        }
        Dialect::answer_failure(is_stop, &failure.message, code)
    });
    ExitCode::from(code)
}

fn say(text: &str) -> u8 {
    output::print(text);
    ALLOWED
}
