# Contributing

The most useful report is one line: a command that is blocked and should not be, or one that is allowed and should not be. `cmdgate check --json --cmd '<command>'` shows what the program thinks. Remove private data first.

## Before a pull request

```sh
scripts/check-hygiene.sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
```

CI runs the same on macOS and Linux, with musl and with Rust 1.89.

## Rules

- No file above 500 lines.
- No `unsafe` outside of `crates/cmdgate-core/src/sys/`, and a `// SAFETY:` comment on each use there.
- No `unwrap`, `expect`, `panic!` or indexing outside of tests. A guard that panics is a guard that is off.
- A new dependency needs a reason that is longer than its code.
- Every rule has tests for what it blocks and for what it leaves alone.
- Fix a bug together with a test that fails without the fix.
- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org).

[ARCHITECTURE.md](ARCHITECTURE.md) explains how the parts fit together and how to add a rule.

## Changing the JSON

Edit `crates/cmdgate-cli/assets/v1.output.schema.json` and copy it to `schemas/`. New fields are fine. Anything else needs a new `schema_version`.

## Releasing

1. Set the version in `Cargo.toml`, in `[workspace.package]` and for `cmdgate-core` in `[workspace.dependencies]`.
2. Draft the section with `git cliff --unreleased --tag vX.Y.Z --prepend CHANGELOG.md`, then edit it for readers.
3. Run `benches/run.sh` and update the numbers in the README if they moved.
4. Merge, then push the tag `vX.Y.Z`. [`dist`](https://axodotdev.github.io/cargo-dist) builds four targets, checksums, attestations, the installer and the Homebrew formula. That last step needs the secret `HOMEBREW_TAP_TOKEN`.
5. `cargo publish -p cmdgate-core`, then `cargo publish -p cmdgate`.

`.github/workflows/release.yml` is generated. Change `dist-workspace.toml` and run `dist generate`.

Contributions are licensed under MIT and Apache-2.0, like the rest.
