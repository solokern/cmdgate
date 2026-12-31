//! Paths as text. Nothing here looks at the disk, because the command has not run yet.

#![forbid(unsafe_code)]

use std::path::PathBuf;

/// Where a path leads, in lower case and without `.`, `..` and double slashes. Case does not matter
/// on most Macs, so `/ETC` is `/etc`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) parts: Vec<String>,
    /// It starts at the root of the disk. Otherwise it starts in an unknown folder.
    pub(crate) is_absolute: bool,
}

impl Place {
    /// The last part, which names the file.
    pub(crate) fn name(&self) -> &str {
        self.parts.last().map_or("", String::as_str)
    }
}

/// Turns the text of paths into places.
#[derive(Clone, Debug)]
pub(crate) struct Paths {
    pub(crate) home: Vec<String>,
    /// The home folder as it is written.
    raw_home: PathBuf,
    /// Folders that cmdgate keeps its own files in.
    pub(crate) guarded: Vec<Vec<String>>,
}

/// Folders with two names on macOS, and on Linux systems that keep `/home` in `/var`.
const ALIASES: [(&[&str], usize); 6] = [
    (&["system", "volumes", "data"], 3),
    (&["private", "tmp"], 1),
    (&["private", "etc"], 1),
    (&["private", "var"], 1),
    (&["proc", "self", "root"], 3),
    (&["var", "home"], 1),
];

impl Paths {
    /// Without a home folder, `~` stands for one with an ordinary name.
    pub(crate) fn new(home: Option<&str>) -> Self {
        let home = home.filter(|home| home.starts_with('/'));
        let home = home.unwrap_or("/home/user");
        let mut parts = Vec::new();
        walk(&mut parts, home);
        one_name(&mut parts);
        Self {
            home: parts,
            raw_home: home.into(),
            guarded: Vec::new(),
        }
    }

    /// The path to open, with its case intact. `None` if the folder is not known.
    pub(crate) fn on_disk(&self, text: &str, cwd: Option<&str>) -> Option<PathBuf> {
        if let Some(rest) = text.strip_prefix('~') {
            let below = rest.strip_prefix('/').or(rest.is_empty().then_some(""))?;
            return Some(self.raw_home.join(below));
        }
        if text.starts_with('/') {
            return Some(text.into());
        }
        let cwd = cwd.filter(|cwd| cwd.starts_with(['/', '~']))?;
        Some(self.on_disk(cwd, None)?.join(text))
    }

    /// Where `text` leads for a command that runs in `cwd`.
    pub(crate) fn place(&self, text: &str, cwd: Option<&str>) -> Place {
        let mut parts = Vec::new();
        let is_absolute = self.start(&mut parts, text) || {
            let known = cwd.is_some_and(|cwd| self.start(&mut parts, cwd));
            walk(&mut parts, text);
            known
        };
        if is_absolute {
            one_name(&mut parts);
        }
        Place { parts, is_absolute }
    }

    /// Follows a path that starts at the root or in a home folder. False for any other.
    fn start(&self, parts: &mut Vec<String>, path: &str) -> bool {
        if let Some(rest) = path.strip_prefix('~') {
            let (user, rest) = rest.split_once('/').unwrap_or((rest, ""));
            if user.is_empty() {
                parts.clone_from(&self.home);
            } else {
                parts.extend(["home".to_owned(), user.to_lowercase()]);
            }
            walk(parts, rest);
            return true;
        }
        let is_absolute = path.starts_with('/');
        if is_absolute {
            walk(parts, path);
        }
        is_absolute
    }

    pub(crate) fn is_home(&self, parts: &[String]) -> bool {
        self.home == parts
    }

    /// The part of a path below the home folder.
    pub(crate) fn below_home<'p>(&self, parts: &'p [String]) -> Option<&'p [String]> {
        parts.strip_prefix(self.home.as_slice())
    }
}

/// Drops the start of a path that leads to the same folder without it.
fn one_name(parts: &mut Vec<String>) {
    for (alias, length) in ALIASES {
        if parts.len() >= alias.len() && parts.iter().zip(alias).all(|(a, b)| a == b) {
            parts.drain(..length);
        }
    }
}

fn walk(parts: &mut Vec<String>, path: &str) {
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part.to_lowercase()),
        }
    }
}

