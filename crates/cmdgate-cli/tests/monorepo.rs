//! In a large repository, Git only looks where a check does, or asks the monitor that is a part of it.
//! Neither may change the answer, run a program or leave something behind.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a test may stop at the first surprise"
)]

mod common;

use common::Home;
use serde_json::{Value, json};
use std::fs;

/// Runs the gate as an agent does, and returns its answer and how Git was asked for changes.
fn stop(home: &Home) -> (Value, Vec<String>) {
    let trace = home.0.join("trace");
    let _ = fs::remove_file(&trace);
    // Git writes its commands down if the user's own configuration asks for it.
    let settings = format!("[trace2]\nperfTarget = {}\n", trace.display());
    home.write(".gitconfig", &settings);
    let input = json!({"hook_event_name": "Stop", "cwd": home.work()}).to_string();
    let answer = home.feed(&["verify", "--json"], input.as_bytes()).json();
    fs::remove_file(home.0.join(".gitconfig")).unwrap();
    let trace = fs::read_to_string(&trace).unwrap();
    let starts = trace.lines().filter(|line| line.contains("| start "));
    let looks = starts.filter(|line| line.contains(" status ") || line.contains(" diff-tree "));
    (answer, looks.map(str::to_owned).collect())
}

/// A repository with files in several folders, and a check that notes that it has run.
fn repository(paths: &str) -> Home {
    let home = Home::new();
    for file in ["src/a.rs", "docs/a.md", "Cargo.toml", "src2/a.rs"] {
        home.write(&format!("work/{file}"), "1");
    }
    home.repository();
    home.write("check.sh", "echo x >> \"${0%/*}/runs\"\n");
    configure(&home, paths);
    home
}

fn configure(home: &Home, paths: &str) {
    let script = home.0.join("check.sh");
    home.configure(&format!(
        "[[verify]]\nrun = 'sh {}'\npaths = {paths}\n",
        script.display()
    ));
}

fn runs(home: &Home) -> usize {
    let text = fs::read_to_string(home.0.join("runs"));
    text.unwrap_or_default().lines().count()
}

#[test]
fn git_only_looks_where_a_check_does_until_one_is_due() {
    let home = repository("['src/**', 'Cargo.*']");
    let paths = " -- ':(top)Cargo.*' ':(top,literal)src'";
    let (answer, looks) = stop(&home);
    assert_eq!(answer["outcome"], "unchanged");
    assert!(looks.len() == 1 && looks[0].ends_with(paths), "{looks:?}");
    // A change elsewhere, committed or not, is nobody's business.
    home.write("work/docs/a.md", "2");
    home.write("work/src2/new.rs", "2");
    assert_eq!(stop(&home).0["outcome"], "unchanged");
    home.commit();
    let (answer, looks) = stop(&home);
    assert_eq!(answer["outcome"], "unchanged");
    assert!(
        looks.len() == 2 && looks.iter().all(|look| look.ends_with(paths)),
        "{looks:?}"
    );
    assert_eq!(stop(&home).1.len(), 1, "the commit is still compared");

    for (file, count) in [("src/a.rs", 1), ("src/new/b.rs", 2), ("Cargo.lock", 3)] {
        home.write(&format!("work/{file}"), "2");
        let (answer, looks) = stop(&home);
        assert_eq!(
            (&answer["outcome"], runs(&home)),
            (&json!("passed"), count),
            "{file}"
        );
        // Now all changes count.
        assert!(!looks.last().unwrap().contains(" -- "), "{looks:?}");
        assert_eq!(stop(&home).0["outcome"], "passed_before");
    }
    assert_eq!(stop(&home).0["changed_files"], 3);
    // It has passed beside other files, so it has to show that it still does.
    home.write("work/docs/a.md", "3");
    assert_eq!(
        (&stop(&home).0["outcome"], runs(&home)),
        (&json!("passed"), 4)
    );
    home.commit();
    assert_eq!(stop(&home).0["outcome"], "passed_before");
    let (answer, looks) = stop(&home);
    assert_eq!((&answer["outcome"], runs(&home)), (&json!("unchanged"), 4));
    assert!(looks.len() == 1 && looks[0].ends_with(paths), "{looks:?}");
    // A commit in the folder of the check.
    home.write("work/src/a.rs", "4");
    home.commit();
    assert_eq!(
        (&stop(&home).0["outcome"], runs(&home)),
        (&json!("passed"), 5)
    );
}

