//! From the tree to instructions, for reading the text forwards or backwards.

#![forbid(unsafe_code)]

use super::{
    PatternError,
    class::Set,
    parse::{Assert, Node},
};

#[derive(Clone, Debug)]
pub(super) enum Inst {
    /// Takes one character and goes on with the next instruction.
    Set(Set),
    Split(usize, usize),
    Jump(usize),
    Assert(Assert),
    Look {
        id: usize,
        negative: bool,
    },
    Match,
}

/// Which way the text is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Direction {
    Forward,
    Backward,
}

#[derive(Clone, Debug)]
pub(super) struct Program {
    pub(super) insts: Vec<Inst>,
    pub(super) direction: Direction,
    /// It starts with `^`, so only one place is worth a try.
    pub(super) anchored: bool,
    /// The ASCII characters that a match can start with. `None` if it can be empty.
    pub(super) first: Option<u128>,
}

impl Program {
    pub(super) fn new(
        node: &Node,
        direction: Direction,
        max_size: usize,
    ) -> Result<Self, PatternError> {
        let mut builder = Builder {
            insts: Vec::new(),
            direction,
            max_size,
            work: 0,
        };
        builder.emit(node)?;
        builder.push(Inst::Match)?;
        let insts = builder.insts;
        let anchored = direction == Direction::Forward
            && matches!(insts.first(), Some(Inst::Assert(Assert::TextStart)));
        let first = first_characters(&insts);
        Ok(Self {
            insts,
            direction,
            anchored,
            first,
        })
    }
}

struct Builder {
    insts: Vec<Inst>,
    direction: Direction,
    max_size: usize,
    /// Nodes and rounds so far. A repetition can cost time without adding an instruction.
    work: usize,
}

/// How much work an instruction may take: the groups around it, and the rounds.
const WORK_PER_STEP: usize = 4;

impl Builder {
    fn too_large(&self) -> PatternError {
        PatternError::new(format!("needs more than {} steps", self.max_size), None)
    }

    fn work(&mut self) -> Result<(), PatternError> {
        self.work += 1;
        if self.work > self.max_size.saturating_mul(WORK_PER_STEP) {
            return Err(self.too_large());
        }
        Ok(())
    }

    /// Returns the place of the instruction.
    fn push(&mut self, inst: Inst) -> Result<usize, PatternError> {
        if self.insts.len() >= self.max_size {
            return Err(self.too_large());
        }
        self.insts.push(inst);
        Ok(self.insts.len() - 1)
    }

    fn set(&mut self, at: usize, inst: Inst) {
        if let Some(slot) = self.insts.get_mut(at) {
            *slot = inst;
        }
    }

    fn emit(&mut self, node: &Node) -> Result<(), PatternError> {
        self.work()?;
        match node {
            Node::Set(set) => self.push(Inst::Set(set.clone())).map(drop),
            Node::Assert(assert) => self.push(Inst::Assert(*assert)).map(drop),
            Node::Look(id, negative) => {
                let (id, negative) = (*id, *negative);
                self.push(Inst::Look { id, negative }).map(drop)
            }
            Node::Cat(nodes) if self.direction == Direction::Backward => {
                nodes.iter().rev().try_for_each(|node| self.emit(node))
            }
            Node::Cat(nodes) => nodes.iter().try_for_each(|node| self.emit(node)),
            Node::Alt(branches) => self.alternatives(branches),
            Node::Repeat { node, min, max } => self.repeat(node, *min, *max),
        }
    }

    fn alternatives(&mut self, branches: &[Node]) -> Result<(), PatternError> {
        let mut exits = Vec::new();
        let last = branches.len().saturating_sub(1);
        for (i, branch) in branches.iter().enumerate() {
            if i == last {
                self.emit(branch)?;
                continue;
            }
            let split = self.push(Inst::Match)?;
            self.emit(branch)?;
            exits.push(self.push(Inst::Match)?);
            self.set(split, Inst::Split(split + 1, self.insts.len()));
        }
        for exit in exits {
            self.set(exit, Inst::Jump(self.insts.len()));
        }
        Ok(())
    }

    fn repeat(&mut self, node: &Node, min: u32, max: Option<u32>) -> Result<(), PatternError> {
        if node.is_empty() || max == Some(0) {
            return Ok(());
        }
        for _ in 0..min {
            self.work()?;
            self.emit(node)?;
        }
        let Some(max) = max else {
            let top = self.push(Inst::Match)?;
            self.emit(node)?;
            self.push(Inst::Jump(top))?;
            self.set(top, Inst::Split(top + 1, self.insts.len()));
            return Ok(());
        };
        let mut skips = Vec::new();
        for _ in min..max {
            self.work()?;
            skips.push(self.push(Inst::Match)?);
            self.emit(node)?;
        }
        for skip in skips {
            self.set(skip, Inst::Split(skip + 1, self.insts.len()));
        }
        Ok(())
    }
}

/// Everything that can be reached without taking a character.
fn first_characters(insts: &[Inst]) -> Option<u128> {
    let mut seen = vec![false; insts.len()];
    let mut todo = vec![0];
    let mut first = 0;
    while let Some(at) = todo.pop() {
        let Some(seen) = seen.get_mut(at) else {
            continue;
        };
        if std::mem::replace(seen, true) {
            continue;
        }
        match insts.get(at)? {
            Inst::Set(set) => first |= set.ascii,
            Inst::Split(a, b) => todo.extend([*a, *b]),
            Inst::Jump(to) => todo.push(*to),
            Inst::Assert(_) | Inst::Look { .. } => todo.push(at + 1),
            Inst::Match => return None,
        }
    }
    Some(first)
}
