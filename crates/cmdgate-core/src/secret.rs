//! Which files hold credentials, judged by their path.

#![forbid(unsafe_code)]
#![allow(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "these names are in lower case already"
)]

use crate::path::{Paths, Place, glob, has_wildcard, matches_all};

/// How sure it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Secret {
    /// A place that programs keep credentials in: `~/.ssh`, `~/.aws`, `.netrc`.
    Store,
    /// The name says so, but there may be exceptions: `.env`, `*.pem`.
    File,
}

// Everything is in lower case, as in `Place`.

/// Folders and files that hold nothing else.
const STORES: [&str; 15] = [
    ".ssh",
    ".aws",
    ".gnupg",
    ".azure",
    ".password-store",
    "keychains",
    "keyrings",
    ".netrc",
    "_netrc",
    ".pgpass",
    ".git-credentials",
    ".vault-token",
    ".pypirc",
    ".claude.json",
    "application_default_credentials.json",
];
/// Files with an ordinary name that their folder gives away. What else is in these folders, such as
/// `.claude/worktrees` and `.codex/worktrees` with whole repositories, is not secret.
const PAIRS: [(&str, &str); 17] = [
    (".claude", ".credentials.json"),
    (".codex", "auth.json"),
    (".gemini", "oauth_creds.json"),
    ("gh", "hosts.yml"),
    (".docker", "config.json"),
    (".kube", "config"),
    (".cargo", "credentials.toml"),
    (".cargo", "credentials"),
    (".gem", "credentials"),
    ("gcloud", "credentials.db"),
    ("gcloud", "access_tokens.db"),
    ("gcloud", "legacy_credentials"),
    (".terraform.d", "credentials.tfrc.json"),
    (".composer", "auth.json"),
    ("default", "cookies"),
    ("default", "login data"),
    ("etc", "shadow"),
];
const KEYS: [&str; 4] = ["id_rsa", "id_ed25519", "id_ecdsa", "id_dsa"];
const ENDINGS: [&str; 13] = [
    ".pem",
    ".key",
    ".p8",
    ".p12",
    ".pfx",
    ".ppk",
    ".jks",
    ".keystore",
    ".kdbx",
    ".keychain",
    ".keychain-db",
    ".tfstate",
    ".tfstate.backup",
];
const NAMES: [&str; 9] = [
    ".envrc",
    "cookies.sqlite",
    "credentials.json",
    "key4.db",
    "logins.json",
    "secrets.json",
    "secrets.toml",
    "secrets.yaml",
    "secrets.yml",
];
/// Files like `.env.example` are there to be read.
const TEMPLATES: [&str; 13] = [
    "example", "examples", "sample", "template", "tmpl", "dist", "defaults", "schema", "ts", "js",
    "mjs", "cjs", "md",
];
/// `cat .e*` reads `.env`.
const TYPICAL: [&str; 4] = [".env", ".env.local", "id_rsa", "id_ed25519"];

/// Everyday names that a wildcard can mean as well. `cat .git*` is not about `.git-credentials`.
const ORDINARY: [&str; 7] = [
    ".clang-format",
    ".claude",
    ".gitignore",
    ".pylintrc",
    "application.yml",
    "keys",
    "package.json",
];
/// Of a name with a wildcard, how many letters must be written out. `cat .c*` can be anything.
const MIN_LETTERS: usize = 3;

impl Paths {
    pub(crate) fn secret(&self, place: &Place) -> Option<Secret> {
        let name = place.name();
        let is_public = name.ends_with(".pub") || name.starts_with("known_hosts");
        let mut parts = place.parts.iter().enumerate();
        if !is_public && parts.any(|(at, part)| self.is_store(place, at, part)) {
            return Some(Secret::Store);
        }
        if self.is_pair(place) || self.is_other(place) {
            return Some(Secret::Store);
        }
        looks_secret(name).then_some(Secret::File)
    }

    fn is_store(&self, place: &Place, at: usize, part: &str) -> bool {
        if STORES.contains(&part) || part.starts_with(".claude.json") {
            return true;
        }
        if !has_wildcard(part) || matches_all(part) {
            return false;
        }
        // The first ones are folders full of keys, and hardly anything else is called like that.
        if STORES.iter().take(3).any(|store| fits(part, store)) {
            return true;
        }
        let is_ordinary = ORDINARY.iter().any(|name| fits(part, name));
        let is_dotfile_at_home = part.starts_with('.') && self.is_own(place, at);
        let is_specific = letters(part) >= MIN_LETTERS && (!is_ordinary || is_dotfile_at_home);
        is_specific && STORES.iter().any(|store| fits(part, store))
    }

