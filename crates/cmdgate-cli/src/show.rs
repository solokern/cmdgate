//! `cmdgate config`: what is in force, and why.

#![forbid(unsafe_code)]

use crate::{
    config::{Config, Flags},
    exit::{self, ALLOWED},
    json, output,
    place::show,
    preset::STRICT,
    problems::Problems,
};
use cmdgate_core::{RULES, Tier, sanitize};
use serde::Serialize;

#[derive(Serialize)]
struct Body<'a> {
    exit_code: u8,
    preset: &'static str,
    allow: &'a [String],
    user_file: Option<String>,
    files: Vec<String>,
    repository: Option<String>,
    rules: Vec<RuleBody>,
    checks: Vec<String>,
    checks_not_trusted: &'a [String],
    problems: &'a Problems,
}

#[derive(Serialize)]
struct RuleBody {
    id: String,
    origin: String,
    is_on: bool,
    can_be_allowed: bool,
    blocks: String,
}

pub(crate) fn run(as_json: bool) -> u8 {
    let cwd = std::env::current_dir().unwrap_or_default();
    let config = Config::load(&cwd, &Flags::default());
    let code = if config.problems.is_empty() {
        ALLOWED
    } else {
        exit::undecided(false)
    };
    let body = Body {
        exit_code: code,
        preset: config.preset.name(),
        allow: &config.allow,
        user_file: config.places.config_file().as_deref().map(show),
        files: config.files.iter().map(|file| show(file)).collect(),
        repository: config.root.as_deref().map(show),
        rules: rules(&config),
        checks: config
            .checks
            .iter()
            .map(|check| sanitize(check.command.as_str()))
            .collect(),
        checks_not_trusted: &config.not_trusted,
        problems: &config.problems,
    };
    if as_json {
        output::print(&json::render("config", code == ALLOWED, body));
    } else {
        output::print(&text(&body));
    }
    code
}

fn rules(config: &Config) -> Vec<RuleBody> {
    let built_in = RULES.iter().map(|rule| RuleBody {
        id: rule.id.to_owned(),
        origin: "built-in".to_owned(),
        is_on: config.policy.is_on(rule),
        can_be_allowed: rule.tier != Tier::Floor,
        blocks: rule.blocks.to_owned(),
    });
    let own = config.policy.deny_rules().iter().map(|rule| RuleBody {
        id: rule.id.clone(),
        origin: rule.origin.to_string(),
        is_on: true,
        can_be_allowed: STRICT.iter().any(|extra| extra.id == rule.id),
        blocks: rule.reason.clone(),
    });
    built_in.chain(own).collect()
}

fn text(body: &Body<'_>) -> String {
    let mut lines = vec![format!("preset      {}", body.preset)];
    let is_read = |file: &String| body.files.contains(file);
    let user = body.user_file.as_ref().map(|file| {
        let note = if is_read(file) { "" } else { " (not in use)" };
        format!("{file}{note}")
    });
    lines.push(format!(
        "your file   {}",
        user.as_deref().unwrap_or("none, HOME is not set")
    ));
    let repository = body.repository.as_deref().unwrap_or("none");
    lines.push(format!("repository  {repository}"));
    lines.push("\nrules".to_owned());
    for rule in &body.rules {
        let state = match rule {
            RuleBody { is_on: false, .. } => "off",
            RuleBody {
                can_be_allowed: true,
                ..
            } => "on",
            RuleBody { origin, .. } if origin == "built-in" => "always",
            RuleBody { origin, .. } => origin,
        };
        lines.push(format!("  {state:<10}  {:<22}  {}", rule.id, rule.blocks));
    }
    if !body.checks.is_empty() || !body.checks_not_trusted.is_empty() {
        lines.push("\nchecks".to_owned());
        lines.extend(
            body.checks
                .iter()
                .map(|command| format!("  runs        {command}")),
        );
        let ignored = body.checks_not_trusted.iter();
        lines.extend(ignored.map(|command| format!("  not trusted {command}")));
    }
    if !body.problems.is_empty() {
        lines.push("\nproblems".to_owned());
        lines.extend(body.problems.iter().map(|problem| format!("  {problem}")));
    }
    lines.join("\n") + "\n"
}
