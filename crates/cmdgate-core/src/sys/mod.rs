//! The few system calls that the standard library does not offer. All `unsafe` code is here.

#![allow(unsafe_code, reason = "calls into libc, each with its own explanation")]

use libc::{c_int, pid_t};
use std::{
    io,
    mem::MaybeUninit,
    ptr,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicI32, Ordering},
    },
    thread,
    time::Duration,
};

pub(crate) use libc::{O_NOFOLLOW, O_NONBLOCK, SIGCONT, SIGKILL, SIGTERM};

/// What a person or an agent sends to stop a hook.
const CANCEL: [c_int; 4] = [libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, SIGTERM];

/// The process groups that a cancelling signal is passed on to. Zero is a free place. A handler can
/// only read plain numbers, so this is no list that grows.
static RUNNING: [AtomicI32; 64] = [const { AtomicI32::new(0) }; 64];

/// The handlers belong to the whole process, and a library can be called from several threads. The
/// first one installs them, and the last one puts back what was there before.
static HANDLERS: Mutex<Handlers> = Mutex::new(Handlers {
    users: 0,
    replaced: Vec::new(),
});

/// How often to ask whether a stopped child goes on.
const PAUSE: Duration = Duration::from_millis(5);

struct Handlers {
    users: usize,
    replaced: Vec<(c_int, libc::sigaction)>,
}

/// Sends a signal to all processes of a group. False if none of them can receive it.
pub(crate) fn signal_group(group: pid_t, signal: c_int) -> bool {
    // Zero and one would mean our own group and every process there is.
    if group <= 1 {
        return false;
    }
    // SAFETY: takes plain integers and touches no memory of ours.
    unsafe { libc::kill(-group, signal) == 0 }
}

/// Waits until a child has ended, and leaves it as a zombie. While it is one, its number cannot
/// belong to any other process or group.
///
/// A child that is only stopped has not ended. This then takes until somebody continues or kills it.
pub(crate) fn wait_for_exit(child: pid_t) {
    let Ok(id) = libc::id_t::try_from(child) else {
        return;
    };
    loop {
        let mut info = MaybeUninit::<libc::siginfo_t>::zeroed();
        let options = libc::WEXITED | libc::WNOWAIT;
        // SAFETY: `info` has room for one `siginfo_t`.
        let result = unsafe { libc::waitid(libc::P_PID, id, info.as_mut_ptr(), options) };
        if result != 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return;
        }
        // SAFETY: it is plain data, all zeroes at first and then filled in by the kernel.
        let code = unsafe { info.assume_init() }.si_code;
        if matches!(code, libc::CLD_EXITED | libc::CLD_KILLED | libc::CLD_DUMPED) {
            return;
        }
        // Nobody has asked for it, but macOS also reports that a child is stopped, at every call.
        thread::sleep(PAUSE);
    }
}

/// Whether anything in the group still runs. Its leader, a zombie, does not count.
#[cfg(not(target_os = "linux"))]
pub(crate) fn has_survivors(group: pid_t) -> bool {
    // Signal zero only asks. macOS says no when there are only zombies.
    signal_group(group, 0)
}

/// Whether anything in the group still runs. Its leader, a zombie, does not count.
#[cfg(target_os = "linux")]
pub(crate) fn has_survivors(group: pid_t) -> bool {
    // Linux accepts signals for zombies, so that would always be true.
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return signal_group(group, 0);
    };
    let runs_in_group = |entry: std::fs::DirEntry| {
        let is_process = entry.file_name().to_string_lossy().parse::<pid_t>().is_ok();
        let stat = is_process.then(|| std::fs::read(entry.path().join("stat")).ok());
        let stat = String::from_utf8_lossy(&stat.flatten()?).into_owned();
        // `17 (name) S 1 17 ...`: state, parent, group. The name can have parentheses in it.
        let (_, rest) = stat.rsplit_once(')')?;
        let mut fields = rest.split_whitespace();
        let state = fields.next()?;
        let of_group = fields.nth(1)?.parse() == Ok(group);
        Some(of_group && !matches!(state, "Z" | "X"))
    };
    processes
        .flatten()
        .any(|entry| runs_in_group(entry) == Some(true))
}

/// While this exists, a signal that ends this process also ends the group.
pub(crate) struct PassOn {
    /// `None` if more groups run at the same time than there are places. That one is on its own.
    place: Option<&'static AtomicI32>,
}

impl PassOn {
    pub(crate) fn to(group: pid_t) -> Self {
        let mut handlers = Handlers::lock();
        let is_free = |place: &&AtomicI32| {
            let taken = place.compare_exchange(0, group, Ordering::SeqCst, Ordering::SeqCst);
            taken.is_ok()
        };
        let place = RUNNING.iter().find(is_free);
        if handlers.users == 0 {
            handlers.install();
        }
        handlers.users += 1;
        Self { place }
    }
}

