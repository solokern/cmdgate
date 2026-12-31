//! What an agent sends on standard input: which tool it is about to use, and on what.
//!
//! Each agent has its own shape. They differ in names more than in structure, so this reads all of
//! them at once instead of asking who is calling.

#![forbid(unsafe_code)]

use crate::exit::{Failure, Result};
use cmdgate_core::Action;
use serde_json::{Map, Value};
use std::io::Read;

const MAX_INPUT: u64 = 16 * 1024 * 1024;

const COMMANDS: [&str; 4] = ["command", "cmd", "commandLine", "CommandLine"];
const FOLDERS: [&str; 6] = [
    "working_directory",
    "workdir",
    "cwd",
    "directory",
    "dir_path",
    "Cwd",
];
const FILES: [&str; 10] = [
    "file_path",
    "filePath",
    "path",
    "paths",
    "file_paths",
    "notebook_path",
    "absolute_path",
    "target_file",
    "AbsolutePath",
    "TargetFile",
];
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
    /// Cursor wants its answers as JSON.
    pub(crate) is_cursor: bool,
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
    read.map_err(|e| Failure::undecided(format!("cannot read stdin: {e}")))?;
    if bytes.len() as u64 > MAX_INPUT {
        return Err(Failure::undecided("the input is larger than 16 MiB"));
    }
    // A byte that is not UTF-8 must not keep anybody from seeing the bytes around it.
    parse(&String::from_utf8_lossy(&bytes))
}

pub(crate) fn parse(text: &str) -> Result<Payload> {
    let text = text.trim_start_matches('\u{feff}');
    if text.trim().is_empty() {
        let hint = "there is no input. Agents send JSON on stdin; to try a command, use --cmd";
        return Err(Failure::undecided(hint));
    }
    // JavaScript can write half of a surrogate pair, which is no valid text anywhere else.
    let parsed = serde_json::from_str(text)
        .or_else(|e| serde_json::from_str(&without_lone_surrogates(text)).map_err(|_| e));
    match parsed {
        Ok(Value::Object(payload)) => read(&payload),
        Ok(_) => Err(Failure::undecided("the input is not a JSON object")),
        Err(e) => Err(Failure::undecided(format!(
            "the input is not valid JSON: {e}"
        ))),
    }
}

fn read(payload: &Map<String, Value>) -> Result<Payload> {
    let text = |key: &str| payload.get(key).and_then(Value::as_str);
    let event = text("hook_event_name").unwrap_or_default();
    let workspace = payload
        .get("workspace_roots")
        .and_then(|roots| roots.get(0)?.as_str());
    let mut found = Payload {
        cwd: text("cwd")
            .filter(|cwd| !cwd.is_empty())
            .or(workspace)
            .map(str::to_owned),
        is_cursor: payload.contains_key("cursor_version"),
        is_repeated_stop: payload.get("stop_hook_active") == Some(&Value::Bool(true)),
        steps: Vec::new(),
    };
    let tool = text("tool_name")
        .or(text("tool"))
        .unwrap_or_default()
        .to_lowercase();
    let input = payload.get("tool_input").or(payload.get("arguments"));
    // Some agents pass on what the model wrote, which is JSON in a string.
    let inner = input
        .and_then(Value::as_str)
        .map(serde_json::from_str::<Value>);
    let input = match (&inner, input) {
        (Some(Ok(inner)), _) => Some(inner),
        (Some(Err(_)), Some(Value::String(line))) => {
            // Or just the command.
            found.steps.push(Step::Shell(line.clone()));
            None
        }
        (_, input) => input,
    };
    match input {
        Some(Value::Object(input)) => {
            let folder = FOLDERS.iter().find_map(|key| input.get(*key)?.as_str());
            if let Some(folder) = folder.filter(|folder| !folder.is_empty()) {
                // It may be relative to where the agent is.
                found.cwd = Some(match &found.cwd {
                    Some(cwd) if !folder.starts_with(['/', '~']) => format!("{cwd}/{folder}"),
                    _ => folder.to_owned(),
                });
            }
            steps(input, &tool, &mut found.steps)?;
        }
        Some(Value::Null) | None => {
            let is_reading = event.to_lowercase().contains("read");
            steps(
                payload,
                if is_reading { "read" } else { "" },
                &mut found.steps,
            )?;
        }
        Some(_) => return Err(Failure::undecided("`tool_input` is not an object")),
    }
    Ok(found)
}

