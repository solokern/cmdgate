# Changelog

All notable changes. Versions follow [Semantic Versioning](https://semver.org).

## 0.1.0 - 2026-12-31

First release.

### Added

- `cmdgate pretool` checks a tool call before it happens. It reads the hook JSON of Claude Code, Codex CLI, Cursor, Gemini CLI, Antigravity and simple loops, or a line from `--cmd`, and answers Antigravity and Cursor in JSON.
- A reader for command lines that follows quotes, variables, `cd`, substitutions, here-documents, nested shells, and programs that start others, such as `sudo`, `xargs`, `find -exec`, `ssh` and `python -c`.
- Nine rules that are always on, seven that a user can allow, and nine more in the `strict` preset.
- Deny rules of your own, as patterns with look-around that take linear time.
- `cmdgate verify` runs the checks of a project before the agent stops, without a shell, with time limits for whole process groups, and only if something has changed.
- Configuration for the user and for a repository, with a floor that a repository cannot lower. Its checks do not run until the user trusts it.
- Text from commands, files and checks is shown without escape sequences and without characters that turn it around, also in JSON.
- `cmdgate init` prints hook settings for six kinds of agents, `cmdgate agent-guide` a snippet for `AGENTS.md`, `CLAUDE.md` or `.cursorrules`.
- `cmdgate test` tries out deny rules, `cmdgate config` shows what is in force, `cmdgate bench` measures the time on your computer.
- `--json` with a versioned schema, printed by `cmdgate --schema`.
