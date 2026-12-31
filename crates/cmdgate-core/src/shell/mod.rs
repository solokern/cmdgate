//! Reads a shell command line the way a shell does, far enough to know what would run.
//!
//! The result is a flat list of commands with quotes removed: also those in `$(...)`, in
//! `sh -c '...'`, behind `sudo` or `xargs`, and in here-documents that a shell reads. Rules look at
//! that list, so `r\m "-rf" /`, `X=/; rm -rf $X` and `bash -c 'rm -rf /'` all look alike.
//!
//! It is not a shell. What only running the command could tell, such as the output of `$(...)`,
//! stays unknown. Every step is linear in the text, with limits on nesting and expansion.

#![forbid(unsafe_code)]

mod braces;
mod find;
mod launch;
mod lexer;
mod nested;
mod redirect;
mod state;
mod word;

pub(crate) use launch::options_end;
pub(crate) use nested::{SHELLS, is_interpreter, literals, runs_stdin};

use std::{ops::Range, rc::Rc};

/// All commands of one command line.
#[derive(Debug, Default)]
pub(crate) struct Script {
    pub(crate) commands: Vec<Command>,
    /// The commands whose output goes into a variable: `x=$(...)`.
    pub(crate) assigned: Vec<Range<usize>>,
    /// It is nested or expanded beyond the limits, so `commands` may be incomplete.
    pub(crate) too_complex: bool,
}

/// One program with its arguments.
#[derive(Clone, Debug, Default)]
pub(crate) struct Command {
    /// The program and its arguments. Empty for a lone redirection.
    pub(crate) words: Vec<Word>,
    pub(crate) redirects: Vec<Redirect>,
    /// Text that arrives on its standard input from here-documents and here-strings.
    pub(crate) stdin: Vec<Rc<str>>,
    /// Program text of an interpreter: `python -c`, or what it reads from a here-document.
    pub(crate) code: Vec<Rc<str>>,
    /// The commands whose output arrives on its standard input.
    pub(crate) input: Range<usize>,
    /// Where it runs, if that is known.
    pub(crate) cwd: Option<Rc<str>>,
    /// It only starts the command that comes next in the list: `sudo`, `xargs`.
    pub(crate) is_wrapper: bool,
    /// `find` runs it on everything below its folders.
    pub(crate) by_find: bool,
    /// It is a shell that executes what it reads from its standard input.
    pub(crate) runs_stdin: bool,
}

impl Command {
    /// The name of the program, without its folder and in lower case, because `/bin/RM` is `rm` on
    /// most Macs.
    pub(crate) fn program(&self) -> String {
        let text = self.words.first().map_or("", |word| word.text.as_str());
        let name = text.rsplit('/').next().unwrap_or_default();
        name.to_ascii_lowercase()
    }

    pub(crate) fn args(&self) -> &[Word] {
        self.words.get(1..).unwrap_or_default()
    }

    /// The command on one line, as rules and messages show it.
    pub(crate) fn text(&self) -> String {
        join(&self.words, |word| &word.text)
    }

    fn args_text(&self) -> String {
        join(self.args(), |word| &word.text)
    }

    /// The output of a plain `echo`.
    fn says(&self) -> Option<String> {
        let args = self.args();
        let is_plain = |word: &Word| word.unknown.is_empty() && !word.is_computed();
        let is_known = match self.program().as_str() {
            "echo" => args.iter().all(is_plain),
            "printf" => matches!(args, [word] if is_plain(word) && !word.text.contains('%')),
            _ => false,
        };
        let flags = args.iter().take_while(|word| word.text == "-n").count();
        let words = args.get(flags..).unwrap_or_default();
        (is_known && self.redirects.is_empty()).then(|| join(words, |word| &word.text))
    }

    /// The same as [`Command::text`] before variables were filled in, if there were any.
    pub(crate) fn raw_text(&self) -> Option<String> {
        let differs = self.words.iter().any(|word| word.raw.is_some());
        differs.then(|| join(&self.words, Word::raw))
    }

    /// It is the start of `[[ a && b ]]`, which goes on in the next command.
    pub(crate) fn opens_test(&self) -> bool {
        let is_start = |word: &Word| word.text == "[[" && !word.quoted;
        let is_end = |word: &Word| word.text == "]]";
        self.words.first().is_some_and(is_start) && !self.words.last().is_some_and(is_end)
    }

    /// The files that `<` puts on its standard input.
    pub(crate) fn reads(&self) -> impl Iterator<Item = &Word> {
        let reads = self.redirects.iter().filter(|r| r.flow == Flow::Read);
        reads.map(|redirect| &redirect.target)
    }

    /// The files that `>` writes to.
    pub(crate) fn writes(&self) -> impl Iterator<Item = &Word> {
        let writes = self.redirects.iter().filter(|r| r.flow == Flow::Write);
        writes.map(|redirect| &redirect.target)
    }
}

fn join<'w>(words: &'w [Word], text: impl Fn(&'w Word) -> &'w str) -> String {
    let mut line = String::new();
    for word in words {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(text(word));
    }
    line
}

/// One word after quotes, variables and escapes.
#[derive(Clone, Debug, Default)]
pub(crate) struct Word {
    pub(crate) text: String,
    /// With `$NAME` still in it. `None` if that makes no difference.
    raw: Option<String>,
    /// The variables that nobody here knows the value of. In `text` they are written `$NAME`.
    pub(crate) unknown: Vec<Variable>,
    /// The commands in its `$(...)`, `` `...` `` and `<(...)`.
    pub(crate) runs: Range<usize>,
    /// It has a `*`, `?` or `[` that a shell would expand.
    pub(crate) glob: bool,
    quoted: bool,
    /// The length of `NAME` in `NAME=value`.
    assigns: Option<usize>,
}

impl Word {
    pub(crate) fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    fn raw(&self) -> &str {
        self.raw.as_deref().unwrap_or(&self.text)
    }

    /// Part of it is the output of a command.
    pub(crate) fn is_computed(&self) -> bool {
        !self.runs.is_empty()
    }

    fn assignment(&self) -> Option<(&str, &str)> {
        let (name, value) = self.text.split_at_checked(self.assigns?)?;
        let value = value.strip_prefix('+').unwrap_or(value);
        Some((name, value.strip_prefix('=')?))
    }
}

/// A variable without a known value.
#[derive(Clone, Debug)]
pub(crate) struct Variable {
    pub(crate) name: String,
    /// Its place in the text of the word.
    pub(crate) at: Range<usize>,
    /// It cannot be empty: `${NAME:?}`, or it was set to something before.
    pub(crate) is_set: bool,
}

/// Which way the data goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Flow {
    Read,
    Write,
}

/// `< file`, `> file`, `2>> file`, `&> file`.
#[derive(Clone, Debug)]
pub(crate) struct Redirect {
    pub(crate) flow: Flow,
    pub(crate) target: Word,
}

/// Reads a command line that starts in the folder `cwd`.
pub(crate) fn read(text: &str, cwd: Option<&str>) -> Script {
    let mut state = state::State::new(text.len(), cwd);
    lexer::read(text, &mut state, 0..0);
    state.finish()
}

/// The same for a program that is started without a shell, as in `["rm", "-rf", "/"]`.
pub(crate) fn read_argv(argv: &[String], cwd: Option<&str>) -> Script {
    let size = argv.iter().map(String::len).sum();
    let mut state = state::State::new(size, cwd);
    let command = Command {
        words: argv.iter().map(Word::plain).collect(),
        ..Command::default()
    };
    launch::launch(&mut state, command);
    state.finish()
}

#[cfg(test)]
mod tests;
