# Architecture

`cmdgate` answers two questions of an agent: "may I do this?" and "am I done?".

```
hook JSON ─▶ payload ─▶ Action ─▶ shell::read ─▶ a flat list of commands ─▶ rules ─▶ 0, 2 or 3
                                                                             ▲
              your config.toml, .cmdgate.toml, flags ─▶ config ─▶ Policy ────┘

Stop JSON ──▶ git status ─▶ digest of the changes ─▶ the same as last time? ─▶ yes: remembered answer
                                                                           └─▶ no: run the checks
```

## Crates

| Crate | Job | Rules |
| --- | --- | --- |
| `cmdgate-core` | Reads command lines, decides, runs checks | Never prints, never exits, never panics |
| `cmdgate` (`crates/cmdgate-cli`) | Arguments, hook formats, configuration files, text, JSON, exit codes | No knowledge of shells or signals |

### `cmdgate-core`

| Module | Job |
| --- | --- |
| `shell` | Turns a command line into the commands that would run. `lexer` and `redirect` read the syntax, `word` quotes and variables, `braces` `{a,b}`, `launch` programs that start others, `nested` scripts in arguments, `find` its `-exec`, `state` variables, folder and limits |
| `rules` | The built-in rules, one file per subject. `Scene` holds what several of them need to know |
| `path`, `secret` | Where a path leads, and which names hold secrets |
| `regex` | Patterns with look-around in linear time |
| `policy` | Which rules are on, and the order in which they speak |
| `file` | Opens configuration files, which must be safe themselves |
| `text` | Makes text from others safe to show |
| `repo` | The top folder and the current branch, without starting `git` |
| `verify` | Changes of a repository, commands without a shell, the state between two calls. `scope` says where Git has to look, `monitor` whether the one of Git may help, `git` starts it |
| `proc` | Runs a program with a time limit, and ends its whole process group |
| `sys` | The only `unsafe` code: `kill`, `waitid`, `sigaction`, `geteuid` |
| `sha256` | For digests of files |

## Decisions

**Rules look at commands, not at text.** The reader follows quotes, variables, `cd`, substitutions and nested shells, and gives a flat list: program, words, redirections, folder, and whose output comes in. A rule such as "deletes something critical" is then a few lines about words and places. Patterns are for the rules of users, and they see the same normalized commands.

**What it does not know stays unknown.** A variable without a value is kept as `$NAME`, a computed word as computed. Each rule decides what that means. `rm -rf "$DIR/"*` is blocked because `DIR` may be empty, and `rm -rf "$DIR"` is not.

**Everything is linear, or has a limit.** An attacker can write the command line, and a hook that runs into its timeout lets the call through. So nested scripts are read from a budget, brace lists stop at 256 words, and only the last 256 variables are looked up. Reaching a limit sets `too_complex`, which is a rule of the floor. Nothing is cut off in silence: a variable that is not among those 256 may have been set before them, so asking for it reaches the limit too.

**An engine of its own for patterns.** Deny rules need look-around ("`git push`, but not with `--dry-run`"), and common engines pay for that with backtracking. This one runs all alternatives side by side, and answers each look-around from a table that one pass over the text has filled in. It only has to say yes or no, so there are no captures and no greedy or lazy matches, and it stays small.

**Two tiers.** The floor holds what no agent needs and nobody can take back. The rest are defaults, which the user may allow. A repository may do neither, because its file comes from whoever wrote the repository.

**The floor speaks first.** If several rules apply, the message is about one that cannot be allowed. Otherwise somebody would allow `sudo` and only then learn about `rm -rf /`.

**"Cannot tell" is an answer.** Most hosts treat every exit code but 2 as "go on". A guard that returns 2 for its own problems would hide them, so there is a separate code 3, and `--fail-closed` for hosts that do not know it. Wrong usage is 64 with or without that flag.

**The state belongs to the changes, not to the time.** The digest covers the names and contents of all files that differ from the last commit that has passed. Committing does not change it, and going back to a state that has passed needs no new run.

**Git only looks where a check does, until one is due.** In a large repository, most of the time goes to `git status`, and most calls end with "nothing has changed". So if every pattern of every check has a fixed start, such as `src/**`, Git gets that as a path. One pattern without (`**/*.rs`, `!x`), or one that Git might read in another way, means a look at everything. Git may find more than the patterns cover, never less, and a test tries that out with many shapes. Once a check has run, its digest covers *all* changed files, because a check may depend on files outside its `paths`. So a second look at everything follows as soon as one is due, and every time until the changes are committed.

**The monitor of Git, but never a new one.** [SECURITY.md](SECURITY.md#the-file-system-monitor) has the conditions. To look at them and wait for the answer takes about 20 ms, so it is only asked in a large repository and only about all of it.

**An option hides the next word only if somebody has listed it.** `--exclude .env` is harmless and `--ignore-case .env` is not, and no program says which of its options take a value. `rules/options.rs` has a table of programs and options. Everything else is a switch, so what comes after it is checked.

**One place knows how an agent wants its answer.** For most it is the exit code. Cursor also reads JSON, and Antigravity reads nothing else and ignores a hook that fails. `dialect` recognizes the agent by the fields of its input, also if that is broken, and even a panic is answered in its form.

**The leader stays uncollected.** `waitid` with `WNOWAIT` says that a check has ended without freeing its process number. Only after the rest of the group is gone is it collected. Until then the number of the group cannot be given to somebody else, so no signal can hit a stranger. macOS also reports a leader that is only stopped, so the reason counts too: a check that stops itself has not ended, and its time runs on.

**Few dependencies.** People have to trust a guard, so there is little to read: `libc` in the library, `serde`, `serde_json` and `toml` in the program. SHA-256 takes a hundred lines and is tested with the vectors of the standard.

## Adding a rule

1. Write the lines down first, in `crates/cmdgate-core/tests/rules/`: what must be blocked, in many spellings, and what people do every day and must not be.
2. Add a `Rule` in `rules/mod.rs` and a function that looks at one `Step`. If it looks at other commands on the line, use the tables in `Scene`, so that it stays linear.
3. Choose the tier. Floor only if no agent ever needs it.
4. Add a row to the table in the README. `tests/contract.rs` compares it with the program.

## JSON

`schemas/v1.output.schema.json` describes every object. Within `schema_version` 1, fields may be added but not removed, renamed or given another meaning.
