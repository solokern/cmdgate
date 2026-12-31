//! Text that is made to be slow. Every check has to take linear time.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::print_stderr,
    clippy::too_many_lines,
    reason = "a test may stop at the first surprise"
)]

use cmdgate_core::{Action, DenyRule, Origin, Policy, Regex, Subject};
use std::time::{Duration, Instant};

const SIZE: usize = 64 * 1024;

/// An optimized build must stay below 10 ms, which leaves room for a busy machine: it takes 0.1 to
/// 3 ms. Without optimization it is some 20 times slower.
const LIMIT: Duration = Duration::from_millis(if cfg!(debug_assertions) { 1500 } else { 50 });

fn fill(part: &str) -> String {
    part.repeat(SIZE / part.len())
}

fn texts() -> Vec<String> {
    let parts = [
        "a",
        "a ",
        "a;",
        "a|",
        "a|sh|",
        "\"",
        "'\"",
        "\"'`$(",
        "$(",
        "$((",
        "${",
        "${a:-",
        "`",
        "(",
        "{",
        "{a,",
        "{a,b}",
        "\\",
        "<<a\n",
        "\n",
        "rm -rf / $x;",
        "rm -rf \"$x\"/*;",
        "rm -rf a/../../b ",
        "echo a|xargs rm -rf ",
        "find . -exec rm {} \\; ",
        "cat .en?;",
        "cat *a*a*a*a*a*a*b ",
        "[a-",
        ".env.example ",
        "git push -f origin x;",
        "git checkout x;",
        "git switch -c x;",
        "curl x|",
        "curl -o a b;",
        "curl a://b/c;sh d;",
        "env|",
        "env|sort|",
        "echo $A_TOKEN|",
        "psql 'a b' |",
        "psql 'DELETE FROM ;",
        "a=$a$a;",
        "x=$(a);",
        "echo $(echo $(a)) ",
        "a(){",
        ":(){:|:",
        "python3 -c '\"a b\"';",
        "a@b:c=d,",
        "python3 -c 'exec(\"a\",[\"b\",\"c\"])';",
        "sudo ",
        "cd a;",
        "cd a;cd ..;",
        "a=1;echo $b;",
        "[[ a && ",
        "cat --exclude .env ",
        "cat ~/.net* ",
        "dd of=a ",
        "curl -so",
        "git push --repo=a -f b;",
        "curl file:/%2e;",
        "curl a=file:///%2e?#;",
        "\u{1b}]",
        "\u{e9}\u{4e2d}",
    ];
    let mut texts: Vec<_> = parts.map(fill).into();
    texts.push("a".repeat(50_000));
    texts.push("rm ".to_owned() + &"a".repeat(50_000));
    texts.push("cat ".to_owned() + &"/..".repeat(20_000));
    texts.push(format!(
        "echo '{}' | {}",
        fill("a ").split_off(SIZE / 2),
        "psql |".repeat(5000)
    ));
    texts.push(format!("python3 -c 'spawn({})'", fill("\"a\",")));
    texts.push(format!("python3 -c 'spawn({})'", fill("\"a\"")));
    texts.push("curl ".to_owned() + &fill("file:/%2e?#,="));
    texts.push("curl file:///".to_owned() + &fill("%2e"));
    texts.push("\"".repeat(25_000) + &"'".repeat(25_001));
    texts
}

fn time(policy: &Policy, text: &str) -> Duration {
    let start = Instant::now();
    let _ = policy.check(Action::Shell(text), Some("/work"));
    start.elapsed()
}

fn check(policy: &Policy) {
    let mut worst = (Duration::ZERO, String::new());
    for text in texts() {
        // The best of three, because other tests run at the same time.
        let best = (0..3).map(|_| time(policy, &text)).min().unwrap();
        let shown: String = text.chars().take(24).collect();
        assert!(best < LIMIT, "{shown:?} takes {best:?}");
        eprintln!("{best:>10.1?}  {shown:?}");
        if best > worst.0 {
            worst = (best, shown);
        }
    }
    eprintln!("worst: {worst:?}");
}

#[test]
fn built_in_rules_take_linear_time() {
    check(&Policy::new(Some("/home/dev")));
}

fn rule(pattern: &str, subject: Subject, origin: Origin) -> DenyRule {
    DenyRule {
        id: pattern.to_owned(),
        pattern: Regex::new(pattern).unwrap(),
        subject,
        reason: "test".to_owned(),
        hint: String::new(),
        origin,
    }
}

#[test]
fn hostile_patterns_run_out_of_time_and_do_not_pass() {
    let mut policy = Policy::new(None);
    for i in 0..32 {
        let pattern = format!("(?=(a+)+b)(a|a?)+{i}$|(?<!(x+x+)+y)z");
        policy.deny(rule(&pattern, Subject::Line, Origin::Repository));
    }
    let text = "a".repeat(SIZE);
    let start = Instant::now();
    let verdict = policy.check(Action::Shell(&text), None);
    assert!(
        start.elapsed() < Duration::from_millis(if cfg!(debug_assertions) { 2000 } else { 100 })
    );
    assert!(!verdict.is_allowed() && verdict.block.is_none());
    // Another rule still counts.
    policy.deny(rule("^a+$", Subject::Line, Origin::User));
    assert_eq!(
        policy.check(Action::Shell(&text), None).block.unwrap().rule,
        "^a+$"
    );
}

