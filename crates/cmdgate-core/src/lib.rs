//! Decides whether a tool call of an AI agent may happen, and whether its work is done.
//!
//! - [`Policy::check`] reads a command line the way a shell would, through quotes, variables,
//!   `$(...)`, `sh -c`, `xargs` and launchers such as `sudo`, and applies the [built-in rules](RULES)
//!   and any [`DenyRule`]. It runs nothing.
//! - [`verify::verify`] runs the checks of a project when files have changed, without a shell.
//!
//! ```
//! use cmdgate_core::{Action, DenyRule, Origin, Policy, Regex, Subject};
//!
//! let mut policy = Policy::new(Some("/home/dev"));
//! policy.allow("sudo")?;
//! policy.deny(DenyRule {
//!     id: "use-pnpm".to_owned(),
//!     pattern: Regex::new("^npm (install|i)( |$)").map_err(|e| e.to_string())?,
//!     subject: Subject::Command,
//!     reason: "This project uses pnpm".to_owned(),
//!     hint: "pnpm install".to_owned(),
//!     origin: Origin::User,
//! });
//! let check = |line| policy.check(Action::Shell(line), Some("/work"));
//! assert!(check("sudo apt-get install jq").is_allowed());
//! assert_eq!(check("cd web && npm install").block.unwrap().rule, "use-pnpm");
//! // The floor has no exceptions.
//! assert_eq!(check("cat .env").block.unwrap().rule, "secret-read");
//! assert!(policy.allow("secret-read").is_err());
//! # Ok::<(), String>(())
//! ```
//!
//! # Time
//!
//! An agent waits for the answer before every call, and the text may come from an attacker. The
//! reader, the rules and the [`Regex`] engine all take time in proportion to the length of the
//! text. Patterns from others also get a [`Budget`]. Running out of it is an error of its own and
//! never means that nothing was found.
//!
//! # What it is not
//!
//! Not a sandbox. A program that the agent writes and then runs can do whatever the user can. The
//! rules stop mistakes and simple attacks, before they happen and with a reason that helps.

#[cfg(not(unix))]
compile_error!("cmdgate needs process groups and O_NOFOLLOW, so it supports macOS and Linux only");

mod file;
mod path;
mod policy;
mod proc;
mod regex;
pub mod repo;
mod rules;
mod secret;
mod sha256;
mod shell;
mod sys;
mod text;
pub mod verify;

pub use file::{Author, read_config};
pub use path::local_paths;
pub use policy::{Action, Block, DenyRule, Origin, Policy, Subject, Verdict, commands};
pub use regex::{Budget, Exhausted, PatternError, Regex};
pub use rules::{RULES, Rule, Tier};
pub use sys::user_id;
pub use text::{sanitize, sanitize_lines, shorten};
