//! The gate at the end of a task: changed files must pass the checks of the project.
//!
//! It looks at the repository and not at what the agent says it has done. State that has passed is
//! remembered, so stopping again without a change costs one `git status`.

#![forbid(unsafe_code)]

mod changes;
mod command;
mod git;
mod monitor;
mod scope;
mod state;

pub use command::CheckCommand;

use crate::{sanitize, sanitize_lines, sha256::Sha256};
use changes::Changes;
use command::Ended;
use state::{State, Store};
use std::{
    path::Path,
    time::{Duration, Instant},
};

/// Something that must succeed before the work counts as done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    /// What to run.
    pub command: CheckCommand,
    /// Folders, files or patterns like `*.rs`. It only runs if one of them has changed. Without
    /// any, every change counts.
    pub paths: Vec<String>,
    /// How long it may take.
    pub limit: Duration,
}

/// Who wants to know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caller {
    /// An agent that is about to stop. It hears of each failure once, or it could never stop.
    Agent,
    /// A person or a script, who gets the same answer each time.
    Person,
}

/// What the gate says.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Outcome {
    /// No file that any check cares about has changed.
    Unchanged,
    /// These changes have passed before.
    PassedBefore,
    /// These changes have failed before, and the [`Caller::Agent`] knows.
    FailedBefore,
    /// All checks have succeeded.
    Passed,
    /// A check has failed.
    Failed {
        /// The command.
        command: String,
        /// Its exit code, or 128 + n for signal n.
        code: i32,
        /// The end of what it has printed, without colors and other escape sequences.
        output: String,
    },
    /// A check was stopped because it took too long.
    TimedOut {
        /// The command.
        command: String,
        /// How long it was allowed to take.
        limit: Duration,
    },
}

/// A look at one repository.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Report {
    /// What the gate says.
    pub outcome: Outcome,
    /// How many files have changed. With [`Outcome::Unchanged`], files elsewhere than the
    /// [`Check::paths`] may be left out, because nobody has looked at them.
    pub changed: usize,
    /// The commands that ran and succeeded, with the time each of them took.
    pub passed: Vec<(String, Duration)>,
    /// What could not be remembered, and why. The next run repeats the checks.
    pub not_saved: Option<String>,
}

/// Runs the checks whose files have changed since they passed the last time.
///
/// `root` is the top folder of a Git repository. `folder` is where the state is kept: it gets mode
/// `0700`, and its files `0600`.
///
/// # Errors
///
/// If Git does not answer. Then nobody knows what has changed.
pub fn verify(
    root: &Path,
    checks: &[Check],
    folder: &Path,
    caller: Caller,
) -> Result<Report, String> {
    let store = Store::new(folder, root);
    let known = store.load();
    let changes = look(root, checks, &known)?;
    let mut report = Report {
        outcome: Outcome::Unchanged,
        changed: changes.files.len(),
        passed: Vec::new(),
        not_saved: None,
    };
    let due: Vec<_> = checks.iter().filter(|c| changes.concern(c)).collect();
    let mut next = known.clone();
    // Once nothing is left that has not been committed, the next look can start from here.
    let settle = |next: &mut State, digest: Option<String>| {
        let is_settled = !changes.is_dirty;
        next.base = Some(
            if is_settled {
                &changes.head
            } else {
                &changes.base
            }
            .clone(),
        );
        next.passed = digest.filter(|_| !is_settled);
        next.failed = None;
    };
    if due.is_empty() {
        if !changes.is_dirty || known.base.is_none() {
            settle(&mut next, None);
        }
    } else {
        // Other checks for the same files are another question.
        let mut digest = Sha256::new();
        for check in &due {
            digest.update(check.command.as_str().as_bytes());
            digest.update(&[0]);
        }
        let (digest, is_complete) = changes.digest(root, digest);
        let digest = Some(digest);
        report.outcome = if known.passed == digest {
            Outcome::PassedBefore
        } else if known.failed == digest && caller == Caller::Agent {
            Outcome::FailedBefore
        } else {
            run(&due, root, &mut report.passed)
        };
        match report.outcome {
            Outcome::FailedBefore => {}
            Outcome::Failed { .. } | Outcome::TimedOut { .. } => {
                next.base = Some(changes.base.clone());
                next.failed = digest;
            }
            _ => settle(&mut next, digest.filter(|_| is_complete)),
        }
    }
    if next != known {
        let saved = store.save(&next);
        report.not_saved = saved.err().map(|e| format!("{}: {e}", folder.display()));
    }
    Ok(report)
}

/// Finds out what has changed. Mostly that is nothing that matters to a check, and then it is enough
/// to look where the checks do.
///
/// Once a check is due, all changes count, also those elsewhere: it may have passed before with other
/// files beside it. So if there is something to check, or was the last time, this looks at everything.
fn look(root: &Path, checks: &[Check], known: &State) -> Result<Changes, String> {
    let base = known.base.as_deref();
    let was_due = known.passed.is_some() || known.failed.is_some();
    let scope = scope::of(checks);
    if !was_due && !scope.is_empty() {
        let changes = Changes::find(root, base, &scope)?;
        if !checks.iter().any(|check| changes.concern(check)) {
            return Ok(changes);
        }
    }
    Changes::find(root, base, &[])
}

fn run(due: &[&Check], root: &Path, passed: &mut Vec<(String, Duration)>) -> Outcome {
    for check in due {
        let command = sanitize(check.command.as_str());
        let start = Instant::now();
        match check.command.run(root, check.limit) {
            Ended::Exited { code: 0, .. } => passed.push((command, start.elapsed())),
            Ended::Exited { code, output } => {
                return Outcome::Failed {
                    command,
                    code,
                    output: sanitize_lines(&output),
                };
            }
            Ended::TimedOut => {
                let limit = check.limit;
                return Outcome::TimedOut { command, limit };
            }
        }
    }
    Outcome::Passed
}