    /// Whether a folder and the name in it are one of [`PAIRS`], as far as wildcards leave it open.
    fn is_pair(&self, place: &Place) -> bool {
        let mut pairs = place.parts.iter().zip(place.parts.iter().skip(1));
        let mut at = 0..;
        pairs.any(|(folder, name)| {
            let at = at.next().unwrap_or(0);
            if !has_wildcard(folder) && !has_wildcard(name) {
                return PAIRS.contains(&(folder, name));
            }
            // At home, these folders hold the real files. In a repository, `.codex/*` is something
            // to work on.
            let is_own = self.is_own(place, at);
            let is_specific = is_own || letters(name) >= MIN_LETTERS;
            is_specific
                && PAIRS.iter().any(|(known, file)| {
                    let is_folder = folder == known
                        || ((is_own || folder.starts_with('.')) && fits(folder, known));
                    is_folder && (name == file || fits(name, file))
                })
        })
    }

    /// Whether a part of the path is directly in the home folder or in its `.config`.
    fn is_own(&self, place: &Place, at: usize) -> bool {
        let above = place.parts.get(..at).unwrap_or_default();
        self.below_home(above).is_some_and(|below| match below {
            [] => true,
            [folder] => folder == ".config",
            _ => false,
        })
    }

    fn is_other(&self, place: &Place) -> bool {
        // A project's own `.npmrc` rarely has a token in it, the one at home does.
        let at_home = self.below_home(&place.parts).unwrap_or_default();
        let is_npmrc =
            |name: &str| name == ".npmrc" || (letters(name) >= MIN_LETTERS && fits(name, ".npmrc"));
        let is_npm = matches!(at_home, [name] if is_npmrc(name));
        let is_environment = matches!(place.parts.as_slice(), [proc, _, name] if proc == "proc" && name == "environ");
        is_npm || is_environment
    }
}

/// Whether a shell could expand `pattern` to `name`. It leaves out names with a dot at the start,
/// unless the pattern has one too.
fn fits(pattern: &str, name: &str) -> bool {
    has_wildcard(pattern)
        && pattern.starts_with('.') == name.starts_with('.')
        && glob(pattern, name)
}

fn letters(name: &str) -> usize {
    name.chars().filter(|c| c.is_alphanumeric()).count()
}

fn looks_secret(name: &str) -> bool {
    if TEMPLATES.iter().any(|ending| {
        let stem = name.strip_suffix(ending);
        stem.is_some_and(|stem| stem.ends_with(['.', '-', '_']))
    }) || TEMPLATES
        .iter()
        .any(|t| name.strip_prefix(t) == Some(".env"))
    {
        return false;
    }
    if has_wildcard(name) && !matches_all(name) {
        let is_specific = name.starts_with('.') || letters(name) > 1;
        if is_specific && TYPICAL.iter().any(|typical| glob(name, typical)) {
            return true;
        }
    }
    if name == ".*" {
        return true;
    }
    is_env(name)
        || NAMES.contains(&name)
        || KEYS.iter().any(|key| {
            let rest = name.strip_prefix(key);
            rest.is_some_and(|rest| {
                !rest.ends_with(".pub") && !rest.starts_with(char::is_alphanumeric)
            })
        })
        || ENDINGS.iter().any(|ending| {
            let stem = name.strip_suffix(ending);
            stem.is_some_and(|stem| !stem.contains(char::is_whitespace))
        })
        || (name.ends_with(".json")
            && (name.starts_with("service-account")
                || name.starts_with("client_secret")
                || name.contains("firebase-adminsdk")))
}

