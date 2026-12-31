//! What an agent sends on standard input: which tool it is about to use, and on what.
//!
//! Each agent has its own shape. They differ in names more than in structure, so this reads all of
//! them at once instead of asking who is calling.

#![forbid(unsafe_code)]

use crate::{
    dialect::Dialect,
    exit::{Failure, Result},
};
use cmdgate_core::Action;
use serde_json::{Map, Value};
use std::io::Read;

const MAX_INPUT: u64 = 16 * 1024 * 1024;

// The names of fields are written like this here: `file_path`, `filePath` and `FilePath` are all
// `filepath`.

const COMMANDS: [&str; 3] = ["command", "cmd", "commandline"];
const FOLDERS: [&str; 5] = ["workingdirectory", "workdir", "cwd", "directory", "dirpath"];
const FILES: [&str; 11] = [
    "filepath",
    "path",
    "paths",
    "filepaths",
    "notebookpath",
    "absolutepath",
    "targetfile",
    "file",
    "searchpath",
    "searchdirectory",
    "directorypath",
];
/// A search with `glob: ".env"` reads that file.
const GLOBS: [&str; 4] = ["glob", "globs", "include", "includes"];
const ADDRESSES: [&str; 2] = ["url", "uri"];
const SQL: [&str; 3] = ["sql", "statement", "statements"];
/// Parts of the names of tools that change files, whoever they belong to.
const WRITING: [&str; 11] = [
    "write", "edit", "patch", "replace", "create", "delete", "remove", "move", "rename",
    "notebook", "append",
];
/// Parts of the names of tools whose `query` is SQL. For most others it is a question.
const DATABASE: [&str; 6] = [
    "sql", "database", "postgres", "supabase", "sqlite", "bigquery",
];

/// One thing that the tool is about to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Shell(String),
    Argv(Vec<String>),
    Read(String),
    Write(String),
    Sql(String),
}

impl Step {
    pub(crate) fn action(&self) -> Action<'_> {
        match self {
            Self::Shell(line) => Action::Shell(line),
            Self::Argv(argv) => Action::Argv(argv),
            Self::Read(file) => Action::Read(file),
            Self::Write(file) => Action::Write(file),
            Self::Sql(sql) => Action::Sql(sql),
        }
    }
}

/// The input of a hook.
#[derive(Debug, Default)]
pub(crate) struct Payload {
    pub(crate) steps: Vec<Step>,
    /// Where the agent works.
    pub(crate) cwd: Option<String>,
    /// How the agent wants to be answered.
    pub(crate) dialect: Dialect,
    /// The agent goes on only because a hook has stopped it from stopping.
    pub(crate) is_repeated_stop: bool,
}

/// Reads all of stdin.
pub(crate) fn from_stdin() -> Result<Payload> {
    let mut bytes = Vec::new();
    let read = std::io::stdin()
        .lock()
        .take(MAX_INPUT + 1)
        .read_to_end(&mut bytes);
    // A byte that is not UTF-8 must not keep anybody from seeing the bytes around it.
    let text = String::from_utf8_lossy(&bytes);
    // Whoever sent something broken also needs an answer that it understands.
    Dialect::guess(&text).remember();
    read.map_err(|e| Failure::undecided(format!("cannot read stdin: {e}")))?;
    if bytes.len() as u64 > MAX_INPUT {
        return Err(Failure::undecided("the input is larger than 16 MiB"));
    }
    let payload = parse(&text)?;
    Dialect::of(&payload).remember();
    read_fields(&payload)
}

fn parse(text: &str) -> Result<Map<String, Value>> {
    let text = text.trim_start_matches('\u{feff}');
    if text.trim().is_empty() {
        let hint = "there is no input. Agents send JSON on stdin; to try a command, use --cmd";
        return Err(Failure::undecided(hint));
    }
    // JavaScript can write half of a surrogate pair, which is no valid text anywhere else.
    let parsed = serde_json::from_str(text)
        .or_else(|e| serde_json::from_str(&without_lone_surrogates(text)).map_err(|_| e));
    match parsed {
        Ok(Value::Object(payload)) => Ok(payload),
        Ok(_) => Err(Failure::undecided("the input is not a JSON object")),
        Err(e) => Err(Failure::undecided(format!(
            "the input is not valid JSON: {e}"
        ))),
    }
}

