//! `cmdgate verify`: is the work really done?

#![forbid(unsafe_code)]

use crate::{
    args::Verify,
    config::{Config, Flags},
    exit::{self, ALLOWED, BLOCKED, Failure, Result},
    json, output, payload,
};
use cmdgate_core::verify::{Caller, Outcome, Report, verify};
use serde::Serialize;
use std::path::PathBuf;

/// How much of the output of a failed check the agent gets to read.
const TAIL: usize = 3000;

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
    let folder = folder.and_then(|folder| folder.canonicalize());
    let folder = folder.map_err(|e| Failure::undecided(format!("cannot find the folder: {e}")))?;
    let flags = Flags {
        checks: options.config.as_deref(),
        allow_repo_verify: options.trusts_repository,
        ..Flags::default()
    };
    let config = Config::load(&folder, &flags);
    // An agent that has been stopped once knows of the problem, and cannot repair it.
    let fail_closed = options.fail_closed && !payload.is_repeated_stop;
    let mut answer = Answer::new(&config, caller, fail_closed);
    if !config.not_trusted.is_empty() {
        let commands = config.not_trusted.join("`, `");
        let root = config.root.as_deref().unwrap_or(&folder).display();
        answer.problems.push(format!(
            "the repository wants to run `{commands}`, which nobody has allowed. If you trust it, \
             add \"{root}\" to trusted_repos in your own configuration"
        ));
    }
    let code = answer.code();
    if options.json {
        output::print(&answer.render());
    } else if payload.is_cursor {
        output::print(&answer.for_cursor());
    }
    if !options.json {
        let text = answer.describe();
        if !text.is_empty() {
            output::warn(&text);
        }
    }
    if payload.is_cursor && code == BLOCKED {
        // Cursor goes on because of the message, not because of the code.
        return Ok(ALLOWED);
    }
    Ok(code)
}

struct Answer {
    report: Option<Report>,
    problems: Vec<String>,
    fail_closed: bool,
}

impl Answer {
    fn new(config: &Config, caller: Caller, fail_closed: bool) -> Self {
        let mut problems = config.problems.clone();
        let mut report = None;
        // Without a repository there are no changes, and without checks no questions.
        if let Some(root) = config.root.as_deref().filter(|_| !config.checks.is_empty()) {
            match &config.places.state {
                None => problems.push("HOME is not set, so there is no place for the state".into()),
                Some(state) => match verify(root, &config.checks, state, caller) {
                    Ok(done) => {
                        problems.extend(done.not_saved.clone());
                        report = Some(done);
                    }
                    Err(why) => problems.push(why),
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
            problems: &'a [String],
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

    fn for_cursor(&self) -> String {
        #[derive(Serialize)]
        struct Body {
            #[serde(skip_serializing_if = "Option::is_none")]
            followup_message: Option<String>,
        }
        let is_blocked = self.code() == BLOCKED;
        let body = Body {
            followup_message: is_blocked.then(|| format!("cmdgate: {}", self.describe())),
        };
        serde_json::to_string(&body).unwrap_or_default() + "\n"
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
