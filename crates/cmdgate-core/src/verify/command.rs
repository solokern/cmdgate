//! Runs the command of a check without a shell.
//!
//! It knows quotes, backslashes, `NAME=value` before a program, `cd folder`, and `&&`, `||`, `;` or
//! a new line between programs. Whatever else a shell would act on is an error with a name, so that
//! nobody believes that a `*` or a `|` had its usual meaning.

#![forbid(unsafe_code)]

use crate::proc::{self, Finished};
use std::{
    io,
    iter::Peekable,
    path::{Path, PathBuf},
    process::Command,
    str::Chars,
    time::{Duration, Instant},
};

/// How much of the output is kept.
const KEEP: usize = 16 * 1024;
const BUILTINS: [&str; 9] = [
    ".", "alias", "eval", "exec", "exit", "export", "set", "source", "unset",
];

/// The command of a check. Reading it runs nothing.
///
/// ```
/// use cmdgate_core::verify::CheckCommand;
///
/// assert!(CheckCommand::parse("cd web && CI=1 npm test").is_ok());
/// let error = CheckCommand::parse("cargo test | tail").unwrap_err();
/// assert!(error.contains("put the command into a script"));
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckCommand {
    text: String,
    steps: Vec<Step>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Step {
    when: When,
    action: Action,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum When {
    Always,
    /// After `&&`
    Passed,
    /// After `||`
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    Enter(String),
    Run {
        variables: Vec<(String, String)>,
        program: String,
        args: Vec<String>,
    },
}

/// How a command has ended.
#[derive(Debug)]
pub(super) enum Ended {
    Exited { code: i32, output: String },
    TimedOut,
}

impl CheckCommand {
    /// Reads a command.
    ///
    /// # Errors
    ///
    /// Says what is wrong, if the command needs a shell or is incomplete.
    pub fn parse(text: &str) -> Result<Self, String> {
        let steps = Parser::new(text).steps().map_err(|why| {
            format!("`{text}` {why}. Checks run without a shell: put the command into a script and run that")
        })?;
        let text = text.to_owned();
        Ok(Self { text, steps })
    }

    /// The command as it was written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Runs all programs one after the other, with one time limit for all of them.
    pub(super) fn run(&self, root: &Path, limit: Duration) -> Ended {
        let end = Instant::now() + limit;
        let mut code = 0;
        let mut output = Vec::new();
        let mut folder = root.to_path_buf();
        for step in &self.steps {
            let is_skipped = match step.when {
                When::Always => false,
                When::Passed => code != 0,
                When::Failed => code == 0,
            };
            if is_skipped {
                continue;
            }
            let left = end.saturating_duration_since(Instant::now());
            match &step.action {
                Action::Enter(name) => {
                    let next = folder.join(name);
                    code = i32::from(!next.is_dir());
                    if code == 0 {
                        folder = next;
                    } else {
                        output.extend(format!("cd: there is no folder {name}\n").into_bytes());
                    }
                }
                Action::Run {
                    variables,
                    program,
                    args,
                } => {
                    // Such a path starts in the folder of the check, not in ours.
                    let path = if program.contains('/') {
                        folder.join(program)
                    } else {
                        PathBuf::from(program)
                    };
                    let mut command = Command::new(path);
                    command.args(args).current_dir(&folder).env("PWD", &folder);
                    command.envs(variables.iter().map(|(name, value)| (name, value)));
                    match proc::run(&mut command, left, KEEP) {
                        Ok(None) => return Ended::TimedOut,
                        Ok(Some(done)) => code = add(&mut output, done),
                        Err(e) => {
                            let is_missing = e.kind() == io::ErrorKind::NotFound;
                            code = if is_missing { 127 } else { 126 };
                            output.extend(format!("{program}: {e}\n").into_bytes());
                        }
                    }
                }
            }
        }
        let output = String::from_utf8_lossy(&output).into_owned();
        Ended::Exited { code, output }
    }
}

fn add(output: &mut Vec<u8>, done: Finished) -> i32 {
    output.extend(done.stdout);
    output.extend(done.stderr);
    done.code
}

/// A word that is not finished yet.
#[derive(Default)]
struct Word {
    text: String,
    is_started: bool,
    is_quoted: bool,
    /// The length of `NAME` in `NAME=value`.
    name: Option<usize>,
}

impl Word {
    fn push(&mut self, c: char, is_quoted: bool) {
        self.text.push(c);
        self.is_started = true;
        self.is_quoted |= is_quoted;
    }
}

struct Parser<'t> {
    rest: Peekable<Chars<'t>>,
    word: Word,
    words: Vec<Word>,
    steps: Vec<Step>,
}

impl<'t> Parser<'t> {
    fn new(text: &'t str) -> Self {
        Self {
            rest: text.chars().peekable(),
            word: Word::default(),
            words: Vec::new(),
            steps: Vec::new(),
        }
    }

    fn steps(mut self) -> Result<Vec<Step>, String> {
        let mut when = When::Always;
        while let Some(c) = self.rest.next() {
            let next = match c {
                '&' if self.rest.next_if_eq(&'&').is_some() => Some(When::Passed),
                '|' if self.rest.next_if_eq(&'|').is_some() => Some(When::Failed),
                ';' | '\n' => Some(When::Always),
                _ => None,
            };
            let Some(next) = next else {
                self.character(c)?;
                continue;
            };
            self.end_word();
            // `a &&` can go on in the next line.
            if c == '\n' && self.words.is_empty() {
                continue;
            }
            self.end_step(when)?;
            when = next;
        }
        self.end_word();
        if !self.words.is_empty() {
            self.end_step(when)?;
        } else if self.steps.is_empty() || when != When::Always {
            return Err("is incomplete".into());
        }
        Ok(self.steps)
    }

    fn character(&mut self, c: char) -> Result<(), String> {
        match c {
            ' ' | '\t' | '\r' => self.end_word(),
            '\'' | '"' => self.quoted(c)?,
            '\\' => match self.rest.next() {
                Some('\n') => {}
                Some(c) => self.word.push(c, true),
                None => return Err("ends with a backslash".into()),
            },
            '#' | '~' if self.word.is_started => self.word.push(c, false),
            '|' | '&' | '<' | '>' | '(' | ')' | '$' | '`' | '*' | '?' | '[' | '{' | '#' | '~'
            | '!' => return Err(format!("uses `{c}`")),
            '=' => {
                let is_name = !self.word.is_quoted && is_name(&self.word.text);
                if self.word.name.is_none() && is_name {
                    self.word.name = Some(self.word.text.len());
                }
                self.word.push(c, false);
            }
            c => self.word.push(c, false),
        }
        Ok(())
    }

    fn quoted(&mut self, quote: char) -> Result<(), String> {
        self.word.is_started = true;
        self.word.is_quoted = true;
        while let Some(c) = self.rest.next() {
            match c {
                c if c == quote => return Ok(()),
                '$' | '`' if quote == '"' => return Err(format!("uses `{c}`")),
                '\\' if quote == '"' => match self.rest.next() {
                    Some('\n') => {}
                    Some(c) => {
                        if !matches!(c, '"' | '\\' | '$' | '`') {
                            self.word.push('\\', true);
                        }
                        self.word.push(c, true);
                    }
                    None => break,
                },
                c => self.word.push(c, true),
            }
        }
        Err(format!("has a {quote} without an end"))
    }

    fn end_word(&mut self) {
        let word = std::mem::take(&mut self.word);
        if word.is_started {
            self.words.push(word);
        }
    }

    fn end_step(&mut self, when: When) -> Result<(), String> {
        let mut words = std::mem::take(&mut self.words).into_iter().peekable();
        let mut variables = Vec::new();
        while let Some(word) = words.next_if(|word| word.name.is_some()) {
            let (name, value) = word.text.split_once('=').unwrap_or_default();
            variables.push((name.to_owned(), value.to_owned()));
        }
        let mut words = words.map(|word| word.text);
        let program = words.next().ok_or("has a step without a program")?;
        let args: Vec<_> = words.collect();
        let action = match (program.as_str(), args.as_slice()) {
            ("cd", [folder]) => Action::Enter(folder.clone()),
            ("cd", _) => return Err("uses `cd` without exactly one folder".into()),
            (name, _) if BUILTINS.contains(&name) => {
                return Err(format!("uses `{name}`, which only a shell has"));
            }
            _ => Action::Run {
                variables,
                program,
                args,
            },
        };
        self.steps.push(Step { when, action });
        Ok(())
    }
}

fn is_name(text: &str) -> bool {
    let is_part = |c: char| c.is_ascii_alphanumeric() || c == '_';
    !text.starts_with(|c: char| c.is_ascii_digit()) && !text.is_empty() && text.chars().all(is_part)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(command: &str) -> (i32, String) {
        let command = CheckCommand::parse(command).unwrap();
        match command.run(Path::new("/"), Duration::from_secs(20)) {
            Ended::Exited { code, output } => (code, output),
            Ended::TimedOut => panic!("{command:?} timed out"),
        }
    }

    #[test]
    fn runs_what_checks_need() {
        for (command, code, output) in [
            (
                "CG_A=1 CG_B='a b' printenv CG_B && printenv CG_A",
                1,
                "a b\n",
            ),
            (
                "cd usr/bin && pwd; cd / \n echo a=b\\ c \"d'e\"",
                0,
                "/usr/bin\na=b c d'e\n",
            ),
            ("false || echo no && false", 1, "no\n"),
            ("false && echo no", 1, ""),
            ("echo one &&\n\n echo two;", 0, "one\ntwo\n"),
            ("echo '*' \"a\\$b\" a#b x~", 0, "* a$b a#b x~\n"),
        ] {
            assert_eq!(result(command), (code, output.to_owned()), "{command}");
        }
        assert_eq!(result("no-such-program-here").0, 127);
        assert_eq!(
            result("cd /no/such && echo x"),
            (1, "cd: there is no folder /no/such\n".into())
        );
        assert_eq!(
            result("cd /usr && cd nothing || pwd").1,
            "cd: there is no folder nothing\n/usr\n"
        );
    }

    #[test]
    fn one_limit_for_all_programs() {
        let command = CheckCommand::parse("sleep 0.1; sleep 20").unwrap();
        let start = Instant::now();
        let ended = command.run(Path::new("/"), Duration::from_millis(400));
        assert!(matches!(ended, Ended::TimedOut) && start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn refuses_what_needs_a_shell() {
        for command in [
            "a | b",
            "a > f",
            "a < f",
            "echo $X",
            "echo \"$X\"",
            "echo `x`",
            "ls *.rs",
            "(a)",
            "a &",
            "a &&",
            "a || ",
            "'a",
            "\"a",
            "a\\",
            "A=1",
            "export A=1",
            "",
            " \n ",
            "a ;; b",
            "~/x",
            "! a",
            "{ a; }",
            "cd",
            "cd a b",
            "source x",
        ] {
            let error = CheckCommand::parse(command).unwrap_err();
            assert!(error.contains("into a script"), "{command}: {error}");
        }
    }
}
