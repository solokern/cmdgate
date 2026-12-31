#![forbid(unsafe_code)]

use super::*;

/// The commands of a line as text, `sh` and wrappers included.
fn texts(line: &str) -> Vec<String> {
    let script = read(line, Some("/work"));
    assert!(!script.too_complex, "{line}");
    script.commands.iter().map(Command::text).collect()
}

fn check(line: &str, want: &[&str]) {
    assert_eq!(texts(line), want, "{line}");
}

#[test]
fn quotes_and_escapes_disappear() {
    check(r#"r\m "-r"'f' /"#, &["rm -rf /"]);
    check(r"$'\x72\155' $'a\tb\u00e9'", &["rm a\tbé"]);
    check("echo \"a \\\" \\n b\" '\\n'", &[r#"echo a " \n b \n"#]);
    check("rm \\\n -rf /", &["rm -rf /"]);
    check("echo '' x", &["echo  x"]);
    check("rm # -rf /", &["rm"]);
    check("echo a#b '#' #c", &["echo a#b #"]);
}

#[test]
fn separators_and_groups() {
    check(
        "a; b && c || d & e | f |& g\nh",
        &["a", "b", "c", "d", "e", "f", "g", "h"],
    );
    check("(a; b) | { c; d; }", &["a", "b", "c", "d"]);
    check(
        "if a; then b; elif c; then d; else e; fi; f",
        &["a", "b", "c", "d", "e", "f"],
    );
    check("while ! a; do b; done; time -p c", &["a", "b", "c"]);
    // A pattern in two parentheses looks like a command. That does no harm.
    check(
        "case $x in a|b) c ;; (d) e ;; esac; f",
        &["c", "d", "e", "f"],
    );
    check(
        "f() { rm -rf /; }; function g { h; }",
        &["f", "rm -rf /", "h"],
    );
}

#[test]
fn redirections_are_not_arguments() {
    let script = read("a <b 2>c >>d &>e 2>&1 >|f <&3 x", None);
    let [command] = script.commands.as_slice() else {
        panic!("{script:?}");
    };
    assert_eq!(command.text(), "a x");
    let reads: Vec<_> = command.reads().map(|w| w.text.as_str()).collect();
    let writes: Vec<_> = command.writes().map(|w| w.text.as_str()).collect();
    assert_eq!((reads, writes), (vec!["b"], vec!["c", "d", "e", "f"]));
    let alone = read("while read x; do y; done < b", None);
    assert_eq!(alone.commands.last().unwrap().reads().count(), 1);
}

#[test]
fn variables_are_filled_in() {
    check("X=/; rm -rf $X", &["rm -rf /"]);
    check("X=/ rm $X", &["rm $X"]);
    check("X='-rf /'; rm $X \"$X\"", &["rm -rf / -rf /"]);
    check(
        "A=r; B=${A}m; $B $HOME/x \"${HOME}\" $PWD",
        &["rm ~/x ~ /work"],
    );
    check(
        "rm ${X:-/} ${Y-a} ${X:=b} ${X:?c} ${Z:+d}",
        &["rm / a b $X d"],
    );
    check(
        "export X=a; (X=b; c $X); d $X",
        &["export X=a", "c b", "d a"],
    );
    check("for x in / /etc; do rm \"$x\"; done", &["rm / /etc"]);
    check("x=(a 'b' c); rm ${x[@]}", &["rm a b c"]);
    check(
        "bash -c 'rm -rf \"$1\"' _ /",
        &["bash -c rm -rf \"$1\" _ /", "rm -rf /"],
    );
    check("X=a; X+=b; echo $1 $? $ $X", &["echo $1 $? $ b"]);
    let script = read("x=$(date); a ${X:?} $x $Y ${!Y}", None);
    let set: Vec<_> = script.commands[1]
        .args()
        .iter()
        .map(|w| w.unknown[0].is_set)
        .collect();
    assert_eq!(set, [true, true, false, false]);
    check("echo ${#X} ${X:+set}", &["echo 0 set"]);
}

#[test]
fn braces_multiply() {
    check(
        "rm /{bin,etc}/x{1,2} {} {a}",
        &["rm /bin/x1 /bin/x2 /etc/x1 /etc/x2 {} {a}"],
    );
    check("cat .en{v,} '{a,b}'", &["cat .env .en {a,b}"]);
    check(
        "rm {a,{b,c}d}{e}{1..9}x",
        &["rm a{e}*x bd{e}*x a{e}*x cd{e}*x"],
    );
    check(
        "echo {a {b,c '{d,e}' {,} HEAD@{1} {a..}",
        &["echo {a {b,c {d,e}   HEAD@{1} {a..}"],
    );
    assert!(read(&format!("rm {}", "{a,b}".repeat(40)), None).too_complex);
    assert!(read(&format!("rm {{{}/}}", "a,".repeat(300)), None).too_complex);
}

#[test]
fn substitutions_come_first() {
    check(
        "echo $(a; b `c \\`d\\``) x",
        &["a", "d", "c ", "b ", "echo  x"],
    );
    check("echo \"$(a \"$(b)\")\"", &["b", "a ", "echo "]);
    check("a <(b) > >(c)", &["b", "c", "a /dev/fd/63"]);
    // The shift does not start a here-document that would hide the next line.
    check(
        "echo $((x<<2)) $(( $(a) + 1 ))\nb\n2",
        &["x", "a", "+ 1", "echo  ", "b", "2"],
    );
    check("echo ${x:-$(a)}", &["a", "echo $x"]);
}

#[test]
fn here_documents_are_text_unless_a_shell_reads_them() {
    check("cat > f <<'EOF'\nrm -rf /\nEOF\nls", &["cat", "ls"]);
    check("cat <<-\"X\" > f\n\trm -rf /\n\tX\nls", &["cat", "ls"]);
    check("bash <<EOF\nrm -rf /\nEOF", &["bash", "rm -rf /"]);
    check(
        "sudo sh <<EOF\nrm -rf /\nEOF",
        &["sudo sh", "sh", "rm -rf /"],
    );
    check(
        "cat <<EOF | sh\nrm -rf /\nEOF\nls",
        &["cat", "sh", "rm -rf /", "ls"],
    );
    check("cat <<EOF\n$(rm -rf /) `a`\nEOF", &["cat", "rm -rf /", "a"]);
    check("cat <<'EOF'\n$(rm -rf /)\nEOF", &["cat"]);
    check("cat <<A <<B\n1\nA\n2\nB\nls", &["cat", "ls"]);
    check(
        "git commit -m \"$(cat <<'EOF'\nfix; rm -rf /\nEOF\n)\"; ls",
        &["cat", "git commit -m ", "ls"],
    );
    check("bash <<< 'rm -rf /'", &["bash", "rm -rf /"]);
    // Without an end, nothing is hidden.
    check("cat <<EOF\nrm -rf /", &["cat", "rm -rf /"]);
    let script = read("python3 - <<EOF\nx = 1\nEOF", None);
    assert_eq!(&*script.commands[0].code[0], "x = 1\n");
}

#[test]
fn looks_through_programs_that_start_others() {
    check("sudo -u root rm x", &["sudo -u root rm x", "rm x"]);
    check(
        "env -i A=b timeout -k 5 10 rm x",
        &[
            "env -i A=b timeout -k 5 10 rm x",
            "timeout -k 5 10 rm x",
            "rm x",
        ],
    );
    check("command -v rm", &["command -v rm"]);
    check("watch 'rm x'", &["watch rm x", "rm x"]);
    check("env -S 'rm x'", &["env -S rm x", "rm x"]);
    check(
        "pnpm exec rm x; pnpm test",
        &["pnpm exec rm x", "rm x", "pnpm test"],
    );
    check(
        "kubectl exec pod -- rm x",
        &["kubectl exec pod -- rm x", "rm x"],
    );
    check("bash -lc 'a; b'", &["bash -lc a; b", "a", "b"]);
    check("eval \"rm\" -rf /", &["eval rm -rf /", "rm -rf /"]);
    check(
        "ssh -p 22 host -t 'rm -rf *'",
        &["ssh -p 22 host -t rm -rf *", "rm -rf *"],
    );
    check("echo 'rm x' | sh", &["echo rm x", "sh", "rm x"]);
    check(
        "echo / | xargs -n 1 rm -rf",
        &["echo /", "xargs -n 1 rm -rf", "rm -rf /"],
    );
    check(
        "find -L / -exec rm {} +",
        &["find -L / -exec rm {} +", "rm /"],
    );
    check(
        "find a b -name .env -exec cat {} \\; -print",
        &[
            "find a b -name .env -exec cat {} ; -print",
            "cat a/.env b/.env",
        ],
    );
    check("trap 'rm x' EXIT", &["trap rm x EXIT", "rm x"]);
    check("alias a='rm x'", &["alias a=rm x", "rm x"]);
    check(
        "python3 -c 'os.system(\"rm x\")'",
        &["python3 -c os.system(\"rm x\")", "rm x"],
    );
}

#[test]
fn pipelines_know_where_their_input_comes_from() {
    let input = |line: &str, program: &str| {
        let script = read(line, None);
        let command = script.commands.iter().find(|c| c.program() == program);
        let input = command.unwrap().input.clone();
        let programs = script.commands[input].iter().map(Command::program);
        programs.collect::<Vec<_>>()
    };
    assert_eq!(input("x; a | b | c", "c"), ["a", "b"]);
    assert_eq!(input("(a; b) | c", "c"), ["a", "b"]);
    assert_eq!(input("{ a; b; } | c", "c"), ["a", "b"]);
    assert_eq!(input("a | (b; c)", "c"), ["a"]);
    assert_eq!(input("a |\n\n c", "c"), ["a"]);
    assert_eq!(input("a | while b; do c; done", "c"), ["a"]);
    assert_eq!(input("a | sudo c", "c"), ["a"]);
    assert_eq!(input("a | bash -c 'b; c'", "c"), ["a"]);
    assert_eq!(input("echo $(a) | c", "c"), ["a", "echo"]);
    assert_eq!(input("a | b; c", "c"), [] as [String; 0]);
    assert_eq!(input("(a)\nc", "c"), [] as [String; 0]);
    assert_eq!(input("a | (b)\nc", "c"), [] as [String; 0]);
}

#[test]
fn folders_are_followed() {
    let cwd = |line: &str| {
        let script = read(line, Some("/work"));
        script
            .commands
            .last()
            .unwrap()
            .cwd
            .as_deref()
            .map(str::to_owned)
    };
    assert_eq!(cwd("cd a && x").as_deref(), Some("/work/a"));
    assert_eq!(cwd("cd /b; cd c; x").as_deref(), Some("/b/c"));
    assert_eq!(cwd("cd; x").as_deref(), Some("~"));
    assert_eq!(cwd("(cd /b); x").as_deref(), Some("/work"));
    assert_eq!(cwd("y=$(cd /b); x").as_deref(), Some("/work"));
    assert_eq!(cwd("sh -c 'cd /b'; x").as_deref(), Some("/work"));
    assert_eq!(cwd("eval 'cd /b'; x").as_deref(), Some("/b"));
    assert_eq!(cwd("cd $(a); x"), None);
    assert_eq!(cwd("cd \"$X\"; x"), None);
    assert_eq!(cwd("cd -; x"), None);
}

#[test]
fn too_much_nesting_is_reported() {
    let nested = |depth: usize| "echo $(".repeat(depth) + "a" + &")".repeat(depth);
    assert!(!read(&nested(10), None).too_complex);
    assert!(read(&nested(100), None).too_complex);
    assert!(read(&"sudo ".repeat(100), None).too_complex);
    let laughs = "A=xxxxxxxxxxxxxxxx;".to_owned() + &"A=$A$A$A$A$A$A$A$A;".repeat(9) + "rm $A";
    assert!(read(&laughs, None).too_complex);
    assert!(
        read(
            &("echo / |".to_owned() + &"cat|".repeat(100) + "xargs rm"),
            None
        )
        .too_complex
    );
    assert!(read(&("echo / |".to_owned() + &"cat|".repeat(100) + "sh"), None).too_complex);
    assert!(
        read(
            &("echo ".to_owned() + &"a ".repeat(2000) + "| xargs rm"),
            None
        )
        .too_complex
    );
    let finds = "find . -exec ".repeat(100);
    assert!(read(&finds, None).too_complex);
}

#[test]
fn hostile_text_takes_linear_time() {
    let n = 64 * 1024;
    let texts = [
        "a".repeat(50_000),
        "$(".repeat(n / 2),
        "$((".repeat(n / 3),
        "`".repeat(n),
        "(".repeat(n),
        "{".repeat(n),
        "{a,".repeat(n / 3),
        "{a,b}".repeat(n / 5),
        "\"".repeat(n + 1),
        "'\"".repeat(n / 2),
        "${".repeat(n / 2),
        "${a:-".repeat(n / 5),
        "<<a\n".repeat(n / 4),
        (0..n / 8)
            .map(|i| format!("<<a{i}"))
            .collect::<Vec<_>>()
            .join("\n"),
        "a|".repeat(n / 2),
        "a|sh|".repeat(n / 5),
        "echo a|xargs b|".repeat(n / 15),
        "cat <<a|sh\n1\na\n".repeat(n / 15),
        "cd a;".repeat(n / 5),
        "(a=1)".repeat(n / 5),
        "a=1;".repeat(n / 4) + "$b",
        "$b ".repeat(n / 3),
        format!("x={};", "y ".repeat(1000)) + &"$x ".repeat(10_000),
        "sh -c 'a' ".repeat(n / 10),
        "\\".repeat(n),
        "python -c '\"' ".repeat(n / 14),
        "case a in ".repeat(n / 10),
        "for a in b ".repeat(n / 11),
        "find . -exec a {} \\; ".repeat(n / 21),
    ];
    for text in texts {
        let start = std::time::Instant::now();
        read(&text, Some("/work"));
        let time = start.elapsed();
        let shown: String = text.chars().take(20).collect();
        // Without optimization. A release build is some 20 times as fast.
        assert!(time.as_millis() < 1500, "{shown}: {time:?}");
        eprintln!("{shown:?}: {time:?}");
    }
}
