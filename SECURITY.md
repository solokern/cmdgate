# Security

## Reporting a vulnerability

Use [private vulnerability reporting](https://github.com/solokern/cmdgate/security/advisories/new). Please do not open a public issue. The latest release gets fixes.

A command that does what a rule of the floor forbids and is still allowed is a bug worth reporting, unless it is in the list of [what gets through](#what-gets-through).

## Who it protects from what

| Threat | Answer |
| --- | --- |
| An agent makes a mistake: `rm -rf "$DIR/"*` with an empty variable, a force push to `main`, `cat .env` | The [rules](README.md#what-it-blocks), and a hint that leads to a better command |
| Text that the agent has read tells it to do harm | The same rules. The floor has no exception that an agent could argue about |
| A cloned repository brings a hostile `.cmdgate.toml` | [It is not trusted](#the-floor) |
| The agent, or a command, edits the guard | `guard-config` blocks changes to the configuration and state of cmdgate and to any `.cmdgate.toml`. `agent-settings` covers the settings that decide which hooks run |
| A command line is made to be slow, so that the hook runs into its timeout and the agent goes on | [Linear time](#time) |

## The floor

These hold with every flag, preset and file:

- The nine rules that are *always on*, and the user's own deny rules.
- A repository can add rules, protected branches and proposals for checks, and nothing else. Any other key is reported, and until it is gone, nothing counts as allowed.
- Its checks **never run** unless you pass `--allow-repo-verify`, name the repository in `trusted_repos`, or pass its file to `--config` yourself. Whoever can write `.cmdgate.toml` could otherwise run any program each time an agent stops.
- Its file must be a regular file of at most 64 KiB, opened without following a link and without waiting for a pipe. At most 32 rules, patterns of at most 512 bytes and a limited compiled size.
- Its texts reach the agent as a quotation, cut to 200 characters. Of its mistakes, at most ten are reported.
- Your own file may be a link, but must belong to you or root, and nobody else may be able to write it. It is not taken from inside the repository that is being worked on, wherever `XDG_CONFIG_HOME`, `HOME` or a link points: both paths are followed to their real place before they are compared. The one exception is a home folder that is itself the top of the repository.
- What cannot be read, compiled or finished in time is never skipped in silence. The other rules stay in force and the exit code is 3, or 2 with `--fail-closed`.

## Text from others

Commands, paths, keys and values of configuration files, and the output of checks can hold escape sequences that recolor or rewrite a terminal, and characters that turn text around or hide it from people but not from an agent. One function, `sanitize`, removes complete escape sequences, all other control characters, and marks for the direction of text. It is applied where such text comes in, so it holds for messages and for `--json`, and once more when anything is printed.

## Time

- The reader of command lines, the rules and the pattern engine take time in proportion to the length of the input. The engine simulates an automaton. It never goes back in the text, also not for look-ahead and look-behind.
- Nesting, variables, braces and pipelines have limits. Beyond them, the line is blocked as `too-complex`. That includes a variable that may have been set before the last 256.
- Compiling a pattern has a limit too, for its size and for the work, so `((((){1000}){1000}){1000})` is refused at once.
- Patterns also have a budget of time: 250 ms for all of yours together, 20 ms for those of a repository. A rule that runs out of it counts as undecided.
- At most 16 MiB are read from stdin.

`tests/hostile.rs` feeds 64 KiB of each of more than 50 hostile shapes through everything.

## Running checks

`cmdgate verify` starts the programs in `[[verify]]` with your rights.

- No shell is involved. The command is split into words by cmdgate, and pipes, redirections, wildcards, `$` and `&` are refused with a hint to use a script.
- Each check has its own process group. After a timeout or a cancelled run, the group gets TERM and two seconds later KILL, which is repeated because a process that is just being forked can miss it. The first process is not collected until the group has been dealt with, so its number cannot belong to somebody else by then.
- A program that starts its own session can survive, but cannot keep the hook waiting: the output is read for at most half a second after the check has ended.
- To notice changes, up to 8 MiB of each changed file are read, without following links and without waiting for pipes. Of larger files, the size and the time of the last change count too.
- To find the changed files, `git status` runs without optional locks, so it does not even refresh the index. If all checks have `paths` with a fixed start, Git only looks there as long as no check is due. The paths reach Git behind a `--` and as literal names, so `:(exclude)x` or `:!x` in a configuration file only names a file.
- A program in `core.fsmonitor` never runs, see below.
- The state is a file with hashes, `0600` in a folder with `0700`, replaced in one step.

### The file system monitor

`core.fsmonitor` can name a program, which Git then starts, or be `true` for a monitor of its own, `git fsmonitor--daemon`, which knows what has changed. `cmdgate verify` switches it off. In a repository with more than about 17,000 files, it makes one exception, and only if all of this is true:

- The value that counts is the word `true` and nothing else. A path, `sh -c ...`, `true; x` and even `yes` or `1` keep it off. `core.fsmonitorHookVersion` is not set anywhere.
- You have started the monitor already. Its socket in the Git folder must be a socket and not a link, both must belong to you, and somebody must answer there. One that is left over from a crash does not count, because Git would start a new monitor then. `cmdgate` only connects to it after everything else has turned out to be true.
- `git version --build-options` says that Git has such a monitor. Before Git 2.36, `true` was the name of a program.
- The system is macOS, the only one where this was tested.

Even then, the value is not left to the configuration. `core.fsmonitor=true` is passed with `-c`, so a file that changes in between cannot bring in a program, and so is `fsmonitor.ipcThreads=0`, with which Git refuses to start a monitor. If yours ends in just that moment, Git looks at the files instead.

For each question, your monitor creates an empty file in `.git/fsmonitor--daemon/cookies` and deletes it, as it does for every `git status`. That changes the time stamp of this folder. Nothing else in the repository changes, and a test compares all of it. A monitor is trusted as much as Git trusts it: one that hides a change also hides it from `verify`.

## What gets through

`cmdgate` is not a sandbox. It judges the text of a command, and the text is not the whole story:

- **Programs that the agent writes.** `python3 script.py`, `make`, `npm test` and `./x.sh` run whatever is in those files.
- **Commands that read whole folders.** `grep -r KEY .` and `tar czf x.tgz .` are everyday commands, and may come across a `.env`.
- **Loading without showing.** `set -a; . ./.env; npm start` is allowed on purpose, and so is `docker run --env-file .env`. Programs need their configuration.
- **Text computed in ways that nobody can follow.** `x=$(date +%s | ...); $x` is not evaluated. Simple cases such as `$(echo rm)` are.
- **Programs that nobody has told it about.** There is a list of programs that start others, of interpreters and of database clients. Something new is seen only by its arguments.
- **What the agent does not ask about.** The host decides which tools call the hook, and what happens if the hook cannot be started. Antigravity goes on in that case.
- **Text for a program that is running already.** Some agents can type into a shell or an interpreter that they have started before. Only the start is checked.
- **A killed hook.** If the host kills `cmdgate verify` with KILL, checks that are running go on until they end.

If the agent works with text from strangers, also run it in a container or a virtual machine, as a user without your credentials.

## Releases

Every release has SHA-256 checksums and a signed SLSA build provenance:

```sh
gh attestation verify cmdgate-aarch64-apple-darwin.tar.xz --repo solokern/cmdgate
```

`cargo deny` checks licenses, advisories and sources on every change. The library needs `libc`, the program also `serde`, `serde_json` and `toml`.
