//! History that others rely on, and work that is not committed yet.

#![forbid(unsafe_code)]

use super::{FORCE_PUSH, Finding, GIT_DISCARD, Scene, Step, has_flag, operands, quote};
use crate::{
    path::{glob, has_wildcard},
    repo,
    shell::{Word, options_end},
};

const PROTECTED: [&str; 2] = ["main", "master"];

struct Git<'w> {
    /// `git -C folder`
    folder: Option<&'w str>,
    verb: &'w str,
    args: &'w [Word],
}

fn parse(step: Step<'_>) -> Option<Git<'_>> {
    if step.program != "git" {
        return None;
    }
    let args = step.command.args();
    let options = options_end(
        args,
        &["-C", "-c", "--git-dir", "--work-tree", "--namespace"],
        false,
    );
    let (before, rest) = args.split_at_checked(options)?;
    let (verb, args) = rest.split_first()?;
    let folder = before.windows(2).find_map(|pair| match pair {
        [option, folder] if option.text == "-C" => Some(folder.text.as_str()),
        _ => None,
    });
    Some(Git {
        folder,
        verb: &verb.text,
        args,
    })
}

fn is_protected(scene: &Scene<'_>, branch: &str) -> bool {
    let own = scene.settings.protected.iter().map(String::as_str);
    let mut all = PROTECTED.into_iter().chain(own);
    // The branch can be a pattern too: `+refs/heads/*`.
    all.any(|name| glob(name, branch) || (has_wildcard(branch) && glob(branch, name)))
}

/// The branch that is checked out in the folder of the command, if anybody knows.
fn current(scene: &Scene<'_>, step: Step<'_>, git: &Git<'_>) -> Option<String> {
    if let Some(branch) = scene.branch.borrow().as_ref() {
        return Some(branch.clone());
    }
    let folder = git.folder.unwrap_or(".");
    let folder = scene.paths.on_disk(folder, step.command.cwd.as_deref())?;
    repo::branch(&folder)
}

/// Whether a word is a branch and nothing that Git could push to.
fn is_only_branch(scene: &Scene<'_>, step: Step<'_>, git: &Git<'_>, name: &str) -> bool {
    let folder = git.folder.unwrap_or(".");
    let folder = scene.paths.on_disk(folder, step.command.cwd.as_deref());
    folder.is_some_and(|folder| {
        scene.may_look()
            && repo::has_branch(&folder, name)
            && !repo::may_have_remote(&folder, name)
            && folder.join(name).symlink_metadata().is_err()
    })
}

/// Remembers `git switch -c topic` for the push that comes after it.
fn follow(scene: &Scene<'_>, step: Step<'_>, git: &Git<'_>) {
    let creates = [
        "-b",
        "-B",
        "-c",
        "-C",
        "--create",
        "--force-create",
        "--orphan",
    ];
    let at = git
        .args
        .iter()
        .position(|word| creates.contains(&word.text.as_str()));
    let (branch, is_new) = match at {
        Some(at) => (git.args.get(at + 1), true),
        None => (operands(git.args, &[]).next(), false),
    };
    let Some(branch) = branch.map(|word| word.text.as_str()) else {
        return;
    };
    // `git checkout README.md` stays on the branch.
    let is_branch = is_new || git.verb == "switch" || is_protected(scene, branch) || {
        let folder = git.folder.unwrap_or(".");
        let folder = scene.paths.on_disk(folder, step.command.cwd.as_deref());
        folder.is_some_and(|folder| repo::has_branch(&folder, branch))
    };
    if is_branch {
        *scene.branch.borrow_mut() = Some(branch.to_owned());
    }
}

pub(super) fn force_push(scene: &Scene<'_>, step: Step<'_>) -> Option<Finding> {
    let git = parse(step)?;
    if matches!(git.verb, "checkout" | "switch") {
        follow(scene, step, &git);
    }
    if git.verb != "push" {
        return None;
    }
    let forces = has_flag(git.args, &['f'], &["--force", "--force-with-lease"]);
    let deletes = has_flag(git.args, &['d'], &["--delete"]);
    if has_flag(git.args, &[], &["--mirror"]) {
        let why = "`--mirror` overwrites and deletes every branch on the remote";
        return Some(Finding::new(&FORCE_PUSH, why));
    }
    if forces && has_flag(git.args, &[], &["--all", "--branches"]) {
        return Some(Finding::new(&FORCE_PUSH, "It would overwrite every branch"));
    }
    let with_value = ["-o", "--push-option", "--repo", "--receive-pack", "--exec"];
    let words: Vec<_> = operands(git.args, &with_value).collect();
    // The first word is the remote. With `--repo origin main`, somebody means a branch, whatever Git
    // makes of it. It also takes `--rep` for that option.
    let mut before_dashes = git.args.iter().take_while(|word| word.text != "--");
    let has_remote = before_dashes.any(|word| word.text.starts_with("--rep"));
    // Git makes a remote of it: `--repo=x origin` pushes the current branch to `origin`. If there is
    // no such remote, it pushes nothing.
    let names_branch = has_remote
        && matches!(words.as_slice(), [word] if is_only_branch(scene, step, &git, &word.text));
    if forces
        && words.len() < 2
        && !names_branch
        && let Some(found) = overwrites(scene, current(scene, step, &git).as_deref())
    {
        return Some(found);
    }
    for word in words.into_iter().skip(usize::from(!has_remote)) {
        let is_forced = forces || word.text.starts_with('+');
        let spec = word.text.trim_start_matches('+');
        let (source, target) = spec.rsplit_once(':').unwrap_or((spec, spec));
        let is_deleted = deletes || (source.is_empty() && spec.starts_with(':'));
        if !is_forced && !is_deleted {
            continue;
        }
        let target = target.strip_prefix("refs/heads/").unwrap_or(target);
        // `git push -f origin $(git branch --show-current)`
        let asks_git = word.is_computed() && target.is_empty() && {
            let commands = scene.script.commands.get(word.runs.clone());
            commands
                .unwrap_or_default()
                .iter()
                .all(|c| c.program() == "git")
        };
        let finding = if asks_git || target == "HEAD" || target == "@" {
            overwrites(scene, current(scene, step, &git).as_deref())
        } else if word.is_computed() || !word.unknown.is_empty() {
            overwrites(scene, None)
        } else {
            overwrites(scene, Some(target))
        };
        if finding.is_some() {
            return finding;
        }
    }
    None
}

fn overwrites(scene: &Scene<'_>, branch: Option<&str>) -> Option<Finding> {
    let why = match branch {
        None => "It overwrites a branch without saying which. Name it, if it is not protected: \
             git push --force-with-lease origin my-branch"
            .to_owned(),
        Some(branch) if is_protected(scene, branch) => {
            format!(
                "It would overwrite or delete {} for everyone",
                quote(branch)
            )
        }
        Some(_) => return None,
    };
    Some(Finding::new(&FORCE_PUSH, why))
}

pub(super) fn discard(_: &Scene<'_>, step: Step<'_>) -> Option<Finding> {
    if step.program == "rm" && has_flag(step.command.args(), &['r', 'R'], &["--recursive"]) {
        let mut targets = operands(step.command.args(), &[]);
        let is_git =
            |word: &Word| word.text.trim_end_matches('/').rsplit('/').next() == Some(".git");
        let history = targets.find(|word| is_git(word))?;
        let why = format!(
            "{} holds all commits, also those not pushed",
            quote(&history.text)
        );
        return Some(Finding::new(&GIT_DISCARD, why));
    }
    let git = parse(step)?;
    let has = |short: &[char], long: &[&str]| has_flag(git.args, short, long);
    // Single files are fine: whoever names one knows what is in it.
    let is_wide = |word: &Word| {
        let path = word.text.trim_end_matches('/');
        matches!(path, "." | ".." | "*" | ":" | ":/" | "./*")
    };
    let everything = || operands(git.args, &["-s", "--source"]).any(is_wide);
    let first = git.args.first().map_or("", |word| word.text.as_str());
    let why = match git.verb {
        "reset" if has(&[], &["--hard"]) => "`git reset --hard` deletes uncommitted changes",
        "clean" if has(&['f'], &["--force"]) && !has(&['n'], &["--dry-run"]) => {
            "`git clean -f` deletes files that Git has no copy of"
        }
        "checkout" if has(&['f'], &["--force"]) || everything() => {
            "This checkout deletes uncommitted changes"
        }
        "switch" if has(&['f'], &["--force", "--discard-changes"]) => {
            "This switch deletes uncommitted changes"
        }
        "restore" if everything() => {
            let only_index = has(&['S'], &["--staged"]) && !has(&['W'], &["--worktree"]);
            if only_index {
                return None;
            }
            "`git restore .` deletes uncommitted changes"
        }
        "stash" if matches!(first, "drop" | "clear") => "It deletes stashed changes",
        _ => return None,
    };
    Some(Finding::new(&GIT_DISCARD, why))
}
