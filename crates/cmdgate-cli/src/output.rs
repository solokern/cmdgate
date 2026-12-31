//! Writing to the terminal or a pipe that may be gone.

#![forbid(unsafe_code)]

use std::io::{self, Write};

/// Prints to stdout. A reader that has left changes nothing about the answer.
pub(crate) fn print(text: &str) {
    let mut stdout = io::stdout().lock();
    let _ = stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush());
}

/// Prints to stderr, which agents read as the reason for exit code 2.
pub(crate) fn warn(message: &str) {
    let _ = writeln!(io::stderr().lock(), "cmdgate: {}", message.trim_end());
}