#[test]
fn one_pattern_for_anything_means_that_git_looks_at_everything() {
    for paths in [
        "[]",
        "['src/**', '**/*.md']",
        "['src', '*.md']",
        "['!x', 'docs']",
        "['docs', '/src']",
    ] {
        let home = repository(paths);
        let (answer, looks) = stop(&home);
        assert_eq!(answer["outcome"], "unchanged", "{paths}");
        assert!(looks.len() == 1 && !looks[0].contains(" -- "), "{looks:?}");
        home.write("work/docs/a.md", "2");
        assert_eq!(
            (&stop(&home).0["outcome"], runs(&home)),
            (&json!("passed"), 1),
            "{paths}"
        );
    }
    // A check without paths beside one that has some.
    let home = repository("['src']");
    home.configure("[[verify]]\nrun = 'true'\npaths = ['src']\n[[verify]]\nrun = 'true'\n");
    home.write("work/docs/a.md", "2");
    assert_eq!(stop(&home).0["outcome"], "passed");
}

/// Git gives a meaning to such paths, and then a change could be missed.
#[test]
fn a_pattern_cannot_mean_something_else_to_git() {
    for (folder, pattern) in [
        (":(exclude)src", ":(exclude)src/**"),
        (":!src", ":!src/**"),
        (":(icase)SRC", ":(icase)SRC"),
        ("-x", "-x/**"),
        ("--output=x", "--output=x"),
        ("a\\b", "a\\b/"),
    ] {
        let home = repository(&format!("['{pattern}']"));
        home.write("work/src/a.rs", "2");
        assert_eq!(stop(&home).0["outcome"], "unchanged", "{pattern}");
        home.write(&format!("work/{folder}/new"), "1");
        let (answer, _) = stop(&home);
        assert_eq!(
            (&answer["outcome"], runs(&home)),
            (&json!("passed"), 1),
            "{pattern}"
        );
    }
    for pattern in [
        "../**",
        "/etc/**",
        "/",
        "..",
        "src/../..",
        ".",
        "",
        "a\\u0000b",
    ] {
        let home = repository(&format!("[\"{pattern}\"]"));
        let (answer, _) = stop(&home);
        assert_eq!(
            (&answer["outcome"], &answer["problems"]),
            (&json!("unchanged"), &json!([]))
        );
    }
}

#[cfg(target_os = "macos")]
mod monitor {
    use super::*;
    use std::{
        io::{ErrorKind, Write},
        os::unix::{
            fs::{MetadataExt, PermissionsExt, symlink},
            net::UnixListener,
        },
        path::{Path, PathBuf},
        process::{Command, Stdio},
        thread,
    };

    /// A repository that is large enough to ask a monitor. Ends it with the test.
    struct Large(Home);

    impl Large {
        fn new() -> Self {
            let home = repository("[]");
            // What makes it large is the size of its index, so entries without a file are enough.
            let blob = "257cc5642cb1a054f08cc83f2d943e56fd3ebe99";
            let name = "long-".repeat(46);
            let names: Vec<_> = (0..8000).map(|i| format!("pad/{i}-{name}")).collect();
            home.write("work/foo", "foo\n");
            home.git(&["hash-object", "-w", "foo"]);
            fs::remove_file(home.work().join("foo")).unwrap();
            let entries = names.iter().map(|name| format!("100644 {blob}\t{name}\0"));
            let entries: String = entries.collect();
            feed(&home, &["update-index", "-z", "--index-info"], &entries);
            home.git(&["commit", "-q", "-m", "large"]);
            let names = names.join("\0");
            feed(
                &home,
                &["update-index", "-z", "--skip-worktree", "--stdin"],
                &names,
            );
            let index = home.work().join(".git/index").metadata().unwrap();
            assert!(index.len() > 3 * 512 * 1024);
            home.git(&["config", "core.untrackedCache", "true"]);
            Self(home)
        }

        fn socket(&self) -> PathBuf {
            self.0.work().join(".git/fsmonitor--daemon.ipc")
        }

        fn is_running(&self) -> bool {
            self.git(&["fsmonitor--daemon", "status"])
        }

