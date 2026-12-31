//! The gate on real repositories.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::print_stderr,
    clippy::too_many_lines,
    reason = "a test may stop at the first surprise"
)]

use cmdgate_core::verify::{Caller, Check, CheckCommand, Outcome, Report, verify};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

/// A repository with one commit, and a folder for the state next to it.
struct Repository {
    folder: PathBuf,
}

impl Repository {
    fn new(name: &str) -> Self {
        let id = std::process::id();
        let folder = std::env::temp_dir().join(format!("cmdgate-verify-{name}-{id}"));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("root")).unwrap();
        let repository = Self { folder };
        repository.git(&["init", "-q", "-b", "main"]);
        repository.write("src/a.rs", "1");
        repository.commit();
        repository
    }

    fn root(&self) -> PathBuf {
        self.folder.join("root")
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.root().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn git(&self, args: &[&str]) {
        let mut command = Command::new("git");
        command.args(["-c", "user.name=dev", "-c", "user.email=dev@example.com"]);
        command
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(self.root());
        let output = command.output().unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
    }

    fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "x"]);
    }

    fn verify(&self, checks: &[Check]) -> Report {
        self.verify_for(checks, Caller::Agent)
    }

    fn verify_for(&self, checks: &[Check], caller: Caller) -> Report {
        verify(&self.root(), checks, &self.folder.join("state"), caller).unwrap()
    }

    /// Runs one check for `src`, and says what came out and how often it has run so far.
    fn outcome(&self, command: &str) -> (Outcome, usize) {
        let outcome = self.verify(&[check(command, &["src"])]).outcome;
        (outcome, self.runs())
    }

    fn runs(&self) -> usize {
        let runs = fs::read_to_string(self.folder.join("runs"));
        runs.unwrap_or_default().lines().count()
    }

    /// A command that notes that it has run.
    fn counting(&self, exit: &str) -> String {
        let script = self.folder.join("check.sh");
        let runs = self.folder.join("runs");
        let text = format!("echo x >> '{}'; echo hello; exit $1", runs.display());
        fs::write(&script, text).unwrap();
        format!("sh '{}' {exit}", script.display())
    }
}