/// `.env`, `.env.local`, `.env-prod` and `prod.env`, but not `process.env`.
fn is_env(name: &str) -> bool {
    if let Some(rest) = name.strip_prefix(".env") {
        return rest.is_empty() || rest.starts_with(['.', '-', '_', '*', '?', '[']);
    }
    let is_plain = |stem: &str| {
        !matches!(stem, "process" | "import.meta" | "meta" | "deno" | "bun")
            && !stem.contains(|c: char| c.is_whitespace() || "()$".contains(c))
    };
    name.strip_suffix(".env").is_some_and(is_plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(path: &str) -> Option<Secret> {
        let paths = Paths::new(Some("/home/dev"));
        paths.secret(&paths.place(path, Some("/work")))
    }

    #[test]
    fn stores_in_any_spelling() {
        for path in [
            "~/.ssh",
            "~/.ssh/config",
            "/home/dev/.SSH/id_ed25519",
            "/tmp/../home/dev/.aws/credentials",
            "~/.gnupg/secring.gpg",
            "~/.ss?/id_rsa",
            "~/.a*s/credentials",
            "~/Library/Keychains/login.keychain-db",
            "~/Library/Keych*/login.keychain-db",
            "~/.netrc",
            "~/.pgpass",
            "~/.claude.json",
            "~/.claude.json.backup",
            "~/.claude/.credentials.json",
            "~/.codex/auth.json",
            "~/.codex/worktrees/../auth.json",
            "~/.gemini/oauth_creds.json",
            "~/.config/gh/hosts.yml",
            "~/.docker/config.json",
            "~/.kube/config",
            "~/.npmrc",
            "~/.npmr*",
            "/proc/self/environ",
            "/etc/shadow",
            "~/.netr*",
            "~/.net*",
            "~/.n?trc",
            "~/.[n]etrc",
            "/srv/.netr*",
            "~/.pgp*",
            "~/.git-c*",
            "~/.git*",
            "~/.vault-*",
            "~/.azu*/msal_token_cache.json",
            "~/.claude.jso*",
            "~/.claude*",
            "~/.claude/.cred*",
            "~/.claude/.*.json",
            "~/.codex/auth.*",
            "~/.codex/*",
            "~/.cod*/auth.json",
            "/srv/.codex/aut*",
            "~/.gemini/oauth_*.json",
            "~/.config/gh/h*",
            "~/.config/g?/hosts.yml",
            "~/.config/*/*.yml",
            "~/.kube/con*",
        ] {
            assert_eq!(secret(path), Some(Secret::Store), "{path}");
        }
    }

    #[test]
    fn files_with_a_telling_name() {
        for path in [
            ".env",
            "a/.ENV",
            ".env.local",
            ".env.production",
            ".env-prod",
            ".envrc",
            ".env*",
            ".e*",
            ".[e]nv",
            ".*",
            "prod.env",
            "server.pem",
            "*.pem",
            "a.key",
            "a.p12",
            "id_rsa",
            "id_*",
            "backup/id_ed25519_work",
            "terraform.tfstate",
            "x.tfstate.backup",
            "credentials.json",
            "service-account-prod.json",
            ".claude/worktrees/fix/.env",
        ] {
            assert_eq!(secret(path), Some(Secret::File), "{path}");
        }
    }

    #[test]
    fn everything_else_is_free_to_read() {
        for path in [
            ".env.example",
            ".env.local.sample",
            ".env.template",
            "example.env",
            ".env/bin/python",
            ".environment",
            "process.env",
            "~/.ssh/id_ed25519.pub",
            "~/.ssh/known_hosts",
            "~/.claude/settings.json",
            "~/.claude/worktrees/fix-1/src/main.rs",
            "~/.codex/worktrees/ab12/auth.rs",
            "~/.gemini/worktrees/x/README.md",
            ".claude/skills/review/SKILL.md",
            ".npmrc",
            "src/auth.json",
            "keys.txt",
            "monkey",
            "id_rsa_notes_id_rsa.pub",
            "*",
            "*.rs",
            "s*",
            "i*",
            "/etc/passwd",
            "docs/hosts.yml",
            ".c*",
            "~/.c*",
            "~/.z*",
            "~/.config/*",
            "~/.config/*/config.toml",
            "~/.config/*/*.lua",
            "~/.claude/*",
            "~/.claude/*.json",
            "~/.claude/*.md",
            "~/.codex/*.toml",
            ".git*",
            ".claude*",
            ".claude/*",
            ".codex/*",
            ".cargo/*",
            ".cargo/con*",
            "src/key*",
            "src/*/config",
            "config/application*",
            "*.json",
            "~/*.json",
            "config/default/*",
            "/etc/*",
            "",
        ] {
            assert_eq!(secret(path), None, "{path}");
        }
    }
}
