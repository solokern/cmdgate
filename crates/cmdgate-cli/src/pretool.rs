//! `cmdgate pretool`: may the agent do this?

#![forbid(unsafe_code)]

use crate::{
    args::{Pretool, Test},
    config::{Config, Flags},
    exit::{self, ALLOWED, BLOCKED, Result},
    json, output,
    payload::{self, Payload, Step},
};
use cmdgate_core::{Block, Origin, Policy, Tier, Verdict};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// The answer to one call of a tool.
struct Answer {
    block: Option<Block>,
    /// Why there is no clear answer without a block.
    problems: Vec<String>,
    fail_closed: bool,
}

impl Answer {
    fn decision(&self) -> &'static str {
        match self {
            Self { block: Some(_), .. } => "block",
            Self { problems, .. } if !problems.is_empty() => "undecided",
            _ => "allow",
        }
    }

    fn code(&self) -> u8 {
        match self.decision() {
            "allow" => ALLOWED,
            "block" => BLOCKED,
            _ => exit::undecided(self.fail_closed),
        }
    }
}

/// Runs the hook and returns its exit code.
pub(crate) fn run(options: Pretool) -> Result<u8> {
    let payload = match options.line {
        Some(line) => Payload {
            steps: vec![Step::Shell(line)],
            ..Payload::default()
        },
        None => payload::from_stdin()?,
    };
    let is_cursor = payload.is_cursor;
    let flags = Flags {
        rules: options.rules.as_deref(),
        preset: options.preset,
        ..Flags::default()
    };
    let (block, problems) = check(&payload, &flags);
    let answer = Answer {
        block,
        problems,
        fail_closed: options.fail_closed,
    };
    if options.json {
        output::print(&render(&answer));
    } else if is_cursor {
        output::print(&for_cursor(&answer));
    }
    if !options.json && answer.code() != ALLOWED {
        output::warn(&describe(&answer));
    }
    Ok(answer.code())
}

/// The first rule that applies, and what kept others from being checked.
fn check(payload: &Payload, flags: &Flags<'_>) -> (Option<Block>, Vec<String>) {
    // Most tools have neither a command nor a file.
    if payload.steps.is_empty() {
        return (None, Vec::new());
    }
    let current = || std::env::current_dir().unwrap_or_default();
    let cwd = payload.cwd.as_ref().map_or_else(current, PathBuf::from);
    let config = Config::load(&cwd, flags);
    let cwd = cwd.to_str().filter(|cwd| cwd.starts_with(['/', '~']));
    let mut problems = config.problems;
    for step in &payload.steps {
        let verdict = config.policy.check(step.action(), cwd);
        if verdict.block.is_some() {
            return (verdict.block, problems);
        }
        problems.extend(out_of_time(&verdict));
    }
    (None, problems)
}

fn out_of_time(verdict: &Verdict) -> impl Iterator<Item = String> {
    let describe = |id| format!("the pattern of rule `{id}` took too long for this command");
    verdict.undecided.iter().map(describe)
}

/// What the agent reads.
fn describe(answer: &Answer) -> String {
    let mut lines = Vec::new();
    if let Some(block) = &answer.block {
        lines.push(format!("blocked by {}", rule(block)));
        lines.push(match block.origin {
            // Anybody could have written this, so it must not look like advice from the user.
            Origin::Repository => format!("  why: the repository says {:?}", block.reason),
            _ => format!("  why: {}", block.reason),
        });
        if !block.subject.is_empty() {
            lines.push(format!("  in: {}", block.subject));
        }
        if !block.hint.is_empty() && block.origin == Origin::Repository {
            lines.push(format!("  instead: the repository says {:?}", block.hint));
        } else if !block.hint.is_empty() {
            lines.push(format!("  instead: {}", block.hint));
        }
    } else {
        lines.push("not allowed, because it cannot be checked completely".to_owned());
    }
    lines.extend(
        answer
            .problems
            .iter()
            .map(|problem| format!("  problem: {problem}")),
    );
    lines.join("\n")
}

fn rule(block: &Block) -> String {
    let kind = match (block.origin, block.tier) {
        (_, Some(Tier::Floor)) => "always on",
        (Origin::BuiltIn, _) => "built in, the user can allow it",
        (Origin::User, _) => "set by the user",
        (Origin::Repository, _) => "set by .cmdgate.toml in this repository",
    };
    format!("{} ({kind})", block.rule)
}

fn render(answer: &Answer) -> String {
    #[derive(Serialize)]
    struct Body<'a> {
        exit_code: u8,
        decision: &'static str,
        rule: Option<RuleBody<'a>>,
        problems: &'a [String],
    }
    #[derive(Serialize)]
    struct RuleBody<'a> {
        id: &'a str,
        origin: String,
        can_be_allowed: bool,
        reason: &'a str,
        hint: &'a str,
        subject: &'a str,
    }
    let rule = answer.block.as_ref().map(|block| RuleBody {
        id: &block.rule,
        origin: block.origin.to_string(),
        can_be_allowed: block.origin == Origin::BuiltIn && block.tier != Some(Tier::Floor),
        reason: &block.reason,
        hint: &block.hint,
        subject: &block.subject,
    });
    let body = Body {
        exit_code: answer.code(),
        decision: answer.decision(),
        rule,
        problems: &answer.problems,
    };
    json::render("pretool", answer.code() == ALLOWED, body)
}

/// Cursor wants JSON even for a yes.
fn for_cursor(answer: &Answer) -> String {
    #[derive(Serialize)]
    struct Body {
        permission: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        agent_message: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        user_message: Option<String>,
    }
    let is_allowed = answer.code() == ALLOWED;
    let message = (!is_allowed).then(|| format!("cmdgate: {}", describe(answer)));
    let body = Body {
        permission: if is_allowed { "allow" } else { "deny" },
        agent_message: message.clone(),
        user_message: message,
    };
    serde_json::to_string(&body).unwrap_or_default() + "\n"
}

/// `cmdgate test`: what one file of rules says about one line. Nothing else has a say.
pub(crate) fn test(options: &Test) -> u8 {
    let cwd = std::env::current_dir().unwrap_or_default();
    let mut problems = Vec::new();
    let policy = only_rules(&options.rules, &mut problems);
    let verdict = policy.check_deny_rules(&options.line, cwd.to_str());
    problems.extend(out_of_time(&verdict));
    let answer = Answer {
        block: verdict.block,
        problems,
        fail_closed: false,
    };
    if options.json {
        output::print(&render(&answer));
        return answer.code();
    }
    let mut text = format!(
        "commands in this line, as patterns see them ({} rules):\n",
        policy.deny_rules().len()
    );
    for command in cmdgate_core::commands(&options.line, cwd.to_str()) {
        text.extend(["  ", &command, "\n"]);
    }
    if answer.code() == ALLOWED {
        text.push_str("no rule matches\n");
    }
    output::print(&text);
    if answer.code() != ALLOWED {
        output::warn(&describe(&answer));
    }
    answer.code()
}

fn only_rules(file: &Path, problems: &mut Vec<String>) -> Policy {
    let mut policy = Policy::new(None);
    let name = file.display().to_string();
    match cmdgate_core::read_config(file, cmdgate_core::Author::User) {
        Ok(Some(text)) => {
            let author = cmdgate_core::Author::User;
            let layer = crate::layer::Layer::parse(&text, &name, author, problems);
            layer.deny.into_iter().for_each(|rule| policy.deny(rule));
        }
        Ok(None) => problems.push(format!("{name} does not exist")),
        Err(why) => problems.push(format!("{name} {why}")),
    }
    policy
}
