//! Runs one program without a shell, with a time limit, bounded output and no leftovers.

#![forbid(unsafe_code)]

use crate::sys;
use std::{
    collections::VecDeque,
    io::{self, Read},
    os::unix::process::{CommandExt, ExitStatusExt},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex, PoisonError,
        mpsc::{self, Sender},
    },
    thread,
    time::{Duration, Instant},
};

/// Between asking a program to stop and killing it.
const GRACE: Duration = Duration::from_secs(2);
/// The same for what a finished program has left running.
const LEFTOVER_GRACE: Duration = Duration::from_millis(500);
/// How long to go on killing. A process can fork while its group is being killed.
const KILLING: Duration = Duration::from_secs(1);
/// How long to wait for the end of the output once the group is gone. Only a process that has
/// moved to a session of its own still holds the pipes then, and nobody waits for that one.
const DRAIN: Duration = Duration::from_millis(500);
const PAUSE: Duration = Duration::from_millis(5);

#[derive(Debug)]
pub(crate) struct Finished {
    /// The exit code, or 128 + n if signal n ended the program, as in a shell.
    pub(crate) code: i32,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
}

/// Runs a program and returns the last `keep` bytes of each stream. `None` if the time was up.
///
/// It gets a process group of its own. When this returns, nothing in that group runs any more,
/// also if the program itself has ended in time.
pub(crate) fn run(
    command: &mut Command,
    limit: Duration,
    keep: usize,
) -> io::Result<Option<Finished>> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = command.spawn()?;
    let group = i32::try_from(child.id()).map_err(io::Error::other)?;
    let pass_on = sys::PassOn::to(group);
    let (closed, streams) = mpsc::channel();
    let stdout = Tail::read(child.stdout.take(), keep, closed.clone());
    let stderr = Tail::read(child.stderr.take(), keep, closed);
    let (exited, exit) = mpsc::channel();
    thread::spawn(move || {
        sys::wait_for_exit(group);
        let _ = exited.send(());
    });
    let is_in_time = exit.recv_timeout(limit).is_ok();
    // Nobody has collected the child yet, so the number of its group is still its own.
    let grace = if is_in_time { LEFTOVER_GRACE } else { GRACE };
    stop_group(group, grace);
    drop(pass_on);
    if !is_in_time {
        // It may have moved to another group. Nobody has collected it, so its number is still its own.
        let _ = child.kill();
        // It has been killed. If it hangs in the kernel, do not hang with it.
        if exit.recv_timeout(DRAIN).is_ok() {
            child.wait()?;
        }
        return Ok(None);
    }
    let status = child.wait()?;
    let end = Instant::now() + DRAIN;
    for _ in 0..2 {
        let _ = streams.recv_timeout(end.saturating_duration_since(Instant::now()));
    }
    let by_signal = || 128 + status.signal().unwrap_or(0);
    Ok(Some(Finished {
        code: status.code().unwrap_or_else(by_signal),
        stdout: stdout.take(),
        stderr: stderr.take(),
    }))
}

/// Asks all processes of the group to end, and kills those that do not.
fn stop_group(group: i32, grace: Duration) {
    if !sys::has_survivors(group) {
        return;
    }
    sys::signal_group(group, sys::SIGTERM);
    // A stopped process only notices once it goes on.
    sys::signal_group(group, sys::SIGCONT);
    let asked = Instant::now();
    while sys::has_survivors(group) {
        let waited = asked.elapsed();
        if waited > grace + KILLING {
            return;
        }
        if waited > grace {
            sys::signal_group(group, sys::SIGKILL);
        }
        thread::sleep(PAUSE);
    }
}

/// The last bytes of a stream. They can be read while something still holds the stream open.
struct Tail(Arc<Mutex<VecDeque<u8>>>);

impl Tail {
    fn read(stream: Option<impl Read + Send + 'static>, keep: usize, closed: Sender<()>) -> Self {
        let shared = Arc::new(Mutex::new(VecDeque::new()));
        let tail = Self(Arc::clone(&shared));
        thread::spawn(move || {
            if let Some(stream) = stream {
                copy(stream, keep, &shared);
            }
            let _ = closed.send(());
        });
        tail
    }

    fn take(&self) -> Vec<u8> {
        let mut bytes = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *bytes).into()
    }
}

