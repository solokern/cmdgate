//! Regular expressions with lookaround that cannot be slow.
//!
//! Every search takes at most (size of the pattern) x (length of the text) steps. There is no
//! backtracking: all alternatives advance together, and each lookaround is answered from a table
//! that one pass over the text fills in. So neither a careless pattern nor a hostile text can make
//! a search explode, and a [`Budget`] bounds the time on top.
//!
//! Supported: literals, `.`, `[...]`, `\d \s \w \b` and their opposites, `^ $ \A \z`, groups,
//! `|`, `* + ? {m,n}`, `(?=) (?!) (?<=) (?<!)` of any width, and the flags `i`, `m` and `s`.
//! Anything else is an error. Lazy quantifiers are accepted and change nothing, because the only
//! question is whether there is a match.

#![forbid(unsafe_code)]

mod class;
mod exec;
mod parse;
mod program;
#[cfg(test)]
mod tests;

use exec::{Search, Then};
use parse::Tree;
use program::{Direction, Program};
use std::{
    fmt,
    ops::Range,
    time::{Duration, Instant},
};

/// A compiled pattern.
///
/// ```
/// use cmdgate_core::Regex;
///
/// let regex = Regex::new(r"^git push(?!.*--dry-run)")?;
/// assert!(regex.is_match("git push origin feature"));
/// assert!(!regex.is_match("git push --dry-run"));
/// # Ok::<(), cmdgate_core::PatternError>(())
/// ```
#[derive(Clone, Debug)]
pub struct Regex {
    pattern: String,
    main: Program,
    looks: Vec<Program>,
    size: usize,
}

/// Why a pattern cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternError {
    what: String,
    at: Option<usize>,
}

impl PatternError {
    fn new(what: impl Into<String>, at: Option<usize>) -> Self {
        let what = what.into();
        Self { what, at }
    }
}

impl fmt::Display for PatternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.at {
            Some(at) => write!(f, "{} at byte {at}", self.what),
            None => f.write_str(&self.what),
        }
    }
}

impl std::error::Error for PatternError {}

/// A search was given up because the time for it had run out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exhausted;

impl fmt::Display for Exhausted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the time for matching has run out")
    }
}

impl std::error::Error for Exhausted {}

/// How long a group of searches may take together. The clock starts with the first search.
#[derive(Clone, Debug)]
pub struct Budget {
    limit: Option<Duration>,
    started: Option<Instant>,
}

impl Budget {
    /// Steps between two looks at the clock, some 50 microseconds.
    const CHECK_EVERY: usize = 8 * 1024;

    /// As long as it takes, which is still linear.
    #[must_use]
    pub const fn unlimited() -> Self {
        Self {
            limit: None,
            started: None,
        }
    }

    /// Gives up after `limit`.
    #[must_use]
    pub const fn new(limit: Duration) -> Self {
        Self {
            limit: Some(limit),
            started: None,
        }
    }

    fn start(&mut self) -> Result<(), Exhausted> {
        if self.limit.is_some() && self.started.is_none() {
            self.started = Some(Instant::now());
            return Ok(());
        }
        self.check()
    }

    fn spend(&mut self, steps: usize) -> Result<(), Exhausted> {
        if steps < Self::CHECK_EVERY {
            return Ok(());
        }
        self.check()
    }

    fn check(&self) -> Result<(), Exhausted> {
        match (self.limit, self.started) {
            (Some(limit), Some(started)) if started.elapsed() >= limit => Err(Exhausted),
            _ => Ok(()),
        }
    }
}

/// Instructions that a pattern may compile to. `(\w{1,1000}){1,1000}` would need a million.
const DEFAULT_SIZE: usize = 10_000;

impl Regex {
    /// Compiles a pattern.
    ///
    /// # Errors
    ///
    /// If the pattern is malformed, uses something that is not supported, or is too large.
    pub fn new(pattern: &str) -> Result<Self, PatternError> {
        Self::with_size(pattern, DEFAULT_SIZE)
    }

    /// Compiles a pattern to at most `size` instructions, each of which costs a step per character.
    ///
    /// # Errors
    ///
    /// As [`Regex::new`].
    pub fn with_size(pattern: &str, size: usize) -> Result<Self, PatternError> {
        let Tree { root, looks } = parse::parse(pattern)?;
        let mut left = size;
        let mut compile = |node, direction| {
            let program = Program::new(node, direction, left)?;
            left = left.saturating_sub(program.insts.len());
            Ok(program)
        };
        let main = compile(&root, Direction::Forward)?;
        let looks = looks.iter().map(|look| {
            let direction = if look.behind {
                Direction::Forward
            } else {
                Direction::Backward
            };
            compile(&look.node, direction)
        });
        let looks = looks.collect::<Result<_, _>>()?;
        Ok(Self {
            pattern: pattern.to_owned(),
            main,
            looks,
            size,
        })
    }

    /// The text it was compiled from.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.pattern
    }

    /// Whether the pattern matches anywhere in the text.
    #[must_use]
    pub fn is_match(&self, text: &str) -> bool {
        self.is_match_within(text, &mut Budget::unlimited()) == Ok(true)
    }

    /// Like [`Regex::is_match`], for patterns and texts that nobody has vouched for.
    ///
    /// # Errors
    ///
    /// If the budget runs out before there is an answer.
    pub fn is_match_within(&self, text: &str, budget: &mut Budget) -> Result<bool, Exhausted> {
        budget.start()?;
        let mut found = false;
        Search::new(self, text, budget).run(&self.main, None, |_| {
            found = true;
            Then::Stop
        })?;
        Ok(found)
    }

    /// The bytes of the first match, as long as it can be.
    #[must_use]
    pub fn find(&self, text: &str) -> Option<Range<usize>> {
        let tree = parse::parse(&self.pattern).ok()?;
        let backward = Program::new(&tree.root, Direction::Backward, self.size).ok()?;
        let mut budget = Budget::unlimited();
        let search = Search::new(self, text, &mut budget);
        let mut start = None;
        let first = search.run(&backward, None, |place| {
            start = Some(place);
            Then::GoOn
        });
        let mut end = None;
        let last = search.run(&self.main, Some(start?), |place| {
            end = Some(place);
            Then::GoOn
        });
        first.and(last).ok()?;
        Some(start?..end?)
    }
}
