//! The hook before an agent stops.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::print_stderr,
    clippy::too_many_lines,
    reason = "a test may stop at the first surprise"
)]

mod common;

use common::{Home, Ran};
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt};

const REPOSITORY: &str = "work/.cmdgate.toml";

fn stop(home: &Home, args: &[&str]) -> Ran {
    let value = json!({"hook_event_name": "Stop", "cwd": home.work(), "stop_hook_active": false});
    home.feed(&[&["verify"], args].concat(), value.to_string().as_bytes())
}

/// A repository with one changed file, and a script that counts how often it has run.
fn changed() -> Home {
    let home = Home::new();
    home.repository();
    home.write("work/a.txt", "2");
    home.write("check.sh", "echo x >> \"${0%/*}/runs\"\necho all good\n");
    home.write(
        "fail.sh",
        "echo x >> \"${0%/*}/runs\"\necho 'a.txt:1: wrong'; exit 7\n",
    );
    home
}

fn runs(home: &Home) -> usize {
    let text = fs::read_to_string(home.0.join("runs"));
    text.unwrap_or_default().lines().count()
}

fn script(home: &Home, name: &str) -> String {
    format!("[[verify]]\nrun = 'sh {}'\n", home.0.join(name).display())
}

#[test]
fn checks_of_a_repository_need_the_users_trust() {
    let home = changed();
    home.write(REPOSITORY, &script(&home, "check.sh"));
    for args in [&[][..], &["--json"], &["--fail-closed"]] {
        let ran = stop(&home, args);
        assert_eq!(
            ran.code,
            if args == ["--fail-closed"] { 2 } else { 3 },
            "{}",
            ran.err
        );
        assert!((ran.err + &ran.out).contains("trusted_repos"));
    }
    // Neither the environment nor the repository can say yes.
    home.write(
        REPOSITORY,
        &("trusted_repos = ['/']\n".to_owned() + &script(&home, "check.sh")),
    );
    assert_eq!(stop(&home, &[]).code, 3);
    assert_eq!(runs(&home), 0);

    home.write(REPOSITORY, &script(&home, "check.sh"));
    let ran = stop(&home, &["--allow-repo-verify"]);
    assert_eq!((ran.code, runs(&home)), (0, 1), "{}", ran.err);
    assert!(ran.err.contains("passed: `sh "), "{}", ran.err);

    home.write("work/a.txt", "3");
    for (trusted, count) in [("~/other", 1), ("~/wor", 1), ("~/work", 2)] {
        home.configure(&format!("trusted_repos = ['{trusted}']"));
        assert_eq!(stop(&home, &[]).code == 0, count == 2, "{trusted}");
        assert_eq!(runs(&home), count, "{trusted}");
    }
}

#[test]
fn a_failure_goes_to_the_agent_once() {
    let home = changed();
    home.configure(&script(&home, "fail.sh"));
    let first = stop(&home, &[]);
    assert_eq!(first.code, 2);
    for part in ["not done yet", "exit code 7", "a.txt:1: wrong"] {
        assert!(first.err.contains(part), "{part}: {}", first.err);
    }
    // Nothing has changed, so the agent cannot repair it. The person hears about it instead.
    let second = stop(&home, &["--json"]);
    assert_eq!(
        (second.code, second.json()["outcome"].as_str()),
        (0, Some("failed_before"))
    );
    assert_eq!(runs(&home), 1);
    // By hand, it runs again.
    let work = home.work();
    let by_hand = home.run(&["verify", "--json", "--root", work.to_str().unwrap()]);
    let failed = by_hand.json()["failed"].clone();
    assert_eq!(
        (by_hand.code, failed["exit_code"].as_i64(), runs(&home)),
        (2, Some(7), 2)
    );
    home.write("work/a.txt", "3");
    assert_eq!((stop(&home, &[]).code, runs(&home)), (2, 3));
}

#[test]
fn unchanged_work_is_not_checked_again() {
    let home = changed();
    home.configure(&script(&home, "check.sh"));
    let outcome = || stop(&home, &["--json"]).json()["outcome"].clone();
    assert_eq!(
        (outcome(), outcome(), runs(&home)),
        (json!("passed"), json!("passed_before"), 1)
    );
    home.write("work/new file é.txt", "x");
    assert_eq!((outcome(), runs(&home)), (json!("passed"), 2));
    // A commit changes no file.
    home.commit();
    assert_eq!((stop(&home, &[]).code, runs(&home)), (0, 2));
    let mode = |path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(home.state()), 0o700);
    for file in fs::read_dir(home.state()).unwrap() {
        assert_eq!(mode(file.unwrap().path()), 0o600);
    }
}