fn read_fields(payload: &Map<String, Value>) -> Result<Payload> {
    let text = |key: &str| payload.get(key).and_then(Value::as_str);
    let is_true = |key: &str| payload.get(key) == Some(&Value::Bool(true));
    let event = text("hook_event_name").or(text("hookEventName"));
    let event = event.unwrap_or_default().to_lowercase();
    let first = |key: &str| payload.get(key).and_then(|all| all.get(0)?.as_str());
    let mut found = Payload {
        cwd: text("cwd")
            .filter(|cwd| !cwd.is_empty())
            .or(first("workspace_roots"))
            .or(first("workspacePaths"))
            .map(str::to_owned),
        dialect: Dialect::of(payload),
        is_repeated_stop: is_true("stop_hook_active") || is_true("continuationActive"),
        steps: Vec::new(),
    };
    let is_antigravity = found.dialect == Dialect::Antigravity;
    let call = payload.get("toolCall").or(payload.get("tool_call"));
    match call.filter(|call| !call.is_null()) {
        Some(Value::Object(call)) => {
            let name = call.get("name").and_then(Value::as_str);
            found.add_call(name.unwrap_or_default(), call.get("args"))?;
        }
        // Only the events around a call have one.
        None if !is_antigravity || !(event.is_empty() || event.contains("tool")) => {}
        _ => return Err(Failure::undecided("`toolCall` is not an object")),
    }
    if is_antigravity {
        return Ok(found);
    }
    let tool = text("tool_name").or(text("tool")).unwrap_or_default();
    match payload.get("tool_input").or(payload.get("arguments")) {
        Some(Value::Null) | None => {
            let is_reading = event.contains("read");
            found.add_steps(payload, if is_reading { "read" } else { "" })?;
        }
        input => found.add_call(tool, input)?,
    }
    Ok(found)
}

impl Payload {
    /// Adds what a tool does with this input.
    fn add_call(&mut self, tool: &str, input: Option<&Value>) -> Result<()> {
        // Some agents pass on what the model wrote, which is JSON in a string.
        let inner = input.and_then(Value::as_str);
        let inner = inner.map(serde_json::from_str::<Value>);
        let input = match (&inner, input) {
            (Some(Ok(inner)), _) => Some(inner),
            (Some(Err(_)), Some(Value::String(line))) => {
                // Or just the command.
                self.steps.push(Step::Shell(line.clone()));
                None
            }
            (_, input) => input,
        };
        let input = match input {
            Some(Value::Object(input)) => input,
            Some(Value::Null) | None => return Ok(()),
            Some(_) => return Err(Failure::undecided("the input of the tool is not an object")),
        };
        let folder = values(input, &FOLDERS).find_map(Value::as_str);
        if let Some(folder) = folder.filter(|folder| !folder.is_empty()) {
            // It may be relative to where the agent is.
            self.cwd = Some(match &self.cwd {
                Some(cwd) if !folder.starts_with(['/', '~']) => format!("{cwd}/{folder}"),
                _ => folder.to_owned(),
            });
        }
        self.add_steps(input, &tool.to_lowercase())?;
        // A tool that calls the tool of a server.
        let text = |name: &str| values(input, &[name]).find_map(Value::as_str);
        if let Some(name) = text("toolname") {
            let server = text("servername").unwrap_or_default();
            let mut arguments = values(input, &["arguments"]);
            self.add_call(&format!("mcp__{server}__{name}"), arguments.next())?;
        }
        Ok(())
    }

    fn add_steps(&mut self, input: &Map<String, Value>, tool: &str) -> Result<()> {
        let steps = &mut self.steps;
        for value in values(input, &COMMANDS) {
            match value {
                Value::String(patch) if tool == "apply_patch" => {
                    steps.extend(patched(patch).map(|file| Step::Write(file.to_owned())));
                }
                Value::String(line) => steps.push(Step::Shell(line.clone())),
                Value::Array(argv) => {
                    let argv = argv.iter().map(|word| word.as_str().map(str::to_owned));
                    let argv: Option<Vec<_>> = argv.collect();
                    let wrong =
                        || Failure::undecided("the command is a list of other things than text");
                    let argv = argv.ok_or_else(wrong)?;
                    match argv.as_slice() {
                        [tool, patch] if tool == "apply_patch" => {
                            steps.extend(patched(patch).map(|file| Step::Write(file.to_owned())));
                        }
                        _ => steps.push(Step::Argv(argv)),
                    }
                }
                Value::Null => {}
                _ => return Err(Failure::undecided("the command is neither text nor a list")),
            }
        }
        // The name of a server says nothing about what its tools do.
        let own_name = tool.rsplit("__").next().unwrap_or_default();
        let is_writing = WRITING.iter().any(|part| own_name.contains(part));
        let mut file = |file: &str| {
            let file = local(file).unwrap_or_else(|| file.to_owned());
            steps.push(if is_writing {
                Step::Write(file)
            } else {
                Step::Read(file)
            });
        };
        texts(values(input, &FILES)).for_each(&mut file);
        let globs = texts(values(input, &GLOBS));
        globs
            .filter(|glob| !glob.starts_with('!'))
            .for_each(&mut file);
        let addresses = texts(values(input, &ADDRESSES));
        addresses
            .filter(|address| local(address).is_some())
            .for_each(&mut file);
        let is_database = DATABASE.iter().any(|part| tool.contains(part));
        let queries = if is_database { &["query"][..] } else { &[] };
        let queries = values(input, &SQL).chain(values(input, queries));
        steps.extend(texts(queries).map(|sql| Step::Sql(sql.to_owned())));
        Ok(())
    }
}

