//! Commands: separators, pipelines and groups.

#![forbid(unsafe_code)]

use super::{
    Command, Flow, Redirect, Word,
    launch::launch,
    redirect::Pending,
    state::{Mark, State, Value},
};
use std::{ops::Range, rc::Rc};

/// Reads `text` and adds its commands to the state. `input` is what arrives on standard input.
pub(super) fn read(text: &str, state: &mut State, input: Range<usize>) {
    if state.reread(text.len()) && state.descend() {
        Lexer { text, at: 0, state }.list(End::Text, input);
        state.ascend();
    }
}

pub(super) struct Lexer<'t, 's> {
    pub(super) text: &'t str,
    pub(super) at: usize,
    pub(super) state: &'s mut State,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    Text,
    Parenthesis,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// `( ... )`, which has variables and a folder of its own.
    Subshell,
    /// `(( ... ))`, where `<<` is a shift.
    Arithmetic,
    /// `{ ... }`, `if ... fi`, `for ... done`.
    Block,
    /// `case ... esac`, where `)` ends a pattern.
    Case,
}

pub(super) struct Group {
    pub(super) kind: Kind,
    mark: Option<Mark>,
    /// The pipeline that the group is a part of.
    pipe: Pipe,
}

/// Where the current command gets its input from.
#[derive(Clone)]
struct Pipe {
    /// The first command of the pipeline.
    start: usize,
    /// There was a `|` since then.
    is_open: bool,
    /// What the group or script around it reads.
    outer: Range<usize>,
}

impl Pipe {
    fn input(&self, now: usize) -> Range<usize> {
        if self.is_open {
            self.start..now
        } else {
            self.outer.clone()
        }
    }
}

/// What has been read of the current command.
#[derive(Default)]
pub(super) struct Draft {
    pub(super) words: Vec<Word>,
    pub(super) redirects: Vec<Redirect>,
    pub(super) stdin: Vec<Rc<str>>,
    /// The commands in `<<< "$(...)"`.
    pub(super) fed_by: Range<usize>,
    /// `case x in` and the patterns of a case.
    is_pattern: bool,
    /// A group has just ended here, as in `(a; b) | c`.
    is_group: bool,
}

impl Draft {
    fn is_empty(&self) -> bool {
        self.words.is_empty() && self.redirects.is_empty() && self.stdin.is_empty()
    }
}

pub(super) struct Frame {
    pub(super) draft: Draft,
    pub(super) groups: Vec<Group>,
    pipe: Pipe,
    pub(super) pending: Vec<Pending>,
    pub(super) unclosed: usize,
}

