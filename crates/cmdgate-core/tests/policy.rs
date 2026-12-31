//! What users can change, and what they cannot.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::print_stderr,
    clippy::too_many_lines,
    reason = "a test may stop at the first surprise"
)]

use cmdgate_core::{Action, DenyRule, Origin, Policy, RULES, Regex, Subject, Tier};
use std::{fs, os::unix::fs::symlink};

fn policy() -> Policy {
    Policy::new(Some("/home/dev"))
}

fn rule(id: &str, pattern: &str, subject: Subject, origin: Origin) -> DenyRule {
    DenyRule {
        id: id.to_owned(),
        pattern: Regex::new(pattern).unwrap(),
        subject,
        reason: "because".to_owned(),
        hint: String::new(),
        origin,
    }
}

fn blocked_by(policy: &Policy, action: Action<'_>) -> Option<String> {
    let block = policy.check(action, Some("/work")).block;
    block.map(|block| block.rule)
}

fn line(policy: &Policy, line: &str) -> Option<String> {
    blocked_by(policy, Action::Shell(line))
}

#[test]
fn only_default_rules_can_be_turned_off() {
    let mut policy = policy();
    for rule in RULES {
        let result = policy.allow(rule.id);
        assert_eq!(result.is_ok(), rule.tier == Tier::Default, "{}", rule.id);
        assert_eq!(policy.is_on(rule), rule.tier == Tier::Floor, "{}", rule.id);
    }
    assert!(policy.allow("nope").is_err());
    for allowed in ["sudo ls", "git reset --hard", "env", "chmod 777 x"] {
        assert_eq!(line(&policy, allowed), None, "{allowed}");
    }
    assert_eq!(
        line(&policy, "sudo rm -rf /").as_deref(),
        Some("critical-path")
    );
}

#[test]
fn branches_can_be_protected_but_never_the_other_way_round() {
    let mut policy = policy();
    let push = "git push -f origin release/1.x";
    assert_eq!(line(&policy, push), None);
    policy.protect_branch("release/*");
    assert_eq!(line(&policy, push).as_deref(), Some("git-force-push"));
    assert!(line(&policy, "git push -f origin main").is_some());
    assert_eq!(line(&policy, "git push -f origin topic"), None);
}

#[test]
fn exceptions_are_for_names_and_not_for_places() {
    let mut policy = policy();
    policy.not_secret("Test*.pem");
    assert_eq!(line(&policy, "cat certs/test-ca.pem"), None);
    for closed in ["cat certs/prod.pem", "cat ~/.ssh/test-ca.pem", "cat .env"] {
        assert_eq!(
            line(&policy, closed).as_deref(),
            Some("secret-read"),
            "{closed}"
        );
    }
}

#[test]
fn guarded_folders_can_be_read_and_not_changed() {
    let mut policy = policy();
    policy.guard("/home/dev/.config/cmdgate");
    // This would close everything.
    policy.guard("/");
    let file = "/home/dev/.config/cmdgate/config.toml";
    assert_eq!(blocked_by(&policy, Action::Read(file)), None);
    let hit = blocked_by(&policy, Action::Write(file));
    assert_eq!(hit.as_deref(), Some("guard-config"));
    for change in [
        "echo > ~/.config/cmdgate/config.toml",
        "rm -r ~/.config/cmdgate",
        "sed -i s/a/b/ ~/.config/cmdgate/config.toml",
    ] {
        assert_eq!(
            line(&policy, change).as_deref(),
            Some("guard-config"),
            "{change}"
        );
    }
    assert_eq!(blocked_by(&policy, Action::Write("/work/a.rs")), None);
}

#[test]
fn deny_rules_look_where_they_say() {
    let mut policy = policy();
    policy.deny(rule("npm", "^npm i", Subject::Command, Origin::User));
    policy.deny(rule("two", "&& *$", Subject::Line, Origin::User));
    policy.deny(rule(
        "gen",
        r"/generated/[^/]*\.rs$",
        Subject::Path,
        Origin::User,
    ));
    for hit in [
        "npm install",
        "a; FOO=1 npm i x",
        "sh -c 'npm i'",
        "echo $(\\npm i)",
    ] {
        assert_eq!(line(&policy, hit).as_deref(), Some("npm"), "{hit}");
    }
    assert_eq!(line(&policy, "echo npm i"), None);
    assert_eq!(line(&policy, "ls && ").as_deref(), Some("two"));
    for file in ["/work/generated/a.rs", "generated/a.rs"] {
        assert_eq!(
            blocked_by(&policy, Action::Write(file)).as_deref(),
            Some("gen"),
            "{file}"
        );
        assert_eq!(
            blocked_by(&policy, Action::Read(file)).as_deref(),
            Some("gen"),
            "{file}"
        );
    }
    assert_eq!(blocked_by(&policy, Action::Write("src/a.rs")), None);
    let argv = ["npm", "i", "a b"].map(str::to_owned);
    assert_eq!(
        blocked_by(&policy, Action::Argv(&argv)).as_deref(),
        Some("npm")
    );
}

#[test]
fn the_floor_speaks_first_and_a_repository_last() {
    let mut policy = policy();
    policy.deny(rule("theirs", ".", Subject::Line, Origin::Repository));
    assert_eq!(line(&policy, "ls").as_deref(), Some("theirs"));
    policy.deny(rule("mine", ".", Subject::Line, Origin::User));
    let block = policy.check(Action::Shell("ls"), None).block.unwrap();
    assert_eq!(
        (block.rule.as_str(), block.origin, block.tier),
        ("mine", Origin::User, None)
    );
    // The default rule is named first, but the floor is more important.
    assert_eq!(
        line(&policy, "sudo ls; cat .env").as_deref(),
        Some("secret-read")
    );
    assert_eq!(line(&policy, "sudo ls").as_deref(), Some("sudo"));
}

#[test]
fn queries_of_database_tools_are_read() {
    let mut policy = policy();
    let sql = Action::Sql("SELECT 1; DROP TABLE users");
    assert_eq!(blocked_by(&policy, sql).as_deref(), Some("sql-destructive"));
    assert_eq!(
        blocked_by(&policy, Action::Sql("SELECT 'DROP TABLE x'")),
        None
    );
    policy.allow("sql-destructive").unwrap();
    assert_eq!(blocked_by(&policy, sql), None);
}

#[test]
fn files_are_judged_by_where_they_lead() {
    let folder = std::env::temp_dir().join(format!("cmdgate-policy-{}", std::process::id()));
    fs::create_dir_all(folder.join(".aws")).unwrap();
    fs::write(folder.join(".aws/credentials"), "x").unwrap();
    symlink(".aws", folder.join("docs")).unwrap();
    symlink("nowhere", folder.join("dangling")).unwrap();
    let policy = Policy::new(folder.to_str());
    let check = |name: &str| {
        let cwd = folder.to_str();
        policy
            .check(Action::Read(name), cwd)
            .block
            .map(|block| block.rule)
    };
    assert_eq!(check("docs/credentials").as_deref(), Some("secret-read"));
    assert_eq!(check("~/docs/credentials").as_deref(), Some("secret-read"));
    assert_eq!(check("dangling"), None);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn messages_fit_on_one_line() {
    let long = format!("rm -rf / {}\n\u{1b}[31m", "é".repeat(5000));
    let block = policy().check(Action::Shell(&long), None).block.unwrap();
    assert!(block.subject.chars().count() <= 203, "{}", block.subject);
    assert!(!block.subject.contains(['\n', '\u{1b}']));
}
