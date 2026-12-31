//! What keeps cmdgate from a clear answer.

#![forbid(unsafe_code)]

use cmdgate_core::sanitize_lines;
use serde::Serialize;

/// A list of problems. They quote files and input that anybody could have written, so each one is
/// made safe to show when it is added.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(transparent)]
pub(crate) struct Problems(Vec<String>);

impl Problems {
    pub(crate) fn push(&mut self, problem: &str) {
        self.0.push(sanitize_lines(problem));
    }

    pub(crate) fn append(&mut self, mut others: Self) {
        self.0.append(&mut others.0);
    }

    /// Keeps the first ones and says so.
    pub(crate) fn truncate(&mut self, most: usize) {
        let Some(more @ 1..) = self.0.len().checked_sub(most) else {
            return;
        };
        self.0.truncate(most);
        self.push(&format!("and {more} more like these"));
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }
}