        fn git(&self, args: &[&str]) -> bool {
            let mut git = Command::new("git");
            let output = git.args(args).current_dir(self.0.work()).output();
            output.unwrap().status.success()
        }

        /// The outcome, and whether the monitor was asked.
        fn stop(&self) -> (String, bool) {
            let (answer, looks) = stop(&self.0);
            assert_eq!(answer["problems"], json!([]));
            let mut asks = looks
                .iter()
                .filter(|look| look.contains("core.fsmonitor=true"));
            let is_asked = asks.clone().next().is_some();
            // Never without the setting that keeps Git from starting one.
            assert!(
                asks.all(|look| look.contains("fsmonitor.ipcThreads=0")),
                "{looks:?}"
            );
            (answer["outcome"].as_str().unwrap().to_owned(), is_asked)
        }
    }

    impl Drop for Large {
        fn drop(&mut self) {
            self.git(&["fsmonitor--daemon", "stop"]);
        }
    }

    fn feed(home: &Home, args: &[&str], input: &str) {
        let mut git = Command::new("git");
        git.args(args)
            .current_dir(home.work())
            .stdin(Stdio::piped());
        let mut git = git.spawn().unwrap();
        git.stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        assert!(git.wait().unwrap().success());
    }

    /// The folder of a test has a path that is too long for the address of a socket.
    fn short(socket: &Path) -> PathBuf {
        let meta = socket.parent().unwrap().metadata().unwrap();
        let folder = PathBuf::from(format!("/.vol/{}/{}", meta.dev(), meta.ino()));
        folder.join(socket.file_name().unwrap())
    }

