//! How an agent wants to be answered.

#![forbid(unsafe_code)]

use crate::{
    exit::{ALLOWED, BLOCKED},
    output,
};
use serde_json::{Map, Value, json};
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether an error, or a panic, has to be answered with JSON as well.
static IS_ANTIGRAVITY: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Dialect {
    /// The exit code decides, and stderr says why. Most agents do it like this.
    #[default]
    ExitCode,
    /// Reads JSON as well as the exit code.
    Cursor,
    /// Reads JSON, and takes every exit code but 0 for a broken hook that has no say.
    Antigravity,
}

impl Dialect {
    /// Recognizes the agent by the names of its fields.
    pub(crate) fn of(payload: &Map<String, Value>) -> Self {
        let has = |key: &str| payload.contains_key(key);
        let is_antigravity = has("toolCall")
            || has("tool_call")
            || (has("hookEventName") && (has("workspacePaths") || has("conversationId")));
        if has("cursor_version") {
            Self::Cursor
        } else if is_antigravity && !has("tool_name") && !has("tool_input") {
            Self::Antigravity
        } else {
            Self::ExitCode
        }
    }

    /// The same for a text that is not valid JSON, or only the start of it. The field that comes
    /// first decides, because everything after it could be a part of a command.
    pub(crate) fn guess(text: &str) -> Self {
        let find = |key: &str| text.find(&format!("\"{key}\""));
        let call = ["toolCall", "tool_call"].into_iter().filter_map(find).min();
        let other = ["tool_name", "tool_input", "hook_event_name", "command"];
        let other = other.into_iter().filter_map(find).min();
        match call {
            Some(call) if other.is_none_or(|other| call < other) => Self::Antigravity,
            _ => Self::ExitCode,
        }
    }

    /// From now on, a failure of cmdgate is answered in this dialect too.
    pub(crate) fn remember(self) {
        IS_ANTIGRAVITY.store(self == Self::Antigravity, Ordering::Relaxed);
    }

    /// The answer if there will be no other one. Returns the exit code.
    pub(crate) fn answer_failure(is_stop: bool, why: &str, code: u8) -> u8 {
        match (IS_ANTIGRAVITY.load(Ordering::Relaxed), is_stop) {
            (false, _) => code,
            (true, true) => Self::Antigravity.answer_stop(why, code),
            (true, false) => Self::Antigravity.answer_call(Some(why), code),
        }
    }

    /// Answers the question whether a tool may be used, with the reason if it may not. Returns the
    /// exit code.
    pub(crate) fn answer_call(self, denied: Option<&str>, code: u8) -> u8 {
        let message = denied.map(|why| format!("cmdgate: {why}"));
        match (self, message) {
            (Self::ExitCode, _) => return code,
            (Self::Cursor, None) => print(&json!({"permission": "allow"})),
            (Self::Cursor, Some(why)) => {
                print(&json!({"permission": "deny", "agent_message": why, "user_message": why}));
            }
            // This leaves the question to the user's own settings.
            (Self::Antigravity, None) => print(&json!({"decision": "allow"})),
            (Self::Antigravity, Some(why)) => print(&json!({"decision": "deny", "reason": why})),
        }
        match self {
            Self::Antigravity => ALLOWED,
            _ => code,
        }
    }

    /// Answers the question whether the agent may stop. These two go on because of the message,
    /// not because of the code.
    pub(crate) fn answer_stop(self, text: &str, code: u8) -> u8 {
        let is_blocked = code == BLOCKED;
        let message = format!("cmdgate: {text}");
        match self {
            Self::ExitCode => return code,
            Self::Cursor if is_blocked => print(&json!({"followup_message": message})),
            Self::Cursor => print(&json!({})),
            Self::Antigravity if is_blocked => {
                print(&json!({"decision": "continue", "reason": message}));
            }
            Self::Antigravity => print(&json!({"decision": "stop"})),
        }
        if is_blocked || self == Self::Antigravity {
            ALLOWED
        } else {
            code
        }
    }
}

fn print(answer: &Value) {
    output::print(&format!("{answer}\n"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_are_recognized_by_their_fields() {
        for (text, want) in [
            (r#"{"toolCall":{}}"#, Dialect::Antigravity),
            (r#"{"tool_call":null}"#, Dialect::Antigravity),
            (
                r#"{"hookEventName":"Stop","conversationId":"x"}"#,
                Dialect::Antigravity,
            ),
            (
                r#"{"hookEventName":"PreToolUse","tool_name":"x","tool_input":{}}"#,
                Dialect::ExitCode,
            ),
            (r#"{"hookEventName":"Stop"}"#, Dialect::ExitCode),
            (r#"{"cursor_version":"2.0"}"#, Dialect::Cursor),
            (r#"{"command":"toolCall"}"#, Dialect::ExitCode),
        ] {
            let payload: Value = serde_json::from_str(text).unwrap();
            assert_eq!(Dialect::of(payload.as_object().unwrap()), want, "{text}");
        }
    }

    #[test]
    fn broken_input_is_answered_too() {
        for (text, want) in [
            (r#"{"cwd":"/","toolCall":{"name":"#, Dialect::Antigravity),
            (
                r#"{"toolCall":{"args":{"command":"x""#,
                Dialect::Antigravity,
            ),
            // Whoever sends these does not know the JSON of Antigravity.
            (r#"{"tool_name":"Bash","toolCall":"#, Dialect::ExitCode),
            (
                r#"{"command":"echo '{\"toolCall\":1}'","toolCall""#,
                Dialect::ExitCode,
            ),
            (r#"{"command":"#, Dialect::ExitCode),
            ("", Dialect::ExitCode),
        ] {
            assert_eq!(Dialect::guess(text), want, "{text}");
        }
    }
}
