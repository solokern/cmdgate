//! Programs that run a script they are given: `sh -c`, `eval`, `ssh`, `python -c`.

#![forbid(unsafe_code)]

use super::{
    Command, Word,
    find::find,
    launch::{launch, options_end},
    lexer,
    state::{State, Value},
};
use std::{ops::Range, rc::Rc};

/// How many commands may feed `xargs` or a shell. More are not looked at, but reported.
const LOOK_BACK: usize = 64;

pub(crate) const SHELLS: [&str; 9] = [
    "sh", "bash", "zsh", "dash", "ksh", "ash", "fish", "csh", "tcsh",
];
/// Interpreters, and the letters that end an option with program text, as in `perl -lne`.
const INTERPRETERS: [(&str, &str); 9] = [
    ("python", "c"),
    ("node", "ep"),
    ("deno", ""),
    ("bun", "ep"),
    ("perl", "eE"),
    ("ruby", "e"),
    ("php", "r"),
    ("osascript", "e"),
    ("lua", "e"),
];

/// Functions of these languages that start a program with a list of arguments.
const STARTERS: [&str; 6] = ["subprocess", "spawn", "exec", "popen", "Popen", "system"];

/// Adds a command that starts no other program by its name, and reads the scripts it is given.
pub(super) fn settle(state: &mut State, command: Command) {
    let program = command.program();
    let name = program.as_str();
    let input = command.input.clone();
    let args = command.args();
    let after_options = |options: &[&str]| {
        let rest = args.get(options_end(args, options, false)..);
        rest.unwrap_or_default().to_vec()
    };
    if SHELLS.contains(&name) {
        return shell(state, command);
    }
    if let Some(letters) = code_letters(name) {
        return interpreter(state, command, letters);
    }
    match name {
        "eval" => {
            let script = join(args);
            state.commands.push(command);
            // It runs in the same shell, so a `cd` in it stays.
            lexer::read(&script, state, input);
        }
        "cd" | "pushd" | "chdir" => {
            let folder = after_options(&[]).first().cloned();
            state.commands.push(command);
            match folder {
                None => state.enter(Some("~")),
                Some(word) if word.is_computed() || !word.unknown.is_empty() => state.enter(None),
                Some(word) if matches!(word.text.as_str(), "-" | "+") => state.enter(None),
                Some(word) => state.enter(Some(&word.text)),
            }
        }
        "popd" => {
            state.commands.push(command);
            state.enter(None);
        }
        "su" | "runuser" => {
            let script = shell_script(args).and_then(|at| args.get(at));
            let script = script.map(|word| word.text.clone());
            state.commands.push(command);
            if let Some(script) = script {
                subshell(state, &script, input);
            }
        }
        "ssh" => {
            let options = [
                "-b", "-c", "-D", "-E", "-e", "-F", "-I", "-i", "-J", "-L", "-l", "-m", "-O", "-o",
                "-p", "-Q", "-R", "-S", "-W", "-w", "-B",
            ];
            let rest = after_options(&options);
            let after_host = rest.get(1..).unwrap_or_default();
            let remote = after_host.get(options_end(after_host, &options, false)..);
            let script = join(remote.unwrap_or_default());
            state.commands.push(command);
            let mark = state.mark();
            state.enter(Some("~"));
            subshell(state, &script, input);
            state.restore(mark);
        }
        "trap" | "alias" => {
            let script = |word: &Word| match word.assignment() {
                Some((_, value)) => value.to_owned(),
                None => word.text.clone(),
            };
            let scripts: Vec<_> = args.iter().map(script).collect();
            state.commands.push(command);
            let scripts = scripts.iter().filter(|text| text.contains(' '));
            scripts.for_each(|script| subshell(state, script, 0..0));
        }
        // `tmux new -d 'npm start'` and `tmux send-keys 'npm start' Enter`
        "tmux" => {
            let scripts: Vec<_> = args.iter().map(|word| word.text.clone()).collect();
            state.commands.push(command);
            let scripts = scripts.iter().filter(|text| text.contains(' '));
            scripts.for_each(|script| subshell(state, script, 0..0));
        }
        "find" | "gfind" | "fd" | "fdfind" => find(state, command),
        _ => state.commands.push(command),
    }
}

