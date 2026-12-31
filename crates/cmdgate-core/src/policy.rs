//! The rules of one user, and what they say about one tool call.

#![forbid(unsafe_code)]

use crate::{
    path::Paths,
    regex::{Budget, Exhausted, Regex},
    rules::{self, Finding, RULES, Rule, Settings, Tier},
    shell::{self, Script},
};
use std::{fmt, time::Duration};

/// How long all patterns of one origin may take for one call. A search takes some microseconds,
/// but a repository could ask for many hard ones.
const REPOSITORY_BUDGET: Duration = Duration::from_millis(20);
const USER_BUDGET: Duration = Duration::from_millis(250);

/// Who wrote a rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// It comes with cmdgate.
    BuiltIn,
    /// The user's own configuration, or a file that they named.
    User,
    /// The configuration in a repository, which nobody has to trust.
    Repository,
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::BuiltIn => "built-in",
            Self::User => "user",
            Self::Repository => "repository",
        })
    }
}

/// What the pattern of a [`DenyRule`] is compared with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Subject {
    /// Each command by itself, without quotes, and with known variables filled in. Also those
    /// inside of `$(...)` and `sh -c`.
    #[default]
    Command,
    /// The whole command line as the agent wrote it.
    Line,
    /// The absolute path of a file that a tool reads or writes.
    Path,
}

/// A rule that blocks whatever its pattern matches.
#[derive(Clone, Debug)]
pub struct DenyRule {
    /// The name in messages.
    pub id: String,
    /// What to look for.
    pub pattern: Regex,
    /// Where to look.
    pub subject: Subject,
    /// Why it is blocked.
    pub reason: String,
    /// What to do instead. May be empty.
    pub hint: String,
    /// Who wrote it.
    pub origin: Origin,
}

