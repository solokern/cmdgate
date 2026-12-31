//! Redirections and here-documents.

#![forbid(unsafe_code)]

use super::{
    Flow, Redirect, Word,
    lexer::{Frame, Kind, Lexer},
    nested,
    state::State,
};

/// Here-documents without an end that are looked for before all further ones count as such.
const MAX_UNCLOSED: usize = 16;

/// A here-document whose text starts on the next line.
pub(super) struct Pending {
    delimiter: String,
    strip_tabs: bool,
    is_literal: bool,
    /// The command it belongs to, once that has an index.
    pub(super) owner: Option<usize>,
}

/// The text of a here-document after `$(...)` was read and variables were filled in.
fn fill_in(text: &str, state: &mut State) -> String {
    if !text.contains(['$', '`', '\\']) || !state.reread(text.len()) || !state.descend() {
        return text.to_owned();
    }
    let filled = Lexer { text, at: 0, state }.here_document();
    state.ascend();
    filled
}

impl Lexer<'_, '_> {
    /// Everything that starts with `<` or `>`.
    pub(super) fn angle(&mut self, frame: &mut Frame) {
        if let Some(word) = self.process() {
            frame.draft.words.push(word);
            return;
        }
        if self.eat("<<<") {
            self.blanks();
            let words = self.word();
            if let Some(word) = words.iter().find(|word| word.is_computed()) {
                frame.draft.fed_by = word.runs.clone();
            }
            let text: Vec<_> = words.into_iter().map(|word| word.text).collect();
            frame.draft.stdin.push(text.join(" ").into());
            return;
        }
        let is_shift = frame.groups.iter().any(|g| g.kind == Kind::Arithmetic);
        if !is_shift && self.rest().starts_with("<<") {
            return self.here_document_start(frame);
        }
        let flow = if self.eat("<>") || self.eat("<") {
            Flow::Read
        } else {
            // `>`, `>>` and `>|`
            self.bump();
            let _ = self.eat(">") || self.eat("|");
            Flow::Write
        };
        self.redirect(frame, flow);
    }

    pub(super) fn redirect(&mut self, frame: &mut Frame, flow: Flow) {
        if self.eat("&") {
            // `2>&1` and `>&-` lead to another stream, `>&file` to a file.
            let is_stream = |c: char| c.is_ascii_digit() || c == '-';
            if self.peek().is_some_and(is_stream) {
                self.word();
                return;
            }
        }
        self.blanks();
        let targets = match self.process() {
            Some(word) => vec![word],
            None => self.word(),
        };
        let redirects = targets.into_iter().map(|target| Redirect { flow, target });
        frame.draft.redirects.extend(redirects);
    }

    /// `<(command)`
    fn process(&mut self) -> Option<Word> {
        let is_process = self.eat("<(") || self.eat(">(");
        is_process.then(|| Word {
            runs: self.substitution(),
            ..Word::plain("/dev/fd/63")
        })
    }

    fn here_document_start(&mut self, frame: &mut Frame) {
        self.eat("<<");
        let strip_tabs = self.eat("-");
        self.blanks();
        let start = self.at;
        let words = self.word();
        let is_literal = self.since(start).contains(['\'', '"', '\\']);
        if let Some(word) = words.into_iter().next() {
            frame.pending.push(Pending {
                delimiter: word.raw().to_owned(),
                strip_tabs,
                is_literal,
                owner: None,
            });
        }
    }

    fn blanks(&mut self) {
        while self.peek().is_some_and(|c| matches!(c, ' ' | '\t')) {
            self.bump();
        }
    }

    /// Reads the documents that were announced on the line that has just ended.
    pub(super) fn here_documents(&mut self, frame: &mut Frame) {
        for pending in std::mem::take(&mut frame.pending) {
            // Without its end, what follows is read as commands. Better too many than too few.
            let Some(body) = self.body(&pending, &mut frame.unclosed) else {
                continue;
            };
            let Some(owner) = pending.owner else { continue };
            let body = if pending.is_literal {
                body
            } else {
                fill_in(&body, self.state)
            };
            nested::here_document(self.state, owner, &body);
        }
    }

    fn body(&mut self, pending: &Pending, unclosed: &mut usize) -> Option<String> {
        if *unclosed == MAX_UNCLOSED {
            return None;
        }
        let rest = self.rest();
        let mut length = 0;
        for line in rest.split_inclusive('\n') {
            let mut text = line.trim_end_matches(['\n', '\r']);
            if pending.strip_tabs {
                text = text.trim_start_matches('\t');
            }
            // In `$(cat <<EOF ... EOF)` some shells let the parenthesis follow at once.
            let end = text.strip_prefix(pending.delimiter.as_str());
            if end.is_some_and(|end| end.is_empty() || end == ")") {
                let body = rest.get(..length)?;
                let tail = end.map_or(0, str::len);
                self.at += length + line.trim_end_matches(['\n', '\r']).len() - tail;
                return Some(body.to_owned());
            }
            length += line.len();
        }
        *unclosed += 1;
        None
    }
}
