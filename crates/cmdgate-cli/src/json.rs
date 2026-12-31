//! The JSON form. Its shape is a promise: see `schemas/v1.output.schema.json`.

#![forbid(unsafe_code)]

use crate::exit::Failure;
use serde::Serialize;

/// Goes up when a field changes its meaning or goes away. New fields do not count.
const SCHEMA_VERSION: u32 = 1;

#[derive(Serialize)]
struct Envelope<T> {
    schema_version: u32,
    kind: &'static str,
    ok: bool,
    #[serde(flatten)]
    body: T,
}

pub(crate) fn render<T: Serialize>(kind: &'static str, ok: bool, body: T) -> String {
    let envelope = Envelope {
        schema_version: SCHEMA_VERSION,
        kind,
        ok,
        body,
    };
    // Serializing plain structs of numbers and strings cannot fail.
    let mut out = serde_json::to_string(&envelope).unwrap_or_default();
    out.push('\n');
    out
}

pub(crate) fn failure(failure: &Failure, exit_code: u8) -> String {
    #[derive(Serialize)]
    struct Body<'a> {
        exit_code: u8,
        error: Reason<'a>,
    }
    #[derive(Serialize)]
    struct Reason<'a> {
        code: &'static str,
        message: &'a str,
    }
    let body = Body {
        exit_code,
        error: Reason {
            code: failure.kind.name(),
            message: &failure.message,
        },
    };
    render("error", false, body)
}
