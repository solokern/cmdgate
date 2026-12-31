#![forbid(unsafe_code)]

use super::*;

fn read(text: &str) -> Result<Payload> {
    parse(text).and_then(|payload| read_fields(&payload))
}

fn steps_of(text: &str) -> Vec<Step> {
    read(text).unwrap().steps
}

fn shell(line: &str) -> Vec<Step> {
    vec![Step::Shell(line.to_owned())]
}

#[test]
fn every_agent_has_its_own_shape() {
    for (text, want) in [
        (
            r#"{"tool_name":"Bash","tool_input":{"command":"ls"},"cwd":"/w"}"#,
            shell("ls"),
        ),
        (r#"{"command":"ls","cwd":"/w"}"#, shell("ls")),
        (
            r#"{"hook_event_name":"beforeShellExecution","command":"ls","cwd":"/w"}"#,
            shell("ls"),
        ),
        (
            r#"{"tool_name":"run_shell_command","tool_input":{"command":"ls"}}"#,
            shell("ls"),
        ),
        (
            r#"{"tool_name":"exec","tool_input":"{\"cmd\":\"ls\"}"}"#,
            shell("ls"),
        ),
        (
            r#"{"tool_name":"exec","tool_input":"ls -l"}"#,
            shell("ls -l"),
        ),
        (
            r#"{"tool_name":"shell","tool_input":{"command":["bash","-lc","ls"]}}"#,
            vec![Step::Argv(vec!["bash".into(), "-lc".into(), "ls".into()])],
        ),
        (
            r#"{"tool_name":"Read","tool_input":{"file_path":"/a"}}"#,
            vec![Step::Read("/a".into())],
        ),
        (
            r#"{"hook_event_name":"beforeReadFile","file_path":"/a","content":"x"}"#,
            vec![Step::Read("/a".into())],
        ),
        (
            r#"{"tool_name":"mcp__fs__write_file","tool_input":{"path":"/a"}}"#,
            vec![Step::Write("/a".into())],
        ),
        (
            r#"{"tool_name":"NotebookEdit","tool_input":{"notebook_path":"/a"}}"#,
            vec![Step::Write("/a".into())],
        ),
        (
            r#"{"tool_name":"Grep","tool_input":{"pattern":"x","path":"/a","glob":".env"}}"#,
            vec![Step::Read("/a".into()), Step::Read(".env".into())],
        ),
        (
            r#"{"tool_name":"read_many","tool_input":{"paths":["a","b"]}}"#,
            vec![Step::Read("a".into()), Step::Read("b".into())],
        ),
        (
            r#"{"tool_name":"mcp__editor__read_file","tool_input":{"path":"/a"}}"#,
            vec![Step::Read("/a".into())],
        ),
        (
            r#"{"tool_name":"grep_search","tool_input":{"include":".env","exclude":"b"}}"#,
            vec![Step::Read(".env".into())],
        ),
        (
            r#"{"tool_name":"mcp__postgres__run","tool_input":{"query":"select 1"}}"#,
            vec![Step::Sql("select 1".into())],
        ),
        (
            r#"{"tool_name":"WebSearch","tool_input":{"query":"drop table x"}}"#,
            vec![],
        ),
        (
            r#"{"tool_name":"TodoWrite","tool_input":{"todos":[]}}"#,
            vec![],
        ),
        (
            r#"{"hook_event_name":"Stop","stop_hook_active":true}"#,
            vec![],
        ),
    ] {
        assert_eq!(steps_of(text), want, "{text}");
    }
}

#[test]
fn patches_name_their_files() {
    let patch = "*** Begin Patch\n*** Update File: a.rs\n@@\n-x\n+y\n*** Add File: b c.rs\n\
        +*** not a file\n*** Move to: d.rs\n*** End Patch";
    let text = serde_json::json!({"tool_name": "apply_patch", "tool_input": {"command": patch}});
    let want: Vec<_> = ["a.rs", "b c.rs", "d.rs"]
        .map(|f| Step::Write(f.into()))
        .into();
    assert_eq!(steps_of(&text.to_string()), want);
    let text = serde_json::json!({"tool_name": "shell", "tool_input": {"command": ["apply_patch", patch]}});
    assert_eq!(steps_of(&text.to_string()), want);
}

#[test]
fn folders_come_from_the_tool_or_the_agent() {
    let cwd = |text: &str| read(text).unwrap().cwd;
    let work = Some("/w".to_owned());
    assert_eq!(cwd(r#"{"command":"ls","cwd":"/w"}"#), work);
    assert_eq!(
        cwd(r#"{"command":"ls","cwd":"","workspace_roots":["/w"]}"#),
        work
    );
    assert_eq!(
        cwd(r#"{"cwd":"/x","tool_input":{"command":"ls","workdir":"/w"}}"#),
        work
    );
    let below = cwd(r#"{"cwd":"/x","tool_input":{"command":"ls","directory":"y"}}"#);
    assert_eq!(below.as_deref(), Some("/x/y"));
    assert_eq!(cwd(r#"{"command":"ls"}"#), None);
}

#[test]
fn half_a_surrogate_pair_hides_nothing() {
    assert_eq!(
        steps_of(r#"{"command":"rm \ud83d -rf / \ude00"}"#),
        shell("rm \u{fffd} -rf / \u{fffd}")
    );
    assert_eq!(
        steps_of(r#"{"command":"a \ud83d\ude00 \\ud83d \u00e9"}"#),
        shell("a \u{1f600} \\ud83d \u{e9}")
    );
    assert_eq!(
        steps_of("{\"command\":\"\\ud83d \\ud83d\\ude00 \\\\ud83d\"}"),
        shell("\u{fffd} \u{1f600} \\ud83d")
    );
}

#[test]
fn what_makes_no_sense_is_not_allowed() {
    for (text, want) in [
        ("", "no input"),
        (" \n", "no input"),
        ("ls -l", "not valid JSON"),
        ("[1]", "not a JSON object"),
        (r#"{"command": 1}"#, "neither text nor a list"),
        (r#"{"command": ["ls", 1]}"#, "other things than text"),
        (r#"{"tool_input": 1}"#, "not an object"),
        (r#"{"toolCall": 1}"#, "not an object"),
        (r#"{"toolCall": null}"#, "not an object"),
        (
            r#"{"hookEventName": "PreToolUse", "conversationId": "x"}"#,
            "not an object",
        ),
        (r#"{"toolCall": {"args": [1]}}"#, "not an object"),
        (
            r#"{"toolCall": {"args": {"CommandLine": 1}}}"#,
            "neither text nor a list",
        ),
        (r#"{"command": "ls""#, "not valid JSON"),
    ] {
        let failure = read(text).unwrap_err();
        assert_eq!(failure.kind.code(), 3);
        assert!(failure.message.contains(want), "{text}: {failure:?}");
    }
}

#[test]
fn antigravity_wraps_the_call() {
    let steps = |name: &str, args: Value| {
        let call = serde_json::json!({"toolCall": {"id": "1", "name": name, "args": args}});
        steps_of(&call.to_string())
    };
    let reads = |file: &str| vec![Step::Read(file.to_owned())];
    let writes = |file: &str| vec![Step::Write(file.to_owned())];
    for (name, args, want) in [
        (
            "run_command",
            serde_json::json!({"CommandLine": "ls"}),
            shell("ls"),
        ),
        ("run_command", Value::String("ls -l".into()), shell("ls -l")),
        ("read_file", serde_json::json!({"Path": "/a"}), reads("/a")),
        (
            "view_file",
            serde_json::json!({"AbsolutePath": "/a"}),
            reads("/a"),
        ),
        (
            "write_file",
            serde_json::json!({"Path": "/a"}),
            writes("/a"),
        ),
        (
            "write_to_file",
            serde_json::json!({"TargetFile": "/a"}),
            writes("/a"),
        ),
        (
            "replace_file_content",
            serde_json::json!({"TargetFile": "/a"}),
            writes("/a"),
        ),
        (
            "list_dir",
            serde_json::json!({"DirectoryPath": "/a"}),
            reads("/a"),
        ),
        (
            "grep_search",
            serde_json::json!({"Query": "x", "SearchPath": "/a", "Includes": [".env", "!b"]}),
            vec![Step::Read("/a".into()), Step::Read(".env".into())],
        ),
        (
            "read_resource",
            serde_json::json!({"Uri": "file:///a"}),
            reads("/a"),
        ),
        (
            "call_mcp_tool",
            serde_json::json!({"ServerName": "editor", "ToolName": "read_file", "Arguments": {"path": "/a"}}),
            reads("/a"),
        ),
        (
            "call_mcp_tool",
            serde_json::json!({"ServerName": "postgres", "ToolName": "run", "Arguments": "{\"query\":\"x\"}"}),
            vec![Step::Sql("x".into())],
        ),
        ("list_permissions", Value::Null, vec![]),
    ] {
        assert_eq!(steps(name, args.clone()), want, "{name} {args}");
    }
    // Nobody sends both, but then both count.
    let both = r#"{"tool_name":"x","tool_input":{"command":"b"},"toolCall":{"args":{"cmd":"a"}}}"#;
    assert_eq!(steps_of(both), [shell("a"), shell("b")].concat());
    let call = r#"{"workspacePaths":["/w"],"toolCall":{"name":"run_command","args":{"CommandLine":"ls","Cwd":"b"}}}"#;
    assert_eq!(read(call).unwrap().cwd.as_deref(), Some("/w/b"));
}

#[test]
fn addresses_of_files_are_paths() {
    for (address, want) in [
        ("file:///a/b", Some("/a/b")),
        ("FILE://localhost/a", Some("/a")),
        ("file:///a/%2Eenv%20x", Some("/a/.env x")),
        ("file:///%zz%+1%2", Some("/%zz%+1%2")),
        ("file://a", Some("a")),
        ("https://example.com/.env", None),
        ("/a/b", None),
        ("é/file://", None),
    ] {
        assert_eq!(local(address).as_deref(), want, "{address}");
    }
}