fn copy(mut stream: impl Read, keep: usize, shared: &Mutex<VecDeque<u8>>) {
    let mut chunk = [0; 16 * 1024];
    loop {
        let bytes = match stream.read(&mut chunk) {
            Ok(0) => return,
            Ok(length) => chunk.get(..length).unwrap_or_default(),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        };
        let mut tail = shared.lock().unwrap_or_else(PoisonError::into_inner);
        tail.extend(bytes);
        let extra = tail.len().saturating_sub(keep);
        tail.drain(..extra);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str, limit: Duration) -> Option<Finished> {
        run(Command::new("/bin/sh").args(["-c", script]), limit, 1024).unwrap()
    }

    /// Whether a process goes away. `kill -0` asks, so that the test needs no `unsafe`.
    fn ends(pid: &str) -> bool {
        let runs = || {
            // A zombie that nobody collects in a container has ended too.
            let state = Command::new("ps")
                .args(["-o", "stat=", "-p", pid])
                .output()
                .unwrap();
            let state = String::from_utf8(state.stdout).unwrap();
            !state.trim().is_empty() && !state.starts_with('Z')
        };
        let start = Instant::now();
        while runs() {
            if start.elapsed() > Duration::from_secs(4) {
                return false;
            }
            thread::sleep(PAUSE);
        }
        true
    }

    fn text(bytes: Vec<u8>) -> String {
        String::from_utf8(bytes).unwrap().trim().to_owned()
    }

    #[test]
    fn reports_the_exit_code_and_the_end_of_the_output() {
        let done = sh("seq 1000; echo no >&2; exit 3", Duration::from_secs(9)).unwrap();
        assert_eq!((done.code, text(done.stderr).as_str()), (3, "no"));
        assert!(done.stdout.len() == 1024 && text(done.stdout).ends_with("999\n1000"));
        assert_eq!(sh("kill -9 $$", Duration::from_secs(9)).unwrap().code, 137);
        assert!(run(&mut Command::new("/no/such/program"), DRAIN, 9).is_err());
    }

    #[test]
    fn an_ordinary_exit_is_not_held_up() {
        let start = Instant::now();
        for _ in 0..5 {
            sh("exit 0", Duration::from_secs(9)).unwrap();
        }
        assert!(start.elapsed() < LEFTOVER_GRACE, "{:?}", start.elapsed());
    }

    #[test]
    fn nothing_is_left_running_after_an_exit() {
        let done = sh("sleep 30 & echo $!", Duration::from_secs(9)).unwrap();
        assert_eq!(done.code, 0);
        assert!(ends(&text(done.stdout)));
    }

    #[test]
    fn a_process_in_another_session_does_not_hold_the_result() {
        let start = Instant::now();
        let script = "perl -e 'use POSIX; $| = 1; exit if fork; setsid; print q(up); sleep 5'; \
            sleep 0.2; exit 3";
        let done = sh(script, Duration::from_secs(4)).unwrap();
        assert_eq!((done.code, text(done.stdout).as_str()), (3, "up"));
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "{:?}",
            start.elapsed()
        );
    }

    /// macOS reports a stopped child as if it had ended.
    #[test]
    fn a_stopped_program_has_not_ended() {
        let script = "(sleep 0.3; kill -CONT $$) & kill -STOP $$; wait; echo on; exit 7";
        let done = sh(script, Duration::from_secs(9)).unwrap();
        assert_eq!((done.code, text(done.stdout).as_str()), (7, "on"));
        // It ends well once it is asked to, but that is no success.
        let script = "trap 'exit 0' TERM; kill -STOP $$; exit 0";
        assert!(sh(script, Duration::from_millis(300)).is_none());
    }

    #[test]
    fn a_program_that_leaves_its_group_and_stops_is_killed() {
        let file = std::env::temp_dir().join(format!("cmdgate-left-{}", std::process::id()));
        let script = format!(
            "echo $$ > {}; exec perl -e 'setpgrp(0, getpgrp(getppid)); kill STOP => $$; sleep 30'",
            file.display()
        );
        let start = Instant::now();
        assert!(sh(&script, Duration::from_millis(500)).is_none());
        assert!(start.elapsed() < GRACE, "{:?}", start.elapsed());
        assert!(ends(std::fs::read_to_string(&file).unwrap().trim()));
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_program_can_clean_up_when_its_time_is_up() {
        let file = std::env::temp_dir().join(format!("cmdgate-term-{}", std::process::id()));
        let script = format!(
            "trap 'echo x > {}; exit' TERM; while :; do sleep 0.05; done",
            file.display()
        );
        assert!(sh(&script, Duration::from_millis(300)).is_none());
        std::fs::remove_file(file).expect("it got no SIGTERM");
    }

    #[test]
    fn what_ignores_sigterm_is_killed() {
        let file = std::env::temp_dir().join(format!("cmdgate-kill-{}", std::process::id()));
        // It also forks all the time, so that one SIGKILL may miss a new process.
        let script = format!(
            "(trap '' TERM; while :; do sleep 0.01; done) & echo $! > {}; wait",
            file.display()
        );
        let start = Instant::now();
        assert!(sh(&script, Duration::from_millis(300)).is_none());
        let time = start.elapsed();
        assert!(
            time > GRACE && time < GRACE + Duration::from_secs(3),
            "{time:?}"
        );
        assert!(ends(std::fs::read_to_string(&file).unwrap().trim()));
        std::fs::remove_file(file).unwrap();
    }
}
