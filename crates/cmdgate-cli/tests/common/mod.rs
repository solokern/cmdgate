//! A home folder of its own for every test, and ways to run the binary in it.
#![allow(
    dead_code,
    unreachable_pub,
    reason = "not every test file uses everything"
)]

use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU32, Ordering},
};

pub struct Home(pub PathBuf);

pub struct Ran {
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl Ran {
    pub fn new(output: Output) -> Self {
        Self {
            code: output.status.code().unwrap(),
            out: String::from_utf8(output.stdout).unwrap(),
            err: String::from_utf8(output.stderr).unwrap(),
        }
    }

    pub fn json(&self) -> Value {
        assert_eq!(self.out.lines().count(), 1, "{}", self.out);
        serde_json::from_str(&self.out).unwrap()
    }
}

impl Home {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("cmdgate-test-{}-{id}", std::process::id());
        let folder = std::env::temp_dir().canonicalize().unwrap().join(name);
        fs::create_dir_all(folder.join("work")).unwrap();
        Self(folder)
    }

    /// The current folder of every command.
    pub fn work(&self) -> PathBuf {
        self.0.join("work")
    }

    pub fn write(&self, path: &str, text: &str) -> PathBuf {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    /// The user's own configuration.
    pub fn configure(&self, text: &str) -> PathBuf {
        self.write(&format!("{}/cmdgate/config.toml", Self::support()), text)
    }

    /// Where programs keep their configuration, below the home folder.
    pub fn support() -> &'static str {
        if cfg!(target_os = "macos") {
            "Library/Application Support"
        } else {
            ".config"
        }
    }

    pub fn state(&self) -> PathBuf {
        let folder = if cfg!(target_os = "macos") {
            "Library/Application Support/cmdgate/state"
        } else {
            ".local/state/cmdgate/state"
        };
        self.0.join(folder)
    }

    pub fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cmdgate"));
        command
            .env("HOME", &self.0)
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_STATE_HOME")
            .stdin(Stdio::null())
            .current_dir(self.work());
        command
    }

    pub fn run(&self, args: &[&str]) -> Ran {
        Ran::new(self.command().args(args).output().unwrap())
    }

    /// Runs with these bytes on stdin.
    pub fn feed(&self, args: &[&str], input: &[u8]) -> Ran {
        self.feed_with(args, input, &[])
    }

    /// The same with these variables.
    pub fn feed_with(&self, args: &[&str], input: &[u8], variables: &[(&str, &PathBuf)]) -> Ran {
        let mut command = self.command();
        command.envs(variables.iter().copied());
        command.args(args).stdin(Stdio::piped());
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        // It may have its answer before it has read everything.
        let _ = stdin.write_all(input);
        drop(stdin);
        Ran::new(child.wait_with_output().unwrap())
    }

    /// The answer to one command line.
    pub fn check(&self, line: &str) -> Ran {
        self.run(&["check", "--cmd", line])
    }

    /// Makes the working folder a repository with one commit.
    pub fn repository(&self) {
        self.git(&["init", "-q", "-b", "main"]);
        self.write("work/a.txt", "1");
        self.commit();
    }

    pub fn git(&self, args: &[&str]) {
        let mut command = Command::new("git");
        command.args(["-c", "user.name=dev", "-c", "user.email=dev@example.com"]);
        command.args(["-c", "commit.gpgsign=false"]).args(args);
        let output = command.current_dir(self.work()).output().unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
    }

    pub fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "x"]);
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
