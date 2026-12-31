//! From the text of a pattern to a tree. What it does not know is an error, never a guess.

#![forbid(unsafe_code)]

use super::{
    PatternError,
    class::{Class, Item, Set},
};
use std::{iter::Peekable, str::CharIndices};

/// Groups in groups. Everything that walks the tree calls itself once per level.
const MAX_DEPTH: usize = 64;
const MAX_REPEAT: u32 = 1000;

/// What must be true between two characters.
#[derive(Clone, Copy, Debug)]
pub(super) enum Assert {
    TextStart,
    TextEnd,
    LineStart,
    LineEnd,
    WordEdge,
    NoWordEdge,
}

#[derive(Clone, Debug)]
pub(super) enum Node {
    Set(Set),
    Cat(Vec<Self>),
    Alt(Vec<Self>),
    Repeat {
        node: Box<Self>,
        min: u32,
        max: Option<u32>,
    },
    Assert(Assert),
    /// Index into [`Tree::looks`], and whether it must not match.
    Look(usize, bool),
}

impl Node {
    /// It matches nothing but the empty text, as `()` and `a{0}` do.
    pub(super) fn is_empty(&self) -> bool {
        matches!(self, Self::Cat(nodes) if nodes.is_empty())
    }
}

/// The body of a lookaround.
#[derive(Clone, Debug)]
pub(super) struct Look {
    pub(super) node: Node,
    pub(super) behind: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Tree {
    pub(super) root: Node,
    /// Inner ones come before those that contain them.
    pub(super) looks: Vec<Look>,
}

#[derive(Clone, Copy, Default)]
struct Flags {
    ignore_case: bool,
    multi_line: bool,
    dot_all: bool,
}

struct Parser<'p> {
    pattern: &'p str,
    rest: Peekable<CharIndices<'p>>,
    flags: Flags,
    depth: usize,
    looks: Vec<Look>,
}

type Parsed<T> = Result<T, PatternError>;

pub(super) fn parse(pattern: &str) -> Parsed<Tree> {
    let mut parser = Parser {
        pattern,
        rest: pattern.char_indices().peekable(),
        flags: Flags::default(),
        depth: 0,
        looks: Vec::new(),
    };
    let root = parser.alternatives()?;
    if parser.peek().is_some() {
        return parser.fail("unmatched )");
    }
    Ok(Tree {
        root,
        looks: parser.looks,
    })
}

