#![forbid(unsafe_code)]

use super::*;

type Span = Option<(usize, usize)>;

/// Pattern, text, and what is found first, as long as it can be.
const CASES: &[(&str, &str, Span)] = &[
    ("b", "abc", Some((1, 2))),
    ("b", "", None),
    ("", "x", Some((0, 0))),
    ("a|ab", "xab", Some((1, 3))),
    ("a*", "baa", Some((0, 0))),
    ("a+?", "baa", Some((1, 3))),
    ("(ab){2,3}", "ababababx", Some((0, 6))),
    ("a{2}", "a aa", Some((2, 4))),
    ("a{,2}", "a{,2}", Some((0, 5))),
    ("a{x}", "a{x}", Some((0, 4))),
    ("x{0,0}y", "xy", Some((1, 2))),
    ("^b", "ab", None),
    ("^b", "a\nb", None),
    ("(?m)^b$", "a\nb\nc", Some((2, 3))),
    (r"\Aa\z", "a", Some((0, 1))),
    (r"\Aa\z", "a\n", None),
    ("a.c", "a\nc abc", Some((4, 7))),
    ("(?s)a.c", "a\nc", Some((0, 3))),
    ("(?i)DROP", "drop", Some((0, 4))),
    ("a(?i:b)c", "aBc", Some((0, 3))),
    ("a(?i:b)c", "aBC", None),
    ("a(?i)b|c", "aB", Some((0, 2))),
    ("(?i)a(?-i:b)", "Ab", Some((0, 2))),
    ("(?i)a(?-i:b)", "AB", None),
    (r"\bcat\b", "concat cat", Some((7, 10))),
    (r"\Bcat\b", "concat cat", Some((3, 6))),
    (r"[^\s/]+", " a/b", Some((1, 2))),
    ("[]a]+", "x]a", Some((1, 3))),
    ("[a-]+", "x-a", Some((1, 3))),
    (r"[\w.-]+", "é-ü.x!", Some((0, 7))),
    (r"\x41\u00e9", "Aé", Some((0, 3))),
    (r"\d+", "٣ 42", Some((3, 5))),
    (
        "(?P<year>\\d{4})-(?<month>\\d\\d)",
        "on 2026-12",
        Some((3, 10)),
    ),
    // Lookaround.
    ("a(?=b)", "ac ab", Some((3, 4))),
    ("a(?!b)", "ab ac", Some((3, 4))),
    ("(?<=b)a", "ca ba", Some((4, 5))),
    ("(?<!b)a", "ba ca", Some((4, 5))),
    ("(?<=x+y*)a", "ya xxyya", Some((7, 8))),
    ("(?<!^)a", "aa", Some((1, 2))),
    ("(?=.*x)(?=.*y)a", "axy", Some((0, 1))),
    ("(?=.*x)(?=.*y)a", "ax", None),
    ("a(?=b(?!c))", "abc abd", Some((4, 5))),
    ("(?<=a(?=bc))b", "ab abc", Some((4, 5))),
    ("^(?!.*--dry-run).*push", "git push --dry-run", None),
    ("^(?!.*--dry-run).*push", "git push", Some((0, 8))),
    ("(?=$)", "ab", Some((2, 2))),
    ("(?<!é)b", "éb ab", Some((5, 6))),
];

#[test]
fn finds_what_it_should() {
    for (pattern, text, want) in CASES {
        let regex = Regex::new(pattern).unwrap();
        let got = regex.find(text).map(|span| (span.start, span.end));
        assert_eq!(got, *want, "{pattern:?} in {text:?}");
        assert_eq!(regex.is_match(text), want.is_some(), "{pattern:?}");
    }
}

