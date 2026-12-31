//! Exit codes. For the agents that call it, 2 means "blocked", so nothing else may use that one.

#![forbid(unsafe_code)]

use cmdgate_core::sanitize_lines;

/// Nothing speaks against it.
pub(crate) const ALLOWED: u8 = 0;
/// A rule applies, or a check has failed.
pub(crate) const BLOCKED: u8 = 2;

/// Why cmdgate has no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The command line makes no sense.
    Usage,
    /// The configuration is broken or unsafe, or the input cannot be understood.
    Undecided,
}

/// The code for "nobody can tell". Some agents take every code but 2 for a yes, and those need
/// `--fail-closed`.
pub(crate) const fn undecided(fail_closed: bool) -> u8 {
    if fail_closed {
        BLOCKED
    } else {
        Kind::Undecided.code()
    }
}

impl Kind {
    pub(crate) const fn code(self) -> u8 {
        match self {
            Self::Usage => 64,
            Self::Undecided => 3,
        }
    }

    /// The name used in JSON.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Usage => "usage",
            Self::Undecided => "undecided",
        }
    }
}

/// An error on its way to the user. Its message can quote anything, so it is made safe to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Failure {
    pub(crate) kind: Kind,
    pub(crate) message: String,
}

pub(crate) type Result<T> = std::result::Result<T, Failure>;

impl Failure {
    pub(crate) fn usage(message: impl Into<String>) -> Self {
        Self {
            kind: Kind::Usage,
            message: sanitize_lines(&message.into()),
        }
    }

    pub(crate) fn undecided(message: impl Into<String>) -> Self {
        Self {
            kind: Kind::Undecided,
            message: sanitize_lines(&message.into()),
        }
    }
}
