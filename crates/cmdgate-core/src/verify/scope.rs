//! Which part of a repository the checks care about, so that Git need not look at the rest.

#![forbid(unsafe_code)]

use super::Check;
use std::collections::BTreeSet;

/// Git compares every file with each of them. With more, looking at all files is about as fast.
const MAX_ROOTS: usize = 100;

/// Arguments for Git that find every file that any of the checks covers, and maybe some more.
/// Empty if such a file can be anywhere.
pub(super) fn of(checks: &[Check]) -> Vec<String> {
    let mut roots = BTreeSet::new();
    for check in checks {
        // Without any, every change counts.
        if check.paths.is_empty() {
            return Vec::new();
        }
        for pattern in &check.paths {
            let Some(root) = root_of(pattern) else {
                return Vec::new();
            };
            roots.insert(root);
        }
    }
    if roots.len() > MAX_ROOTS {
        return Vec::new();
    }
    roots.into_iter().collect()
}

/// What all files have in common that `covers` finds for this pattern. `None` if that is nothing, or
/// if Git might read it in another way.
///
/// Git gives a meaning to `:`, `!` and wildcards in a path, and fails for one that leads out of the
/// repository. On macOS, it also rewrites accents.
fn root_of(pattern: &str) -> Option<String> {
    let is_path = |path: &str| {
        let mut parts = path.split('/');
        path.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
            && parts.all(|part| !matches!(part, "" | "." | ".."))
    };
    if pattern.starts_with('!') {
        return None;
    }
    let Some(wildcard) = pattern.find(['*', '?', '[']) else {
        let path = pattern.trim_end_matches('/');
        return is_path(path).then(|| literal(path));
    };
    let start = pattern.get(..wildcard)?;
    if let Some((folder, _)) = start.rsplit_once('/') {
        return is_path(folder).then(|| literal(folder));
    }
    // `Cargo.*` lies at the top. A `*` of Git matches everything too, also a `/`.
    let is_harmless = |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b);
    let is_name = !start.is_empty() && start.bytes().all(is_harmless);
    is_name.then(|| format!(":(top){start}*"))
}

/// The argument for exactly this file, or everything in this folder.
fn literal(path: &str) -> String {
    format!(":(top,literal){path}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verify::{CheckCommand, changes::covers};
    use std::time::Duration;

    const NONE: [&str; 0] = [];

    fn check(paths: &[&str]) -> Check {
        Check {
            command: CheckCommand::parse("true").unwrap(),
            paths: paths.iter().map(|&path| path.to_owned()).collect(),
            limit: Duration::from_secs(1),
        }
    }

    #[test]
    fn a_pattern_becomes_the_folder_that_it_cannot_leave() {
        for (pattern, want) in [
            ("src", ":(top,literal)src"),
            ("src/", ":(top,literal)src"),
            ("src/**", ":(top,literal)src"),
            ("crates/foo/*/src/*.rs", ":(top,literal)crates/foo"),
            ("web/a?.ts", ":(top,literal)web"),
            ("web/[ab].ts", ":(top,literal)web"),
            ("Cargo.toml", ":(top,literal)Cargo.toml"),
            ("a b/c", ":(top,literal)a b/c"),
            ("-x", ":(top,literal)-x"),
            (":(icase)x/y", ":(top,literal):(icase)x/y"),
            ("Cargo.*", ":(top)Cargo.*"),
            ("Cargo.?oml", ":(top)Cargo.*"),
        ] {
            assert_eq!(root_of(pattern).as_deref(), Some(want), "{pattern}");
        }
    }

    #[test]
    fn whatever_may_be_anywhere_or_read_in_another_way_means_everything() {
        for pattern in [
            "",
            "/",
            "*",
            "**/*.rs",
            "*.rs",
            "?x",
            "[ab]/x",
            "!docs/**",
            "!x",
            "/src",
            "/src/**",
            "../x",
            "src/../x",
            "src/./x",
            "./src",
            ".",
            "src//x",
            "src//*.rs",
            "caf\u{e9}",
            "caf\u{e9}/**",
            "a\0b",
            "a\nb/*",
            ":!x*",
            ":x*",
            "a\\*",
            "a b*",
        ] {
            assert_eq!(root_of(pattern), None, "{pattern:?}");
            assert_eq!(of(&[check(&["src"]), check(&["lib", pattern])]), NONE);
        }
    }

    #[test]
    fn one_check_for_everything_is_enough() {
        let (one, two) = (check(&["src/**", "Cargo.*"]), check(&["src", "lib/x/"]));
        let want = [":(top)Cargo.*", ":(top,literal)lib/x", ":(top,literal)src"];
        assert_eq!(of(&[one.clone(), two]), want);
        assert_eq!(of(&[one, check(&[])]), NONE);
        assert_eq!(of(&[]), NONE);
        let many: Vec<String> = (0..=MAX_ROOTS).map(|i| format!("d{i}/*")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(of(&[check(&many)]), NONE);
    }

    /// Whatever a pattern covers has to be below its root, or a change would go unnoticed.
    #[test]
    fn no_covered_file_is_outside() {
        let parts = [
            "a", "ab", "b.rs", "*", "**", "a*", "?", "[ab]", "!a", ".", "..", "", "a[", "]",
        ];
        let names = ["a", "ab", "b.rs", "*", "a*", "[ab]", "a[", "]", "!a"];
        let join = |parts: &[&str]| -> Vec<String> {
            let two = parts
                .iter()
                .flat_map(|a| parts.iter().map(move |b| format!("{a}/{b}")));
            let three = two
                .clone()
                .flat_map(|a| parts.iter().map(move |b| format!("{a}/{b}")));
            let one = parts.iter().map(|&a| a.to_owned());
            one.chain(two).chain(three).collect()
        };
        let files = join(&names);
        for pattern in join(&parts) {
            let Some(root) = root_of(&pattern) else {
                continue;
            };
            let is_below = |file: &str| {
                if let Some(root) = root.strip_prefix(":(top,literal)") {
                    let rest = file.strip_prefix(root);
                    return rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
                }
                let start = root.strip_prefix(":(top)").unwrap().strip_suffix('*');
                file.starts_with(start.unwrap())
            };
            for file in &files {
                let is_missed = covers(&pattern, file.as_ref()) && !is_below(file);
                assert!(
                    !is_missed,
                    "{pattern} covers {file}, which is not in {root}"
                );
            }
        }
    }
}