impl Drop for PassOn {
    fn drop(&mut self) {
        let mut handlers = Handlers::lock();
        if let Some(place) = self.place {
            place.store(0, Ordering::SeqCst);
        }
        handlers.users = handlers.users.saturating_sub(1);
        if handlers.users == 0 {
            handlers.restore();
        }
    }
}

impl Handlers {
    fn lock() -> MutexGuard<'static, Self> {
        HANDLERS.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn install(&mut self) {
        for signal in CANCEL {
            // SAFETY: `sigaction` is plain data, and all zeroes is a valid value of it.
            let mut action: libc::sigaction = unsafe { MaybeUninit::zeroed().assume_init() };
            action.sa_sigaction = on_cancel as extern "C" fn(c_int) as libc::sighandler_t;
            let old = set_action(signal, None);
            // Under `nohup`, the caller asked to survive this signal.
            if let Some(old) = old.filter(|old| old.sa_sigaction != libc::SIG_IGN) {
                set_action(signal, Some(&action));
                self.replaced.push((signal, old));
            }
        }
    }

    fn restore(&mut self) {
        for (signal, old) in self.replaced.drain(..) {
            set_action(signal, Some(&old));
        }
    }
}

/// Installs `action`, or only looks if there is none. Returns what was there before.
fn set_action(signal: c_int, action: Option<&libc::sigaction>) -> Option<libc::sigaction> {
    let new = action.map_or(ptr::null(), ptr::from_ref);
    let mut old = MaybeUninit::<libc::sigaction>::uninit();
    // SAFETY: `new` is null or leads to a live `sigaction`, and `old` has room for one.
    let result = unsafe { libc::sigaction(signal, new, old.as_mut_ptr()) };
    // SAFETY: the call has succeeded, so the kernel has filled in `old`.
    (result == 0).then(|| unsafe { old.assume_init() })
}

/// Runs inside of a signal handler, where only a few calls are allowed: `kill` and `_exit` are.
extern "C" fn on_cancel(signal: c_int) {
    for place in &RUNNING {
        let group = place.load(Ordering::SeqCst);
        signal_group(group, SIGTERM);
        signal_group(group, SIGCONT);
    }
    // SAFETY: ends the process at once. Nothing of ours needs to be cleaned up.
    unsafe { libc::_exit(128 + signal) }
}

/// The user that this process acts as.
#[must_use]
pub fn user_id() -> u32 {
    // SAFETY: takes nothing and cannot fail.
    unsafe { libc::geteuid() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handler(signal: c_int) -> libc::sighandler_t {
        set_action(signal, None).unwrap().sa_sigaction
    }

    #[test]
    fn handlers_stay_until_the_last_group_is_done() {
        let ours = on_cancel as extern "C" fn(c_int) as libc::sighandler_t;
        // Whoever runs the tests may ignore some: `nohup` does so with SIGHUP, and a script with
        // SIGINT and SIGQUIT for what it starts in the background. Those stay ignored.
        let (ignored, caught): (Vec<c_int>, Vec<c_int>) = CANCEL
            .into_iter()
            .partition(|&signal| handler(signal) == libc::SIG_IGN);
        let all_are = |signals: &[c_int], want| signals.iter().all(|&s| handler(s) == want);
        let is_installed = || all_are(&caught, ours) && all_are(&ignored, libc::SIG_IGN);
        // Numbers that no process has. Other tests may hold places at the same time.
        let groups = [i32::MAX, i32::MAX - 1, i32::MAX - 2];
        let runs = |group: i32| RUNNING.iter().any(|p| p.load(Ordering::SeqCst) == group);
        let [first, second, third] = groups.map(PassOn::to);
        assert!(groups.into_iter().all(runs) && is_installed());
        drop(first);
        drop(third);
        assert!(!runs(groups[0]) && runs(groups[1]) && is_installed());
        drop(second);
        assert!(!groups.into_iter().any(runs));
        let threads: Vec<_> = (0..200)
            .map(|i| thread::spawn(move || drop(PassOn::to(i32::MAX - 10 - i))))
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        let handlers = Handlers::lock();
        let is_used = handlers.users > 0;
        assert!(caught.iter().all(|&s| (handler(s) == ours) == is_used));
        assert!(all_are(&ignored, libc::SIG_IGN));
        let replaced = if is_used { caught.len() } else { 0 };
        assert_eq!(handlers.replaced.len(), replaced);
    }
}