fn steps(input: &Map<String, Value>, tool: &str, steps: &mut Vec<Step>) -> Result<()> {
    for value in COMMANDS.iter().filter_map(|key| input.get(*key)) {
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
    let is_writing = WRITING.iter().any(|part| tool.contains(part));
    let mut file = |file: &str| {
        let file = file.strip_prefix("file://").unwrap_or(file).to_owned();
        steps.push(if is_writing {
            Step::Write(file)
        } else {
            Step::Read(file)
        });
    };
    for value in FILES.iter().filter_map(|key| input.get(*key)) {
        match value {
            Value::String(name) => file(name),
            Value::Array(names) => names.iter().filter_map(Value::as_str).for_each(&mut file),
            _ => {}
        }
    }
    let text = |key: &str| input.get(key).and_then(Value::as_str);
    // `Grep` with `glob: ".env"` reads that file.
    if let Some(glob) = text("glob").filter(|glob| !glob.starts_with('!')) {
        file(glob);
    }
    if let Some(url) = text("url").filter(|url| url.starts_with("file://")) {
        file(url);
    }
    let is_database = DATABASE.iter().any(|part| tool.contains(part));
    let queries = SQL.iter().chain(is_database.then_some(&"query"));
    for value in queries.filter_map(|key| input.get(*key)) {
        match value {
            Value::String(sql) => steps.push(Step::Sql(sql.clone())),
            Value::Array(all) => {
                let all = all.iter().filter_map(Value::as_str);
                steps.extend(all.map(|sql| Step::Sql(sql.to_owned())));
            }
            _ => {}
        }
    }
    Ok(())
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
mod tests {
    use super::*;

    fn steps_of(text: &str) -> Vec<Step> {
        parse(text).unwrap().steps
    }

    fn shell(line: &str) -> Vec<Step> {
        vec![Step::Shell(line.to_owned())]
    }

    #[test]
    fn every_agent_has_its_own_shape() {
        for (text, want) in [
            (
                r#"{"tool_name":"Bash","tool_input":{"command":"ls"},"cwd":"/w"}"#,
                shell("ls"),
            ),
            (r#"{"command":"ls","cwd":"/w"}"#, shell("ls")),
            (
                r#"{"hook_event_name":"beforeShellExecution","command":"ls","cwd":"/w"}"#,
                shell("ls"),
            ),
            (
                r#"{"tool_name":"run_shell_command","tool_input":{"command":"ls"}}"#,
                shell("ls"),
            ),
            (
                r#"{"tool_name":"exec","tool_input":"{\"cmd\":\"ls\"}"}"#,
                shell("ls"),
            ),
            (
                r#"{"tool_name":"exec","tool_input":"ls -l"}"#,
                shell("ls -l"),
            ),
            (
                r#"{"tool_name":"shell","tool_input":{"command":["bash","-lc","ls"]}}"#,
                vec![Step::Argv(vec!["bash".into(), "-lc".into(), "ls".into()])],
            ),
            (
                r#"{"tool_name":"Read","tool_input":{"file_path":"/a"}}"#,
                vec![Step::Read("/a".into())],
            ),
            (
                r#"{"hook_event_name":"beforeReadFile","file_path":"/a","content":"x"}"#,
                vec![Step::Read("/a".into())],
            ),
            (
                r#"{"tool_name":"mcp__fs__write_file","tool_input":{"path":"/a"}}"#,
                vec![Step::Write("/a".into())],
            ),
            (
                r#"{"tool_name":"NotebookEdit","tool_input":{"notebook_path":"/a"}}"#,
                vec![Step::Write("/a".into())],
            ),
            (
                r#"{"tool_name":"Grep","tool_input":{"pattern":"x","path":"/a","glob":".env"}}"#,
                vec![Step::Read("/a".into()), Step::Read(".env".into())],
            ),
            (
                r#"{"tool_name":"read_many","tool_input":{"paths":["a","b"]}}"#,
                vec![Step::Read("a".into()), Step::Read("b".into())],
            ),
            (
                r#"{"tool_name":"mcp__postgres__run","tool_input":{"query":"select 1"}}"#,
                vec![Step::Sql("select 1".into())],
            ),
            (
                r#"{"tool_name":"WebSearch","tool_input":{"query":"drop table x"}}"#,
                vec![],
            ),
            (
                r#"{"tool_name":"TodoWrite","tool_input":{"todos":[]}}"#,
                vec![],
            ),
            (
                r#"{"hook_event_name":"Stop","stop_hook_active":true}"#,
                vec![],
            ),
        ] {
            assert_eq!(steps_of(text), want, "{text}");
        }
    }

    #[test]
    fn patches_name_their_files() {
        let patch = "*** Begin Patch\n*** Update File: a.rs\n@@\n-x\n+y\n*** Add File: b c.rs\n\
            +*** not a file\n*** Move to: d.rs\n*** End Patch";
        let text =
            serde_json::json!({"tool_name": "apply_patch", "tool_input": {"command": patch}});
        let want: Vec<_> = ["a.rs", "b c.rs", "d.rs"]
            .map(|f| Step::Write(f.into()))
            .into();
        assert_eq!(steps_of(&text.to_string()), want);
        let text = serde_json::json!({"tool_name": "shell", "tool_input": {"command": ["apply_patch", patch]}});
        assert_eq!(steps_of(&text.to_string()), want);
    }

    #[test]
    fn folders_come_from_the_tool_or_the_agent() {
        let cwd = |text: &str| parse(text).unwrap().cwd;
        let work = Some("/w".to_owned());
        assert_eq!(cwd(r#"{"command":"ls","cwd":"/w"}"#), work);
        assert_eq!(
            cwd(r#"{"command":"ls","cwd":"","workspace_roots":["/w"]}"#),
            work
        );
        assert_eq!(
            cwd(r#"{"cwd":"/x","tool_input":{"command":"ls","workdir":"/w"}}"#),
            work
        );
        let below = cwd(r#"{"cwd":"/x","tool_input":{"command":"ls","directory":"y"}}"#);
        assert_eq!(below.as_deref(), Some("/x/y"));
        assert_eq!(cwd(r#"{"command":"ls"}"#), None);
    }

    #[test]
    fn half_a_surrogate_pair_hides_nothing() {
        assert_eq!(
            steps_of(r#"{"command":"rm \ud83d -rf / \ude00"}"#),
            shell("rm \u{fffd} -rf / \u{fffd}")
        );
        assert_eq!(
            steps_of(r#"{"command":"a \ud83d\ude00 \\ud83d \u00e9"}"#),
            shell("a \u{1f600} \\ud83d \u{e9}")
        );
        assert_eq!(
            steps_of("{\"command\":\"\\ud83d \\ud83d\\ude00 \\\\ud83d\"}"),
            shell("\u{fffd} \u{1f600} \\ud83d")
        );
    }

    #[test]
    fn what_makes_no_sense_is_not_allowed() {
        for (text, want) in [
            ("", "no input"),
            (" \n", "no input"),
            ("ls -l", "not valid JSON"),
            ("[1]", "not a JSON object"),
            (r#"{"command": 1}"#, "neither text nor a list"),
            (r#"{"command": ["ls", 1]}"#, "other things than text"),
            (r#"{"tool_input": 1}"#, "not an object"),
            (r#"{"command": "ls""#, "not valid JSON"),
        ] {
            let failure = parse(text).unwrap_err();
            assert_eq!(failure.kind.code(), 3);
            assert!(failure.message.contains(want), "{text}: {failure:?}");
        }
    }
}
