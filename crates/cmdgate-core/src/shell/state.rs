//! What a shell remembers from one command to the next, and the limits on all of it.

#![forbid(unsafe_code)]

use super::{Command, Script};
use std::{ops::Range, rc::Rc};

/// Shells in shells, and `$(...)` in `$(...)`.
const MAX_DEPTH: usize = 16;
/// Variables can hold each other, so a short text could grow without end.
const MAX_EXPANSION: usize = 256 * 1024;
/// Text that is read again because a shell is started on it.
const MAX_REREAD: usize = 1024 * 1024;
/// How many variables back a name is looked for.
const MAX_VARIABLES: usize = 256;
/// Beyond any real path.
const MAX_FOLDER: usize = 1024;

/// The value of a variable.
#[derive(Clone, Debug)]
pub(super) enum Value {
    Text(Rc<str>),
    /// One word after the other, as in `for x in a b` and `x=(a b)`.
    List(Rc<str>),
    /// Set, but nobody here knows to what: `x=$(date)`.
    Unknown,
}

pub(super) struct State {
    pub(super) commands: Vec<Command>,
    pub(super) assigned: Vec<Range<usize>>,
    pub(super) cwd: Option<Rc<str>>,
    variables: Vec<(String, Value)>,
    depth: usize,
    expansion: usize,
    reread: usize,
    pub(super) too_complex: bool,
}

/// What a subshell must put back when it ends.
pub(super) struct Mark {
    cwd: Option<Rc<str>>,
    variables: usize,
}

impl State {
    pub(super) fn new(size: usize, cwd: Option<&str>) -> Self {
        Self {
            commands: Vec::new(),
            assigned: Vec::new(),
            cwd: cwd.map(Rc::from),
            variables: Vec::new(),
            depth: 0,
            expansion: MAX_EXPANSION,
            reread: MAX_REREAD.max(size.saturating_mul(4)),
            too_complex: false,
        }
    }

    pub(super) fn finish(self) -> Script {
        Script {
            commands: self.commands,
            assigned: self.assigned,
            too_complex: self.too_complex,
        }
    }

    pub(super) fn give_up(&mut self) {
        self.too_complex = true;
    }

    /// Enters a nested command. False if there are too many, and then it must be left out.
    pub(super) fn descend(&mut self) -> bool {
        if self.depth == MAX_DEPTH {
            self.give_up();
            return false;
        }
        self.depth += 1;
        true
    }

    pub(super) fn ascend(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    /// Whether there is room to read `size` more bytes.
    pub(super) fn reread(&mut self, size: usize) -> bool {
        cap(&mut self.reread, size) || {
            self.give_up();
            false
        }
    }

    pub(super) fn mark(&self) -> Mark {
        Mark {
            cwd: self.cwd.clone(),
            variables: self.variables.len(),
        }
    }

    pub(super) fn restore(&mut self, mark: Mark) {
        self.cwd = mark.cwd;
        self.variables.truncate(mark.variables);
    }

    pub(super) fn assign(&mut self, name: &str, value: Value) {
        self.variables.push((name.to_owned(), value));
    }

    /// The value, if the command line itself has set the variable. Pays for its length.
    pub(super) fn value(&mut self, name: &str) -> Option<Value> {
        let mut recent = self.variables.iter().rev().take(MAX_VARIABLES);
        let Some((_, value)) = recent.find(|(known, _)| known == name) else {
            if self.variables.len() > MAX_VARIABLES {
                // It may have been set before those, and then the shell knows its value.
                self.give_up();
            }
            return None;
        };
        let value = value.clone();
        if let Value::Text(text) | Value::List(text) = &value
            && !self.expand(text.len())
        {
            return Some(Value::Unknown);
        }
        Some(value)
    }

    /// Whether the text may grow by `size` more bytes.
    pub(super) fn expand(&mut self, size: usize) -> bool {
        cap(&mut self.expansion, size) || {
            self.give_up();
            false
        }
    }

    /// `cd folder`. `None` if nobody knows where that is.
    pub(super) fn enter(&mut self, folder: Option<&str>) {
        self.cwd = folder.and_then(|folder| {
            let start = if folder.starts_with(['/', '~']) {
                ""
            } else {
                let cwd = self.cwd.as_deref();
                cwd.filter(|cwd| cwd.starts_with(['/', '~']))?
            };
            Some(join(start, folder).into())
        });
        if self.cwd.take_if(|cwd| cwd.len() > MAX_FOLDER).is_some() {
            self.give_up();
        }
    }
}

/// Follows `path` from the folder `start`, without the `.` and `..` that would pile up when a script
/// goes back and forth.
fn join(start: &str, path: &str) -> String {
    let mut folder = String::new();
    for part in start.split('/').chain(path.split('/')) {
        let is_first = folder.is_empty();
        match (part, folder.rsplit_once('/')) {
            ("" | ".", _) => {}
            // Above `~` is a folder that has no other name here.
            ("..", None) if !is_first => folder.push_str("/.."),
            ("..", Some((_, ".."))) => folder.push_str("/.."),
            ("..", above) => {
                let length = above.map_or(0, |(above, _)| above.len());
                folder.truncate(length);
            }
            (part, _) if is_first && part.starts_with('~') => folder.push_str(part),
            (part, _) => folder.extend(["/", part]),
        }
    }
    if folder.is_empty() {
        folder.push('/');
    }
    folder
}

/// Takes `size` out of what is left. False if that is not enough.
fn cap(left: &mut usize, size: usize) -> bool {
    match left.checked_sub(size) {
        Some(rest) => {
            *left = rest;
            true
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_do_not_grow_when_a_script_goes_back() {
        for (start, path, want) in [
            ("/work", "a", "/work/a"),
            ("/work", ".", "/work"),
            ("/work", "./a//b/", "/work/a/b"),
            ("/work/a", "../b", "/work/b"),
            ("/work", "../..", "/"),
            ("/", "a", "/a"),
            ("", "/x/../y", "/y"),
            ("", "~", "~"),
            ("", "~/a", "~/a"),
            ("~/a", "..", "~"),
            ("~", "..", "~/.."),
            ("~/..", "../b", "~/../../b"),
            ("~/../b", "..", "~/.."),
            ("~", "a~", "~/a~"),
        ] {
            assert_eq!(join(start, path), want, "{start} {path}");
        }
    }

    #[test]
    fn what_is_forgotten_is_reported() {
        let mut state = State::new(0, Some("/work"));
        state.assign("X", Value::Unknown);
        for i in 0..MAX_VARIABLES {
            assert!(state.value("X").is_some() && !state.too_complex, "{i}");
            state.assign("Y", Value::Unknown);
        }
        assert!(state.value("Y").is_some() && !state.too_complex);
        assert!(state.value("X").is_none() && state.too_complex);
        let mut state = State::new(0, Some("/work"));
        state.enter(Some(&"a/".repeat(MAX_FOLDER)));
        assert!(state.cwd.is_none() && state.too_complex);
    }
}
