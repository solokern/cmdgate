//! The rules that come with cmdgate.
//!
//! Each looks at one command of a [`Script`], with quotes, variables and wrappers already out of
//! the way. The floor has no switch: nothing in this crate can turn one of its rules off.

#![forbid(unsafe_code)]

mod critical;
mod env;
mod git;
mod network;
mod protect;
mod secrets;
mod sql;
mod system;

use crate::{
    path::{Paths, Place},
    shell::{self, Command, Script, Word},
};
use std::cell::{Cell, RefCell};

/// Whether a rule can be turned off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    /// Always on. No file, flag or preset changes that.
    Floor,
    /// On, until the user turns it off in their own configuration. A repository cannot.
    Default,
}

/// A rule that comes with cmdgate.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Rule {
    /// The name in messages and in `allow`.
    pub id: &'static str,
    /// Whether it can be turned off.
    pub tier: Tier,
    /// What it blocks.
    pub blocks: &'static str,
    /// What to do instead.
    pub hint: &'static str,
}

const fn rule(id: &'static str, tier: Tier, blocks: &'static str, hint: &'static str) -> Rule {
    Rule {
        id,
        tier,
        blocks,
        hint,
    }
}

static CRITICAL_PATH: Rule = rule(
    "critical-path",
    Tier::Floor,
    "Deleting, or changing the owner or mode of, /, the home folder, system folders or everything in them",
    "Name the exact folder to delete, below the project or a temporary folder.",
);
static DISK_WIPE: Rule = rule(
    "disk-wipe",
    Tier::Floor,
    "Formatting or overwriting disks: mkfs, dd of=/dev/..., diskutil erase",
    "Work on a disk image file. A person has to do this to a real disk.",
);
static FORK_BOMB: Rule = rule(
    "fork-bomb",
    Tier::Floor,
    "Functions that start copies of themselves without end",
    "There is no safe variant of this command.",
);
static FORCE_PUSH: Rule = rule(
    "git-force-push",
    Tier::Floor,
    "Force-pushing to, or deleting, main, master and other protected branches",
    "Push a branch of your own and open a pull request: git push -u origin my-branch",
);
static PIPE_TO_SHELL: Rule = rule(
    "pipe-to-shell",
    Tier::Floor,
    "Running code that was just downloaded or decoded, before anyone could read it",
    "Download to a file, read it, then run it in a separate command.",
);
static SECRET_READ: Rule = rule(
    "secret-read",
    Tier::Floor,
    "Reading, copying, uploading or committing files with credentials",
    "Read a template such as .env.example. To see which names are set, ask the person.",
);
static SECRET_WRITE: Rule = rule(
    "secret-write",
    Tier::Floor,
    "Writing into places for credentials, such as ~/.ssh/authorized_keys",
    "Show the person what to add and where.",
);
static GUARD_CONFIG: Rule = rule(
    "guard-config",
    Tier::Floor,
    "Changing the configuration or the state of cmdgate",
    "Only the person may change what is guarded. Show them the lines to add.",
);
static TOO_COMPLEX: Rule = rule(
    "too-complex",
    Tier::Floor,
    "Commands that are nested or expanded too deeply to be read",
    "Put the steps into a script file, or run them one by one.",
);
static RM_UNSET: Rule = rule(
    "rm-unset-variable",
    Tier::Default,
    "rm -rf \"$DIR/\"*, which deletes / if DIR is empty",
    "Let the shell stop if it is empty: rm -rf \"${DIR:?}\"/*",
);
static GIT_DISCARD: Rule = rule(
    "git-discard",
    Tier::Default,
    "Throwing away uncommitted work: git reset --hard, git clean -f, git checkout ., rm -rf .git",
    "Keep a copy with `git stash -u`, or use `git reset --keep`, which refuses to lose changes.",
);
static SQL: Rule = rule(
    "sql-destructive",
    Tier::Default,
    "DROP DATABASE, SCHEMA or TABLE, TRUNCATE, and DELETE without WHERE",
    "Put it in a migration that a person can review, or delete with a WHERE clause.",
);
static ENV_DUMP: Rule = rule(
    "env-dump",
    Tier::Default,
    "Printing all environment variables, or one that is named like a secret",
    "Names only: env | cut -d= -f1. Is it set: echo ${NAME:+set}",
);
static WORLD_WRITABLE: Rule = rule(
    "world-writable",
    Tier::Default,
    "chmod 777 and other modes that let every user write",
    "Give the least that works, such as chmod u+x or chmod 755.",
);
static SUDO: Rule = rule(
    "sudo",
    Tier::Default,
    "Commands as another user: sudo, doas, su, pkexec",
    "Do it without root, or ask the person to run it.",
);
static AGENT_SETTINGS: Rule = rule(
    "agent-settings",
    Tier::Default,
    "Changing the settings that decide which hooks run, such as ~/.claude/settings.json",
    "Show the person the change, so that they can make it.",
);

