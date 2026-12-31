//! Promises to other programs and to readers: the JSON Schema, the help and the documents.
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
use std::{fs, path::PathBuf};

fn root(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path)
}

fn read(path: &str) -> String {
    fs::read_to_string(root(path)).unwrap()
}

/// The part of JSON Schema that our schema uses. An unknown keyword is an error, so that no rule
/// is ever skipped without notice.
fn check(schema: &Value, value: &Value, defs: &Value) -> Result<(), String> {
    for (keyword, rule) in schema.as_object().unwrap() {
        let ok = match keyword.as_str() {
            "$schema" | "$id" | "$defs" | "title" | "description" => true,
            "$ref" => {
                let name = rule.as_str().unwrap().strip_prefix("#/$defs/").unwrap();
                check(&defs[name], value, defs)?;
                true
            }
            "const" => value == rule,
            "enum" => rule.as_array().unwrap().contains(value),
            "type" => match rule {
                Value::Array(types) => types.iter().any(|name| has_type(value, name)),
                one => has_type(value, one),
            },
            "minimum" => value.as_f64().is_none_or(|v| v >= rule.as_f64().unwrap()),
            "required" => {
                let mut names = rule.as_array().unwrap().iter();
                value.is_null() || names.all(|name| value.get(name.as_str().unwrap()).is_some())
            }
            "properties" => {
                for (name, rule) in rule.as_object().unwrap() {
                    if let Some(value) = value.get(name) {
                        check(rule, value, defs).map_err(|e| format!("{name}: {e}"))?;
                    }
                }
                true
            }
            "items" => {
                for item in value.as_array().into_iter().flatten() {
                    check(rule, item, defs)?;
                }
                true
            }
            "oneOf" => {
                let all = rule.as_array().unwrap().iter();
                all.filter(|schema| check(schema, value, defs).is_ok())
                    .count()
                    == 1
            }
            other => return Err(format!("the test does not know {other}")),
        };
        if !ok {
            return Err(format!("{keyword} {rule} does not hold for {value}"));
        }
    }
    Ok(())
}

fn has_type(value: &Value, name: &Value) -> bool {
    match name.as_str().unwrap() {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        other => panic!("unknown type {other}"),
    }
}

fn schema(home: &Home) -> Value {
    serde_json::from_str(&home.run(&["--schema"]).out).unwrap()
}

#[test]
fn the_printed_schema_is_the_published_one() {
    let printed = Home::new().run(&["--schema"]).out;
    let hint = "copy crates/cmdgate-cli/assets/v1.output.schema.json to schemas/";
    assert!(printed == read("schemas/v1.output.schema.json"), "{hint}");
}

/// One of every kind of output, and of every outcome that is easy to get.
fn outputs(home: &Home) -> Vec<Ran> {
    home.repository();
    let check = |line: &str| home.run(&["check", "--json", "--cmd", line]);
    let verify = || home.run(&["verify", "--json", "--root", home.work().to_str().unwrap()]);
    let rules = home.write("rules.toml", "[[deny]]\nid = 'x'\npattern = 'x'\n");
    let rules = rules.to_str().unwrap();
    let mut all = vec![
        check("ls"),
        check("cat .env"),
        check("sudo ls"),
        home.run(&["check", "--json", "--rules", rules, "--cmd", "x"]),
        home.run(&["test", "--json", "--rule-file", rules, "--cmd", "x"]),
        home.run(&["config", "--json"]),
        home.run(&["bench", "--runs", "1", "--json"]),
        home.run(&["--json", "--nope"]),
        home.feed(&["pretool", "--json"], b"{"),
        home.feed(&["pretool", "--json", "--fail-closed"], b"{"),
        verify(),
    ];
    home.write("work/a.txt", "2");
    for run in ["true", "false", "sleep 9"] {
        home.configure(&format!("[[verify]]\nrun = '{run}'\ntimeout = 1\n"));
        all.push(verify());
        let stop = json!({"cwd": home.work()}).to_string();
        all.push(home.feed(&["verify", "--json"], stop.as_bytes()));
    }
    home.write(
        "work/.cmdgate.toml",
        "allow = ['sudo']\n[[verify]]\nrun = 'make'\n",
    );
    all.extend([check("ls"), home.run(&["config", "--json"]), verify()]);
    all
}

#[test]
fn every_kind_of_output_follows_the_schema() {
    let home = Home::new();
    let schema = schema(&home);
    let mut seen = Vec::new();
    for ran in outputs(&home) {
        let value = ran.json();
        assert_eq!(check(&schema, &value, &schema["$defs"]), Ok(()), "{value}");
        assert_eq!(value["exit_code"], ran.code, "{value}");
        assert_eq!(value["ok"], ran.code == 0, "{value}");
        for key in ["kind", "decision", "outcome"] {
            seen.extend(value[key].as_str().map(str::to_owned));
        }
    }
    for name in [
        "pretool",
        "verify",
        "config",
        "bench",
        "error",
        "allow",
        "block",
        "undecided",
        "unchanged",
        "passed",
        "passed_before",
        "failed",
        "failed_before",
        "timed_out",
    ] {
        assert!(
            seen.iter().any(|seen| seen == name),
            "no output with {name}"
        );
    }
}