/// The values of all fields with one of these names, however they are written.
fn values<'a>(input: &'a Map<String, Value>, names: &[&str]) -> impl Iterator<Item = &'a Value> {
    let is_wanted = |key: &str| {
        let letters = || key.bytes().filter(|b| !matches!(b, b'_' | b'-'));
        let is_same = |name: &&str| {
            let letters = letters().map(|b| b.to_ascii_lowercase());
            letters.eq(name.bytes())
        };
        names.iter().any(is_same)
    };
    input
        .iter()
        .filter(move |(key, _)| is_wanted(key))
        .map(|(_, value)| value)
}

/// All texts, on their own or in a list.
fn texts<'a>(values: impl Iterator<Item = &'a Value>) -> impl Iterator<Item = &'a str> {
    values
        .flat_map(|value| match value {
            Value::Array(all) => all.as_slice(),
            one => std::slice::from_ref(one),
        })
        .filter_map(Value::as_str)
}

/// The path in an address like `file:///home/dev/a%20b`.
fn local(address: &str) -> Option<String> {
    let (scheme, rest) = address.split_at_checked(7)?;
    if !scheme.eq_ignore_ascii_case("file://") {
        return None;
    }
    let path = match rest.split_once('/') {
        Some((host, _)) => rest.get(host.len()..)?,
        None => rest,
    };
    let mut bytes = Vec::with_capacity(path.len());
    let mut parts = path.split('%');
    bytes.extend(parts.next()?.bytes());
    for part in parts {
        let (digits, after) = part.split_at_checked(2).unwrap_or((part, ""));
        let is_code = digits.len() == 2 && !digits.starts_with('+');
        let byte = u8::from_str_radix(digits, 16).ok();
        match byte.filter(|_| is_code) {
            Some(byte) => bytes.push(byte),
            None => bytes.extend(std::iter::once(b'%').chain(digits.bytes())),
        }
        bytes.extend(after.bytes());
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The files in the patch format of Codex.
fn patched(patch: &str) -> impl Iterator<Item = &str> {
    patch.lines().filter_map(|line| {
        let file = line.trim_start().strip_prefix("*** ")?;
        let (what, file) = file.split_once(": ")?;
        let is_file = matches!(what, "Add File" | "Update File" | "Delete File" | "Move to");
        is_file.then(|| file.trim())
    })
}

/// Replaces `\ud83d` without its other half.
fn without_lone_surrogates(text: &str) -> String {
    let unit = |text: &str| {
        let digits = text.strip_prefix("\\u")?.get(..4)?;
        u16::from_str_radix(digits, 16).ok()
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('\\') {
        let (before, escape) = rest.split_at_checked(start).unwrap_or((rest, ""));
        out.push_str(before);
        let next = escape.get(6..).and_then(unit);
        let (new, length) = match unit(escape) {
            Some(0xd800..=0xdbff) if matches!(next, Some(0xdc00..=0xdfff)) => (None, 12),
            Some(0xd800..=0xdfff) => (Some("\\ufffd"), 6),
            Some(_) => (None, 6),
            // A backslash and what comes after it, which could be another backslash.
            None => (None, 1 + escape.chars().nth(1).map_or(0, char::len_utf8)),
        };
        let (old, after) = escape.split_at_checked(length).unwrap_or((escape, ""));
        out.push_str(new.unwrap_or(old));
        rest = after;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests;