#[test]
fn refuses_what_it_does_not_know() {
    for (pattern, why) in [
        ("(", "missing )"),
        (")", "unmatched )"),
        ("[a", "missing ]"),
        ("[]", "missing ]"),
        ("*a", "nothing to repeat"),
        ("a**", "repeats a repetition"),
        ("a++", "repeats a repetition"),
        ("a{2}{3}", "repeats a repetition"),
        ("a*{3}", "repeats a repetition"),
        ("^*", "nothing to repeat"),
        ("(?=a)*", "nothing to repeat"),
        ("(){2}", "nothing to repeat"),
        ("(a{0})*", "nothing to repeat"),
        ("((?i))+", "nothing to repeat"),
        (r"(a)\1", "back-references"),
        (r"\k<x>", "back-references"),
        (r"\p{L}", "\\p is not supported"),
        ("[[:alpha:]]", "[:name:]"),
        ("(?x)a", "(?x is not supported"),
        ("(?>a)", "(?> is not supported"),
        ("a{2,1}", "ends before it starts"),
        ("a{1001}", "at most 1000"),
        ("a{0,99999999999}", "at most 1000"),
        ("[z-a]", "not a range"),
        (r"[\d-z]", "not a range"),
        (r"\xZZ", "2 hexadecimal digits"),
        (r"\ud800", "not a character"),
        ("a\\", "nothing after the backslash"),
        ("(?<name", "missing >"),
        ("((a{999}){999}){999}", "more than 10000 steps"),
    ] {
        let error = Regex::new(pattern).unwrap_err().to_string();
        assert!(error.contains(why), "{pattern}: {error}");
    }
    let deep = "(".repeat(5000) + &")".repeat(5000);
    assert!(Regex::new(&deep).unwrap_err().to_string().contains("deep"));
    let error = Regex::new("ab)").unwrap_err();
    assert_eq!(error.to_string(), "unmatched ) at byte 2");
}

/// The same questions, answered by trying everything. Slow and obviously right.
mod oracle {
    use super::super::{
        class::is_word,
        parse::{Assert, Look, Node, parse},
    };

    /// Every place where a match that starts at `at` can end.
    fn ends(node: &Node, looks: &[Look], text: &[char], at: usize) -> Vec<usize> {
        let mut found = match node {
            Node::Set(set) => match text.get(at) {
                Some(&c) if set.has(c) => vec![at + 1],
                _ => vec![],
            },
            Node::Cat(nodes) => nodes.iter().fold(vec![at], |from, node| {
                let next = from.iter().flat_map(|&at| ends(node, looks, text, at));
                next.collect()
            }),
            Node::Alt(nodes) => {
                let all = nodes.iter().flat_map(|node| ends(node, looks, text, at));
                all.collect()
            }
            Node::Repeat { node, min, max } => {
                let (mut all, mut from) = (vec![], vec![at]);
                for round in 0..=max.unwrap_or(min + 8) {
                    if round >= *min {
                        all.extend(&from);
                    }
                    let next = from.iter().flat_map(|&at| ends(node, looks, text, at));
                    from = next.collect();
                    from.sort_unstable();
                    from.dedup();
                }
                all
            }
            Node::Assert(assert) => {
                let before = at.checked_sub(1).map(|i| text[i]);
                let after = text.get(at).copied();
                let edge = before.is_some_and(is_word) != after.is_some_and(is_word);
                let holds = match assert {
                    Assert::TextStart => before.is_none(),
                    Assert::TextEnd => after.is_none(),
                    Assert::LineStart => before.is_none_or(|c| c == '\n'),
                    Assert::LineEnd => after.is_none_or(|c| c == '\n'),
                    Assert::WordEdge => edge,
                    Assert::NoWordEdge => !edge,
                };
                if holds { vec![at] } else { vec![] }
            }
            Node::Look(id, negative) => {
                let look = &looks[*id];
                let holds = if look.behind {
                    (0..=at).any(|from| ends(&look.node, looks, text, from).contains(&at))
                } else {
                    !ends(&look.node, looks, text, at).is_empty()
                };
                if holds == *negative { vec![] } else { vec![at] }
            }
        };
        found.sort_unstable();
        found.dedup();
        found
    }