/// What a tool is about to do.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum Action<'a> {
    /// Run a line in a shell.
    Shell(&'a str),
    /// Start a program without a shell.
    Argv(&'a [String]),
    /// Read a file.
    Read(&'a str),
    /// Write, change or delete a file.
    Write(&'a str),
    /// Send a query to a database.
    Sql(&'a str),
}

/// Why a call must not happen.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Block {
    /// The rule that says so.
    pub rule: String,
    /// Who wrote the rule.
    pub origin: Origin,
    /// Whether it can be turned off. `None` for deny rules.
    pub tier: Option<Tier>,
    /// What is wrong with the call.
    pub reason: String,
    /// What to do instead. May be empty.
    pub hint: String,
    /// The part of the command line that the rule is about.
    pub subject: String,
}

/// The answer to one [`Action`].
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Verdict {
    /// The first rule that applies, those that cannot be turned off before all others.
    pub block: Option<Block>,
    /// Rules that did not finish in time. Without a `block`, the call is neither allowed nor
    /// blocked, and must not happen.
    pub undecided: Vec<String>,
}

impl Verdict {
    /// Every rule has been checked, and none applies.
    #[must_use]
    pub fn is_allowed(&self) -> bool {
        self.block.is_none() && self.undecided.is_empty()
    }
}

/// All rules that are on. The floor always is.
///
/// ```
/// use cmdgate_core::{Action, Policy};
///
/// let policy = Policy::new(Some("/home/dev"));
/// let check = |line| policy.check(Action::Shell(line), Some("/work"));
/// assert!(check("cargo test && git status").is_allowed());
///
/// let block = check(r#"X=/; bash -c "rm -rf $X""#).block.unwrap();
/// assert_eq!(block.rule, "critical-path");
/// assert_eq!(block.subject, "rm -rf /");
/// ```
#[derive(Clone, Debug)]
pub struct Policy {
    paths: Paths,
    settings: Settings,
    allowed: Vec<&'static str>,
    deny: Vec<DenyRule>,
}

impl Policy {
    /// Only the built-in rules, all of them on. `home` is what `~` stands for.
    #[must_use]
    pub fn new(home: Option<&str>) -> Self {
        Self {
            paths: Paths::new(home),
            settings: Settings::default(),
            allowed: Vec::new(),
            deny: Vec::new(),
        }
    }

    /// Turns a built-in rule off.
    ///
    /// # Errors
    ///
    /// If there is no such rule, or if it belongs to the floor.
    pub fn allow(&mut self, id: &str) -> Result<(), String> {
        let rule = RULES.iter().find(|rule| rule.id == id);
        let rule = rule.ok_or_else(|| format!("there is no built-in rule `{id}`"))?;
        if rule.tier == Tier::Floor {
            return Err(format!(
                "`{id}` is part of the floor and cannot be turned off"
            ));
        }
        self.allowed.push(rule.id);
        Ok(())
    }

    /// Protects more branches than `main` and `master` from force pushes. `*` stands for anything.
    pub fn protect_branch(&mut self, pattern: impl Into<String>) {
        self.settings.protected.push(pattern.into());
    }

    /// Says that a file with a name like `test.pem` holds no secret. `*` stands for anything.
    /// Places such as `~/.ssh` stay closed.
    pub fn not_secret(&mut self, pattern: &str) {
        self.settings.not_secret.push(pattern.to_lowercase());
    }

    /// Keeps agents from changing a folder, because cmdgate has its own files there.
    pub fn guard(&mut self, folder: &str) {
        let place = self.paths.place(folder, None);
        if place.is_absolute && place.parts.len() > 1 {
            self.paths.guarded.push(place.parts);
        }
    }

    /// Adds a rule. There is no way to remove one.
    pub fn deny(&mut self, rule: DenyRule) {
        self.deny.push(rule);
    }

    /// The rules added with [`Policy::deny`].
    #[must_use]
    pub fn deny_rules(&self) -> &[DenyRule] {
        &self.deny
    }

    /// Whether a built-in rule is on.
    #[must_use]
    pub fn is_on(&self, rule: &Rule) -> bool {
        rule.tier == Tier::Floor || !self.allowed.contains(&rule.id)
    }

    /// Checks what a tool is about to do in the folder `cwd`. The time it takes grows with the
    /// length of the text, and with nothing else.
    #[must_use]
    pub fn check(&self, action: Action<'_>, cwd: Option<&str>) -> Verdict {
        let is_on = |rule: &Rule| self.is_on(rule);
        match action {
            Action::Shell(line) => self.check_script(Some(line), &shell::read(line, cwd)),
            Action::Argv(argv) => self.check_script(None, &shell::read_argv(argv, cwd)),
            Action::Read(file) => self.check_file(file, cwd, false),
            Action::Write(file) => self.check_file(file, cwd, true),
            Action::Sql(sql) => {
                let found = rules::check_sql(sql).filter(|found| is_on(found.rule));
                match found {
                    Some(found) => blocked(found, shorten(sql)),
                    None => self.check_deny(&Texts {
                        line: Some(sql),
                        ..Texts::default()
                    }),
                }
            }
        }
    }

    /// Checks a command line against the rules added with [`Policy::deny`] only. For trying out
    /// a pattern, because a built-in rule could be faster.
    #[must_use]
    pub fn check_deny_rules(&self, line: &str, cwd: Option<&str>) -> Verdict {
        self.check_patterns(Some(line), &shell::read(line, cwd))
    }

    fn check_script(&self, line: Option<&str>, script: &Script) -> Verdict {
        let is_on = |rule: &Rule| self.is_on(rule);
        let found = rules::check_script(line, script, &self.paths, &self.settings, is_on);
        if let Some((found, at)) = found {
            let command = script
                .commands
                .get(at)
                .filter(|command| command.words.len() > 1);
            // `sh` alone explains nothing. In `curl ... | sh`, the rest of the line does.
            let subject = command.map(shell::Command::text);
            let subject = subject.as_deref().or(line).unwrap_or_default();
            return blocked(found, shorten(subject));
        }
        self.check_patterns(line, script)
    }

    fn check_patterns(&self, line: Option<&str>, script: &Script) -> Verdict {
        if self.deny.is_empty() {
            return Verdict::default();
        }
        let raw = script.commands.iter().filter_map(shell::Command::raw_text);
        let commands: Vec<_> = script
            .commands
            .iter()
            .map(shell::Command::text)
            .chain(raw)
            .collect();
        let joined = line.is_none().then(|| commands.join(" "));
        self.check_deny(&Texts {
            commands,
            line: line.or(joined.as_deref()),
            paths: Vec::new(),
        })
    }

    fn check_file(&self, file: &str, cwd: Option<&str>, is_write: bool) -> Verdict {
        let is_on = |rule: &Rule| self.is_on(rule);
        // A link with a harmless name can lead anywhere.
        let on_disk = self.paths.on_disk(file, cwd);
        let real = on_disk.as_deref().and_then(rules::real_path);
        let mut names = vec![file.to_owned()];
        names.extend(real);
        for name in &names {
            let found = rules::check_file(name, cwd, is_write, &self.paths, &self.settings, is_on);
            if let Some(found) = found {
                return blocked(found, shorten(file));
            }
        }
        if let (Some(on_disk), Some(first)) = (&on_disk, names.first_mut()) {
            *first = on_disk.to_string_lossy().into_owned();
        }
        self.check_deny(&Texts {
            paths: names,
            ..Texts::default()
        })
    }

    fn check_deny(&self, texts: &Texts<'_>) -> Verdict {
        let mut verdict = Verdict::default();
        for (origin, budget) in [
            (Origin::BuiltIn, USER_BUDGET),
            (Origin::User, USER_BUDGET),
            (Origin::Repository, REPOSITORY_BUDGET),
        ] {
            let mut budget = Budget::new(budget);
            for rule in self.deny.iter().filter(|rule| rule.origin == origin) {
                match texts.find(rule, &mut budget) {
                    Ok(None) => {}
                    Ok(Some(subject)) => {
                        verdict.block = Some(Block {
                            rule: rule.id.clone(),
                            origin,
                            tier: None,
                            reason: rule.reason.clone(),
                            hint: rule.hint.clone(),
                            subject: shorten(subject),
                        });
                        return verdict;
                    }
                    Err(Exhausted) => verdict.undecided.push(rule.id.clone()),
                }
            }
        }
        verdict
    }
}

/// What patterns are compared with.
#[derive(Default)]
struct Texts<'a> {
    commands: Vec<String>,
    line: Option<&'a str>,
    paths: Vec<String>,
}

impl Texts<'_> {
    fn find(&self, rule: &DenyRule, budget: &mut Budget) -> Result<Option<&str>, Exhausted> {
        let texts = match rule.subject {
            Subject::Command => self.commands.as_slice(),
            Subject::Path => self.paths.as_slice(),
            Subject::Line => {
                let line = self.line.unwrap_or_default();
                let is_match = !line.is_empty() && rule.pattern.is_match_within(line, budget)?;
                return Ok(is_match.then_some(line));
            }
        };
        for text in texts {
            if rule.pattern.is_match_within(text, budget)? {
                return Ok(Some(text));
            }
        }
        Ok(None)
    }
}

fn blocked(found: Finding, subject: String) -> Verdict {
    let block = Block {
        rule: found.rule.id.to_owned(),
        origin: Origin::BuiltIn,
        tier: Some(found.rule.tier),
        reason: found.reason,
        hint: found.rule.hint.to_owned(),
        subject,
    };
    Verdict {
        block: Some(block),
        undecided: Vec::new(),
    }
}

/// One line of at most 200 characters.
fn shorten(text: &str) -> String {
    let is_shown = |c: &char| !c.is_control() || c.is_whitespace();
    let spaced = |c: char| if c.is_whitespace() { ' ' } else { c };
    let mut short: String = text
        .chars()
        .filter(is_shown)
        .map(spaced)
        .take(200)
        .collect();
    if short.len() < text.len() && text.chars().nth(200).is_some() {
        short.push_str("...");
    }
    short
}

/// The commands in a line, as the patterns of deny rules see them.
///
/// ```
/// let commands = cmdgate_core::commands("cd web && sudo sh -c 'npm  \"ci\"'", None);
/// assert_eq!(commands, ["cd web", "sudo sh -c npm  \"ci\"", "sh -c npm  \"ci\"", "npm ci"]);
/// ```
#[must_use]
pub fn commands(line: &str, cwd: Option<&str>) -> Vec<String> {
    let script = shell::read(line, cwd);
    script.commands.iter().map(shell::Command::text).collect()
}