    /// Everything in `.git` with its time and size.
    fn snapshot(folder: &Path) -> Vec<(PathBuf, i64, i64, u64)> {
        let mut all = Vec::new();
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let meta = path.symlink_metadata().unwrap();
            all.push((path.clone(), meta.mtime(), meta.mtime_nsec(), meta.len()));
            if meta.is_dir() {
                all.append(&mut snapshot(&path));
            }
        }
        all.sort();
        all
    }

    #[test]
    fn a_running_one_notices_every_change_and_goes_on() {
        let large = Large::new();
        let home = &large.0;
        home.git(&["config", "core.fsmonitor", "true"]);
        // This starts it, and notes in the index from when on to ask.
        home.git(&["status"]);
        home.git(&["status"]);
        let git = home.work().join(".git");
        let before = snapshot(&git);
        assert_eq!(large.stop(), ("unchanged".into(), true));
        let after = snapshot(&git);
        let traces = after.iter().filter(|entry| !before.contains(entry));
        let traces: Vec<_> = traces
            .map(|(path, ..)| path.strip_prefix(&git).unwrap())
            .collect();
        assert_eq!(traces, [Path::new("fsmonitor--daemon/cookies")]);
        assert_eq!(before.len(), after.len());

        let change = |file: &str, text: &str, want: (&str, usize)| {
            home.write(&format!("work/{file}"), text);
            let (outcome, is_asked) = large.stop();
            assert_eq!(
                (outcome.as_str(), runs(home), is_asked),
                (want.0, want.1, true),
                "{file}"
            );
        };
        change("a.txt", "2", ("passed", 1));
        change("a.txt", "2", ("passed_before", 1));
        change("new/deep/b.txt", "1", ("passed", 2));
        // The second one in a folder that is new as a whole.
        change("new/deep/c \u{e9}.txt", "1", ("passed", 3));
        change("new/deep/b.txt", "2", ("passed", 4));
        assert_eq!(stop(home).0["changed_files"], 3);
        fs::remove_dir_all(home.work().join("new")).unwrap();
        assert_eq!(large.stop().0, "passed");
        home.git(&["checkout", "-q", "a.txt"]);
        assert_eq!(large.stop(), ("unchanged".into(), true));
        assert!(large.is_running(), "it was ended together with Git");
        // Where a check only looks at a part, that is faster without it.
        configure(home, "['src']");
        assert_eq!(large.stop(), ("unchanged".into(), false));
    }

    #[test]
    fn one_that_does_not_run_is_never_started() {
        let large = Large::new();
        let home = &large.0;
        home.git(&["config", "core.fsmonitor", "true"]);
        let assert_untouched = |when: &str| {
            let before = snapshot(&home.work().join(".git"));
            assert_eq!(large.stop(), ("unchanged".into(), false), "{when}");
            assert_eq!(before, snapshot(&home.work().join(".git")), "{when}");
            assert!(!large.is_running(), "{when}");
        };
        assert_untouched("there never was one");
        // A crash and a restart of the computer leave the socket behind, and nobody listens.
        drop(UnixListener::bind(short(&large.socket())).unwrap());
        assert!(large.socket().exists());
        assert_untouched("its socket is left over");
        fs::remove_file(large.socket()).unwrap();
        // A link that leads to another program, such as an agent for keys.
        let agent = UnixListener::bind(short(&home.0.join("agent"))).unwrap();
        agent.set_nonblocking(true).unwrap();
        symlink(home.0.join("agent"), large.socket()).unwrap();
        assert_untouched("the socket belongs to another program");
        assert_eq!(agent.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
        fs::remove_file(large.socket()).unwrap();
        // The test would notice: Git itself does start one.
        home.git(&["status"]);
        assert!(large.is_running());
    }

    /// Whoever listens there only hears from us if the user has turned the monitor on.
    #[test]
    fn nobody_is_called_unless_it_is_turned_on() {
        let large = Large::new();
        let home = &large.0;
        let listener = UnixListener::bind(short(&large.socket())).unwrap();
        listener.set_nonblocking(true).unwrap();
        for value in ["false", "0", "yes", "/no/such/program", ""] {
            home.git(&["config", "core.fsmonitor", value]);
            assert_eq!(large.stop(), ("unchanged".into(), false), "{value:?}");
            let call = listener.accept().map(drop);
            assert_eq!(call.unwrap_err().kind(), ErrorKind::WouldBlock, "{value:?}");
        }
        home.git(&["config", "--unset", "core.fsmonitor"]);
        assert_eq!(large.stop(), ("unchanged".into(), false));
        let call = listener.accept().map(drop);
        assert_eq!(call.unwrap_err().kind(), ErrorKind::WouldBlock);
        // The test would notice. This one answers the first call and is gone for the second.
        home.git(&["config", "core.fsmonitor", "true"]);
        listener.set_nonblocking(false).unwrap();
        let call = thread::spawn(move || listener.accept().map(drop));
        assert_eq!(large.stop(), ("unchanged".into(), true));
        call.join().unwrap().unwrap();
    }

    #[test]
    fn no_program_runs_in_its_place() {
        let large = Large::new();
        let home = &large.0;
        // Everything else would be fine: it is running.
        home.git(&["fsmonitor--daemon", "start"]);
        let sprung = home.0.join("sprung");
        // Git adds its own arguments, and they are not names of files to create.
        let touch = format!("touch '{}' #", sprung.display());
        let evil = home.write("evil.sh", &format!("#!/bin/sh\n{touch}\n"));
        fs::set_permissions(&evil, fs::Permissions::from_mode(0o755)).unwrap();
        for hook in [
            evil.to_str().unwrap().to_owned(),
            format!("sh -c \"{touch}\""),
            format!("true; {touch}"),
            format!("true\n{touch}"),
        ] {
            for version in ["1", "2"] {
                home.git(&["config", "core.fsmonitorHookVersion", version]);
                for value in [&hook, "true"] {
                    home.git(&["config", "core.fsmonitor", value]);
                    assert_eq!(large.stop(), ("unchanged".into(), false), "{value:?}");
                    assert!(!sprung.exists(), "{value:?} ran");
                }
                home.git(&["config", "--unset", "core.fsmonitorHookVersion"]);
                home.git(&["config", "core.fsmonitor", &hook]);
                assert_eq!(large.stop(), ("unchanged".into(), false), "{hook:?}");
                assert!(!sprung.exists(), "{hook:?} ran");
            }
            // The trap works: Git itself does run the program.
            home.git(&["--no-optional-locks", "status"]);
            assert!(sprung.exists(), "{hook:?} is never used");
            fs::remove_file(&sprung).unwrap();
        }
        for word in ["TRUE", "yes", "on", "1"] {
            home.git(&["config", "core.fsmonitor", word]);
            assert_eq!(large.stop(), ("unchanged".into(), false), "{word}");
        }
        home.git(&["config", "core.fsmonitor", "true"]);
        assert_eq!(large.stop(), ("unchanged".into(), true));
    }
}
