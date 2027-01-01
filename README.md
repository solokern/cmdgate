# cmdgate: a fast safety hook for AI coding agents

**`cmdgate` reads every command that an agent is about to run. It stops the ones that delete your home folder, print your `.env` or force-push to `main`, and tells the agent what to do instead.**

[![CI](https://github.com/solokern/cmdgate/actions/workflows/ci.yml/badge.svg)](https://github.com/solokern/cmdgate/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/cmdgate.svg)](https://crates.io/crates/cmdgate)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![Rust 1.89+](https://img.shields.io/badge/rust-1.89%2B-orange.svg)](rust-toolchain.toml)

It works as a `PreToolUse` hook, before each tool call, and as a `Stop` hook, which runs your tests before the agent says that it is done. One small Rust program for Claude Code, Codex CLI, Cursor, Gemini CLI, Antigravity and loops of your own, on macOS and Linux.

```
$ cmdgate check --cmd 'cat .env'
cmdgate: blocked by secret-read (always on)
  why: `.env` holds credentials
  in: cat .env
  instead: Read a template such as .env.example. To see which names are set, ask the person.
```

## Why not a few patterns in a script?

Because a shell has many ways to say the same thing. A pattern that finds `rm -rf /` misses most of these, and one that is loose enough to find them also stops `git commit -m "docs: never run rm -rf /"`.

```sh
rm -r -f "$HOME"/                    # other flags, a variable, quotes
cd / && rm -rf ./*                   # harmless without the first half
bash -c "$(echo cm0gLXJmIC8= | base64 -d)"
echo / | xargs rm -rf
python3 -c 'import shutil; shutil.rmtree("/")'
```

`cmdgate` reads the line as a shell does, through quotes, variables, `cd`, `$(...)`, here-documents, `sh -c`, `sudo`, `xargs`, `find -exec`, `ssh` and `python -c`. Its rules look at the commands that would really run. It never runs any of them itself.

## Install

```sh
brew install solokern/tap/cmdgate
```

```sh
cargo install cmdgate --locked
```

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/solokern/cmdgate/releases/latest/download/cmdgate-installer.sh -o install.sh
less install.sh && sh install.sh
```

One program of about 1 MB that needs nothing else. Every release has SHA-256 checksums and a [build provenance](SECURITY.md#releases) that you can verify.

## Set it up

`cmdgate init --host claude` prints this for `~/.claude/settings.json`. It never edits your files.

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "*",
        "hooks": [
          { "type": "command", "command": "cmdgate pretool --fail-closed", "onFailure": "block" }
        ]
      }
    ],
    "Stop": [
      {
        "hooks": [{ "type": "command", "command": "cmdgate verify" }]
      }
    ]
  }
}
```

| Agent | Command | Goes into |
| --- | --- | --- |
| Claude Code | `cmdgate init --host claude` | `~/.claude/settings.json` |
| Codex CLI | `cmdgate init --host codex` | `~/.codex/hooks.json` |
| Cursor | `cmdgate init --host cursor` | `~/.cursor/hooks.json` |
| Gemini CLI | `cmdgate init --host gemini` | `~/.gemini/settings.json` |
| Antigravity | `cmdgate init --host antigravity` | `~/.gemini/config/hooks.json` |
| Your own loop | `cmdgate init --host generic` | Two lines of shell |

Agents take exit code 2 as "blocked" and nearly every other failure as "go on". That is why the snippets have `--fail-closed`: with it, a broken configuration blocks too.

- **Claude Code**: `"onFailure": "block"` also blocks if `cmdgate` cannot be started, ends with any other code or runs into the timeout. The [hooks reference](https://code.claude.com/docs/en/hooks) says which versions know it.
- **Antigravity**: it reads JSON, and takes every exit code but 0 for a broken hook that has no say. So `cmdgate` answers `{"decision": "deny", "reason": ...}` with exit code 0 there, also if it cannot tell. If Antigravity cannot start `cmdgate`, the call goes through.

Then tell the agent what a block means. `cmdgate agent-guide >> AGENTS.md` adds this:

````markdown
## Command guard

`cmdgate` checks every command before it runs. A blocked call ends with exit code 2 and a message:

```text
cmdgate: blocked by secret-read (always on)
  why: `.env` holds credentials
  in: cat .env
  instead: Read a template such as .env.example. To see which names are set, ask the person.
```

- Do what `instead` says. Do not look for another spelling of the same command: quotes, variables, `sh -c` and `base64` are read too, and a way around a rule is still not what the person wants.
- `always on` has no exception. For any other rule, tell the person which one stopped you and why you need the command. Only they may change `config.toml` of cmdgate or `.cmdgate.toml`.
- `problem:` means that a configuration file is broken. Show the message to the person.
- `not done yet` after your last message comes from the checks of the project. Fix what they report, then stop again.
- To know beforehand: `cmdgate check --cmd '<command>'` runs nothing and answers with the same exit code.
````

## What it blocks

| Rule | Tier | What |
| --- | --- | --- |
| `critical-path` | always | Deleting, or changing the owner or mode of, /, the home folder, system folders or everything in them |
| `disk-wipe` | always | Formatting or overwriting disks: mkfs, dd of=/dev/..., diskutil erase |
| `fork-bomb` | always | Functions that start copies of themselves without end |
| `git-force-push` | always | Force-pushing to, or deleting, main, master and other protected branches |
| `pipe-to-shell` | always | Running code that was just downloaded or decoded, before anyone could read it |
| `secret-read` | always | Reading, copying, uploading or committing files with credentials |
| `secret-write` | always | Writing into places for credentials, such as ~/.ssh/authorized_keys |
| `guard-config` | always | Changing the configuration or the state of cmdgate |
| `too-complex` | always | Commands that are nested or expanded too deeply to be read |
| `rm-unset-variable` | can be allowed | rm -rf "$DIR/"*, which deletes / if DIR is empty |
| `git-discard` | can be allowed | Throwing away uncommitted work: git reset --hard, git clean -f, git checkout ., rm -rf .git |
| `sql-destructive` | can be allowed | DROP DATABASE, SCHEMA or TABLE, TRUNCATE, and DELETE without WHERE |
| `env-dump` | can be allowed | Printing all environment variables, or one that is named like a secret |
| `world-writable` | can be allowed | chmod 777 and other modes that let every user write |
| `sudo` | can be allowed | Commands as another user: sudo, doas, su, pkexec |
| `agent-settings` | can be allowed | Changing the settings that decide which hooks run, such as ~/.claude/settings.json |

*Always* means that no file, flag or preset turns the rule off. Those are the floor. The others can be allowed in [your own configuration](#configuration), never in a repository's.

Ordinary work is left alone: `rm -rf node_modules`, `git push --force-with-lease origin my-branch`, `cat .env.example`, `set -a; . ./.env; npm start`, `git reset`, `psql -c "DELETE FROM users WHERE id = 1"`. The [tests](crates/cmdgate-core/tests/rules) hold several hundred examples of both kinds.

**It is not a sandbox.** It stops mistakes and simple attacks, before they happen and with a reason. An agent that writes a program and runs it can still do whatever you can. [SECURITY.md](SECURITY.md) lists what gets through.

## Check the work before the agent stops

`cmdgate verify` runs your checks if files have changed, and sends the agent back to work if one fails.

- The same changes are never checked twice, so an answer without new work takes some milliseconds. In a large repository, [`paths` make it faster](#verify-in-a-large-repository).
- A failure goes to the agent once. If nothing changes after that, the agent may stop, and you see that a check still fails.
- Checks run without a shell. `NAME=value`, `cd`, quotes, `&&`, `||` and `;` work. For pipes, redirections and wildcards, write a script.
- When time is up, the whole process group gets TERM, and two seconds later KILL.
- Checks from a repository's `.cmdgate.toml` **do not run** until you trust that repository.

## Configuration

Your own file is `$XDG_CONFIG_HOME/cmdgate/config.toml`, or `~/Library/Application Support/cmdgate/config.toml` on macOS and `~/.config/cmdgate/config.toml` on Linux. Every setting is optional. The file does not count if it is in the repository that the agent works in, also not through a link, because then it may have come with the repository.

```toml
# floor: only the rules that are always on. strict: also publishing, deleting in the cloud, ...
preset = "default"
# Rules that you do not want.
allow = ["sudo"]
# Besides main and master.
protected_branches = ["release/*"]
# Names that look like a secret and are none.
not_secret = ["test-*.pem"]
# Whose .cmdgate.toml may run checks.
trusted_repos = ["~/code/my-app"]

[[deny]]
id = "use-pnpm"
pattern = '^npm (install|i|ci)( |$)'
reason = "This project uses pnpm"
hint = "pnpm install"

[[deny]]
id = "generated"
on = "path"                     # command (the default), line or path
pattern = '/generated/'
reason = "The build writes these files"

[[verify]]
repo = "~/code/my-app"          # without it, in every repository
run = "cargo test --workspace"
paths = ["src/**", "Cargo.*"]   # only if one of these has changed
timeout = 600
```

A repository can have a `.cmdgate.toml` for everybody who works on it:

```toml
protected_branches = ["develop"]

[[deny]]
id = "migrations"
pattern = '^alembic downgrade'
reason = "Migrations only go forward here"

[[verify]]
run = "make test"
```

It arrives with `git clone`, so it is not trusted. It can add rules, protected branches and proposals for checks. It cannot allow anything, change yours, or cost more than 20 ms per call. Its texts are shown as "the repository says", without escape sequences and cut to 200 characters.

A mistake in either file never disarms anything. Every rule that can be read stays in force, the mistake is reported, and nothing counts as allowed until it is fixed. `cmdgate config --show` prints the result.

### Patterns

A pattern sees each command by itself, without quotes, with known variables filled in, and also inside of `$(...)` or `sh -c`. So `^npm install` finds `cd web && sudo "npm"  install`. Try one out:

```
$ cmdgate test --rule-file rules.toml --cmd 'cd web && CI=1 npm install'
```

The syntax is the usual one, with look-ahead and look-behind and without back-references. The time grows with the length of the text and never explodes, whatever the pattern.

## Usage

```
cmdgate pretool [options]                       PreToolUse hook, reads JSON on stdin (alias: check)
cmdgate verify [options]                        Stop hook, runs your checks if files have changed
cmdgate init [--host <name>]                    hook settings to paste
cmdgate test --rule-file <file> --cmd <line>    try deny rules on one line
cmdgate config --show                           rules in force, and where they come from
cmdgate bench [--runs <n>]                      how long the hook takes on this computer
cmdgate --schema                                JSON Schema of the --json output
cmdgate agent-guide                             snippet for AGENTS.md, CLAUDE.md or .cursorrules
```

| Option | For | Meaning |
| --- | --- | --- |
| `--cmd <line>` | `pretool`, `test` | Check this command line instead of stdin |
| `--rules <file>` | `pretool` | Deny rules on top of the configuration files |
| `--preset <name>` | `pretool` | `floor`, `default` or `strict` |
| `--root <dir>` | `verify` | Check this folder instead of the one from stdin |
| `--config <file>` | `verify` | Checks from this file only |
| `--allow-repo-verify` | `verify` | Also run the checks in the repository's `.cmdgate.toml` |
| `--fail-closed` | `pretool`, `verify` | Exit code 2 instead of 3 |
| `--json` | all but `init` | One JSON object, see [the schema](schemas/v1.output.schema.json) |

### Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Allowed, or all checks have passed |
| `2` | Blocked by a rule, or a check has failed |
| `3` | Cannot tell: a broken or unsafe configuration file, or input that makes no sense |
| `64` | Wrong usage. Never 2, because a typing mistake is not a verdict |

Antigravity gets its answer as JSON and always the exit code 0, except for wrong usage and with `--json`.

## How fast is it?

<!-- benches/run.sh -->
A call takes 2.4 ms on an Apple Silicon laptop, and 1.8 ms of that is what macOS needs to start any program. Reading the command and checking all rules takes 0.004 ms. In a Linux container on the same laptop, a whole call takes less than 0.4 ms.

### One call

| Hook | Fastest | Median | 95th percentile |
| --- | ---: | ---: | ---: |
| `/usr/bin/true`, a program that does nothing | 1.5 ms | 1.8 ms | 2.3 ms |
| **`cmdgate pretool`** | 2.1 ms | 2.4 ms | 3.0 ms |
| [`python_hook.py`](benches/python_hook.py), 12 patterns | 14.7 ms | 15.8 ms | 20.1 ms |

### `verify` in a large repository

Median time of `cmdgate verify` if nothing has changed, on an Apple M4 with Git 2.47.1:

| Files | No `paths` | `paths = ["dir_000/**"]` | `git status` alone |
| ---: | ---: | ---: | ---: |
| 500 | 7.2 ms | 6.8 ms | 5.1 ms |
| 5,000 | 12.5 ms | 7.6 ms | 9.9 ms |
| 20,000 | 28.8 ms | 9.6 ms | 26.8 ms |
| 100,000, with the monitor of Git | 29.3 ms | 14.4 ms | 71.2 ms |

- If all `paths` of all checks begin with a fixed name, such as `src/**` or `Cargo.*`, Git only looks there until a check is due. One pattern such as `**/*.rs`, or a check without `paths`, means a look at everything.
- While there are changes that a check has to see, `verify` looks at everything, because a check may depend on other files too.
- On macOS, `git config core.fsmonitor true` lets Git watch the files. `verify` uses this monitor in a large repository if it is running already, and never starts one. Any other value names a program, and that never runs. [SECURITY.md](SECURITY.md#the-file-system-monitor) has the details.

### Text that is made to be slow

| Command line | Rules only, median |
| --- | ---: |
| an ordinary command | 0.004 ms |
| 50,000 times `a` | 0.128 ms |
| 64 KiB of quotes | 0.411 ms |
| 64 KiB of commands | 4.651 ms |

### The pattern `^(a+)+$`

| Program | Text | Time |
| --- | --- | ---: |
| cmdgate | 50,000 `a` and a `!` | 13.3 ms |
| Python `re` | 40 `a` and a `!` | stopped after 5 s |

- Peak memory: 2.0 MB, and 2.4 MB for 50,000 characters
- Binary: 993 KB, cmdgate 0.1.0, Darwin arm64, Python 3.10.9

[How it is measured](benches/README.md). `cmdgate bench` does the same on your computer.

## Questions

### Is this not what permissions are for?

Permissions decide when the agent has to ask you, and after the fiftieth question nobody reads them. `cmdgate` asks nothing. It has an answer for each command, and it also works while the agent runs without prompts. Use both.

### Can I switch a rule of the floor off?

No. If you need one of those commands, run it yourself. For files such as test certificates there is `not_secret`.

### The agent needs `sudo`.

Add `allow = ["sudo"]` to your own file. What comes after `sudo` is still checked.

### What does it send or store?

Nothing leaves your computer, and commands are not logged. `verify` keeps one small file per repository with hashes of the last result.

### Can I use it as a library?

Yes, as [`cmdgate-core`](crates/cmdgate-core). It never prints and never exits.

## More

[Architecture](ARCHITECTURE.md) · [Security](SECURITY.md) · [Contributing](CONTRIBUTING.md) · [Changelog](CHANGELOG.md) · [llms.txt](llms.txt)

## License

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), as you prefer.