/// Where the address of a local file begins, as in `--url=file:///tmp`. `None` if the first address in
/// the text is another one: in `https://example.com/?from=file:///tmp`, the file is on that server.
pub(crate) fn file_address(text: &str) -> Option<&str> {
    let address = text.get(text.find(":/")?.checked_sub(4)?..)?;
    let scheme = address.get(..4)?;
    scheme.eq_ignore_ascii_case("file").then_some(address)
}

/// The paths that an address like `file:///home/dev/a%20b` can mean. Empty for any other address.
///
/// There are two if it has a `?` or a `#`. Most programs open what is before that, but not all.
#[must_use]
pub fn local_paths(address: &str) -> Vec<String> {
    let rest = match address.split_at_checked(5) {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("file:") => rest,
        _ => return Vec::new(),
    };
    let path = match rest.strip_prefix("//") {
        // The name of a host comes first. It is empty or `localhost`.
        Some(rest) => rest.find('/').and_then(|at| rest.get(at..)).unwrap_or(rest),
        // `file:/tmp` is short for `file:///tmp`.
        None if rest.starts_with('/') => rest,
        None => return Vec::new(),
    };
    let mut paths = vec![decode(path)];
    if let Some((before, _)) = path.split_once(['?', '#']) {
        paths.push(decode(before));
    }
    paths
}

