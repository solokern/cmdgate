//! Antigravity reads JSON, and takes every exit code but 0 for a broken hook that has no say.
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
use serde_json::{Value, json};

/// A hook input as the documentation shows it.
fn call(home: &Home, name: &str, args: &Value) -> Value {
    json!({
        "conversationId": "c1", "workspacePaths": [home.work()], "transcriptPath": "/t.jsonl",
        "hookEventName": "PreToolUse", "cwd": home.work(), "stepIdx": 3,
        "toolCall": {"id": "1", "name": name, "args": args},
    })
}

fn ask(home: &Home, args: &[&str], input: &Value) -> Ran {
    home.feed(&[&["pretool"], args].concat(), input.to_string().as_bytes())
}

/// The reason, if the answer is no. Both kinds of answers have to be complete.
fn denied(ran: &Ran) -> Option<String> {
    let answer = ran.json();
    assert_eq!(ran.code, 0, "{answer}");
    if answer == json!({"decision": "allow"}) {
        assert_eq!(ran.err, "");
        return None;
    }
    assert_eq!(answer["decision"], "deny", "{answer}");
    let reason = answer["reason"].as_str().unwrap().to_owned();
    assert_eq!(ran.err.trim_end(), reason);
    Some(reason)
}

#[test]
fn every_tool_is_understood() {
    let home = Home::new();
    home.write(".aws/credentials", "x");
    let link = home.work().join("notes.txt");
    std::os::unix::fs::symlink("../.aws/credentials", link).unwrap();
    for (name, args, rule) in [
        (
            "run_command",
            json!({"CommandLine": "rm -rf /"}),
            "critical-path",
        ),
        (
            "run_command",
            json!({"CommandLine": "rm -rf *", "Cwd": "/"}),
            "critical-path",
        ),
        (
            "run_command",
            json!({"CommandLine": "cat .env", "Cwd": "sub"}),
            "secret-read",
        ),
        (
            "view_file",
            json!({"AbsolutePath": "/x/.env"}),
            "secret-read",
        ),
        ("read_file", json!({"Path": "/x/.env"}), "secret-read"),
        ("read_file", json!({"Path": "notes.txt"}), "secret-read"),
        (
            "grep_search",
            json!({"SearchPath": ".", "Includes": [".env"]}),
            "secret-read",
        ),
        (
            "read_resource",
            json!({"Uri": "file:///x/%2Eenv"}),
            "secret-read",
        ),
        (
            "write_file",
            json!({"Path": "~/.ssh/authorized_keys"}),
            "secret-write",
        ),
        (
            "write_to_file",
            json!({"TargetFile": ".cmdgate.toml"}),
            "guard-config",
        ),
        (
            "edit_file",
            json!({"Path": ".agents/hooks.json"}),
            "agent-settings",
        ),
        (
            "replace_file_content",
            json!({"TargetFile": "~/.gemini/config/hooks.json"}),
            "agent-settings",
        ),
        (
            "call_mcp_tool",
            json!({"ServerName": "x", "ToolName": "sh", "Arguments": {"command": "rm -rf /"}}),
            "critical-path",
        ),
        (
            "call_mcp_tool",
            json!({"ServerName": "x", "ToolName": "sh", "Arguments": "{\"command\": \"rm -rf /\"}"}),
            "critical-path",
        ),
    ] {
        let reason = denied(&ask(&home, &[], &call(&home, name, &args)));
        let reason = reason.unwrap_or_else(|| panic!("allowed: {name} {args}"));
        let start = format!("cmdgate: blocked by {rule} (");
        assert!(reason.starts_with(&start), "{args}: {reason}");
    }
    for (name, args) in [
        ("run_command", json!({"CommandLine": "ls -la", "Cwd": "/"})),
        ("view_file", json!({"AbsolutePath": "/x/.env.example"})),
        ("read_file", json!({"Path": "README.md"})),
        ("write_file", json!({"Path": ".env"})),
        (
            "grep_search",
            json!({"SearchPath": ".", "Query": ".env", "Includes": ["!.env"]}),
        ),
        ("read_url", json!({"Url": "https://example.com/.env"})),
        ("list_permissions", json!({})),
        ("list_permissions", Value::Null),
    ] {
        let ran = ask(&home, &["--fail-closed"], &call(&home, name, &args));
        assert_eq!(denied(&ran), None, "{name} {args}");
    }
    // The other spelling.
    let input = json!({"tool_call": {"name": "run_command", "args": {"CommandLine": "rm -rf /"}}});
    assert!(denied(&ask(&home, &[], &input)).is_some());
}