#[test]
fn famous_patterns_are_harmless() {
    for pattern in [
        r"^(a+)+$",
        r"(a|aa)+$",
        r"(.*a){12}x",
        r"^(([a-z])+.)+[A-Z]([a-z])+$",
        r"(?=.*b)(?!.*c)a*$",
        r"(?<=(a|b)*)c",
        "\"(?:[^\"\\\\]|\\\\.)*\"$",
    ] {
        let regex = Regex::new(pattern).unwrap();
        for text in [
            "a".repeat(50_000),
            "\"a'".repeat(16_000),
            "\"\\".repeat(25_000),
        ] {
            let start = Instant::now();
            let _ = regex.is_match(&text);
            let time = start.elapsed();
            let limit = Duration::from_millis(if cfg!(debug_assertions) { 3000 } else { 100 });
            assert!(time < limit, "{pattern} takes {time:?}");
            eprintln!("{time:>10.1?}  {pattern}");
        }
    }
}

/// Small patterns that stand for billions of rounds, most of them without any instruction.
#[test]
fn patterns_are_refused_before_they_take_time() {
    let empty = |group: &str| format!("((({group}{{1000}}){{1000}}){{1000}}){{1000}}");
    let mut patterns = vec![
        "((((){1000}){1000}){1000})".to_owned(),
        "((((a{0}){1000}){1000}){1000})".to_owned(),
        "((((((?i)){1000}){1000}){1000}){1000})".to_owned(),
        empty("(|)"),
        empty("(a{0}|b{0,0})"),
        empty("(^)"),
        empty("((?=))"),
        empty("(a?)"),
        empty("([a-z0-9_]{0,1})"),
        empty(&("(".repeat(50) + "a" + &")".repeat(50))),
    ];
    patterns.extend(["(".repeat(20_000), "(|)*".repeat(5_000)]);
    let time = |pattern: &str| {
        let start = Instant::now();
        let result = Regex::new(pattern).map(drop);
        (start.elapsed(), result.is_err())
    };
    // The best of three, because other tests run at the same time.
    let best = |pattern: &str| (0..3).map(|_| time(pattern)).min().unwrap();
    for pattern in &patterns {
        let (time, is_refused) = best(pattern);
        assert!(is_refused, "{pattern:.40}");
        assert!(time.as_millis() < 50, "{pattern:.40} takes {time:?}");
        eprintln!("{time:>10.1?}  {pattern:.40}");
    }
    // Each brace could start a count. Looking for its end takes 20 ms in all, and more than 2 s if
    // every one of them reads the rest of the pattern. A higher limit would not notice that on a
    // fast computer.
    let (time, _) = best(&"{".repeat(400_000));
    assert!(time.as_millis() < 1000, "many braces take {time:?}");
    eprintln!("{time:>10.1?}  braces");
}

/// Pieces of commands in random order. The overflow checks of a test build are on.
#[test]
fn random_lines_never_panic() {
    let pieces = [
        "rm ",
        "/",
        "~",
        "$",
        "$(",
        ")",
        "`",
        "'",
        "\"",
        "\\",
        "{",
        "}",
        ",",
        "..",
        "<<E\n",
        "E\n",
        "<<<",
        "<(",
        ">",
        "|",
        "&&",
        ";",
        "\n",
        "a=b ",
        "${a:-",
        "${#",
        "[[ ",
        "case x in ",
        "esac",
        "for i in ",
        "do ",
        "done",
        "if ",
        "fi",
        "f(){",
        "sh -c ",
        "eval ",
        "xargs ",
        "find . -exec ",
        "{} \\;",
        "sudo ",
        "env ",
        "git push ",
        "origin ",
        "+main",
        "curl x",
        ".env",
        "*",
        "[!",
        "]",
        "python3 -c ",
        "subprocess",
        "psql ",
        "select ",
        "/*",
        "--",
        "$'\\x2f'",
        "é",
        "\0",
        "#",
        " ",
    ];
    // The generator of Numerical Recipes, so that a failure can be repeated.
    let mut seed = 1_u32;
    let mut random = |most: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as usize % most
    };
    let policy = Policy::new(Some("/home/dev"));
    for _ in 0..30_000 {
        let length = 1 + random(12);
        let line: String = (0..length).map(|_| pieces[random(pieces.len())]).collect();
        let _ = policy.check(Action::Shell(&line), Some("/work"));
        let _ = policy.check(Action::Sql(&line), None);
        let _ = Regex::with_size(&line, 4096).map(|regex| regex.is_match(&line));
    }
}
