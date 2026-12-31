//! Makes text from strangers safe to show: in a terminal, in JSON, and to an agent that reads it.

#![forbid(unsafe_code)]

use std::iter::Peekable;

/// One line without anything that acts instead of being read.
///
/// Drops complete escape sequences of terminals, all other control characters, and characters that
/// change the direction of text or cannot be seen. Line breaks and tabs become spaces.
///
/// ```
/// use cmdgate_core::sanitize;
///
/// assert_eq!(sanitize("\u{1b}[31mred\u{1b}[0m\nand \u{202e}back"), "red and back");
/// ```
#[must_use]
pub fn sanitize(text: &str) -> String {
    clean(text, false)
}

/// The same as [`sanitize`] for longer texts, which keep their line breaks and tabs.
#[must_use]
pub fn sanitize_lines(text: &str) -> String {
    clean(text, true)
}

/// Sanitizes a text and cuts it to `most` characters, with a sign that there was more.
#[must_use]
pub fn shorten(text: &str, most: usize) -> String {
    let mut short = sanitize(text);
    if let Some((end, _)) = short.char_indices().nth(most) {
        short.truncate(end);
        short.push_str("...");
    }
    short
}

fn clean(text: &str, keeps_lines: bool) -> String {
    let is_kept = |c: char| keeps_lines && matches!(c, '\n' | '\t');
    if text.chars().all(|c| matches!(c, ' '..='~') || is_kept(c)) {
        return text.to_owned();
    }
    let mut clean = String::with_capacity(text.len());
    // They go first, so that none of them can break a sequence into parts that nobody knows.
    let mut rest = text.chars().filter(|c| !is_hidden(*c)).peekable();
    while let Some(c) = rest.next() {
        match c {
            '\u{1b}' => escape(&mut rest),
            '\u{9b}' => control_sequence(&mut rest),
            '\u{90}' | '\u{98}' | '\u{9d}'..='\u{9f}' => {
                control_string(&mut rest);
            }
            c if is_kept(c) => clean.push(c),
            c if c.is_whitespace() => clean.push(' '),
            c if c.is_control() => {}
            c => clean.push(c),
        }
    }
    clean
}

/// Characters of the category `Cf` that nobody sees. Some turn the text around them, and others
/// can carry a message that only a program reads. The joiners that scripts and emoji need stay.
const fn is_hidden(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{feff}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}'
        | '\u{fff9}'..='\u{fffb}'
        | '\u{e0000}'..='\u{e007f}')
}

/// What comes after the escape character. Of a sequence that nobody knows, only that one goes.
fn escape(rest: &mut Peekable<impl Iterator<Item = char> + Clone>) {
    match rest.peek() {
        Some('[') => {
            rest.next();
            control_sequence(rest);
        }
        Some(']' | 'P' | 'X' | '^' | '_') => {
            let mut ahead = rest.clone();
            ahead.next();
            if control_string(&mut ahead) {
                *rest = ahead;
            }
        }
        // `ESC ( B` selects a set of characters. `tput sgr0` prints it after every color.
        Some('(' | ')') => {
            let mut ahead = rest.clone();
            ahead.next();
            if ahead.next_if(char::is_ascii_alphanumeric).is_some() {
                *rest = ahead;
            }
        }
        _ => {}
    }
}

/// `31m` after `ESC [`. A terminal goes on when it finds a control character in there.
fn control_sequence(rest: &mut Peekable<impl Iterator<Item = char>>) {
    let is_inside = |c: &char| matches!(c, ' '..='?') || (c.is_control() && !is_start(*c));
    while rest.next_if(is_inside).is_some() {}
    let _ = rest.next_if(|c| matches!(c, '@'..='~'));
}

const fn is_start(c: char) -> bool {
    matches!(
        c,
        '\u{1b}' | '\u{90}' | '\u{98}' | '\u{9b}' | '\u{9d}'..='\u{9f}'
    )
}

/// The title of a window or the address of a link, up to its end. False if it has none, and then
/// nothing is taken: hiding the rest of the text would be worse than showing too much of it.
fn control_string(rest: &mut Peekable<impl Iterator<Item = char> + Clone>) -> bool {
    let mut ahead = rest.clone();
    let has_end = loop {
        match ahead.next() {
            Some('\u{7}' | '\u{9c}') => break true,
            Some('\u{1b}') => break ahead.next() == Some('\\'),
            None => break false,
            // The next one starts here, so this stays linear.
            Some(c) if c.is_control() => break false,
            Some(_) => {}
        }
    };
    if has_end {
        *rest = ahead;
    }
    has_end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_left_that_acts() {
        for (text, want) in [
            ("plain ~", "plain ~"),
            ("\u{1b}[31mred\u{1b}[0m", "red"),
            ("a\u{1b}[38;5;196;1mb\u{1b}[2 qc\u{1b}[?25l", "abc"),
            ("\u{9b}31mred", "red"),
            (
                "\u{1b}]0;title\u{7}x\u{1b}]8;;https://example.com\u{1b}\\y",
                "xy",
            ),
            ("\u{1b}P1$q\u{1b}\\x\u{1b}_a\u{9c}y\u{9d}0;t\u{7}z", "xyz"),
            ("\u{1b}(B\u{1b}[mx", "x"),
            // Without an end, or unknown.
            ("\u{1b}]0;all the rest", "]0;all the rest"),
            ("\u{9d}a\u{9d}b", "ab"),
            ("a\u{1b}", "a"),
            ("a\u{1b}[", "a"),
            ("a\u{1b}[31", "a"),
            ("\u{1b}é", "é"),
            // Attempts to take a sequence apart.
            ("\u{1b}\u{202e}[31mx", "x"),
            ("\u{1b}[3\u{200e}1mx", "x"),
            ("\u{1b}[3\u{0}1mx", "x"),
            ("\u{1b}[3\u{1b}[31mx", "x"),
            ("\u{1b}\u{1b}[31mx", "x"),
            (
                "\u{202e}a\u{2066}b\u{2069}c\u{61c}d\u{200f}e\u{feff}f",
                "abcdef",
            ),
            ("a\u{e0041}\u{e0042}\u{200b}b", "ab"),
            ("a\r\nb\tc\u{85}d\u{2028}e\u{a0}f", "a  b c d e f"),
            ("\u{0}\u{8}\u{7f}é 中 👩\u{200d}💻", "é 中 👩\u{200d}💻"),
        ] {
            assert_eq!(sanitize(text), want, "{text:?}");
        }
        assert_eq!(sanitize_lines("a\n\u{1b}[1mb\t\u{202e}c"), "a\nb\tc");
    }

    #[test]
    fn a_text_is_cut_after_it_was_cleaned() {
        assert_eq!(shorten("ab", 2), "ab");
        assert_eq!(shorten("é中x", 2), "é中...");
        assert_eq!(shorten(&("\u{1b}[31m".repeat(50) + "ab"), 2), "ab");
    }

    #[test]
    fn hostile_text_takes_linear_time() {
        for part in [
            "\u{1b}", "\u{1b}[", "\u{1b}]", "\u{9d}", "\u{1b}]a", "\u{1b}[1", "\u{202e}", "\u{1b}(",
        ] {
            let text = part.repeat(200_000);
            let start = std::time::Instant::now();
            let _ = sanitize(&text);
            let time = start.elapsed();
            assert!(time.as_millis() < 1500, "{part:?} takes {time:?}");
        }
    }
}
