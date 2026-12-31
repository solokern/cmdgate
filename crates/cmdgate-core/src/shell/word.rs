//! Words: quotes, escapes, variables and braces.

#![forbid(unsafe_code)]

use super::{
    Variable, Word, braces,
    lexer::Lexer,
    state::{State, Value},
};
use std::ops::Range;

/// A word under construction. It can turn into several, because `$x` without quotes is split.
#[derive(Default)]
pub(super) struct Builder {
    word: Word,
    done: Vec<Word>,
    /// Something belongs to the word, even if it is only `""`.
    started: bool,
    braces: bool,
}

impl Builder {
    fn push(&mut self, c: char) {
        self.started = true;
        self.word.text.push(c);
        if let Some(raw) = &mut self.word.raw {
            raw.push(c);
        }
    }

    fn quoted(&mut self) {
        self.started = true;
        self.word.quoted = true;
    }

    /// Puts `value` where the text says `source`.
    fn fill(&mut self, source: &str, value: &str, split: bool) {
        self.started = true;
        let raw = self.word.raw.get_or_insert_with(|| self.word.text.clone());
        raw.push_str(source);
        for (i, part) in value.split(char::is_whitespace).enumerate() {
            if i > 0 && split {
                self.split();
            } else if i > 0 {
                self.word.text.push(' ');
            }
            self.word.text.push_str(part);
            self.started |= !part.is_empty();
        }
    }

    fn split(&mut self) {
        if !self.word.text.is_empty() {
            self.done.push(std::mem::take(&mut self.word));
        }
        self.started = false;
    }

    fn unknown(&mut self, name: &str, source: &str, is_set: bool) {
        self.started = true;
        let start = self.word.text.len();
        if source != format!("${name}") || self.word.raw.is_some() {
            let raw = self.word.raw.get_or_insert_with(|| self.word.text.clone());
            raw.push_str(source);
        }
        self.word.text.push('$');
        self.word.text.push_str(name);
        self.word.unknown.push(Variable {
            name: name.to_owned(),
            at: start..self.word.text.len(),
            is_set,
        });
    }

    fn runs(&mut self, runs: Range<usize>) {
        self.started = true;
        self.word.runs = if self.word.runs.is_empty() {
            runs
        } else {
            self.word.runs.start..runs.end
        };
    }

    fn finish(mut self, state: &mut State) -> Vec<Word> {
        if self.started {
            self.done.push(self.word);
        }
        if self.braces {
            let words = self.done.into_iter();
            return words.flat_map(|word| braces::expand(word, state)).collect();
        }
        self.done
    }
}

impl Lexer<'_, '_> {
    /// Reads up to the next blank or operator.
    pub(super) fn word(&mut self) -> Vec<Word> {
        let mut out = Builder::default();
        while let Some(c) = self.peek() {
            match c {
                ' ' | '\t' | '\r' | '\n' | ';' | '&' | '|' | '(' | ')' | '<' | '>' => break,
                '*' | '?' | '[' => {
                    out.word.glob = true;
                    self.bump();
                    out.push(c);
                }
                '{' => {
                    out.braces = true;
                    self.bump();
                    out.push(c);
                }
                '=' => {
                    let name = &out.word.text;
                    let name = name.strip_suffix('+').unwrap_or(name);
                    let is_name = !out.word.quoted && out.word.raw.is_none() && is_name(name);
                    if out.word.assigns.is_none() && out.done.is_empty() && is_name {
                        out.word.assigns = Some(name.len());
                    }
                    self.bump();
                    out.push(c);
                }
                '\'' => {
                    self.bump();
                    out.quoted();
                    self.until_quote(&mut out);
                }
                '"' => {
                    self.bump();
                    out.quoted();
                    self.text(&mut out, Some('"'));
                }
                '\\' => {
                    self.bump();
                    match self.bump() {
                        None | Some('\n') => {}
                        Some(c) => {
                            out.quoted();
                            out.push(c);
                        }
                    }
                }
                '$' | '`' => self.expansion(&mut out, false),
                c => {
                    self.bump();
                    out.push(c);
                }
            }
        }
        out.finish(self.state)
    }

    fn until_quote(&mut self, out: &mut Builder) {
        while let Some(c) = self.bump().filter(|c| *c != '\'') {
            out.push(c);
        }
    }

    /// Text in which only `$`, `` ` `` and `\` are special: `"..."`, here-documents, and the
    /// second half of `${name:-...}`.
    fn text(&mut self, out: &mut Builder, end: Option<char>) {
        while let Some(c) = self.peek() {
            match c {
                c if Some(c) == end => {
                    self.bump();
                    return;
                }
                '$' | '`' => self.expansion(out, true),
                '\\' => {
                    self.bump();
                    match self.bump() {
                        Some('\n') | None => {}
                        Some(c @ ('"' | '\\' | '$' | '`')) => out.push(c),
                        Some(c) => {
                            out.push('\\');
                            out.push(c);
                        }
                    }
                }
                '\'' | '"' if end == Some('}') => {
                    self.bump();
                }
                c => {
                    self.bump();
                    out.push(c);
                }
            }
        }
    }

    /// All of the remaining text as one word.
    pub(super) fn here_document(&mut self) -> String {
        let mut out = Builder::default();
        self.text(&mut out, None);
        let words: Vec<_> = out
            .finish(self.state)
            .into_iter()
            .map(|word| word.text)
            .collect();
        words.join(" ")
    }

