//! The hook before each tool call, as agents use it.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::print_stderr,
    clippy::too_many_lines,
    reason = "a test may stop at the first surprise"
)]

mod common;

use common::Home;
use serde_json::{Value, json};

fn payload(home: &Home, value: &Value) -> common::Ran {
    home.feed(&["pretool"], value.to_string().as_bytes())
}

#[test]
fn every_kind_of_answer_has_its_exit_code() {
    let home = Home::new();
    let allowed = home.check("cargo test");
    assert_eq!(
        (allowed.code, allowed.out.as_str(), allowed.err.as_str()),
        (0, "", "")
    );
    let blocked = home.check("rm -rf ~");
    assert_eq!((blocked.code, blocked.out.as_str()), (2, ""));
    for part in [
        "critical-path (always on)",
        "why: ",
        "in: rm -rf ~",
        "instead: ",
    ] {
        assert!(blocked.err.contains(part), "{part}: {}", blocked.err);
    }
    let unclear = home.feed(&["pretool"], b"ls -l");
    assert_eq!(unclear.code, 3, "{}", unclear.err);
    for args in [
        &["pretool", "--nope"][..],
        &["pretool", "--preset", "x"],
        &["nope"],
    ] {
        assert_eq!(home.run(args).code, 64, "{args:?}");
    }
}

#[test]
fn no_flag_turns_a_typing_mistake_into_a_verdict() {
    let home = Home::new();
    let ran = home.run(&["pretool", "--fail-closed", "--nope", "--json"]);
    assert_eq!(
        (ran.code, ran.json()["error"]["code"].as_str()),
        (64, Some("usage"))
    );
}

#[test]
fn agents_that_only_know_two_get_two() {
    let home = Home::new();
    for input in ["", "ls", "[]", "{\"command\": 1}"] {
        assert_eq!(home.feed(&["pretool"], input.as_bytes()).code, 3, "{input}");
        let closed = home.feed(&["pretool", "--fail-closed", "--json"], input.as_bytes());
        assert_eq!(
            (closed.code, closed.json()["exit_code"].as_i64()),
            (2, Some(2)),
            "{input}"
        );
    }
    assert_eq!(
        home.feed(&["pretool", "--fail-closed"], b"{\"command\": \"ls\"}")
            .code,
        0
    );
}

#[test]
fn agents_send_what_they_like() {
    let home = Home::new();
    let bash = |line: &str| json!({"tool_name": "Bash", "tool_input": {"command": line}});
    let tool =
        |name: &str, key: &str, value: &str| json!({"tool_name": name, "tool_input": {key: value}});
    for (value, code) in [
        (bash("ls"), 0),
        (bash("cat .env"), 2),
        (json!({"command": "cat .env"}), 2),
        (
            json!({"tool_name": "shell", "tool_input": {"command": ["bash", "-lc", "cat .env"]}}),
            2,
        ),
        (
            json!({"tool_name": "shell", "tool_input": {"command": ["cat", "a b", ".env"]}}),
            2,
        ),
        (
            json!({"tool_name": "shell", "tool_input": {"command": ["echo", "cat .env"]}}),
            0,
        ),
        (tool("Read", "file_path", "/x/.env"), 2),
        (tool("Read", "file_path", "/x/.env.example"), 0),
        (
            tool("Read", "file_path", "~/.claude/worktrees/x/src/a.rs"),
            0,
        ),
        (tool("Read", "file_path", "~/.claude/.credentials.json"), 2),
        (tool("Write", "file_path", "/x/.env"), 0),
        (tool("Write", "file_path", "~/.ssh/authorized_keys"), 2),
        (tool("Edit", "file_path", "/x/.cmdgate.toml"), 2),
        (tool("Edit", "file_path", "~/.claude/settings.json"), 2),
        (tool("Grep", "glob", ".env*"), 2),
        (tool("WebFetch", "url", "file:///home/dev/.netrc"), 2),
        (tool("WebFetch", "url", "FILE:/x/%2Eenv#L1"), 2),
        (tool("mcp__postgres__query", "query", "DROP TABLE users"), 2),
        (tool("WebSearch", "query", "how to DROP TABLE users"), 0),
        (
            tool(
                "apply_patch",
                "command",
                "*** Update File: .cmdgate.toml\n+x",
            ),
            2,
        ),
        (
            tool("apply_patch", "command", "*** Update File: a.md\n+cat .env"),
            0,
        ),
        (tool("Task", "prompt", "read .env"), 0),
        (
            json!({"hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": {}}),
            0,
        ),
    ] {
        let ran = payload(&home, &value);
        assert_eq!(ran.code, code, "{value}: {}", ran.err);
    }
}

