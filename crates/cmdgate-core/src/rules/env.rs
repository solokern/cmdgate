//! Environment variables hold the tokens of the person who started the agent.

#![forbid(unsafe_code)]

use super::{ENV_DUMP, Finding, Scene, Step, quote};
use crate::shell::{Command, Script, Word, options_end};
use std::ops::Range;

/// Parts of names such as `GITHUB_TOKEN` and `DB_PASSWORD`.
const SECRET: [&str; 11] = [
    "APIKEY",
    "CREDENTIAL",
    "CREDENTIALS",
    "PASSPHRASE",
    "PASSWD",
    "PASSWORD",
    "PAT",
    "SECRET",
    "SECRETS",
    "TOKEN",
    "TOKENS",
];
/// `KEY` alone can be anything, after one of these it is a secret.
const KEY: [&str; 11] = [
    "ACCESS",
    "ADMIN",
    "API",
    "AUTH",
    "DEPLOY",
    "ENCRYPTION",
    "MASTER",
    "PRIVATE",
    "ROLE",
    "SECRET",
    "SIGNING",
];
/// They show what they are given, or most of it.
const VIEWERS: [&str; 19] = [
    "awk", "base64", "bat", "cat", "cut", "fold", "grep", "head", "hexdump", "less", "more", "nl",
    "od", "rev", "sed", "sort", "tail", "tee", "xxd",
];

pub(super) fn check(scene: &Scene<'_>, step: Step<'_>) -> Option<Finding> {
    if step.command.is_wrapper {
        return None;
    }
    if dumps(step) && !only_names(scene, step.index) {
        let why = "It prints all environment variables, with every token in them";
        return Some(Finding::new(&ENV_DUMP, why));
    }
    if scene.captured.get(step.index).is_some_and(|c| *c) {
        return None;
    }
    let what = printed(step)?;
    let goes_on = step
        .command
        .writes()
        .any(|word| !word.text.starts_with("/dev/"));
    let reader = scene.readers(step.index).next();
    let is_used = reader.is_some_and(|(_, program)| !VIEWERS.contains(&program));
    if goes_on || is_used {
        return None;
    }
    let why = format!("It prints {what}");
    Some(Finding::new(&ENV_DUMP, why))
}

/// Whether the output of each command goes somewhere else than to the agent, because it is in a
/// `$(...)`. In `echo $(...)` it still ends up on the screen.
pub(super) fn captured(script: &Script, programs: &[String]) -> Vec<bool> {
    let commands = || script.commands.iter().zip(programs);
    let shows = |program: &str| {
        VIEWERS.contains(&program) || matches!(program, "echo" | "print" | "printf")
    };
    let readers = commands().filter(|(command, program)| !command.is_wrapper && !shows(program));
    let is_read = covered(script, readers.map(|(command, _)| &command.input));
    let takes = commands()
        .zip(is_read)
        .filter(|((command, program), is_read)| {
            *is_read || !shows(program) || writes_file(Some(command))
        });
    let words = takes.flat_map(|((command, _), _)| &command.words);
    let computed = words.filter(|word| word.is_computed());
    let arguments = computed.map(|word| &word.runs);
    covered(script, arguments.chain(&script.assigned))
}

/// Which commands are in one of the ranges.
fn covered<'r>(script: &Script, ranges: impl Iterator<Item = &'r Range<usize>>) -> Vec<bool> {
    // How many ranges start and end at each command. The sum so far says how many are open.
    let mut changes = vec![0_isize; script.commands.len() + 1];
    for range in ranges.filter(|range| !range.is_empty()) {
        if let Some(start) = changes.get_mut(range.start) {
            *start += 1;
        }
        if let Some(end) = changes.get_mut(range.end) {
            *end -= 1;
        }
    }
    let mut open = 0;
    let is_open = |change: &isize| {
        open += change;
        open > 0
    };
    changes.iter().map(is_open).collect()
}

fn dumps(step: Step<'_>) -> bool {
    let args = step.command.args();
    let texts: Vec<&str> = args.iter().map(|word| word.text.as_str()).collect();
    match step.program {
        "env" => options_end(args, &["-u", "-C"], true) == args.len(),
        "printenv" => texts.iter().all(|text| text.starts_with('-')),
        "export" | "set" => matches!(texts.as_slice(), [] | ["-p"]),
        "declare" | "typeset" => {
            matches!(
                texts.as_slice(),
                [] | ["-x" | "-p" | "-px" | "-xp"] | ["-x", "-p"] | ["-p", "-x"]
            )
        }
        _ => step.command.code.iter().any(|code| {
            let dense: String = code.chars().filter(|c| !c.is_whitespace()).collect();
            let dumps = [
                "print(os.environ)",
                "print(dict(os.environ))",
                "console.log(process.env)",
                "stringify(process.env)",
                "stringify(process.env,",
            ];
            // `node -p process.env`
            dense == "process.env" || dumps.iter().any(|dump| dense.contains(dump))
        }),
    }
}