#[test]
fn what_cannot_be_checked_is_denied() {
    let home = Home::new();
    let mut without_call = call(&home, "x", &json!({}));
    without_call.as_object_mut().unwrap().remove("toolCall");
    let inputs = [
        json!({"toolCall": 1}).to_string(),
        json!({"toolCall": null}).to_string(),
        without_call.to_string(),
        call(&home, "run_command", &json!({"CommandLine": 7})).to_string(),
        call(&home, "run_command", &json!([1])).to_string(),
        // Cut off, or too long.
        "{\"cwd\": \"/\", \"toolCall\": {\"name\": \"run_command\", \"args\"".to_owned(),
        "{\"toolCall\": \"".to_owned() + &"a".repeat(17 * 1024 * 1024),
    ];
    for input in inputs {
        for args in [&["pretool"][..], &["pretool", "--fail-closed"]] {
            let ran = home.feed(args, input.as_bytes());
            let reason = denied(&ran).unwrap_or_else(|| panic!("allowed: {input:.80}"));
            assert!(reason.starts_with("cmdgate: "), "{input:.80}: {reason}");
            assert!(!reason.contains("bug"), "{input:.80}: {reason}");
        }
    }
    home.write("work/.cmdgate.toml", "nonsense");
    let ls = call(&home, "run_command", &json!({"CommandLine": "ls"}));
    let reason = denied(&ask(&home, &[], &ls)).unwrap();
    assert!(reason.contains("is not valid TOML"), "{reason}");
}

/// Whoever asks for the JSON of cmdgate gets that, with the usual exit code.
#[test]
fn json_is_the_same_for_every_agent() {
    let home = Home::new();
    let input = call(&home, "run_command", &json!({"CommandLine": "rm -rf /"}));
    let ran = ask(&home, &["--json"], &input);
    let answer = ran.json();
    assert_eq!((ran.code, answer["kind"].as_str()), (2, Some("pretool")));
    assert_eq!(answer["rule"]["id"], "critical-path");
    let broken = home.feed(&["pretool", "--json"], b"{\"toolCall\": 1");
    assert_eq!(broken.code, 3);
}

#[test]
fn a_failed_check_keeps_the_agent_going_once() {
    let home = Home::new();
    home.repository();
    home.write("work/a.txt", "2");
    home.configure("[[verify]]\nrun = 'false'\n");
    let stop = |is_repeated: bool, args: &[&str]| {
        let input = json!({
            "hookEventName": "Stop", "conversationId": "c1", "workspacePaths": [home.work()],
            "terminationReason": "done", "continuationActive": is_repeated,
        });
        let args = [&["verify"], args].concat();
        let ran = home.feed(&args, input.to_string().as_bytes());
        assert_eq!(ran.code, 0, "{}", ran.err);
        ran.json()
    };
    let first = stop(false, &[]);
    assert_eq!(first["decision"], "continue");
    let reason = first["reason"].as_str().unwrap();
    assert!(
        reason.contains("`false` ended with exit code 1"),
        "{reason}"
    );
    assert_eq!(stop(true, &[]), json!({"decision": "stop"}));
    let broken = b"{\"hookEventName\": \"Stop\", \"toolCall\"";
    let ran = home.feed(&["verify"], broken);
    assert_eq!((ran.code, ran.json()), (0, json!({"decision": "stop"})));
    home.configure("nonsense");
    assert_eq!(stop(false, &["--fail-closed"])["decision"], "continue");
    assert_eq!(stop(true, &["--fail-closed"])["decision"], "stop");
    assert_eq!(stop(false, &[])["decision"], "stop");
}
