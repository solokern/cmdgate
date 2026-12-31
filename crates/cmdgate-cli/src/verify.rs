//! `cmdgate verify`: is the work really done?

#![forbid(unsafe_code)]

use crate::{
    args::Verify,
    config::{Config, Flags},
    exit::{self, ALLOWED, BLOCKED, Result},
    json, output, payload,
    place::show,
    problems::Problems,
};
use cmdgate_core::{
    shorten,
    verify::{Caller, Outcome, Report, verify},
};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// How much of the output of a failed check the agent gets to read.
const TAIL: usize = 3000;
/// How much of the commands that a repository wants to run.
const MAX_COMMANDS: usize = 200;

/// Runs the gate and returns the exit code.
pub(crate) fn run(options: &Verify) -> Result<u8> {
    let payload = match options.root {
        // Somebody runs this by hand or in a script, and stdin is something else.
        Some(_) => payload::Payload::default(),
        None => payload::from_stdin()?,
    };
    let caller = if options.root.is_some() {
        Caller::Person
    } else {
        Caller::Agent
    };
    let folder = options
        .root
        .clone()
        .or(payload.cwd.clone().map(PathBuf::from));
    let folder = folder.map_or_else(std::env::current_dir, Ok);
    // An agent that has been stopped once knows of the problem, and cannot repair it.
    let fail_closed = options.fail_closed && !payload.is_repeated_stop;
    let answer = match folder.and_then(|folder| folder.canonicalize()) {
        Ok(folder) => check(&folder, options, caller, fail_closed),
        Err(e) => {
            let mut problems = Problems::default();
            problems.push(&format!("cannot find the folder: {e}"));
            Answer {
                report: None,
                problems,
                fail_closed,
            }
        }
    };
    let code = answer.code();
    if options.json {
        output::print(&answer.render());
        return Ok(code);
    }
    let text = answer.describe();
    if !text.is_empty() {
        output::warn(&text);
    }
    Ok(payload.dialect.answer_stop(&text, code))
}

fn check(folder: &Path, options: &Verify, caller: Caller, fail_closed: bool) -> Answer {
    let flags = Flags {
        checks: options.config.as_deref(),
        allow_repo_verify: options.trusts_repository,
        ..Flags::default()
    };
    let config = Config::load(folder, &flags);
    let mut answer = Answer::new(&config, caller, fail_closed);
    if !config.not_trusted.is_empty() {
        let commands = shorten(&config.not_trusted.join("`, `"), MAX_COMMANDS);
        let root = show(config.root.as_deref().unwrap_or(folder));
        answer.problems.push(&format!(
            "the repository wants to run `{commands}`, which nobody has allowed. If you trust it, \
             add \"{root}\" to trusted_repos in your own configuration"
        ));
    }
    answer
}

struct Answer {
    report: Option<Report>,
    problems: Problems,
    fail_closed: bool,
}

impl Answer {
    fn new(config: &Config, caller: Caller, fail_closed: bool) -> Self {
        let mut problems = config.problems.clone();
        let mut report = None;
        // Without a repository there are no changes, and without checks no questions.
        if let Some(root) = config.root.as_deref().filter(|_| !config.checks.is_empty()) {
            match &config.places.state {
                None => problems.push("HOME is not set, so there is no place for the state"),
                Some(state) => match verify(root, &config.checks, state, caller) {
                    Ok(done) => {
                        done.not_saved.iter().for_each(|why| problems.push(why));
                        report = Some(done);
                    }
                    Err(why) => problems.push(&why),
                },
            }
        }
        Self {
            report,
            problems,
            fail_closed,
        }
    }

    fn outcome(&self) -> &Outcome {
        let report = self.report.as_ref();
        report.map_or(&Outcome::Unchanged, |report| &report.outcome)
    }

    fn code(&self) -> u8 {
        match self.outcome() {
            Outcome::Failed { .. } | Outcome::TimedOut { .. } => BLOCKED,
            _ if !self.problems.is_empty() => exit::undecided(self.fail_closed),
            _ => ALLOWED,
        }
    }

    /// What the agent reads. Empty if there is nothing to say.
    fn describe(&self) -> String {
        let mut lines = Vec::new();
        match self.outcome() {
            Outcome::Failed {
                command,
                code,
                output,
            } => {
                lines.push(format!(
                    "not done yet: `{command}` ended with exit code {code}"
                ));
                let output = tail(output);
                if !output.is_empty() {
                    lines.push(format!("\n{output}\n"));
                }
                lines.push("Fix it, then stop again.".to_owned());
            }
            Outcome::TimedOut { command, limit } => lines.push(format!(
                "not done yet: `{command}` was stopped after {} s. Find out why it hangs, or ask \
                 the person to raise its timeout.",
                limit.as_secs()
            )),
            Outcome::FailedBefore => lines.push(
                "a check still fails, and nothing has changed since. Tell the person about it."
                    .to_owned(),
            ),
            Outcome::Passed => {
                let passed = self.report.iter().flat_map(|report| &report.passed);
                lines.extend(passed.map(|(command, time)| {
                    format!("passed: `{command}` in {:.1} s", time.as_secs_f64())
                }));
            }
            _ => {}
        }
        lines.extend(
            self.problems
                .iter()
                .map(|problem| format!("problem: {problem}")),
        );
        lines.join("\n")
    }

    fn render(&self) -> String {
        #[derive(Serialize)]
        struct Body<'a> {
            exit_code: u8,
            outcome: &'static str,
            changed_files: usize,
            passed: Vec<Passed<'a>>,
            failed: Option<Failed<'a>>,
            problems: &'a Problems,
        }
        #[derive(Serialize)]
        struct Passed<'a> {
            command: &'a str,
            duration_ms: u64,
        }
        #[derive(Serialize)]
        struct Failed<'a> {
            command: &'a str,
            exit_code: Option<i32>,
            output: &'a str,
        }
        let (outcome, failed) = match self.outcome() {
            Outcome::PassedBefore => ("passed_before", None),
            Outcome::FailedBefore => ("failed_before", None),
            Outcome::Passed => ("passed", None),
            Outcome::Failed {
                command,
                code,
                output,
            } => {
                let failed = Failed {
                    command,
                    exit_code: Some(*code),
                    output: tail(output),
                };
                ("failed", Some(failed))
            }
            Outcome::TimedOut { command, .. } => {
                let failed = Failed {
                    command,
                    exit_code: None,
                    output: "",
                };
                ("timed_out", Some(failed))
            }
            _ => ("unchanged", None),
        };
        let passed = self.report.iter().flat_map(|report| &report.passed);
        let passed = passed.map(|(command, time)| Passed {
            command,
            duration_ms: u64::try_from(time.as_millis()).unwrap_or(u64::MAX),
        });
        let body = Body {
            exit_code: self.code(),
            outcome,
            changed_files: self.report.as_ref().map_or(0, |report| report.changed),
            passed: passed.collect(),
            failed,
            problems: &self.problems,
        };
        json::render("verify", self.code() == ALLOWED, body)
    }
}

/// The end of a text, from the start of a line if possible.
fn tail(text: &str) -> &str {
    let text = text.trim_end();
    let start = text.len().saturating_sub(TAIL);
    let start = (start..text.len()).find(|at| text.is_char_boundary(*at));
    let end = text.get(start.unwrap_or(0)..).unwrap_or(text);
    if end.len() == text.len() {
        return end;
    }
    end.split_once('\n').map_or(end, |(_, lines)| lines)
}