impl Parser<'_> {
    fn fail<T>(&mut self, what: impl Into<String>) -> Parsed<T> {
        let at = self.rest.peek().map_or(self.pattern.len(), |&(at, _)| at);
        Err(PatternError::new(what, Some(at)))
    }

    fn peek(&mut self) -> Option<char> {
        self.rest.peek().map(|&(_, c)| c)
    }

    fn next(&mut self) -> Option<char> {
        self.rest.next().map(|(_, c)| c)
    }

    fn eat(&mut self, want: char) -> bool {
        self.rest.next_if(|&(_, c)| c == want).is_some()
    }

    /// What has not been read yet.
    fn ahead(&self) -> &str {
        let mut rest = self.rest.clone();
        let at = rest.peek().map_or(self.pattern.len(), |&(at, _)| at);
        self.pattern.get(at..).unwrap_or_default()
    }

    fn eat_all(&mut self, want: &str) -> bool {
        let found = self.ahead().starts_with(want);
        if found {
            want.chars().for_each(|_| {
                self.next();
            });
        }
        found
    }

    fn alternatives(&mut self) -> Parsed<Node> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return self.fail("groups are nested too deeply");
        }
        let first = self.sequence()?;
        if self.peek() != Some('|') {
            self.depth -= 1;
            return Ok(first);
        }
        let mut branches = vec![first];
        while self.eat('|') {
            branches.push(self.sequence()?);
        }
        self.depth -= 1;
        Ok(Node::Alt(branches))
    }

    fn sequence(&mut self) -> Parsed<Node> {
        let mut nodes = Vec::new();
        while let Some(c) = self.peek().filter(|c| !matches!(c, '|' | ')')) {
            if let Some(atom) = self.atom(c)? {
                let node = self.repeated(atom)?;
                if !node.is_empty() {
                    nodes.push(node);
                }
            }
        }
        Ok(Node::Cat(nodes))
    }

    /// `None` for `(?i)`, which matches nothing by itself.
    fn atom(&mut self, c: char) -> Parsed<Option<Node>> {
        if matches!(c, '*' | '+' | '?') {
            return self.fail("nothing to repeat");
        }
        self.next();
        let flags = self.flags;
        Ok(Some(match c {
            '(' => return self.group(),
            '[' => Node::Set(self.class()?),
            '.' if flags.dot_all => Node::Set(Set::new(Vec::new(), true, false)),
            '.' => Node::Set(Set::new(vec![Item::Range('\n', '\n')], true, false)),
            '^' if flags.multi_line => Node::Assert(Assert::LineStart),
            '^' => Node::Assert(Assert::TextStart),
            '$' if flags.multi_line => Node::Assert(Assert::LineEnd),
            '$' => Node::Assert(Assert::TextEnd),
            '\\' => self.escaped()?,
            c => Node::Set(Set::literal(c, flags.ignore_case)),
        }))
    }

    fn escaped(&mut self) -> Parsed<Node> {
        let assert = match self.peek() {
            Some('b') => Assert::WordEdge,
            Some('B') => Assert::NoWordEdge,
            Some('A') => Assert::TextStart,
            Some('z') => Assert::TextEnd,
            _ => {
                let item = self.escape()?;
                return Ok(Node::Set(Set::new(
                    vec![item],
                    false,
                    self.flags.ignore_case,
                )));
            }
        };
        self.next();
        Ok(Node::Assert(assert))
    }

    /// The part after a backslash, in a class or outside.
    fn escape(&mut self) -> Parsed<Item> {
        let Some(c) = self.next() else {
            return self.fail("nothing after the backslash");
        };
        let literal = match c {
            'd' | 'D' => return Ok(Item::Class(Class::Digit, c == 'd')),
            's' | 'S' => return Ok(Item::Class(Class::Space, c == 's')),
            'w' | 'W' => return Ok(Item::Class(Class::Word, c == 'w')),
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            '0' => '\0',
            'x' => self.hex(2)?,
            'u' => self.hex(4)?,
            '1'..='9' | 'k' => return self.fail("back-references are not supported"),
            c if c.is_ascii_alphanumeric() => {
                return self.fail(format!("\\{c} is not supported"));
            }
            c => c,
        };
        Ok(Item::Range(literal, literal))
    }

    fn hex(&mut self, digits: usize) -> Parsed<char> {
        let mut code = 0;
        for _ in 0..digits {
            let Some(digit) = self.next().and_then(|c| c.to_digit(16)) else {
                return self.fail(format!("expected {digits} hexadecimal digits"));
            };
            code = code * 16 + digit;
        }
        match char::from_u32(code) {
            Some(c) => Ok(c),
            None => self.fail("not a character"),
        }
    }

    fn class(&mut self) -> Parsed<Set> {
        let negated = self.eat('^');
        let mut items = Vec::new();
        loop {
            let low = match self.next() {
                None => return self.fail("missing ]"),
                Some(']') if !items.is_empty() => break,
                Some('[') if self.ahead().starts_with(':') => {
                    return self.fail("[:name:] is not supported");
                }
                Some('\\') => self.escape()?,
                Some(c) => Item::Range(c, c),
            };
            let is_range = self.peek() == Some('-') && !self.ahead().starts_with("-]");
            items.push(if is_range { self.range(low)? } else { low });
        }
        Ok(Set::new(items, negated, self.flags.ignore_case))
    }

    fn range(&mut self, low: Item) -> Parsed<Item> {
        self.next();
        let high = match self.next() {
            Some('\\') => self.escape()?,
            Some(c) => Item::Range(c, c),
            None => return self.fail("missing ]"),
        };
        match (low, high) {
            (Item::Range(low, _), Item::Range(high, _)) if low <= high => {
                Ok(Item::Range(low, high))
            }
            _ => self.fail("not a range of characters"),
        }
    }

    fn group(&mut self) -> Parsed<Option<Node>> {
        let outer = self.flags;
        let look = [
            ("?=", false, false),
            ("?!", false, true),
            ("?<=", true, false),
            ("?<!", true, true),
        ];
        for (opening, behind, negative) in look {
            if self.eat_all(opening) {
                let node = self.body(outer)?;
                self.looks.push(Look { node, behind });
                return Ok(Some(Node::Look(self.looks.len() - 1, negative)));
            }
        }
        if self.eat_all("?P<") || self.eat_all("?<") {
            // Nothing refers to groups, so a name is only for the reader.
            while self.peek().is_some_and(super::class::is_word) {
                self.next();
            }
            if !self.eat('>') {
                return self.fail("missing > after the name of the group");
            }
        } else if self.eat('?') && !self.set_flags()? {
            return Ok(None);
        }
        self.body(outer).map(Some)
    }

    fn body(&mut self, outer: Flags) -> Parsed<Node> {
        let node = self.alternatives()?;
        self.flags = outer;
        if self.eat(')') {
            Ok(node)
        } else {
            self.fail("missing )")
        }
    }

    /// `i-s:` in `(?i-s:...)`. False for `(?i)`, which has no body and applies to what follows.
    fn set_flags(&mut self) -> Parsed<bool> {
        let mut on = true;
        loop {
            match self.next() {
                Some(':') => return Ok(true),
                Some(')') => return Ok(false),
                Some('-') if on => on = false,
                Some('i') => self.flags.ignore_case = on,
                Some('m') => self.flags.multi_line = on,
                Some('s') => self.flags.dot_all = on,
                Some(c) => return self.fail(format!("(?{c} is not supported")),
                None => return self.fail("missing )"),
            }
        }
    }

    fn repeated(&mut self, atom: Node) -> Parsed<Node> {
        let (min, max) = match self.peek() {
            Some('*') => (0, None),
            Some('+') => (1, None),
            Some('?') => (0, Some(1)),
            Some('{') => match self.counts()? {
                Some(counts) => counts,
                None => return Ok(atom),
            },
            _ => return Ok(atom),
        };
        // The sign, or the brace that `counts` stopped at.
        self.next();
        if matches!(atom, Node::Assert(_) | Node::Look(..)) || atom.is_empty() {
            return self.fail("nothing to repeat");
        }
        // Lazy or greedy, the answer to "does it match" is the same.
        self.eat('?');
        let is_count = self.peek() == Some('{') && self.counts()?.is_some();
        if is_count || matches!(self.peek(), Some('*' | '+' | '?')) {
            return self.fail("repeats a repetition, use a group");
        }
        if max == Some(0) {
            return Ok(Node::Cat(Vec::new()));
        }
        Ok(Node::Repeat {
            node: Box::new(atom),
            min,
            max,
        })
    }

    /// `{2}`, `{2,}` or `{2,5}`, up to the closing brace. Any other brace is a plain character.
    fn counts(&mut self) -> Parsed<Option<(u32, Option<u32>)>> {
        // Only as far as it can be a count. Looking for the brace in all of the rest, once for each
        // `{`, would take the square of the length.
        let ahead = self.ahead().get(1..).unwrap_or_default();
        let is_part = |c: char| c.is_ascii_digit() || c == ',';
        let length = ahead.find(|c| !is_part(c)).unwrap_or(ahead.len());
        let Some((inside, true)) = ahead
            .split_at_checked(length)
            .map(|(inside, after)| (inside, after.starts_with('}')))
        else {
            return Ok(None);
        };
        let (low, high) = inside.split_once(',').unwrap_or((inside, inside));
        let is_number = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
        if low.is_empty() || !is_number(low) || !is_number(high) {
            return Ok(None);
        }
        let number = |s: &str| s.parse().ok().filter(|n| *n <= MAX_REPEAT);
        let min = number(low);
        let max = (!high.is_empty()).then(|| number(high));
        let (Some(min), None | Some(Some(_))) = (min, max) else {
            return self.fail(format!("a repetition can have at most {MAX_REPEAT} rounds"));
        };
        let max = max.flatten();
        if max.is_some_and(|max| max < min) {
            return self.fail("the repetition ends before it starts");
        }
        // Both braces are ASCII, and so is all that is between them.
        (0..=length).for_each(|_| {
            self.next();
        });
        Ok(Some((min, max)))
    }
}
