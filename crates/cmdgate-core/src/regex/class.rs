//! Sets of characters.

#![forbid(unsafe_code)]

use std::sync::Arc;

/// One shorthand class.
#[derive(Clone, Copy, Debug)]
pub(super) enum Class {
    Digit,
    Space,
    Word,
}

impl Class {
    fn has(self, c: char) -> bool {
        match self {
            Self::Digit => c.is_ascii_digit(),
            Self::Space => c.is_whitespace(),
            Self::Word => is_word(c),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Item {
    Range(char, char),
    /// The class, or everything else when the flag is false.
    Class(Class, bool),
}

impl Item {
    fn has(self, c: char) -> bool {
        match self {
            Self::Range(low, high) => (low..=high).contains(&c),
            Self::Class(class, want) => class.has(c) == want,
        }
    }
}

/// What one step of a pattern accepts. A bitmap answers for ASCII, the items for the rest.
#[derive(Clone, Debug)]
pub(super) struct Set {
    pub(super) ascii: u128,
    /// Shared, because `[...]{1000}` has a thousand copies of the set.
    items: Arc<[Item]>,
    negated: bool,
    ignore_case: bool,
}

impl Set {
    pub(super) fn new(items: Vec<Item>, negated: bool, ignore_case: bool) -> Self {
        let mut set = Self {
            ascii: 0,
            items: items.into(),
            negated,
            ignore_case,
        };
        for byte in 0..128u8 {
            if set.has_slowly(char::from(byte)) {
                set.ascii |= 1 << byte;
            }
        }
        set
    }

    /// The same as `new` with one character, without asking all of ASCII about it. A long pattern
    /// is mostly literals, and that question took nearly all the time of reading one.
    pub(super) fn literal(c: char, ignore_case: bool) -> Self {
        let bit = |c: char| if c.is_ascii() { 1 << u32::from(c) } else { 0 };
        let ascii = if ignore_case {
            bit(c.to_ascii_lowercase()) | bit(c.to_ascii_uppercase())
        } else {
            bit(c)
        };
        Self {
            ascii,
            items: Arc::new([Item::Range(c, c)]),
            negated: false,
            ignore_case,
        }
    }

    pub(super) fn has(&self, c: char) -> bool {
        if c.is_ascii() {
            self.ascii >> u32::from(c) & 1 == 1
        } else {
            self.has_slowly(c)
        }
    }

    fn has_slowly(&self, c: char) -> bool {
        let any = |c: char| self.items.iter().any(|item| item.has(c));
        let found = any(c) || (self.ignore_case && other_cases(c).into_iter().any(any));
        found != self.negated
    }
}

/// The spellings of a letter that count as the same one under `(?i)`.
fn other_cases(c: char) -> [char; 3] {
    fn only(mut all: impl ExactSizeIterator<Item = char>, or: char) -> char {
        if all.len() == 1 {
            all.next().unwrap_or(or)
        } else {
            or
        }
    }
    let upper = only(c.to_uppercase(), c);
    [
        only(c.to_lowercase(), c),
        upper,
        only(upper.to_lowercase(), upper),
    ]
}

/// `\w`: letters, digits and the underscore.
pub(super) fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_does_not_matter_when_it_should_not() {
        let set = Set::new(vec![Item::Range('a', 'c')], false, true);
        assert!(set.has('B') && set.has('b') && !set.has('d'));
        let not = Set::new(vec![Item::Range('A', 'C')], true, true);
        assert!(!not.has('b') && not.has('d') && not.has('é'));
        assert!(Set::literal('É', true).has('é'));
        // The Kelvin sign is a `k`.
        assert!(Set::literal('k', true).has('\u{212a}'));
    }

    #[test]
    fn a_literal_is_a_set_of_one() {
        // The last two are the long s and the Kelvin sign, which have ASCII letters as other cases.
        for c in ('\0'..='\u{24f}').chain(['\u{17f}', '\u{212a}']) {
            for ignore_case in [false, true] {
                let set = Set::new(vec![Item::Range(c, c)], false, ignore_case);
                let literal = Set::literal(c, ignore_case);
                assert_eq!(literal.ascii, set.ascii, "{c:?}, {ignore_case}");
            }
        }
    }

    #[test]
    fn classes_and_their_complements() {
        let space = Set::new(vec![Item::Class(Class::Space, true)], false, false);
        assert!(space.has('\t') && space.has('\u{a0}') && !space.has('x'));
        let not_digit = Set::new(vec![Item::Class(Class::Digit, false)], false, false);
        assert!(!not_digit.has('7') && not_digit.has('x') && not_digit.has('é'));
        assert!(is_word('é') && is_word('_') && !is_word('-'));
    }
}
