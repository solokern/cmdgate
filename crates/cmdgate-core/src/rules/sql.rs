//! Statements that delete whole tables.

#![forbid(unsafe_code)]

use super::{Finding, SQL, Scene, Step};

const CLIENTS: [&str; 16] = [
    "psql",
    "pgcli",
    "mysql",
    "mycli",
    "mariadb",
    "sqlite3",
    "sqlcmd",
    "cockroach",
    "clickhouse",
    "clickhouse-client",
    "duckdb",
    "bq",
    "snowsql",
    "wrangler",
    "supabase",
    "usql",
];
/// `docker exec -it db psql -c ...`: the client may come after some other words.
const FIRST_WORDS: usize = 12;
/// How far back in the pipeline the SQL can be.
const LOOK_BACK: usize = 8;

pub(super) fn check(scene: &Scene<'_>, step: Step<'_>) -> Option<Finding> {
    let command = step.command;
    let texts = || command.args().iter().map(|word| word.text.as_str());
    let found = |why: String| Some(Finding::new(&SQL, why));
    let has = |wanted: &[&str]| texts().any(|text| wanted.contains(&text));
    match step.program {
        "dropdb" => return found("`dropdb` deletes a whole database".to_owned()),
        "mysqladmin" if has(&["drop"]) => {
            return found("`mysqladmin drop` deletes a whole database".to_owned());
        }
        "redis-cli" => {
            let mut words = texts().map(str::to_ascii_lowercase);
            let flush = words.find(|word| word == "flushall" || word == "flushdb")?;
            return found(format!("`{flush}` deletes all keys"));
        }
        "mongosh" | "mongo" => {
            let mut drops = texts().filter(|text| text.contains(".dropDatabase("));
            return drops
                .next()
                .and_then(|_| found("It deletes a whole database".to_owned()));
        }
        _ => {}
    }
    let name = |word: &str| word.rsplit('/').next().map(str::to_ascii_lowercase);
    let mut first = command.words.iter().take(FIRST_WORDS);
    let is_client =
        first.any(|word| name(&word.text).is_some_and(|n| CLIENTS.contains(&n.as_str())));
    if !is_client || command.is_wrapper {
        return None;
    }
    let std::ops::Range { start, end } = command.input;
    let near = start.max(end.saturating_sub(LOOK_BACK))..end;
    let fed = scene.script.commands.get(near).unwrap_or_default();
    let fed = fed.iter().flat_map(|command| {
        let args = command.args().iter().map(|word| word.text.as_str());
        args.chain(command.stdin.iter().map(|text| &**text))
    });
    let own = texts().chain(command.stdin.iter().map(|text| &**text));
    let mut statements = own
        .chain(fed)
        .filter(|text| text.contains(char::is_whitespace));
    statements.find_map(check_text)
}

/// Checks SQL. Text in quotes and comments does not count.
pub(crate) fn check_text(sql: &str) -> Option<Finding> {
    let mut words: Vec<String> = Vec::new();
    let mut tokens = Tokens {
        rest: sql,
        is_open: false,
    };
    loop {
        let token = tokens.next();
        match token {
            Some(token) if token != ";" => words.push(token.to_ascii_uppercase()),
            _ => {
                if let Some(why) = statement(&words) {
                    return Some(Finding::new(&SQL, why));
                }
                words.clear();
                token?;
            }
        }
    }
}

fn statement(words: &[String]) -> Option<String> {
    let word = |at: usize| words.get(at).map_or("", String::as_str);
    if word(0) == "TRUNCATE" {
        return Some("`TRUNCATE` deletes every row".to_owned());
    }
    // One look at the end is enough for all, or this would not be linear.
    let last_where = words
        .iter()
        .rposition(|word| word == "WHERE" || word == "USING");
    for at in 0..words.len() {
        let next = word(at + 1);
        if word(at) == "DROP" && matches!(next, "DATABASE" | "SCHEMA" | "TABLE" | "KEYSPACE") {
            return Some(format!("`DROP {next}` cannot be undone"));
        }
        if word(at) == "DELETE" && next == "FROM" && last_where.is_none_or(|last| last < at) {
            return Some("`DELETE` without `WHERE` deletes every row".to_owned());
        }
    }
    None
}

/// Words and semicolons.
struct Tokens<'s> {
    rest: &'s str,
    /// There is a comment without an end, so nobody has to look for one again.
    is_open: bool,
}

impl<'s> Iterator for Tokens<'s> {
    type Item = &'s str;

    fn next(&mut self) -> Option<&'s str> {
        loop {
            let is_word = |c: char| c.is_alphanumeric() || c == '_';
            let start = self
                .rest
                .find(|c: char| is_word(c) || ";'\"`-/".contains(c))?;
            let text = self.rest.get(start..)?;
            let first = text.chars().next()?;
            let after = text.get(first.len_utf8()..)?;
            // An open end hides nothing: what comes after it is read as usual.
            let skip = |end: &str, from: &'s str| from.split_once(end).map(|(_, rest)| rest);
            match first {
                ';' => {
                    self.rest = after;
                    return text.get(..1);
                }
                '\'' | '"' | '`' => self.rest = skip(text.get(..1)?, after).unwrap_or(after),
                '-' if after.starts_with('-') => self.rest = skip("\n", after).unwrap_or_default(),
                '/' if after.starts_with('*') && !self.is_open => {
                    let end = skip("*/", after);
                    self.is_open = end.is_none();
                    self.rest = end.unwrap_or(after);
                }
                '-' | '/' => self.rest = after,
                _ => {
                    let end = text.find(|c: char| !is_word(c)).unwrap_or(text.len());
                    let (word, rest) = text.split_at_checked(end)?;
                    self.rest = rest;
                    return Some(word);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_that_delete_everything() {
        for sql in [
            "DROP DATABASE x",
            "select 1; drop  table if exists users;",
            "drop/**/schema public cascade",
            "TRUNCATE TABLE users",
            "BEGIN; truncate users; COMMIT",
            "DELETE FROM users",
            "delete from users -- where id = 1",
            "DELETE FROM a WHERE x; DELETE FROM b",
            "it's; drop table x",
        ] {
            assert!(check_text(sql).is_some(), "{sql}");
        }
        for sql in [
            "SELECT 'DROP TABLE x'",
            "DELETE FROM users WHERE id = 1",
            "ALTER TABLE x DROP COLUMN y",
            "SELECT TRUNCATE(1.5, 1)",
            "-- DROP TABLE x\nSELECT 1",
            "/* DROP TABLE x */ SELECT 1",
            "CREATE TABLE \"drop table\" (id int)",
            "",
        ] {
            assert!(check_text(sql).is_none(), "{sql}");
        }
        for hostile in ["'", "/*", "/* ", "--", "DELETE FROM ", "\"'`"] {
            let start = std::time::Instant::now();
            check_text(&hostile.repeat(30_000));
            assert!(start.elapsed().as_millis() < 500, "{hostile}");
        }
    }
}