#[test]
fn the_folder_of_the_agent_counts() {
    let home = Home::new();
    let remove = |cwd: &str| {
        let value = json!({"tool_name": "Bash", "tool_input": {"command": "rm -rf *"}, "cwd": cwd});
        payload(&home, &value).code
    };
    assert_eq!(remove("/"), 2);
    assert_eq!(remove(home.0.to_str().unwrap()), 2);
    assert_eq!(remove(home.work().to_str().unwrap()), 0);
}

#[test]
fn broken_text_hides_nothing() {
    let home = Home::new();
    for input in [
        &b"{\"command\": \"echo \xff\xfe; rm -rf /\"}"[..],
        b"{\"command\": \"echo \\ud83d; rm -rf /\"}",
        b"\xef\xbb\xbf{\"command\": \"rm -rf /\"}",
        b"{\"command\": \"echo \\u0000; rm -rf /\"}",
        b"{\"command\": \"rm -rf /\", \"command\": \"rm -rf /\"}",
    ] {
        let ran = home.feed(&["pretool"], input);
        assert_eq!(
            ran.code,
            2,
            "{}: {}",
            String::from_utf8_lossy(input),
            ran.err
        );
    }
}

#[test]
fn a_huge_input_is_not_read_to_the_end() {
    let home = Home::new();
    let mut input = b"{\"command\": \"".to_vec();
    input.resize(17 * 1024 * 1024, b'a');
    let ran = home.feed(&["pretool"], &input);
    assert_eq!(ran.code, 3);
    assert!(ran.err.contains("larger than 16 MiB"), "{}", ran.err);
}

#[test]
fn links_are_followed() {
    let home = Home::new();
    home.write(".aws/credentials", "x");
    std::os::unix::fs::symlink("../.aws/credentials", home.work().join("notes.txt")).unwrap();
    std::os::unix::fs::symlink("a.txt", home.work().join("b.txt")).unwrap();
    home.write("work/a.txt", "x");
    let ran = home.check("cat notes.txt");
    assert_eq!(ran.code, 2);
    assert!(ran.err.contains("leads to"), "{}", ran.err);
    assert_eq!(home.check("cat b.txt").code, 0);
    let read = |file: &str| {
        let value =
            json!({"tool_name": "Read", "tool_input": {"file_path": home.work().join(file)}});
        payload(&home, &value).code
    };
    assert_eq!((read("notes.txt"), read("b.txt")), (2, 0));
}

#[test]
fn the_current_branch_decides_about_a_bare_force_push() {
    let home = Home::new();
    home.repository();
    assert_eq!(home.check("git push --force").code, 2);
    assert_eq!(
        home.check("git push --force-with-lease origin HEAD").code,
        2
    );
    home.git(&["checkout", "-q", "-b", "topic"]);
    for line in [
        "git push --force",
        "git push -f origin HEAD",
        "git push -f origin $(git branch --show-current)",
    ] {
        assert_eq!(home.check(line).code, 0, "{line}");
    }
    assert_eq!(home.check("git checkout main && git push --force").code, 2);
    // This stays on the branch, because it is a file.
    assert_eq!(home.check("git checkout a.txt && git push --force").code, 0);
    home.git(&["checkout", "-q", "main"]);
    assert_eq!(home.check("git checkout a.txt && git push --force").code, 2);
    assert_eq!(home.check("git checkout topic && git push --force").code, 0);
    // A worktree has its own branch, and shares the others.
    home.git(&["worktree", "add", "-q", "../tree", "topic"]);
    assert_eq!(home.check("cd ../tree && git push --force").code, 0);
    assert_eq!(home.check("git -C ../tree push --force").code, 0);
    assert_eq!(
        home.check("cd ../tree && git checkout main && git push -f")
            .code,
        2
    );
}