/// `env | cut -d= -f1`, `env | wc -l` and `env | grep '^NODE'` keep the values to themselves.
fn only_names(scene: &Scene<'_>, index: usize) -> bool {
    if writes_file(scene.script.commands.get(index)) {
        return false;
    }
    for (command, program) in scene.readers(index) {
        let has = |options: &[&str]| {
            let mut args = command.args().iter();
            args.any(|word| options.contains(&word.text.as_str()))
        };
        match program {
            "cut" if has(&["-d="]) && has(&["-f1"]) => return true,
            "wc" => return true,
            "awk" if has(&["-F="]) && has(&["{print $1}", "{ print $1 }"]) => return true,
            "grep" | "egrep" | "rg" if has(&["-q", "-c", "--quiet", "--count"]) => return true,
            "grep" | "egrep" | "rg" => return is_narrow(command),
            "sort" | "head" | "tail" if !writes_file(Some(command)) => {}
            _ => return false,
        }
    }
    false
}

fn writes_file(command: Option<&Command>) -> bool {
    command.is_some_and(|command| command.writes().any(|word| word.text != "/dev/null"))
}

/// It asks for certain variables, and not for secret ones.
fn is_narrow(command: &Command) -> bool {
    let mut args = command.args().iter().map(|word| word.text.as_str());
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "_^=|\\-".contains(c);
    let inverts = command.args().iter().any(|word| {
        let text = word.text.as_str();
        text == "--invert-match"
            || (text.starts_with('-') && !text.starts_with("--") && text.contains('v'))
    });
    let pattern = args.find(|text| !text.starts_with('-')).unwrap_or_default();
    let names = pattern
        .split(['|', '\\', '^', '='])
        .filter(|name| !name.is_empty());
    let mut names = names.peekable();
    !inverts
        && names.peek().is_some()
        && pattern.chars().all(is_plain)
        && names.all(|name| name.len() > 2 && !is_secret(name) && !hints(name))
}

/// `grep -i key` finds all keys.
fn hints(pattern: &str) -> bool {
    let pattern = pattern.to_ascii_uppercase();
    ["KEY", "PASS", "AUTH", "CRED", "TOK", "SEC", "API"]
        .iter()
        .any(|part| pattern.contains(part))
}

/// Commands that print an access token.
const TOKENS: [(&str, &[&str]); 8] = [
    ("aws", &["configure", "export-credentials"]),
    ("az", &["account", "get-access-token"]),
    ("gcloud", &["auth", "print-access-token"]),
    ("gcloud", &["auth", "print-identity-token"]),
    ("gh", &["auth", "token"]),
    ("heroku", &["auth:token"]),
    ("kubectl", &["config", "view", "--raw"]),
    ("op", &["read"]),
];

/// The secret that the command prints.
fn printed(step: Step<'_>) -> Option<String> {
    let args = step.command.args();
    match step.program {
        "echo" | "printf" | "print" => {
            let mut unknown = args.iter().flat_map(|word: &Word| &word.unknown);
            let found = unknown.find(|variable| is_secret(&variable.name))?;
            Some(format!("the value of `${}`", found.name))
        }
        "printenv" => {
            let found = args.iter().find(|word| is_secret(&word.text))?;
            Some(format!("the value of {}", quote(&found.text)))
        }
        program => {
            let is_verb = |verb: &&[&str]| {
                args.len() >= verb.len() && args.iter().zip(*verb).all(|(a, v)| a.text == *v)
            };
            let mut known = TOKENS.iter().filter(|(name, _)| *name == program);
            known.find(|(_, verb)| is_verb(verb))?;
            Some("an access token".to_owned())
        }
    }
}

/// Whether a variable with this name is likely to hold a secret.
fn is_secret(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    let mut before = "";
    for part in name.split('_') {
        if SECRET.contains(&part) || (part == "KEY" && KEY.contains(&before)) {
            return true;
        }
        before = part;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_secrets() {
        for name in [
            "GITHUB_TOKEN",
            "OPENAI_API_KEY",
            "AWS_SECRET_ACCESS_KEY",
            "db_password",
            "TOKEN",
            "SUPABASE_SERVICE_ROLE_KEY",
        ] {
            assert!(is_secret(name), "{name}");
        }
        for name in [
            "PATH",
            "TOKENIZERS_PARALLELISM",
            "CACHE_KEY",
            "KEY",
            "PUBLIC_KEY",
            "",
            "_",
        ] {
            assert!(!is_secret(name), "{name}");
        }
    }
}
