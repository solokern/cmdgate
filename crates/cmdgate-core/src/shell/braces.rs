//! Braces: `a{b,c}` is `ab` and `ac`.

#![forbid(unsafe_code)]

use super::{Word, state::State};

/// `{a,b}{c,d}` doubles with every pair of braces.
const MAX_WORDS: usize = 256;

/// All words that the braces stand for. If there are too many, the state says so.
pub(super) fn expand(word: Word, state: &mut State) -> Vec<Word> {
    let mut open = vec![word.text.clone()];
    let mut done = Vec::new();
    while let Some(text) = open.pop() {
        let Some(group) = first(&text) else {
            done.push(text);
            continue;
        };
        let parts = group.parts(&text);
        let size = parts.iter().map(String::len).sum();
        if open.len() + done.len() + parts.len() > MAX_WORDS || !state.expand(size) {
            state.give_up();
            return vec![word];
        }
        open.extend(parts.into_iter().rev());
    }
    let with_text = |text: String| Word {
        glob: word.glob || text.contains('*'),
        text,
        // The places of the variables are gone, but that there were some still matters.
        ..word.clone()
    };
    done.into_iter().map(with_text).collect()
}

/// A pair of braces that means something.
struct Group {
    start: usize,
    /// The commas in it, but not those in braces inside. None for `{a..z}`.
    commas: Vec<usize>,
    end: usize,
}

impl Group {
    fn parts(&self, text: &str) -> Vec<String> {
        let before = text.get(..self.start).unwrap_or_default();
        let after = text.get(self.end + 1..).unwrap_or_default();
        if self.commas.is_empty() {
            // Whoever compares `a{a..z}` with a path gets the same answer for `a*`.
            return vec![format!("{before}*{after}")];
        }
        let starts = std::iter::once(self.start).chain(self.commas.iter().copied());
        let ends = self.commas.iter().copied().chain([self.end]);
        let parts = starts
            .zip(ends)
            .filter_map(|(start, end)| text.get(start + 1..end));
        parts.map(|part| format!("{before}{part}{after}")).collect()
    }
}

/// The first group that has no other one in it.
fn first(text: &str) -> Option<Group> {
    let mut open: Vec<(usize, Vec<usize>)> = Vec::new();
    for (at, c) in text.char_indices() {
        match c {
            '{' => open.push((at, Vec::new())),
            ',' => {
                if let Some((_, commas)) = open.last_mut() {
                    commas.push(at);
                }
            }
            '}' => {
                let Some((start, commas)) = open.pop() else {
                    continue;
                };
                let inside = text.get(start + 1..at).unwrap_or_default();
                if !commas.is_empty() || is_range(inside) {
                    return Some(Group {
                        start,
                        commas,
                        end: at,
                    });
                }
            }
            _ => {}
        }
    }
    None
}

/// `a..z` or `1..9..2`
fn is_range(inside: &str) -> bool {
    let is_bound = |part: &str| {
        let part = part.strip_prefix('-').unwrap_or(part);
        !part.is_empty() && part.chars().all(char::is_alphanumeric)
    };
    inside.contains("..") && inside.split("..").all(is_bound)
}