/// Git takes a word after `--repo` for the remote, and then pushes the current branch to it.
#[test]
fn a_lone_word_next_to_repo_is_a_branch_only_if_it_is_no_remote() {
    let home = Home::new();
    home.repository();
    home.git(&["branch", "feature"]);
    home.git(&["branch", "origin"]);
    home.git(&["branch", "folder"]);
    home.git(&["remote", "add", "origin", "../remote"]);
    home.write("work/folder/x", "");
    let code = |line: &str| home.check(line).code;
    for line in [
        "git push --repo=origin --force feature",
        "git push --force --repo origin feature",
    ] {
        assert_eq!(code(line), 0, "{line}");
    }
    for line in [
        "git push --repo=origin --force",
        "git push --repo=origin --force main",
        "git push --repo=elsewhere --force origin",
        "git push --repo=origin --force ../remote",
        "git push --repo=origin --force folder",
        "git push --repo=origin --force unknown",
        "git push --force feature",
    ] {
        assert_eq!(code(line), 2, "{line}");
    }
    home.git(&["config", "remote.feature.url", "../remote"]);
    assert_eq!(code("git push --repo=origin --force feature"), 2);
    home.git(&["config", "--remove-section", "remote.feature"]);
    home.git(&["config", "include.path", "../more"]);
    assert_eq!(code("git push --repo=origin --force feature"), 2);
}

#[test]
fn cursor_gets_its_own_json() {
    let home = Home::new();
    let ask = |line: &str| {
        let value = json!({
            "hook_event_name": "beforeShellExecution", "cursor_version": "2.0",
            "command": line, "cwd": "/", "workspace_roots": ["/"],
        });
        payload(&home, &value)
    };
    let yes = ask("ls");
    assert_eq!((yes.code, yes.json()), (0, json!({"permission": "allow"})));
    let no = ask("rm -rf /");
    assert_eq!(
        (no.code, no.json()["permission"].as_str()),
        (2, Some("deny"))
    );
    assert!(
        no.json()["agent_message"]
            .as_str()
            .unwrap()
            .contains("critical-path")
    );
}

#[test]
fn a_reader_that_leaves_changes_nothing() {
    let home = Home::new();
    let mut command = home.command();
    command.args(["check", "--json", "--cmd", "rm -rf /"]);
    command.stdout(std::process::Stdio::piped());
    let mut child = command.spawn().unwrap();
    drop(child.stdout.take());
    assert_eq!(child.wait().unwrap().code(), Some(2));
}

#[test]
fn a_rule_file_can_be_tried_out() {
    let home = Home::new();
    let rules = home.write(
        "rules.toml",
        "[[deny]]\nid = 'no-publish'\npattern = '^npm publish'\nreason = 'CI does that'\n",
    );
    let test = |line: &str| {
        home.run(&[
            "test",
            "--rule-file",
            rules.to_str().unwrap(),
            "--cmd",
            line,
        ])
    };
    let hit = test("cd x && sudo npm  \"publish\"");
    assert_eq!(hit.code, 2);
    assert!(hit.out.contains("  npm publish\n"), "{}", hit.out);
    assert!(hit.err.contains("no-publish (set by the user)") && hit.err.contains("CI does that"));
    // Only the file counts, not the built-in rules.
    let miss = test("rm -rf /");
    assert_eq!(miss.code, 0, "{}", miss.err);
    assert!(miss.out.contains("no rule matches"));
    home.write("rules.toml", "[[deny]]\nid = 'x'\npattern = '('\n");
    assert_eq!(test("ls").code, 3);
    let missing = home.run(&["test", "--rule-file", "/no/such", "--cmd", "ls"]);
    assert_eq!(missing.code, 3);
}

#[test]
fn bench_measures_the_real_program() {
    let home = Home::new();
    let ran = home.run(&["bench", "--runs", "3", "--json"]);
    let json = ran.json();
    let results = json["results"].as_array().unwrap();
    assert_eq!((ran.code, results.len()), (0, 6));
    assert!(
        results
            .iter()
            .all(|row| row["median_ms"].as_f64().unwrap() > 0.0)
    );
    assert!(
        home.run(&["bench", "--runs", "1"])
            .out
            .contains("the whole hook")
    );
}