    pub(super) fn find(pattern: &str, text: &str) -> Option<(usize, usize)> {
        let tree = parse(pattern).unwrap();
        let text: Vec<char> = text.chars().collect();
        (0..=text.len()).find_map(|at| {
            let end = ends(&tree.root, &tree.looks, &text, at).into_iter().max()?;
            Some((at, end))
        })
    }
}

/// Small numbers that look random and are the same every time.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        usize::try_from(self.0 >> 33).unwrap() % n
    }

    fn pattern(&mut self, depth: usize) -> String {
        let atoms = ["a", "b", "c", ".", "[ab]", "[^a]", r"\b", "^", "$", r"\B"];
        let kind = if depth == 0 { 0 } else { self.below(9) };
        match kind {
            0..=2 => atoms[self.below(atoms.len())].to_owned(),
            3 | 4 => self.pattern(depth - 1) + &self.pattern(depth - 1),
            5 => format!(
                "(?:{}|{})",
                self.pattern(depth - 1),
                self.pattern(depth - 1)
            ),
            6 => {
                let sign = ["*", "+", "?", "{2}", "{1,2}"][self.below(5)];
                format!("(?:{}){sign}", self.pattern(depth - 1))
            }
            _ => {
                let look = ["?=", "?!", "?<=", "?<!"][self.below(4)];
                format!("({look}{})", self.pattern(depth - 1))
            }
        }
    }
}

#[test]
fn agrees_with_trying_everything() {
    let mut random = Random(7);
    let mut matches = 0;
    for _ in 0..4000 {
        let pattern = random.pattern(4);
        let length = random.below(7);
        let text: String = (0..length)
            .map(|_| ['a', 'b', 'c', ' '][random.below(4)])
            .collect();
        let got = Regex::new(&pattern).unwrap().find(&text);
        let want = oracle::find(&pattern, &text);
        assert_eq!(
            got.map(|s| (s.start, s.end)),
            want,
            "{pattern:?} in {text:?}"
        );
        matches += u32::from(want.is_some());
    }
    assert!((500..3900).contains(&matches), "{matches}");
}

#[test]
fn takes_twice_as_long_for_twice_the_text() {
    // Each of these takes exponential or cubic time when it is tried by backtracking.
    for pattern in [
        "(a+)+$",
        "(a|a)*b",
        "(a*)*b",
        "(.*)(.*)(.*)(.*)=",
        "(?=(a+)+b)a",
        "(?<!(a|aa)+b)(?=(a|aa)+c)a",
        "^(?!.*(?:a.*){20}b).*c$",
    ] {
        let regex = Regex::new(pattern).unwrap();
        let time = |length: usize| {
            let text = "a".repeat(length);
            let rounds = (0..3).map(|_| {
                let start = Instant::now();
                assert!(regex.find(&text).is_none() || pattern == "(a+)+$");
                start.elapsed()
            });
            rounds.min().unwrap()
        };
        let (short, long) = (time(4_000), time(64_000));
        // 16 times the text. Quadratic time would be 256 times as much.
        let factor = long.as_secs_f64() / short.as_secs_f64().max(1e-5);
        assert!(factor < 64.0, "{pattern}: {short:?}, then {long:?}");
    }
}

#[test]
fn stops_when_the_time_is_up() {
    let regex = Regex::new("(?:a?){300}b").unwrap();
    let text = "a".repeat(1_000_000);
    let start = Instant::now();
    let mut budget = Budget::new(Duration::from_millis(20));
    let answer = regex.is_match_within(&text, &mut budget);
    assert_eq!(answer, Err(Exhausted));
    assert!(
        start.elapsed() < Duration::from_millis(500),
        "{:?}",
        start.elapsed()
    );
    // Nothing is left for the next pattern either.
    let next = Regex::new("x").unwrap();
    assert_eq!(next.is_match_within("x", &mut budget), Err(Exhausted));
}