/// Replaces `%2E` with the character that it stands for.
fn decode(text: &str) -> String {
    let mut parts = text.split('%');
    let mut bytes = parts.next().unwrap_or_default().as_bytes().to_vec();
    for part in parts {
        let (digits, after) = part.split_at_checked(2).unwrap_or((part, ""));
        let is_code = digits.len() == 2 && !digits.starts_with('+');
        let byte = u8::from_str_radix(digits, 16).ok();
        match byte.filter(|_| is_code) {
            Some(byte) => bytes.push(byte),
            None => bytes.extend(std::iter::once(b'%').chain(digits.bytes())),
        }
        bytes.extend(after.bytes());
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// `*`, `.*`, `**` or `.[!.]*`: everything in a folder, whatever it is called.
pub(crate) fn matches_all(part: &str) -> bool {
    part.contains('*') && part.chars().all(|c| "*?.[]!^".contains(c))
}

pub(crate) fn has_wildcard(part: &str) -> bool {
    part.contains(['*', '?', '['])
}

/// Whether a shell would expand `pattern` to `name`. Knows `*`, `?` and `[...]`.
pub(crate) fn glob(pattern: &str, name: &str) -> bool {
    let (mut pattern, mut name) = (pattern, name);
    // Where to go on after the last `*` if it has to take one more character.
    let mut retry: Option<(&str, &str)> = None;
    loop {
        if let Some(rest) = pattern.strip_prefix('*') {
            retry = Some((rest, name));
            pattern = rest;
            continue;
        }
        let next = name.chars().next();
        let Some(after) = next.and_then(|c| step(pattern, c)) else {
            if pattern.is_empty() && name.is_empty() {
                return true;
            }
            let Some((after_star, from)) = retry else {
                return false;
            };
            let mut shorter = from.chars();
            if shorter.next().is_none() {
                return false;
            }
            retry = Some((after_star, shorter.as_str()));
            (pattern, name) = (after_star, shorter.as_str());
            continue;
        };
        pattern = after;
        name = name.strip_prefix(|_: char| true).unwrap_or_default();
    }
}

/// Matches one character and returns the rest of the pattern.
fn step(pattern: &str, c: char) -> Option<&str> {
    let mut rest = pattern.chars();
    match rest.next()? {
        '?' => Some(rest.as_str()),
        '[' => {
            // The first `]` belongs to the set in `[]a]`.
            let inside = rest.as_str();
            let from = inside
                .char_indices()
                .nth(1)
                .map_or(inside.len(), |(at, _)| at);
            let end = from + inside.get(from..)?.find(']')?;
            let set = inside.get(..end)?;
            let (set, negated) = match set.strip_prefix(['!', '^']) {
                Some(set) => (set, true),
                None => (set, false),
            };
            let found = in_set(set, c);
            (found != negated).then(|| inside.get(end + 1..)).flatten()
        }
        literal => (literal == c).then_some(rest.as_str()),
    }
}

fn in_set(set: &str, c: char) -> bool {
    let set: Vec<char> = set.chars().take(64).collect();
    let range = |three: &[char]| matches!(three, [low, '-', high] if (*low..=*high).contains(&c));
    set.contains(&c) || set.windows(3).any(range)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_dots_homes_and_folders() {
        let paths = Paths::new(Some("/home/dev"));
        let show = |text: &str, cwd| {
            let place = paths.place(text, cwd);
            let start = if place.is_absolute { "/" } else { "" };
            format!("{start}{}", place.parts.join("/"))
        };
        for (text, want) in [
            ("/a/./b//../C", "/a/c"),
            ("/../..", "/"),
            ("~", "/home/dev"),
            ("~/x/..", "/home/dev"),
            ("~/..", "/home"),
            ("~user/x", "/home/user/x"),
            ("x", "/work/x"),
            ("..", "/"),
            ("/private/tmp/x", "/tmp/x"),
            ("/System/Volumes/Data/Users", "/users"),
        ] {
            assert_eq!(show(text, Some("/work")), want, "{text}");
        }
        assert_eq!(show("a/../../b", None), "b");
        assert_eq!(show("a", Some("~/x")), "/home/dev/x/a");
        assert_eq!(Paths::new(None).home, ["home", "user"]);
    }

    #[test]
    fn a_home_with_two_names_is_one_home() {
        for (home, other) in [
            ("/private/var/x/dev", "/var/x/dev"),
            ("/var/x/dev", "/private/var/x/dev"),
            ("/home/dev", "/var/home/dev"),
            ("/var/home/dev", "/home/dev"),
            ("/Users/dev", "/System/Volumes/Data/Users/dev"),
        ] {
            let paths = Paths::new(Some(home));
            for text in ["~", home, other] {
                assert!(
                    paths.is_home(&paths.place(text, None).parts),
                    "{home} {text}"
                );
            }
        }
    }

    #[test]
    fn addresses_of_files_are_paths() {
        for (address, want) in [
            ("file:///a/b", &["/a/b"][..]),
            ("FILE://localhost/a", &["/a"]),
            ("file:/a/%2eenv", &["/a/.env"]),
            ("file:///a/%2Eenv%20x", &["/a/.env x"]),
            ("file:///a/%252Eenv", &["/a/%2Eenv"]),
            ("file:///%zz%+1%2", &["/%zz%+1%2"]),
            ("file:///%", &["/%"]),
            ("file:///a%3Fb", &["/a?b"]),
            ("file:///a?b#c", &["/a?b#c", "/a"]),
            ("file:///a#b/%2E", &["/a#b/.", "/a"]),
            ("file://a", &["a"]),
            ("file:a", &[]),
            ("file:", &[]),
            ("https://example.com/.env", &[]),
            ("/a/b", &[]),
            ("\u{e9}/file://", &[]),
        ] {
            assert_eq!(local_paths(address), want, "{address}");
        }
        for (text, want) in [
            ("--url=File:///a", Some("File:///a")),
            ("file:/a", Some("file:/a")),
            ("https://example.com/?from=file:///a", None),
            ("\u{e9}le:/a", None),
            (":/file:/a", None),
            ("file:a", None),
        ] {
            assert_eq!(file_address(text), want, "{text}");
        }
    }

    #[test]
    fn globs_match_like_in_a_shell() {
        for (pattern, name, want) in [
            (".env", ".env", true),
            (".e*", ".env", true),
            (".e??", ".env", true),
            (".[e]nv", ".env", true),
            (".[!e]nv", ".env", false),
            (".[a-f]nv", ".env", true),
            ("*n*v*", ".env", true),
            ("*x", ".env", false),
            ("", "", true),
            ("", "a", false),
            ("a", "", false),
            ("[", "[", false),
            ("**", "", true),
            ("é?", "éa", true),
        ] {
            assert_eq!(glob(pattern, name), want, "{pattern} {name}");
        }
        let start = std::time::Instant::now();
        assert!(!glob(&"*a".repeat(30_000), &"a".repeat(60)));
        assert!(!glob(&("*".repeat(30_000) + "b"), &"a".repeat(1000)));
        assert!(start.elapsed().as_millis() < 500);
        assert!(matches_all("*") && matches_all(".[!.]*") && !matches_all("*.rs"));
        assert!(!matches_all("..") && has_wildcard("a?"));
    }
}
