//! Runs a program over a text. All alternatives advance together, one character at a time, so the
//! work is at most (instructions x characters) whatever the pattern looks like.

#![forbid(unsafe_code)]

use super::{
    Budget, Exhausted, Regex,
    class::is_word,
    parse::Assert,
    program::{Direction, Inst, Program},
};
use std::cell::{OnceCell, RefCell};

/// One bit per position of the text.
struct Bits(Vec<u64>);

impl Bits {
    fn new(length: usize) -> Self {
        Self(vec![0; length / 64 + 1])
    }

    fn set(&mut self, at: usize) {
        if let Some(word) = self.0.get_mut(at / 64) {
            *word |= 1 << (at % 64);
        }
    }

    fn get(&self, at: usize) -> bool {
        self.0.get(at / 64).is_some_and(|w| w >> (at % 64) & 1 == 1)
    }
}

/// A set of instructions that keeps the order in which they were added and empties in no time.
struct List {
    dense: Vec<usize>,
    sparse: Vec<usize>,
}

impl List {
    fn new(size: usize) -> Self {
        Self {
            dense: Vec::with_capacity(size),
            sparse: vec![0; size],
        }
    }

    /// False if it was there already.
    fn add(&mut self, inst: usize) -> bool {
        let Some(slot) = self.sparse.get_mut(inst) else {
            return false;
        };
        if self.dense.get(*slot) == Some(&inst) {
            return false;
        }
        *slot = self.dense.len();
        self.dense.push(inst);
        true
    }
}

/// A place between two characters.
#[derive(Clone, Copy)]
struct Place {
    at: usize,
    before: Option<char>,
    after: Option<char>,
}

impl Place {
    fn holds(self, assert: Assert) -> bool {
        let at_edge = || self.before.is_some_and(is_word) != self.after.is_some_and(is_word);
        match assert {
            Assert::TextStart => self.before.is_none(),
            Assert::TextEnd => self.after.is_none(),
            Assert::LineStart => self.before.is_none_or(|c| c == '\n'),
            Assert::LineEnd => self.after.is_none_or(|c| c == '\n'),
            Assert::WordEdge => at_edge(),
            Assert::NoWordEdge => !at_edge(),
        }
    }
}

/// What to do after a match was found at some place.
#[derive(PartialEq, Eq)]
pub(super) enum Then {
    Stop,
    GoOn,
}

/// One pattern on one text. Knows for each lookaround where it matches, once somebody has asked.
pub(super) struct Search<'r, 't, 'b> {
    regex: &'r Regex,
    text: &'t str,
    looks: Vec<OnceCell<Bits>>,
    budget: RefCell<&'b mut Budget>,
}

impl<'r, 't, 'b> Search<'r, 't, 'b> {
    pub(super) fn new(regex: &'r Regex, text: &'t str, budget: &'b mut Budget) -> Self {
        Self {
            regex,
            text,
            looks: regex.looks.iter().map(|_| OnceCell::new()).collect(),
            budget: RefCell::new(budget),
        }
    }

    /// Reports every place where a match ends, in reading order. A `start` allows matches from
    /// there only.
    pub(super) fn run(
        &self,
        program: &Program,
        start: Option<usize>,
        mut found: impl FnMut(usize) -> Then,
    ) -> Result<(), Exhausted> {
        let forward = program.direction == Direction::Forward;
        let from = start.unwrap_or(if forward { 0 } else { self.text.len() });
        let only_here = start.is_some() || program.anchored;
        let mut place = self.place(from);
        // Instructions that wait for a character, and those that go on after the last one.
        let mut waiting = List::new(program.insts.len());
        let mut going: Vec<usize> = Vec::with_capacity(program.insts.len());
        let mut steps = 0;
        loop {
            if place.at == from || !only_here {
                if going.is_empty() && !only_here {
                    place = self.skip(program, place);
                }
                going.push(0);
            } else if going.is_empty() {
                return self.budget.borrow_mut().spend(steps);
            }
            waiting.dense.clear();
            let mut matched = false;
            while let Some(at) = going.pop() {
                steps += 1;
                if !waiting.add(at) {
                    continue;
                }
                match program.insts.get(at) {
                    Some(Inst::Split(a, b)) => going.extend([*b, *a]),
                    Some(Inst::Jump(to)) => going.push(*to),
                    Some(Inst::Assert(assert)) if place.holds(*assert) => going.push(at + 1),
                    Some(Inst::Look { id, negative }) if self.look(*id, place.at)? != *negative => {
                        going.push(at + 1);
                    }
                    Some(Inst::Match) => matched = true,
                    _ => {}
                }
            }
            if steps > Budget::CHECK_EVERY {
                self.budget.borrow_mut().spend(steps)?;
                steps = 0;
            }
            if matched && found(place.at) == Then::Stop {
                return Ok(());
            }
            let next = if forward { place.after } else { place.before };
            let Some(c) = next else {
                return self.budget.borrow_mut().spend(steps);
            };
            for &at in &waiting.dense {
                if matches!(program.insts.get(at), Some(Inst::Set(set)) if set.has(c)) {
                    going.push(at + 1);
                }
            }
            place = self.step(place, c, forward);
        }
    }

    fn place(&self, at: usize) -> Place {
        Place {
            at,
            before: self.text.get(..at).and_then(|t| t.chars().next_back()),
            after: self.text.get(at..).and_then(|t| t.chars().next()),
        }
    }

    fn step(&self, place: Place, over: char, forward: bool) -> Place {
        if forward {
            let at = place.at + over.len_utf8();
            Place {
                at,
                before: Some(over),
                after: self.text.get(at..).and_then(|t| t.chars().next()),
            }
        } else {
            let at = place.at.saturating_sub(over.len_utf8());
            Place {
                at,
                before: self.text.get(..at).and_then(|t| t.chars().next_back()),
                after: Some(over),
            }
        }
    }

    /// Goes to the next place where a match can start. Nothing is under way.
    fn skip(&self, program: &Program, place: Place) -> Place {
        let Some(first) = program.first else {
            return place;
        };
        let can_start = |b: &u8| !b.is_ascii() || first >> b & 1 == 1;
        let bytes = self.text.as_bytes();
        // ASCII is passed over byte by byte, so this always ends between two characters.
        let to = if program.direction == Direction::Forward {
            let ahead = bytes.get(place.at..).unwrap_or_default();
            ahead
                .iter()
                .position(can_start)
                .map_or(bytes.len(), |n| place.at + n)
        } else {
            let behind = bytes.get(..place.at).unwrap_or_default();
            behind.iter().rposition(can_start).map_or(0, |n| n + 1)
        };
        if to == place.at {
            place
        } else {
            self.place(to)
        }
    }

    fn look(&self, id: usize, at: usize) -> Result<bool, Exhausted> {
        let Some(cell) = self.looks.get(id) else {
            return Ok(false);
        };
        if let Some(bits) = cell.get() {
            return Ok(bits.get(at));
        }
        let mut bits = Bits::new(self.text.len());
        if let Some(program) = self.regex.looks.get(id) {
            // Looking behind asks where matches end, so it reads forwards. Looking ahead asks where
            // they start, so it reads backwards. Both need one pass for the whole text.
            self.run(program, None, |place| {
                bits.set(place);
                Then::GoOn
            })?;
        }
        Ok(cell.get_or_init(|| bits).get(at))
    }
}