#[test]
fn nothing_to_check_is_fine() {
    let home = Home::new();
    let quiet = stop(&home, &[]);
    assert_eq!(
        (quiet.code, quiet.out.as_str(), quiet.err.as_str()),
        (0, "", "")
    );
    home.configure("[[verify]]\nrun = 'false'\n");
    assert_eq!(stop(&home, &[]).code, 0);
    home.repository();
    assert_eq!(stop(&home, &["--json"]).json()["outcome"], "unchanged");
    home.write("work/a.txt", "2");
    assert_eq!(stop(&home, &[]).code, 2);
}

#[test]
fn checks_can_belong_to_one_repository_or_to_some_files() {
    let home = changed();
    home.configure(
        "[[verify]]\nrepo = '~/other'\nrun = 'false'\n[[verify]]\npaths = ['src/**']\nrun = 'false'\n",
    );
    assert_eq!(stop(&home, &[]).code, 0);
    home.write("work/src/x.rs", "");
    assert_eq!(stop(&home, &[]).code, 2);
}

#[test]
fn a_file_on_the_command_line_replaces_all_others() {
    let home = changed();
    home.configure("[[verify]]\nrun = 'false'\n");
    let file = home.write("checks.toml", &script(&home, "check.sh"));
    let ran = stop(&home, &["--config", file.to_str().unwrap()]);
    assert_eq!((ran.code, runs(&home)), (0, 1), "{}", ran.err);
    assert_eq!(stop(&home, &["--config", "/no/such"]).code, 3);
}

#[test]
fn an_agent_is_not_kept_forever() {
    let home = changed();
    home.configure("nonsense");
    let again = json!({"cwd": home.work(), "stop_hook_active": true}).to_string();
    assert_eq!(stop(&home, &["--fail-closed"]).code, 2);
    let ran = home.feed(&["verify", "--fail-closed"], again.as_bytes());
    assert_eq!(ran.code, 3, "{}", ran.err);
    // The folder of the agent can be gone as well.
    for (is_repeated, want) in [(false, 2), (true, 3)] {
        let input = json!({"cwd": "/no/such", "stop_hook_active": is_repeated}).to_string();
        let ran = home.feed(&["verify", "--fail-closed"], input.as_bytes());
        assert_eq!(ran.code, want, "{}", ran.err);
        assert!(ran.err.contains("cannot find the folder"), "{}", ran.err);
    }
}

#[test]
fn cursor_goes_on_with_a_message() {
    let home = changed();
    home.configure("[[verify]]\nrun = 'false'\n");
    let value = json!({
        "hook_event_name": "stop", "cursor_version": "2.0", "workspace_roots": [home.work()],
    });
    let ask = || home.feed(&["verify"], value.to_string().as_bytes());
    let ran = ask();
    let message = ran.json()["followup_message"].as_str().unwrap().to_owned();
    assert!(
        ran.code == 0 && message.contains("`false` ended with exit code 1"),
        "{message}"
    );
    assert_eq!(ask().json(), json!({}));
}

#[test]
fn a_check_that_hangs_is_stopped() {
    let home = changed();
    home.write("hang.sh", "sleep 60 & sleep 60");
    home.configure(&(script(&home, "hang.sh") + "timeout = 1\n"));
    let start = std::time::Instant::now();
    let ran = stop(&home, &["--json"]);
    assert_eq!(
        (ran.code, ran.json()["outcome"].as_str()),
        (2, Some("timed_out"))
    );
    assert!(start.elapsed().as_secs() < 10);
}

#[test]
fn shell_syntax_belongs_into_a_script() {
    let home = changed();
    for run in [
        "make | tee x",
        "make > x",
        "ls *.rs",
        "echo $(id)",
        "echo $HOME",
        "a & b",
    ] {
        home.configure(&format!("[[verify]]\nrun = '{run}'\n"));
        let ran = stop(&home, &[]);
        assert!(
            ran.code == 3 && ran.err.contains("script"),
            "{run}: {} {}",
            ran.code,
            ran.err
        );
    }
}