    /// `$...` or `` `...` ``.
    fn expansion(&mut self, out: &mut Builder, quoted: bool) {
        let start = self.at;
        if self.eat("`") {
            let runs = self.backquotes();
            return self.output(out, runs, start, quoted);
        }
        if self.eat("$(") {
            let runs = self.substitution();
            return self.output(out, runs, start, quoted);
        }
        if !quoted && self.eat("$'") {
            out.quoted();
            return self.c_string(out);
        }
        if !quoted && self.eat("$\"") {
            out.quoted();
            return self.text(out, Some('"'));
        }
        if self.eat("${") {
            return self.braced(out, start, quoted);
        }
        self.bump();
        let name = self.name();
        if name.is_empty() {
            // `$1` and `$?`, or a dollar sign that means itself.
            let special = |c: &char| c.is_ascii_digit() || "@*#?$!-".contains(*c);
            match self.peek().filter(special) {
                Some(_) => {
                    let from = self.at;
                    self.bump();
                    let name = self.since(from);
                    self.variable(out, name, start, quoted);
                }
                None => out.push('$'),
            }
            return;
        }
        self.variable(out, name, start, quoted);
    }

    /// What `$(...)` leaves in the word: the text of `$(echo text)`, or a note that it is computed.
    fn output(&mut self, out: &mut Builder, runs: Range<usize>, start: usize, quoted: bool) {
        let text = match self.state.commands.get(runs.clone()) {
            Some([only]) => only.says(),
            _ => None,
        };
        match text.filter(|text| self.state.expand(text.len())) {
            Some(text) => out.fill(self.since(start), &text, !quoted),
            None => out.runs(runs),
        }
    }

    fn variable(&mut self, out: &mut Builder, name: &str, start: usize, quoted: bool) {
        let source = self.since(start);
        match self.known(name) {
            Some(Value::Text(value)) => out.fill(source, &value, !quoted),
            Some(Value::List(value)) => out.fill(source, &value, true),
            Some(Value::Unknown) => out.unknown(name, source, true),
            None => out.unknown(name, source, false),
        }
    }

    fn known(&mut self, name: &str) -> Option<Value> {
        self.state.value(name).or_else(|| match name {
            // Kept as a sign, so that `$HOME/x`, `~/x` and the full path are the same place.
            "HOME" => Some(Value::Text("~".into())),
            "PWD" => self.state.cwd.clone().map(Value::Text),
            _ => None,
        })
    }

    /// The rest of `${...}`.
    fn braced(&mut self, out: &mut Builder, start: usize, quoted: bool) {
        // `${#name}` is a length and `${!name}` the value of yet another variable.
        let is_length = self.eat("#");
        let is_indirect = self.eat("!");
        let name = self.name();
        let operator = [":-", ":=", ":?", ":+", "-", "=", "?", "+"];
        let operator = operator.into_iter().find(|sign| self.eat(sign));
        let mut operand = Builder::default();
        if self.state.descend() {
            self.text(&mut operand, Some('}'));
            self.state.ascend();
        }
        if !operand.word.runs.is_empty() {
            out.runs(operand.word.runs.clone());
        }
        let source = self.since(start);
        if is_length {
            return out.fill(source, "0", false);
        }
        if is_indirect || name.is_empty() {
            return out.unknown(name, source, false);
        }
        let value = self.known(name);
        let fallback = operand.word.text;
        match operator {
            // Also when it is a secret: what comes out is only the text after the sign.
            Some(":+" | "+") => out.fill(source, &fallback, !quoted),
            Some(":-" | "-" | ":=" | "=") if value.is_none() && !fallback.is_empty() => {
                out.fill(source, &fallback, !quoted);
            }
            _ => match value {
                Some(Value::Text(value)) => out.fill(source, &value, !quoted),
                Some(Value::List(value)) => out.fill(source, &value, true),
                Some(Value::Unknown) => out.unknown(name, source, true),
                None => out.unknown(name, source, matches!(operator, Some(":?" | "?"))),
            },
        }
    }

    /// `$'...'`, where `\x2f` is a slash.
    fn c_string(&mut self, out: &mut Builder) {
        while let Some(c) = self.bump().filter(|c| *c != '\'') {
            if c != '\\' {
                out.push(c);
                continue;
            }
            let Some(c) = self.bump() else { return };
            let code = match c {
                'n' => Some(10),
                't' => Some(9),
                'r' => Some(13),
                'e' | 'E' => Some(27),
                'x' => self.digits(16, 2),
                'u' => self.digits(16, 4),
                'U' => self.digits(16, 8),
                '0'..='7' => {
                    self.at -= 1;
                    self.digits(8, 3)
                }
                c => Some(u32::from(c)),
            };
            if let Some(c) = code.and_then(char::from_u32) {
                out.push(c);
            }
        }
    }

    fn digits(&mut self, radix: u32, most: usize) -> Option<u32> {
        let mut code = None;
        for _ in 0..most {
            let Some(digit) = self.peek().and_then(|c| c.to_digit(radix)) else {
                break;
            };
            self.bump();
            code = Some(code.unwrap_or(0) * radix + digit);
        }
        code
    }
}

pub(super) fn is_name(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !text.starts_with(|c: char| c.is_ascii_digit())
        && !text.is_empty()
}