#[test]
fn the_schema_rejects_what_it_should() {
    let home = Home::new();
    let schema = schema(&home);
    let good = home.run(&["check", "--json", "--cmd", "cat .env"]).json();
    for (key, bad) in [
        ("schema_version", json!(2)),
        ("kind", json!("verify")),
        ("exit_code", json!(64)),
        ("decision", json!("maybe")),
        ("rule", json!({"id": "x"})),
        ("problems", json!([1])),
        ("ok", json!("yes")),
    ] {
        let mut value = good.clone();
        value[key] = bad;
        assert!(check(&schema, &value, &schema["$defs"]).is_err(), "{value}");
    }
}

#[test]
fn documents_quote_the_real_output() {
    let home = Home::new();
    let readme = read("README.md");
    let guide = home.run(&["agent-guide"]).out;
    assert!(
        readme.contains(guide.trim()),
        "README.md: update the agent snippet"
    );
    let snippet = home.run(&["init", "--host", "claude"]).out;
    // The full path is there because this program is not in PATH.
    let snippet = snippet.replace(env!("CARGO_BIN_EXE_cmdgate"), "cmdgate");
    assert!(
        readme.contains(snippet.trim()),
        "README.md: update the hooks of Claude Code"
    );
    let blocked = home.check("cat .env").err;
    for text in [&guide, &readme] {
        assert!(text.contains(blocked.trim()), "{blocked}");
    }
    let help = home.run(&["--help"]).out;
    assert!(help.lines().count() <= 30 && help.lines().all(|line| line.len() <= 100));
    assert_eq!(home.run(&[]).out, help);
    let llms = read("llms.txt");
    for command in ["pretool", "verify", "init", "test", "config", "bench"] {
        let command = format!("cmdgate {command}");
        assert!(help.contains(&command) && readme.contains(&command) && llms.contains(&command));
    }
    for flag in [
        "--cmd",
        "--rules",
        "--preset",
        "--root",
        "--config",
        "--allow-repo-verify",
        "--fail-closed",
        "--json",
        "--rule-file",
        "--runs",
        "--host",
    ] {
        assert!(help.contains(flag) && readme.contains(flag), "{flag}");
    }
}

#[test]
fn every_exit_code_and_every_rule_is_documented() {
    let readme = read("README.md");
    for code in [0, 2, 3, 64] {
        assert!(readme.contains(&format!("| `{code}` |")), "{code}");
    }
    let home = Home::new();
    let config = home.run(&["config", "--json"]).json();
    for rule in config["rules"].as_array().unwrap() {
        let tier = if rule["can_be_allowed"] == true {
            "can be allowed"
        } else {
            "always"
        };
        let blocks = rule["blocks"].as_str().unwrap();
        let row = format!("| `{}` | {tier} | {blocks} |", rule["id"].as_str().unwrap());
        assert!(readme.contains(&row), "README.md lacks: {row}");
    }
}

#[test]
fn the_examples_of_configuration_are_valid() {
    let readme = read("README.md");
    let blocks = readme.split("```toml\n").skip(1);
    let blocks: Vec<_> = blocks
        .map(|rest| rest.split("```").next().unwrap())
        .collect();
    let [user, repository] = blocks.as_slice() else {
        panic!("README.md has {} TOML blocks", blocks.len());
    };
    let home = Home::new();
    home.configure(user);
    home.write("work/.cmdgate.toml", repository);
    let config = home.run(&["config", "--json"]);
    assert_eq!(config.json()["problems"], json!([]));
    assert_eq!(config.code, 0);
}

#[test]
fn the_examples_in_the_readme_are_true() {
    let home = Home::new();
    let readme = read("README.md");
    let blocks = readme.split("```sh\n").skip(1);
    let blocks = blocks.map(|rest| rest.split("```").next().unwrap());
    let attacks: Vec<_> = blocks.filter(|block| block.contains("rmtree")).collect();
    assert_eq!(attacks.len(), 1);
    for line in attacks[0].lines() {
        assert_eq!(home.check(line).code, 2, "{line}");
    }
    let start = "Ordinary work is left alone:";
    let ordinary = readme.lines().find(|line| line.starts_with(start)).unwrap();
    let commands: Vec<_> = ordinary.split('`').skip(1).step_by(2).collect();
    assert!(commands.len() > 5);
    for line in commands {
        let ran = home.check(line);
        assert_eq!(ran.code, 0, "{line}: {}", ran.err);
    }
    assert_eq!(
        home.check("git commit -m \"docs: never run rm -rf /\"")
            .code,
        0
    );
}

/// The snippets start the program that exists, with flags that it knows.
#[test]
fn hooks_of_every_agent_work() {
    let home = Home::new();
    for host in [
        "claude",
        "codex",
        "cursor",
        "gemini",
        "antigravity",
        "generic",
    ] {
        let text = home.run(&["init", "--host", host]).out;
        if host != "generic" {
            let _: Value = serde_json::from_str(&text).unwrap();
        }
        let commands = text.split("cmdgate ").skip(1);
        let commands = commands.map(|rest| rest.split(['"', '\n']).next().unwrap());
        let mut count = 0;
        for command in commands {
            let args: Vec<_> = command.split_whitespace().collect();
            let ran = home.feed(&args, b"{\"command\": \"ls\"}");
            assert_eq!(ran.code, 0, "{host}: {command}: {}", ran.err);
            count += 1;
        }
        assert!(count >= 2, "{host}");
    }
}
