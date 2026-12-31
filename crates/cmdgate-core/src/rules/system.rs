//! Disks, permissions and other users.

#![forbid(unsafe_code)]

use super::{DISK_WIPE, Finding, SUDO, Scene, Step, WORLD_WRITABLE, operands, quote};
use crate::path::Place;

fn is_disk(place: &Place) -> bool {
    let [dev, name, ..] = place.parts.as_slice() else {
        return false;
    };
    let disks = [
        "disk", "rdisk", "sd", "hd", "vd", "xvd", "nvme", "mmcblk", "mapper", "md", "dm-",
    ];
    dev == "dev" && place.is_absolute && disks.iter().any(|disk| name.starts_with(disk))
}

pub(super) fn disk_wipe(scene: &Scene<'_>, step: Step<'_>) -> Option<Finding> {
    let args = step.command.args();
    let first = args.first().map_or("", |word| word.text.as_str());
    let formats = match step.program {
        "wipefs" | "blkdiscard" => true,
        "diskutil" => {
            let verb = first.to_ascii_lowercase();
            let verbs = [
                "erase",
                "partition",
                "zero",
                "random",
                "secureerase",
                "reformat",
            ];
            verbs.iter().any(|v| verb.starts_with(v))
                || (verb == "apfs" && args.iter().any(|w| w.text.starts_with("delete")))
        }
        "sgdisk" => args
            .iter()
            .any(|w| matches!(w.text.as_str(), "-Z" | "-z" | "--zap-all")),
        name => name.starts_with("mkfs") || name.starts_with("newfs"),
    };
    let asks_only = args
        .iter()
        .any(|w| matches!(w.text.as_str(), "-n" | "--help" | "--version"));
    if formats && !asks_only && !args.is_empty() {
        let why = format!("{} erases a disk", quote(&step.command.text()));
        return Some(Finding::new(&DISK_WIPE, why));
    }
    let written = step.command.writes().map(|word| word.text.as_str());
    let named = args.iter().filter_map(|word| match step.program {
        "dd" => word.text.strip_prefix("of="),
        "shred" | "tee" => Some(word.text.as_str()),
        _ => None,
    });
    let copied = matches!(step.program, "cp" | "mv")
        .then(|| args.last())
        .flatten();
    let copied = copied.map(|word| word.text.as_str());
    let mut targets = written.chain(named).chain(copied);
    let disk = targets.find(|text| is_disk(&scene.place(step, text)))?;
    let why = format!("It overwrites the disk {}", quote(disk));
    Some(Finding::new(&DISK_WIPE, why))
}

/// `:(){ :|:& };:` under any name.
pub(super) fn is_fork_bomb(text: &str) -> bool {
    if !text.contains("()") {
        return false;
    }
    let dense: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let mut rest = dense.as_str();
    let mut before = "";
    while let Some((head, body)) = rest.split_once("(){") {
        let is_end = |c: char| ";&|{}()'\"`".contains(c);
        let head = if head.is_empty() { before } else { head };
        let name = head.rsplit(is_end).next().unwrap_or_default();
        let name = name.strip_prefix("function").unwrap_or(name);
        let twice = body.strip_prefix(name).and_then(|b| b.strip_prefix('|'));
        let is_bomb = twice
            .and_then(|b| b.strip_prefix(name))
            .is_some_and(|b| b.starts_with('&'));
        if is_bomb && !name.is_empty() {
            return true;
        }
        (before, rest) = (name, body);
    }
    false
}

pub(super) fn world_writable(_: &Scene<'_>, step: Step<'_>) -> Option<Finding> {
    let is_chmod = step.program == "chmod";
    let is_made = matches!(step.program, "mkdir" | "install");
    if !is_chmod && !is_made {
        return None;
    }
    let args = step.command.args();
    let mode = if is_chmod {
        // `chmod -R +w` and `chmod o+w` look alike to an option parser, `chmod -w` does not.
        operands(args, &[]).next()?.text.clone()
    } else {
        let at = args
            .iter()
            .position(|w| matches!(w.text.as_str(), "-m" | "--mode"));
        let next = at.and_then(|at| args.get(at + 1));
        let long = args.iter().find_map(|w| w.text.strip_prefix("--mode="));
        next.map(|word| word.text.as_str()).or(long)?.to_owned()
    };
    let everyone = mode.split(',').any(everyone_may_write);
    everyone.then(|| {
        let why = format!("Mode {} lets every user write", quote(&mode));
        Finding::new(&WORLD_WRITABLE, why)
    })
}

fn everyone_may_write(mode: &str) -> bool {
    if mode.bytes().all(|b| b.is_ascii_digit()) {
        let digits = mode.as_bytes();
        // `1777`, as on /tmp, lets people delete only what is theirs.
        let is_sticky = digits.len() > 3 && digits.first().is_some_and(|d| (d - b'0') & 1 == 1);
        return digits.len() > 2
            && digits.last().is_some_and(|d| (d - b'0') & 2 == 2)
            && !is_sticky;
    }
    let Some(at) = mode.find(['+', '=']) else {
        return false;
    };
    let (who, what) = mode.split_at(at);
    who.contains(['a', 'o']) && what.contains('w')
}

pub(super) fn sudo(_: &Scene<'_>, step: Step<'_>) -> Option<Finding> {
    let args = step.command.args();
    let is_root = match step.program {
        // `sudo -k`, `sudo -l` and `sudo --version` run nothing.
        "sudo" | "doas" | "pkexec" => {
            step.command.is_wrapper
                || args
                    .iter()
                    .any(|w| matches!(w.text.as_str(), "-i" | "-s" | "-e"))
        }
        "su" | "sudoedit" | "visudo" => true,
        _ => false,
    };
    is_root.then(|| {
        let why = format!("{} acts as another user", quote(step.program));
        Finding::new(&SUDO, why)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fork_bombs_under_any_name() {
        for bomb in [
            ":(){ :|:& };:",
            "bomb() { bomb | bomb & }; bomb",
            "function f() { f|f& }\nf",
            "x() { ls; }; :(){ :|:& };:",
        ] {
            assert!(is_fork_bomb(bomb), "{bomb}");
        }
        for fine in ["f() { g | h & }; f", "a() { a; }", "echo '()'", "(){|&}"] {
            assert!(!is_fork_bomb(fine), "{fine}");
        }
        let long = "a(){".repeat(16_000);
        assert!(!is_fork_bomb(&long));
    }

    #[test]
    fn modes_that_let_everyone_write() {
        for mode in [
            "777", "0777", "666", "a+w", "o+rw", "ugo+rwx", "a=rwx", "772",
        ] {
            assert!(everyone_may_write(mode), "{mode}");
        }
        for mode in [
            "755", "644", "1777", "3777", "+x", "u+w", "g+w", "a+x", "o-w", "7", "",
        ] {
            assert!(!everyone_may_write(mode), "{mode}");
        }
    }
}