fn subshell(state: &mut State, script: &str, input: Range<usize>) {
    let mark = state.mark();
    lexer::read(script, state, input);
    state.restore(mark);
}

fn join(words: &[Word]) -> String {
    super::join(words, |word| &word.text)
}

fn shell(state: &mut State, mut command: Command) {
    let args = command.args();
    let input = command.input.clone();
    if let Some(at) = shell_script(args) {
        let script = args.get(at).map_or("", |word| &word.text).to_owned();
        let parameters: Vec<_> = args.iter().skip(at + 1).take(10).cloned().collect();
        state.commands.push(command);
        let mark = state.mark();
        for (i, word) in parameters.iter().enumerate() {
            state.assign(&i.to_string(), Value::Text(word.text.as_str().into()));
        }
        let all = join(parameters.get(1..).unwrap_or_default());
        state.assign("@", Value::List(all.as_str().into()));
        state.assign("*", Value::List(all.into()));
        lexer::read(&script, state, input);
        state.restore(mark);
        return;
    }
    let options = options_end(args, &["-o", "-O", "--rcfile", "--init-file"], false);
    let script = args.get(options);
    command.runs_stdin = script.is_none_or(is_stdin) || args.iter().any(|word| word.text == "-s");
    if !command.runs_stdin {
        return state.commands.push(command);
    }
    let mut scripts = command.stdin.clone();
    state.commands.push(command);
    scripts.extend(fed_script(state, &input));
    for text in &scripts {
        subshell(state, text, 0..0);
    }
}

fn interpreter(state: &mut State, mut command: Command, letters: &str) {
    let args = command.args();
    let takes_code = |word: &Word| {
        let text = word.text.as_str();
        matches!(text, "--eval" | "--print" | "eval")
            || (text.starts_with('-') && !text.starts_with("--") && text.ends_with(letter(letters)))
    };
    let after = args.iter().skip(1);
    let code = args
        .iter()
        .zip(after)
        .filter(|(option, _)| takes_code(option));
    let mut code: Vec<Rc<str>> = code.map(|(_, code)| code.text.as_str().into()).collect();
    if code.is_empty() {
        code.clone_from(&command.stdin);
    }
    command.code.clone_from(&code);
    state.commands.push(command);
    for code in &code {
        started_by(state, code);
    }
}

/// `os.system("rm -rf /")` and `subprocess.run(["rm", "-rf", "/"])`
fn started_by(state: &mut State, code: &str) {
    let scripts = literals(code).filter(|text| text.contains(' '));
    scripts.for_each(|script| subshell(state, script, 0..0));
    if !STARTERS.iter().any(|starter| code.contains(starter)) {
        return;
    }
    // Strings with nothing but commas and brackets between them.
    let mut words: Vec<Word> = Vec::new();
    let mut end = 0;
    for (start, text) in quoted(code) {
        let between = code.get(end..start).unwrap_or_default();
        let between = between.trim_matches(['"', '\'', '`']);
        let is_list = |c: char| c == ',' || c == '[' || c.is_whitespace();
        if !between.contains(',') || !between.chars().all(is_list) {
            start_list(state, std::mem::take(&mut words));
        }
        words.push(Word::plain(text));
        end = start + text.len();
    }
    start_list(state, words);
}

fn start_list(state: &mut State, words: Vec<Word>) {
    if words.len() > 1 {
        let command = Command {
            words,
            ..Command::default()
        };
        launch(state, command);
    }
}

fn letter(letters: &str) -> impl Fn(char) -> bool {
    move |c| letters.contains(c)
}

/// `curl ... | bash -`
fn is_stdin(word: &Word) -> bool {
    matches!(
        word.text.as_str(),
        "-" | "/dev/stdin" | "/dev/fd/0" | "/proc/self/fd/0"
    )
}

pub(crate) fn is_interpreter(program: &str) -> bool {
    code_letters(program).is_some()
}

