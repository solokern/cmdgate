# Working on cmdgate

A safety and verification hook for coding agents. Rust 2024, two crates: `crates/cmdgate-core` (library) and `crates/cmdgate-cli` (the `cmdgate` program). Read [ARCHITECTURE.md](ARCHITECTURE.md) before a change that spans modules.

## Commands

```sh
cargo test --workspace                                  # about 15 seconds
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
scripts/check-hygiene.sh                                # personal data, file length, unsafe, copies
benches/run.sh                                          # the numbers in the README, below a minute
```

All but the last must pass before a commit.

## Rules

- Never turn "cannot tell" into "allowed". A limit that is reached, a file that cannot be read and a rule that does not compile each end in exit code 3 or a block.
- Exit code 2 means blocked, and nothing else. Wrong usage is 64.
- Everything that reads a command line takes linear time and has a limit. `tests/hostile.rs` gets a line for every new loop over the input.
- A new rule needs lines that it blocks *and* everyday lines that it leaves alone, in `crates/cmdgate-core/tests/rules/`. A false alarm is a bug: people switch off what annoys them.
- A new key in a repository's `.cmdgate.toml` is a security decision. See the floor in [SECURITY.md](SECURITY.md).
- `cmdgate-core` never prints, never exits and never panics.
- Text from a command, a file or a check goes through `sanitize` before anybody sees it. `Problems` and `Failure` do that. `tests/escapes.rs` gets a line for every new place that shows such text.
- `git` in `verify/git.rs` switches `core.fsmonitor` off. Only `monitor::ON` may turn it on, and only after `monitor::is_usable`. A program in that setting never runs, and no monitor is ever started. Nobody connects to its socket before the setting and the owner have been checked.
- `verify::scope` may make Git find more than the patterns of a check cover, never less. If in doubt, it asks for everything.
- An option goes into `rules/options.rs` only for programs in which it always takes a value.
- `unsafe` only in `crates/cmdgate-core/src/sys/`, with a `// SAFETY:` comment.
- At most 500 lines per file.
- Examples use `/home/dev`, `/work` and `example.com`. No real names, paths or projects.

## Where things are

| To change | Look at |
| --- | --- |
| How a command line is read | `crates/cmdgate-core/src/shell/`, expectations in `shell/tests.rs` |
| Which programs start others | `LAUNCHERS` in `shell/launch.rs`, `settle` in `shell/nested.rs` |
| A built-in rule | `crates/cmdgate-core/src/rules/` |
| Which files hold secrets | `crates/cmdgate-core/src/secret.rs` |
| Which options hide a file | `crates/cmdgate-core/src/rules/options.rs` |
| The pattern engine | `crates/cmdgate-core/src/regex/` |
| Running checks | `crates/cmdgate-core/src/verify/`, `proc.rs`, `sys/` |
| Where Git looks for changes | `crates/cmdgate-core/src/verify/scope.rs`, `monitor.rs`, tests in `crates/cmdgate-cli/tests/monorepo.rs` |
| Keys of configuration files | `crates/cmdgate-cli/src/layer.rs`, their order in `config.rs` |
| What agents send and expect | `crates/cmdgate-cli/src/payload.rs`, `dialect.rs`, `assets/hosts/` |
| JSON output | The `Body` types next to each command, `assets/v1.output.schema.json` and its copy in `schemas/` |
| Help, and the snippet for other projects | `crates/cmdgate-cli/assets/help.txt`, `agent-guide.md`, both checked against the README |