impl<'t> Lexer<'t, '_> {
    pub(super) fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    pub(super) fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at += c.len_utf8();
        Some(c)
    }

    pub(super) fn eat(&mut self, token: &str) -> bool {
        let found = self.rest().starts_with(token);
        if found {
            self.at += token.len();
        }
        found
    }

    pub(super) fn rest(&self) -> &'t str {
        self.text.get(self.at..).unwrap_or_default()
    }

    pub(super) fn since(&self, start: usize) -> &'t str {
        self.text.get(start..self.at).unwrap_or_default()
    }

    /// The name of a variable, which may be empty.
    pub(super) fn name(&mut self) -> &'t str {
        let rest = self.rest();
        let is_part = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let length = rest.find(|c| !is_part(c)).unwrap_or(rest.len());
        let name = rest.get(..length).unwrap_or_default();
        if name.starts_with(|c: char| c.is_ascii_digit()) {
            return "";
        }
        self.at += length;
        name
    }

    /// The rest of `$(...)`. Returns the commands in it.
    pub(super) fn substitution(&mut self) -> Range<usize> {
        let start = self.state.commands.len();
        if self.state.descend() {
            let mark = self.state.mark();
            self.list(End::Parenthesis, 0..0);
            self.state.restore(mark);
            self.state.ascend();
        }
        start..self.state.commands.len()
    }

    /// The rest of `` `...` ``.
    pub(super) fn backquotes(&mut self) -> Range<usize> {
        let mut inside = String::new();
        while let Some(c) = self.bump().filter(|c| *c != '`') {
            match self.peek() {
                Some(next @ ('`' | '\\' | '$')) if c == '\\' => {
                    self.bump();
                    inside.push(next);
                }
                _ => inside.push(c),
            }
        }
        let start = self.state.commands.len();
        let mark = self.state.mark();
        read(&inside, self.state, 0..0);
        self.state.restore(mark);
        start..self.state.commands.len()
    }

    fn list(&mut self, end: End, input: Range<usize>) {
        let mut frame = Frame {
            draft: Draft::default(),
            groups: Vec::new(),
            pipe: Pipe {
                start: self.state.commands.len(),
                is_open: false,
                outer: input,
            },
            pending: Vec::new(),
            unclosed: 0,
        };
        // `$((1 << 2))` calculates, `$((a; b) | c)` runs commands. Both are read as commands.
        if end == End::Parenthesis && self.eat("(") {
            self.enter(&mut frame, Kind::Arithmetic);
        }
        // What is too complex is blocked, whatever else there is.
        while let Some(c) = self.peek().filter(|_| !self.state.too_complex) {
            match c {
                ' ' | '\t' | '\r' => {
                    self.bump();
                }
                '\\' if self.eat("\\\n") => {}
                '#' => {
                    let rest = self.rest();
                    self.at += rest.find('\n').unwrap_or(rest.len());
                }
                '\n' => {
                    self.bump();
                    self.finish(&mut frame, false);
                    self.here_documents(&mut frame);
                }
                '&' if self.eat("&>>") || self.eat("&>") => {
                    self.redirect(&mut frame, Flow::Write);
                }
                ';' | '&' => {
                    self.bump();
                    self.finish(&mut frame, false);
                }
                '|' => {
                    let is_pipe = !self.eat("||");
                    if is_pipe && !self.eat("|&") {
                        self.bump();
                    }
                    self.finish(&mut frame, is_pipe);
                }
                '(' => self.open_parenthesis(&mut frame),
                ')' => {
                    self.bump();
                    if frame.groups.is_empty() && end == End::Parenthesis {
                        break;
                    }
                    self.close_parenthesis(&mut frame);
                }
                '<' | '>' => self.angle(&mut frame),
                _ => self.plain_word(&mut frame),
            }
        }
        self.finish(&mut frame, false);
        self.here_documents(&mut frame);
        // Whatever is still open ends here too, the first one last.
        while let Some(group) = frame.groups.pop() {
            self.leave(&mut frame, group);
        }
    }

    fn open_parenthesis(&mut self, frame: &mut Frame) {
        // `name()` defines a function, whose body comes next.
        if !frame.draft.is_empty() {
            self.finish(frame, false);
        }
        if self.eat("((") {
            self.enter(frame, Kind::Arithmetic);
            self.enter(frame, Kind::Arithmetic);
        } else {
            self.bump();
            self.enter(frame, Kind::Subshell);
        }
    }

    fn close_parenthesis(&mut self, frame: &mut Frame) {
        if frame.groups.last().is_some_and(|g| g.kind == Kind::Case) {
            frame.draft.is_pattern = true;
        }
        self.finish(frame, false);
        let is_group = |group: &mut Group| matches!(group.kind, Kind::Subshell | Kind::Arithmetic);
        if let Some(group) = frame.groups.pop_if(is_group) {
            self.leave(frame, group);
        }
    }

    fn enter(&mut self, frame: &mut Frame, kind: Kind) {
        let now = self.state.commands.len();
        let inside = Pipe {
            start: now,
            is_open: false,
            outer: frame.pipe.input(now),
        };
        frame.groups.push(Group {
            kind,
            mark: (kind == Kind::Subshell).then(|| self.state.mark()),
            pipe: std::mem::replace(&mut frame.pipe, inside),
        });
    }

    fn leave(&mut self, frame: &mut Frame, group: Group) {
        frame.pipe = group.pipe;
        frame.draft.is_group = true;
        if let Some(mark) = group.mark {
            self.state.restore(mark);
        }
    }

    fn plain_word(&mut self, frame: &mut Frame) {
        let start = self.at;
        let words = self.word();
        let source = self.since(start);
        if source.is_empty() {
            // Nothing that starts a word, and nothing that `list` knows. Never stand still.
            self.bump();
            return;
        }
        let is_first = frame.draft.words.is_empty() && frame.draft.redirects.is_empty();
        if is_first && self.keyword(frame, source) {
            return;
        }
        if source.bytes().all(|b| b.is_ascii_digit()) && matches!(self.peek(), Some('<' | '>')) {
            // `2>`
            return;
        }
        let is_array = words.len() == 1
            && self.peek() == Some('(')
            && words
                .first()
                .and_then(Word::assignment)
                .is_some_and(|(_, value)| value.is_empty());
        if is_array {
            return self.array(&words);
        }
        frame.draft.words.extend(words);
    }

    /// `name=(a b c)`.
    fn array(&mut self, words: &[Word]) {
        self.bump();
        let mut items = Vec::new();
        while let Some(c) = self.peek().filter(|c| *c != ')') {
            let word = self.word();
            if word.is_empty() && !matches!(c, '\'' | '"' | '$' | '`' | '\\') {
                self.bump();
            }
            items.extend(word.into_iter().map(|word| word.text));
        }
        self.bump();
        if let Some((name, _)) = words.first().and_then(Word::assignment) {
            self.state.assign(name, Value::List(items.join(" ").into()));
        }
    }

    /// Words that only have a meaning at the start of a command. True if it was one.
    fn keyword(&mut self, frame: &mut Frame, word: &str) -> bool {
        match word {
            "{" | "if" | "while" | "until" => self.enter(frame, Kind::Block),
            "}" | "fi" | "done" => self.close(frame, Kind::Block),
            "case" => {
                self.enter(frame, Kind::Case);
                frame.draft.is_pattern = true;
            }
            "esac" => self.close(frame, Kind::Case),
            "for" | "select" => {
                self.enter(frame, Kind::Block);
                self.loop_variable();
            }
            "then" | "elif" | "else" | "do" | "!" | "coproc" => {}
            "time" => {
                self.eat(" -p");
            }
            "function" => {
                self.eat(" ");
                self.word();
            }
            _ => return false,
        }
        true
    }

    /// Without `)`, a group can also be closed by a keyword.
    fn close(&mut self, frame: &mut Frame, kind: Kind) {
        if let Some(group) = frame.groups.pop_if(|group| group.kind == kind) {
            self.leave(frame, group);
        }
    }

    /// `x in a b c` after `for`. The variable stands for all values at once.
    fn loop_variable(&mut self) {
        let mut words = Vec::new();
        while let Some(c) = self.peek().filter(|c| !matches!(c, ';' | '\n' | '(' | ')')) {
            if matches!(c, ' ' | '\t' | '<' | '>' | '|' | '&' | '\r') {
                self.bump();
            } else {
                words.extend(self.word());
            }
        }
        let mut words = words.into_iter();
        let name = words.next();
        if let (Some(name), Some("in")) = (name, words.next().as_ref().map(|w| w.text.as_str())) {
            let words: Vec<_> = words.collect();
            let value = if words.iter().any(Word::is_computed) {
                Value::Unknown
            } else {
                let texts: Vec<_> = words.into_iter().map(|word| word.text).collect();
                Value::List(texts.join(" ").into())
            };
            self.state.assign(&name.text, value);
        }
    }

    /// The current command is complete. `is_pipe` says that the next one reads its output.
    fn finish(&mut self, frame: &mut Frame, is_pipe: bool) {
        let draft = std::mem::take(&mut frame.draft);
        let is_blank = draft.is_empty() && !draft.is_group;
        let owner = self.state.commands.len();
        if !draft.is_pattern {
            let input = frame.pipe.input(owner);
            self.add(draft, input);
        }
        let has_owner = self.state.commands.len() > owner;
        for pending in &mut frame.pending {
            pending.owner = pending.owner.or(has_owner.then_some(owner));
        }
        if is_pipe {
            frame.pipe.is_open = true;
        } else if !(is_blank && frame.pipe.is_open) {
            // After `a |`, the pipeline goes on in the next line.
            frame.pipe.start = self.state.commands.len();
            frame.pipe.is_open = false;
        }
    }

    fn add(&mut self, draft: Draft, input: Range<usize>) {
        let Draft {
            mut words,
            redirects,
            stdin,
            fed_by,
            ..
        } = draft;
        let is_assignment = |word: &Word| word.assignment().is_some();
        let count = words.iter().take_while(|w| is_assignment(w)).count();
        let rest = words.split_off(count);
        let computed = words.iter().filter(|word| word.is_computed());
        let assigned = computed.map(|word| word.runs.clone());
        self.state.assigned.extend(assigned);
        let runs_nothing = rest.is_empty() && redirects.is_empty() && stdin.is_empty();
        if runs_nothing {
            for word in &words {
                self.assign(word);
            }
            return;
        }
        let program = rest.first().map_or("", |word| word.text.as_str());
        if matches!(
            program,
            "export" | "declare" | "local" | "readonly" | "typeset"
        ) {
            for word in &rest {
                self.assign(word);
            }
        }
        let command = Command {
            words: rest,
            redirects,
            stdin,
            input: if fed_by.is_empty() { input } else { fed_by },
            ..Command::default()
        };
        launch(self.state, command);
    }

    fn assign(&mut self, word: &Word) {
        let Some((name, value)) = word.assignment() else {
            return;
        };
        let is_known = !word.is_computed() && word.unknown.is_empty();
        let value = if is_known {
            Value::Text(value.into())
        } else {
            Value::Unknown
        };
        self.state.assign(name, value);
    }
}
