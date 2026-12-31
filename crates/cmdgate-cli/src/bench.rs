//! `cmdgate bench`: how long an agent waits, measured on this computer.

#![forbid(unsafe_code)]

use crate::{
    exit::{ALLOWED, Failure, Result},
    json, output,
};
use cmdgate_core::{Action, Policy};
use serde::Serialize;
use std::{
    hint::black_box,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const PAYLOAD: &str = r#"{"tool_name":"Bash","tool_input":{"command":"cd app && npm ci && git status --short | head -20"},"cwd":"/"}"#;
/// The longest command that an agent is likely to send.
const LARGE: usize = 64 * 1024;

#[derive(Serialize)]
struct Row {
    name: &'static str,
    runs: usize,
    median_ms: f64,
    p95_ms: f64,
    max_ms: f64,
}

pub(crate) fn run(runs: usize, as_json: bool) -> Result<u8> {
    let own = std::env::current_exe();
    let own = own.map_err(|e| Failure::undecided(format!("cannot find this program: {e}")))?;
    let nothing = ["/usr/bin/true", "/bin/true"].map(Path::new);
    let nothing = nothing.into_iter().find(|path| path.exists());
    // They take turns, so that whatever else the computer does slows both down.
    let (mut times, mut empty) = (Vec::with_capacity(runs), Vec::with_capacity(runs));
    // The first start reads the program from disk.
    for i in 0..=runs {
        let hook = start(&own, &["pretool"]);
        let hook =
            hook.map_err(|e| Failure::undecided(format!("cannot start this program: {e}")))?;
        let nothing = nothing.and_then(|path| start(path, &[]).ok());
        if i > 0 {
            times.push(hook);
            empty.extend(nothing);
        }
    }
    let mut rows = vec![row("the whole hook, as an agent calls it", times)];
    if !empty.is_empty() {
        rows.push(row("for comparison: a program that does nothing", empty));
    }
    let policy = Policy::new(Some("/home/dev"));
    let line = "cd app && npm ci && git status --short | head -20";
    for (name, line) in [
        ("rules only: an ordinary command", line.to_owned()),
        ("rules only: 50,000 times `a`", "a".repeat(50_000)),
        ("rules only: 64 KiB of quotes", "\"'`$(".repeat(LARGE / 5)),
        (
            "rules only: 64 KiB of commands",
            "ls -l a;".repeat(LARGE / 8),
        ),
    ] {
        let time = || {
            let start = Instant::now();
            black_box(policy.check(Action::Shell(black_box(&line)), Some("/")));
            start.elapsed()
        };
        rows.push(row(name, (0..runs.min(50)).map(|_| time()).collect()));
    }
    if as_json {
        #[derive(Serialize)]
        struct Body {
            exit_code: u8,
            results: Vec<Row>,
        }
        let body = Body {
            exit_code: ALLOWED,
            results: rows,
        };
        output::print(&json::render("bench", true, body));
        return Ok(ALLOWED);
    }
    let mut text = format!(
        "{:<44} {:>9} {:>9} {:>9}\n",
        "milliseconds", "median", "p95", "max"
    );
    let lines = rows.iter().map(|row| {
        let Row {
            name,
            median_ms,
            p95_ms,
            max_ms,
            ..
        } = row;
        format!("{name:<44} {median_ms:>9.3} {p95_ms:>9.3} {max_ms:>9.3}\n")
    });
    text.extend(lines);
    output::print(&text);
    Ok(ALLOWED)
}

/// How long a program takes from start to end, with a payload on stdin.
fn start(program: &Path, args: &[&str]) -> std::io::Result<Duration> {
    let start = Instant::now();
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        // A program that does nothing may be gone already.
        let _ = stdin.write_all(PAYLOAD.as_bytes());
    }
    child.wait()?;
    Ok(start.elapsed())
}

fn row(name: &'static str, mut times: Vec<Duration>) -> Row {
    times.sort();
    let at = |percent: usize| {
        let index = (times.len() * percent / 100).min(times.len().saturating_sub(1));
        times
            .get(index)
            .map_or(0.0, |time| time.as_secs_f64() * 1000.0)
    };
    Row {
        name,
        runs: times.len(),
        median_ms: at(50),
        p95_ms: at(95),
        max_ms: at(100),
    }
}