/// All built-in rules, the floor first.
pub static RULES: [&Rule; 16] = [
    &CRITICAL_PATH,
    &DISK_WIPE,
    &FORK_BOMB,
    &FORCE_PUSH,
    &PIPE_TO_SHELL,
    &SECRET_READ,
    &SECRET_WRITE,
    &GUARD_CONFIG,
    &TOO_COMPLEX,
    &RM_UNSET,
    &GIT_DISCARD,
    &SQL,
    &ENV_DUMP,
    &WORLD_WRITABLE,
    &SUDO,
    &AGENT_SETTINGS,
];

/// A rule that applies, and to what.
#[derive(Debug)]
pub(crate) struct Finding {
    pub(crate) rule: &'static Rule,
    pub(crate) reason: String,
}

impl Finding {
    fn new(rule: &'static Rule, reason: impl Into<String>) -> Self {
        let reason = reason.into();
        Self { rule, reason }
    }
}

/// What the user has set, as far as built-in rules are concerned.
#[derive(Clone, Debug, Default)]
pub(crate) struct Settings {
    /// Patterns for branches besides `main` and `master`.
    pub(crate) protected: Vec<String>,
    /// Files that only look like secrets, as patterns for whole paths.
    pub(crate) not_secret: Vec<String>,
}

/// Everything that a rule can know about the command line.
pub(crate) struct Scene<'a> {
    pub(crate) script: &'a Script,
    /// The program of each command.
    programs: Vec<String>,
    /// How many of the commands before each one bring code from outside.
    sources: Vec<usize>,
    pub(crate) paths: &'a Paths,
    pub(crate) settings: &'a Settings,
    /// The output of the command goes on to another one, or into a variable: `$(...)`.
    captured: Vec<bool>,
    /// The branch that an earlier command on the line has switched to.
    branch: RefCell<Option<String>>,
    /// Files that earlier commands on the line have downloaded.
    downloads: RefCell<Vec<Place>>,
    /// How many more times a rule may look at the disk.
    looks: Cell<usize>,
}

/// Following links costs some 10 microseconds each.
const MAX_LOOKS: usize = 32;

impl<'a> Scene<'a> {
    pub(crate) fn new(script: &'a Script, paths: &'a Paths, settings: &'a Settings) -> Self {
        let programs: Vec<_> = script.commands.iter().map(Command::program).collect();
        let mut sources = vec![0];
        for (command, program) in script.commands.iter().zip(&programs) {
            let before = sources.last().copied().unwrap_or(0);
            sources.push(before + usize::from(network::is_source(command, program)));
        }
        Self {
            captured: env::captured(script, &programs),
            script,
            programs,
            sources,
            paths,
            settings,
            branch: RefCell::new(None),
            downloads: RefCell::new(Vec::new()),
            looks: Cell::new(MAX_LOOKS),
        }
    }

    fn may_look(&self) -> bool {
        let left = self.looks.get();
        self.looks.set(left.saturating_sub(1));
        left > 0
    }

    /// The first finding of a rule that is on, those of the floor before all others.
    pub(crate) fn check(&self, is_on: impl Fn(&Rule) -> bool) -> Option<(Finding, usize)> {
        let mut later = None;
        for (index, (command, program)) in
            self.script.commands.iter().zip(&self.programs).enumerate()
        {
            for check in CHECKS {
                let found = check(
                    self,
                    Step {
                        command,
                        program,
                        index,
                    },
                );
                match found {
                    Some(found) if found.rule.tier == Tier::Floor => return Some((found, index)),
                    Some(found) if later.is_none() && is_on(found.rule) => {
                        later = Some((found, index));
                    }
                    _ => {}
                }
            }
        }
        if self.script.too_complex {
            let why = "The command is nested or expanded too deeply to be checked";
            return Some((Finding::new(&TOO_COMPLEX, why), 0));
        }
        later
    }

