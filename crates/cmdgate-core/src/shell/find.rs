//! `find` with `-exec`, and what it finds.

#![forbid(unsafe_code)]

use super::{
    Command, Word,
    launch::{MAX_LAYERS, launch},
    state::State,
};

/// What `find` finds: its folders, or a pattern in each of them.
pub(super) fn found(command: &Command) -> Vec<Word> {
    let is_early = |word: &&Word| matches!(word.text.as_str(), "-H" | "-L" | "-P" | "-E" | "-x");
    let early = command.args().iter().take_while(is_early).count();
    let args = command.args().get(early..).unwrap_or_default();
    let is_folder = |word: &&Word| !word.text.starts_with(['-', '(', '!']);
    let folders = args.iter().take_while(is_folder).take(8);
    let mut folders: Vec<&str> = folders.map(|word| word.text.as_str()).collect();
    if folders.is_empty() {
        folders.push(".");
    }
    let tests = ["-name", "-iname", "-path", "-ipath", "-wholename"];
    let mut names = args.windows(2).filter_map(|pair| match pair {
        [test, name] if tests.contains(&test.text.as_str()) => Some(name.text.as_str()),
        _ => None,
    });
    let name = names.next();
    let is_filtered = args.iter().any(|word| {
        matches!(
            word.text.as_str(),
            "-regex" | "-iregex" | "-newer" | "-mtime" | "-mmin" | "-size" | "-empty" | "-perm"
        )
    });
    let target = |folder: &str| match name {
        Some(name) => format!("{folder}/{name}"),
        None if is_filtered => format!("{folder}/found"),
        None => folder.to_owned(),
    };
    folders
        .into_iter()
        .map(|f| Word::plain(target(f)))
        .collect()
}

/// `find . -exec rm {} \;`
pub(super) fn find(state: &mut State, command: Command) {
    let mut inner = Vec::new();
    let args = command.args();
    let mut at = 0;
    while let Some(word) = args.get(at) {
        at += 1;
        let runs = matches!(
            word.text.as_str(),
            "-exec" | "-execdir" | "-ok" | "-okdir" | "-x" | "-X" | "--exec" | "--exec-batch"
        );
        if !runs || inner.len() == MAX_LAYERS {
            continue;
        }
        let rest = args.get(at..).unwrap_or_default();
        let is_end = |word: &Word| matches!(word.text.as_str(), ";" | "+");
        let length = rest.iter().position(is_end).unwrap_or(rest.len());
        inner.push(rest.get(..length).unwrap_or_default().to_vec());
        at += length;
    }
    let targets = found(&command);
    let cwd = command.cwd.clone();
    state.commands.push(command);
    if inner.is_empty() || !state.descend() {
        return;
    }
    for words in inner {
        let mut filled = Vec::new();
        for word in words {
            if word.text.contains("{}") {
                filled.extend(targets.iter().cloned());
            } else {
                filled.push(word);
            }
        }
        launch(
            state,
            Command {
                words: filled,
                by_find: true,
                cwd: cwd.clone(),
                ..Command::default()
            },
        );
    }
    state.ascend();
}