impl Drop for Repository {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

fn check(command: &str, paths: &[&str]) -> Check {
    Check {
        command: CheckCommand::parse(command).unwrap(),
        paths: paths.iter().map(|&path| path.to_owned()).collect(),
        limit: Duration::from_secs(20),
    }
}

#[test]
fn runs_once_for_each_change() {
    let repository = Repository::new("once");
    let pass = repository.counting("0");
    assert_eq!(repository.outcome(&pass), (Outcome::Unchanged, 0));
    repository.write("src/a.rs", "2");
    assert_eq!(repository.outcome(&pass), (Outcome::Passed, 1));
    assert_eq!(repository.outcome(&pass), (Outcome::PassedBefore, 1));
    // The same text in a commit is no change.
    repository.commit();
    assert_eq!(repository.outcome(&pass), (Outcome::PassedBefore, 1));
    assert_eq!(repository.outcome(&pass), (Outcome::Unchanged, 1));
    repository.write("src/b.rs", "new");
    assert_eq!(repository.outcome(&pass), (Outcome::Passed, 2));
    // Another command is another question.
    let other = format!("{pass} again");
    assert_eq!(repository.outcome(&other), (Outcome::Passed, 3));
}

#[test]
fn a_commit_does_not_hide_a_change() {
    let repository = Repository::new("commit");
    let pass = repository.counting("0");
    assert_eq!(repository.outcome(&pass), (Outcome::Unchanged, 0));
    repository.write("src/a.rs", "2");
    repository.commit();
    assert_eq!(repository.outcome(&pass), (Outcome::Passed, 1));
    repository.write("docs/x.md", "2");
    repository.commit();
    assert_eq!(repository.outcome(&pass), (Outcome::Unchanged, 1));
    // The commit that was checked last is gone.
    repository.write("src/a.rs", "3");
    repository.git(&["checkout", "-q", "--orphan", "other"]);
    repository.commit();
    repository.git(&["branch", "-D", "main"]);
    repository.git(&["reflog", "expire", "--expire=now", "--all"]);
    repository.git(&["gc", "-q", "--prune=now"]);
    assert_eq!(repository.outcome(&pass), (Outcome::Passed, 2));
    assert_eq!(repository.outcome(&pass), (Outcome::Unchanged, 2));
}

#[test]
fn commits_that_were_never_pushed_count_at_the_first_look() {
    let repository = Repository::new("ahead");
    let remote = repository.folder.join("remote");
    let remote = remote.to_str().unwrap();
    repository.git(&["init", "-q", "--bare", remote]);
    repository.git(&["remote", "add", "origin", remote]);
    repository.git(&["push", "-q", "-u", "origin", "main"]);
    repository.write("src/a.rs", "2");
    repository.commit();
    let pass = repository.counting("0");
    assert_eq!(repository.outcome(&pass), (Outcome::Passed, 1));
}

#[test]
fn a_failure_is_reported_once() {
    let repository = Repository::new("fail");
    let fail = repository.counting("3");
    repository.write("src/a.rs", "2");
    let (outcome, runs) = repository.outcome(&fail);
    let Outcome::Failed { code, output, .. } = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!((code, output.as_str(), runs), (3, "hello\n", 1));
    assert_eq!(repository.outcome(&fail), (Outcome::FailedBefore, 1));
    // A person gets the whole answer again.
    let again = repository.verify_for(&[check(&fail, &["src"])], Caller::Person);
    assert!(matches!(again.outcome, Outcome::Failed { .. }));
    repository.write("src/a.rs", "3");
    let again = repository.outcome(&fail);
    assert!(matches!(again, (Outcome::Failed { .. }, 3)));
    // Taking the change back is fine too.
    repository.write("src/a.rs", "1");
    assert_eq!(repository.outcome(&fail), (Outcome::Unchanged, 3));
}

#[test]
fn only_checks_for_changed_files_run() {
    let repository = Repository::new("paths");
    repository.write("web/src/a b\"\u{e9}.ts", "1");
    let checks = [
        check("false", &["src"]),
        check("true", &["web/"]),
        check("echo x", &["*.ts"]),
        check("printenv HOME", &[]),
    ];
    let report = repository.verify(&checks);
    assert_eq!((report.outcome, report.changed), (Outcome::Passed, 1));
    let ran = report.passed.iter().map(|(command, _)| command.as_str());
    let ran: Vec<_> = ran.collect();
    assert_eq!(ran, ["true", "echo x", "printenv HOME"]);
}

#[test]
fn renamed_deleted_and_strange_files() {
    let repository = Repository::new("names");
    let pass = repository.counting("0");
    repository.git(&["mv", "src/a.rs", "moved.rs"]);
    assert_eq!(repository.outcome(&pass), (Outcome::Passed, 1));
    repository.git(&["reset", "-q", "--hard"]);
    fs::remove_file(repository.root().join("src/a.rs")).unwrap();
    assert_eq!(repository.outcome(&pass), (Outcome::Passed, 2));
    // A pipe would block whoever reads it, and a link can lead anywhere.
    let pipe = repository.root().join("src/pipe");
    assert!(Command::new("mkfifo").arg(pipe).status().unwrap().success());
    let link = repository.root().join("src/link");
    std::os::unix::fs::symlink("/dev/zero", link).unwrap();
    assert_eq!(repository.outcome(&pass).1, 3);
    assert_eq!(repository.outcome(&pass), (Outcome::PassedBefore, 3));
}

#[test]
fn a_check_that_takes_too_long_fails() {
    let repository = Repository::new("slow");
    repository.write("src/a.rs", "2");
    let slow = Check {
        limit: Duration::from_millis(200),
        ..check("sleep 20", &[])
    };
    let outcome = repository.verify(std::slice::from_ref(&slow)).outcome;
    assert!(matches!(outcome, Outcome::TimedOut { .. }), "{outcome:?}");
    assert_eq!(repository.verify(&[slow]).outcome, Outcome::FailedBefore);
}

#[test]
fn a_check_that_stops_has_not_passed() {
    let repository = Repository::new("stopped");
    repository.write("src/a.rs", "2");
    let script = repository.folder.join("stop.sh");
    fs::write(&script, "trap 'exit 0' TERM; kill -STOP $$; exit 0").unwrap();
    let stopped = Check {
        limit: Duration::from_millis(300),
        ..check(&format!("sh '{}'", script.display()), &[])
    };
    let outcome = repository.verify(&[stopped]).outcome;
    assert!(matches!(outcome, Outcome::TimedOut { .. }), "{outcome:?}");
}

#[test]
fn without_a_repository_nobody_knows() {
    let folder = Path::new("/");
    let state = std::env::temp_dir().join("cmdgate-verify-none");
    let checks = [check("true", &[])];
    assert!(verify(folder, &checks, &state, Caller::Person).is_err());
}