    fn place(&self, step: Step<'_>, text: &str) -> Place {
        self.paths.place(text, step.command.cwd.as_deref())
    }

    /// Whether one of these commands brings code from outside.
    fn has_source(&self, range: &std::ops::Range<usize>) -> bool {
        self.sources.get(range.end) > self.sources.get(range.start)
    }

    /// The commands after this one in its pipeline.
    fn readers(&self, index: usize) -> impl Iterator<Item = (&Command, &str)> {
        let after = self
            .script
            .commands
            .iter()
            .zip(&self.programs)
            .skip(index + 1);
        let near = after.take(64).filter(|(command, _)| !command.is_wrapper);
        let readers = near.filter(move |(command, _)| command.input.contains(&index));
        readers.map(|(command, program)| (command, program.as_str()))
    }
}

/// One command of the script.
#[derive(Clone, Copy)]
struct Step<'a> {
    command: &'a Command,
    program: &'a str,
    index: usize,
}

type Check = fn(&Scene<'_>, Step<'_>) -> Option<Finding>;

/// The floor comes first, because the first finding is the one to report.
const CHECKS: [Check; 13] = [
    critical::check,
    system::disk_wipe,
    git::force_push,
    network::pipe_to_shell,
    protect::guard_config,
    secrets::check,
    critical::unset_variable,
    git::discard,
    sql::check,
    env::check,
    system::world_writable,
    protect::agent_settings,
    system::sudo,
];

/// Checks a whole command line.
pub(crate) fn check_script(
    text: Option<&str>,
    script: &Script,
    paths: &Paths,
    settings: &Settings,
    is_on: impl Fn(&Rule) -> bool,
) -> Option<(Finding, usize)> {
    if text.is_some_and(system::is_fork_bomb) {
        let why = "It starts copies of itself until the machine stops";
        return Some((Finding::new(&FORK_BOMB, why), 0));
    }
    Scene::new(script, paths, settings).check(is_on)
}

/// Checks a file that a tool is about to read or write.
pub(crate) fn check_file(
    path: &str,
    cwd: Option<&str>,
    is_write: bool,
    paths: &Paths,
    settings: &Settings,
    is_on: impl Fn(&Rule) -> bool,
) -> Option<Finding> {
    let place = paths.place(path, cwd);
    let mut found = secrets::check_place(path, &place, is_write, paths, settings);
    if is_write {
        found = found.or_else(|| protect::check_place(path, &place, paths));
    }
    found.filter(|found| found.rule.tier == Tier::Floor || is_on(found.rule))
}

pub(crate) use secrets::real_path;
pub(crate) use sql::check_text as check_sql;

/// `-rf`, `-fr`, `-r -f` or `--recursive`.
fn has_flag(args: &[Word], short: &[char], long: &[&str]) -> bool {
    args.iter()
        .take_while(|word| word.text != "--")
        .any(|word| {
            let text = word.text.as_str();
            match text.strip_prefix('-') {
                Some(name) if name.starts_with('-') => {
                    // GNU programs and Git accept `--rec` for `--recursive`.
                    let name = text.split('=').next().unwrap_or_default();
                    name.len() > 4 && long.iter().any(|long| long.starts_with(name))
                }
                Some(letters) => letters.contains(short),
                None => false,
            }
        })
}

/// The words that are no options. After `--`, all are.
fn operands<'w>(args: &'w [Word], with_value: &'w [&str]) -> impl Iterator<Item = &'w Word> {
    let mut rest = args;
    let mut only_operands = false;
    std::iter::from_fn(move || {
        if !only_operands {
            let options = shell::options_end(rest, with_value, false);
            let dashes = options.checked_sub(1).and_then(|last| rest.get(last));
            only_operands = dashes.is_some_and(|word| word.text == "--");
            rest = rest.get(options..)?;
        }
        let (first, more) = rest.split_first()?;
        rest = more;
        Some(first)
    })
}

/// Shortens what a message quotes.
fn quote(text: &str) -> String {
    let mut shown: String = text.chars().filter(|c| !c.is_control()).take(80).collect();
    if shown.len() < text.len() {
        shown.push_str("...");
    }
    format!("`{shown}`")
}