/// The place of the word after `-c`, `-lc` or `-xec`.
fn shell_script(args: &[Word]) -> Option<usize> {
    let is_flag = |text: &str| {
        text == "--command"
            || text
                .strip_prefix('-')
                .is_some_and(|flags| !flags.starts_with('-') && flags.contains('c'))
    };
    let at = args.iter().position(|word| is_flag(&word.text))? + 1;
    // `sh -c -e 'script'` is the same as `sh -e -c 'script'`.
    let more = args.get(at..)?.iter();
    Some(at + more.take_while(|word| word.text.starts_with('-')).count())
}

/// `None` if the program is no interpreter. `python3.12` is `python`.
fn code_letters(program: &str) -> Option<&'static str> {
    let name = program.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    let name = if name == "nodejs" { "node" } else { name };
    let mut known = INTERPRETERS.iter();
    let found = known.find(|(known, _)| *known == name);
    found.map(|(_, letters)| *letters)
}

/// True for a program that executes program text from its standard input.
pub(crate) fn runs_stdin(command: &Command) -> bool {
    if command.runs_stdin {
        return true;
    }
    let program = command.program();
    if matches!(program.as_str(), "source" | ".") {
        return command.args().first().is_some_and(is_stdin);
    }
    if !is_interpreter(&program) {
        return false;
    }
    // `python -m json.tool`, `python script.py` and `node -e ...` read data instead.
    let mut args = command.args().iter();
    args.all(|word| is_stdin(word) || matches!(word.text.as_str(), "-u" | "-i"))
}

/// What stands between quotes in program text.
pub(crate) fn literals(code: &str) -> impl Iterator<Item = &str> {
    quoted(code).map(|(_, text)| text)
}

/// The same, and where each begins.
fn quoted(code: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut rest = code;
    std::iter::from_fn(move || {
        loop {
            let start = rest.find(['"', '\'', '`'])?;
            let quote = rest.get(start..=start)?;
            let inside = rest.get(start + 1..)?;
            // At most once for each kind of quote, so this stays linear.
            let Some((text, after)) = inside.split_once(quote) else {
                rest = inside;
                continue;
            };
            let at = code.len() - inside.len();
            rest = after;
            return Some((at, text));
        }
    })
}

/// A here-document has been read. Whoever executes it is known by now.
pub(super) fn here_document(state: &mut State, owner: usize, body: &str) {
    let text: Rc<str> = body.into();
    let end = state.commands.len().min(owner + LOOK_BACK);
    if end < state.commands.len() {
        state.give_up();
    }
    let line = state.commands.get_mut(owner..end).unwrap_or_default();
    let (mut is_script, mut is_code) = (false, false);
    // `sudo bash <<EOF`: the document goes on to the command inside.
    let mut is_owner = true;
    for command in line {
        if is_owner || command.input.contains(&owner) {
            if command.runs_stdin {
                is_script = true;
            } else if runs_stdin(command) {
                is_code = true;
                command.code.push(text.clone());
            }
            command.stdin.push(text.clone());
        }
        is_owner &= command.is_wrapper;
    }
    if is_script {
        subshell(state, body, 0..0);
    } else if is_code {
        started_by(state, body);
    }
}

/// The commands whose output arrives. Too many of them are too complex.
pub(super) fn fed_by<'s>(state: &'s mut State, input: &Range<usize>) -> &'s [Command] {
    if input.len() > LOOK_BACK {
        state.give_up();
    }
    state.commands.get(input.clone()).unwrap_or_default()
}

/// `echo 'rm -rf /' | sh`: the text is a script.
fn fed_script(state: &mut State, input: &Range<usize>) -> Vec<Rc<str>> {
    let commands = fed_by(state, input);
    let mut scripts = Vec::new();
    for command in commands {
        match command.program().as_str() {
            "echo" | "printf" => {
                scripts.push(command.args_text().replace("\\n", "\n").into());
            }
            _ => scripts.extend(command.stdin.iter().cloned()),
        }
    }
    scripts
}
