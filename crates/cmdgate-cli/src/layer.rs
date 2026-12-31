//! One configuration file.

#![forbid(unsafe_code)]

use crate::{preset::Preset, problems::Problems};
use cmdgate_core::{
    Author, DenyRule, Origin, Regex, Subject, sanitize, shorten,
    verify::{Check, CheckCommand},
};
use std::time::Duration;
use toml::{Table, Value};

const DEFAULT_LIMIT: Duration = Duration::from_secs(300);
const MAX_LIMIT: i64 = 3600;
/// Limits for what comes with a repository, which must not be able to slow every command down.
const MAX_RULES: usize = 32;
const MAX_PATTERN: usize = 512;
const MAX_SIZE: usize = 4096;
const MAX_TEXT: usize = 200;
const MAX_PROBLEMS: usize = 10;
const MAX_ID: usize = 64;

/// What a file says. All of it is optional.
#[derive(Debug, Default)]
pub(crate) struct Layer {
    pub(crate) preset: Option<Preset>,
    pub(crate) allow: Vec<String>,
    pub(crate) protected_branches: Vec<String>,
    pub(crate) not_secret: Vec<String>,
    pub(crate) trusted_repos: Vec<String>,
    pub(crate) repo_rules: Option<bool>,
    pub(crate) deny: Vec<DenyRule>,
    pub(crate) verify: Vec<Entry>,
}

/// A check, and the repository it is for.
#[derive(Debug)]
pub(crate) struct Entry {
    pub(crate) repo: Option<String>,
    pub(crate) check: Check,
}

impl Layer {
    /// Takes everything that makes sense, and adds the rest to `problems`.
    pub(crate) fn parse(text: &str, name: &str, author: Author, problems: &mut Problems) -> Self {
        let mut reader = Reader {
            name,
            author,
            problems: Problems::default(),
        };
        let mut layer = Self::default();
        match text.parse::<Table>() {
            Ok(table) => {
                for (key, value) in table {
                    layer.set(&key, value, &mut reader);
                }
            }
            Err(e) => reader.not_toml(text, &e),
        }
        if author == Author::Anybody {
            reader.problems.truncate(MAX_PROBLEMS);
        }
        problems.append(reader.problems);
        layer
    }

    fn set(&mut self, key: &str, value: Value, reader: &mut Reader<'_>) {
        let is_users = matches!(
            key,
            "preset" | "allow" | "not_secret" | "trusted_repos" | "repo_rules"
        );
        if is_users && reader.author == Author::Anybody {
            let why = "is only for the user's own file. A repository can add rules, nothing else";
            return reader.problem(key, why);
        }
        match key {
            "preset" => {
                let name = reader.string(key, value);
                self.preset = name.and_then(|name| match name.parse::<Preset>() {
                    Ok(preset) => Some(preset),
                    Err(why) => {
                        reader.problem(key, &why);
                        None
                    }
                });
            }
            "allow" => self.allow = reader.strings(key, value),
            "protected_branches" => self.protected_branches = reader.strings(key, value),
            "not_secret" => self.not_secret = reader.strings(key, value),
            "trusted_repos" => self.trusted_repos = reader.strings(key, value),
            "repo_rules" => match value.as_bool() {
                Some(value) => self.repo_rules = Some(value),
                None => reader.problem(key, "must be true or false"),
            },
            "deny" => {
                let tables = reader.tables(key, value).into_iter().enumerate();
                self.deny = tables
                    .filter_map(|(i, table)| reader.deny(i + 1, table))
                    .collect();
            }
            "verify" => {
                let tables = reader.tables(key, value).into_iter().enumerate();
                self.verify = tables
                    .filter_map(|(i, table)| reader.verify(i + 1, table))
                    .collect();
            }
            _ => reader.problem(key, "is not a known setting"),
        }
    }
}

struct Reader<'a> {
    name: &'a str,
    author: Author,
    problems: Problems,
}

