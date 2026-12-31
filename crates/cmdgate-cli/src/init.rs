//! Prints what to add to the settings of an agent. It never edits them.

#![forbid(unsafe_code)]

use std::str::FromStr;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Host {
    #[default]
    Claude,
    Codex,
    Cursor,
    Gemini,
    Antigravity,
    Generic,
}

impl FromStr for Host {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, String> {
        match name {
            "claude" => Ok(Self::Claude),
            "codex" => Ok(Self::Codex),
            "cursor" => Ok(Self::Cursor),
            "gemini" => Ok(Self::Gemini),
            "antigravity" => Ok(Self::Antigravity),
            "generic" => Ok(Self::Generic),
            _ => Err("it is one of claude, codex, cursor, gemini, antigravity, generic".to_owned()),
        }
    }
}

/// The settings on stdout, and where they go on stderr, so that the output can be piped.
pub(crate) fn snippet(host: Host) -> (String, &'static str) {
    let (template, file) = match host {
        Host::Claude => (
            include_str!("../assets/hosts/claude.json"),
            "Merge this into ~/.claude/settings.json, or .claude/settings.json for one project.",
        ),
        Host::Codex => (
            include_str!("../assets/hosts/codex.json"),
            "Merge this into ~/.codex/hooks.json, or .codex/hooks.json for one project.",
        ),
        Host::Cursor => (
            include_str!("../assets/hosts/cursor.json"),
            "Merge this into ~/.cursor/hooks.json, or .cursor/hooks.json for one project.",
        ),
        Host::Gemini => (
            include_str!("../assets/hosts/gemini.json"),
            "Merge this into ~/.gemini/settings.json, or .gemini/settings.json for one project.",
        ),
        Host::Antigravity => (
            include_str!("../assets/hosts/antigravity.json"),
            "Merge this into ~/.gemini/config/hooks.json, or .agents/hooks.json for one project.",
        ),
        Host::Generic => (
            include_str!("../assets/hosts/generic.sh"),
            "Call this before every tool call of your agent.",
        ),
    };
    (
        template.replace("cmdgate ", &format!("{} ", program())),
        file,
    )
}

/// `cmdgate` if that is enough to find it, and its full path if not.
fn program() -> String {
    let name = "cmdgate";
    let folders = std::env::var_os("PATH").unwrap_or_default();
    let is_in_path = std::env::split_paths(&folders).any(|folder| folder.join(name).is_file());
    let own = std::env::current_exe().ok().filter(|_| !is_in_path);
    let own = own.as_deref().and_then(|path| path.to_str());
    // A path with a space or a quote would need two kinds of quotes in these files.
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "/._-+".contains(c);
    own.filter(|path| path.chars().all(is_plain))
        .unwrap_or(name)
        .to_owned()
}