impl Reader<'_> {
    fn problem(&mut self, key: &str, why: &str) {
        let name = self.name;
        let (key, why) = (self.quote(key), self.quote(why));
        self.problems.push(&format!("{name}: `{key}` {why}"));
    }

    /// Text that goes to the agent. A repository must not get room for a story.
    fn quote(&self, text: &str) -> String {
        match self.author {
            Author::Anybody => shorten(text, MAX_TEXT),
            Author::User => sanitize(text),
        }
    }

    fn not_toml(&mut self, text: &str, error: &toml::de::Error) {
        let name = self.name;
        // The whole message shows the line, which helps nobody but the owner of the file.
        let why = match self.author {
            Author::User => error.to_string(),
            Author::Anybody => {
                let start = error.span().map_or(0, |span| span.start);
                let before = text.get(..start).unwrap_or_default();
                let line = before.matches('\n').count() + 1;
                format!("line {line}: {}", self.quote(error.message()))
            }
        };
        self.problems
            .push(&format!("{name} is not valid TOML: {}", why.trim()));
    }

    fn string(&mut self, key: &str, value: Value) -> Option<String> {
        if let Value::String(text) = value {
            return Some(text);
        }
        self.problem(key, "must be a string");
        None
    }

    fn strings(&mut self, key: &str, value: Value) -> Vec<String> {
        let Value::Array(values) = value else {
            self.problem(key, "must be a list of strings");
            return Vec::new();
        };
        values
            .into_iter()
            .filter_map(|value| self.string(key, value))
            .collect()
    }

    fn tables(&mut self, key: &str, value: Value) -> Vec<Table> {
        let Value::Array(mut values) = value else {
            self.problem(key, &format!("must be written as [[{key}]]"));
            return Vec::new();
        };
        if self.author == Author::Anybody && values.len() > MAX_RULES {
            let why = format!("has more than {MAX_RULES} entries. The first ones are in force");
            self.problem(key, &why);
            values.truncate(MAX_RULES);
        }
        let mut tables = Vec::new();
        for value in values {
            match value {
                Value::Table(table) => tables.push(table),
                _ => self.problem(key, &format!("must be written as [[{key}]]")),
            }
        }
        tables
    }

    /// Takes a string out of a table. What stays in there at the end is not known.
    fn take(&mut self, table: &mut Table, entry: &str, key: &str) -> Option<String> {
        let value = table.remove(key)?;
        self.string(&format!("{entry}.{key}"), value)
    }

    fn rest(&mut self, table: &Table, entry: &str) {
        for key in table.keys() {
            self.problem(&format!("{entry}.{key}"), "is not a known setting");
        }
    }

    fn deny(&mut self, number: usize, mut table: Table) -> Option<DenyRule> {
        let is_foreign = self.author == Author::Anybody;
        let id = self.take(&mut table, &format!("deny[{number}]"), "id");
        let entry = id
            .as_ref()
            .map_or(format!("deny[{number}]"), |id| format!("deny {id}"));
        let id = id.unwrap_or_else(|| {
            self.problem(&entry, "needs an id");
            format!("deny-{number}")
        });
        let subject = match self.take(&mut table, &entry, "on").as_deref() {
            None | Some("command") => Subject::Command,
            Some("line") => Subject::Line,
            Some("path") => Subject::Path,
            Some(_) => {
                self.problem(&format!("{entry}.on"), "is one of command, line, path");
                Subject::Command
            }
        };
        let mut text = |key: &str| {
            let text = self.take(&mut table, &entry, key).unwrap_or_default();
            self.quote(&text)
        };
        let (reason, hint) = (text("reason"), text("hint"));
        let pattern = self.take(&mut table, &entry, "pattern");
        self.rest(&table, &entry);
        let Some(pattern) = pattern else {
            self.problem(&entry, "needs a pattern, so it is not in force");
            return None;
        };
        let regex = if !is_foreign {
            Regex::new(&pattern)
        } else if pattern.len() <= MAX_PATTERN {
            Regex::with_size(&pattern, MAX_SIZE)
        } else {
            let why =
                format!("has a pattern of more than {MAX_PATTERN} bytes, so it is not in force");
            self.problem(&entry, &why);
            return None;
        };
        let pattern = match regex {
            Ok(regex) => regex,
            Err(e) => {
                self.problem(&entry, &format!("is not in force: {e}"));
                return None;
            }
        };
        let reason = if reason.is_empty() {
            self.quote(&format!("It matches the pattern {}", pattern.as_str()))
        } else {
            reason
        };
        let origin = if is_foreign {
            Origin::Repository
        } else {
            Origin::User
        };
        Some(DenyRule {
            id: sanitize(&id).chars().take(MAX_ID).collect(),
            pattern,
            subject,
            reason,
            hint,
            origin,
        })
    }

    fn verify(&mut self, number: usize, mut table: Table) -> Option<Entry> {
        let entry = format!("verify[{number}]");
        let run = self.take(&mut table, &entry, "run");
        let repo = match self.author {
            Author::User => self.take(&mut table, &entry, "repo"),
            // It cannot speak for other repositories.
            Author::Anybody => None,
        };
        let paths = table.remove("paths");
        let paths = paths.map(|paths| self.strings(&format!("{entry}.paths"), paths));
        let limit = match table.remove("timeout") {
            None => DEFAULT_LIMIT,
            Some(Value::Integer(seconds @ 1..=MAX_LIMIT)) => {
                Duration::from_secs(seconds.unsigned_abs())
            }
            Some(_) => {
                let why = format!("must be a number of seconds from 1 to {MAX_LIMIT}");
                self.problem(&format!("{entry}.timeout"), &why);
                DEFAULT_LIMIT
            }
        };
        self.rest(&table, &entry);
        let Some(run) = run else {
            self.problem(&entry, "needs a command: run = \"cargo test\"");
            return None;
        };
        match CheckCommand::parse(&run) {
            Ok(command) => {
                let paths = paths.unwrap_or_default();
                let check = Check {
                    command,
                    paths,
                    limit,
                };
                Some(Entry { repo, check })
            }
            Err(why) => {
                let name = self.name;
                let why = self.quote(&why);
                self.problems.push(&format!("{name}: {entry}: {why}"));
                None
            }
        }
    }
}
