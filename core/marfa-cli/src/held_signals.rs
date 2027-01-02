use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

const SIGNALS: [libc::c_int; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];

// One request to stop can arrive twice: `timeout` signals its child and then the child's group, a closing terminal sends `SIGHUP` as the shell does, and a wrapper passes on the Ctrl-C the terminal also sent.
const ONE_REQUEST_MILLIS: u64 = 100;

static NOTICE: OnceLock<String> = OnceLock::new();

const RENEWAL_NOTICE: &str = "Saving your renewed sign-in before stopping, which can take up to 90 seconds. Press Ctrl-C again to stop now; you may then need to run marfa login.\n";

static RENEWING: AtomicBool = AtomicBool::new(false);
static ARRIVED: AtomicI32 = AtomicI32::new(0);
static ARRIVED_AT: AtomicU64 = AtomicU64::new(0);

struct Holds {
    count: usize,
    before: Vec<(libc::c_int, libc::sigaction)>,
}

static HOLDS: Mutex<Holds> = Mutex::new(Holds {
    count: 0,
    before: Vec::new(),
});

fn holds() -> MutexGuard<'static, Holds> {
    HOLDS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_millis() -> u64 {
    // SAFETY: the time is writable for the call, and `clock_gettime` is
    // async-signal-safe.
    let now = unsafe {
        let mut now: libc::timespec = std::mem::zeroed();
        libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now);
        now
    };
    now.tv_sec as u64 * 1000 + now.tv_nsec as u64 / 1_000_000
}

fn say_why_it_waits() {
    // SAFETY: `write` is async-signal-safe and reads only the constant. The
    // code the handler interrupted may not have read its `errno` yet.
    unsafe {
        #[cfg(target_os = "macos")]
        let errno = libc::__error();
        #[cfg(not(target_os = "macos"))]
        let errno = libc::__errno_location();
        let before = *errno;
        libc::write(
            libc::STDERR_FILENO,
            RENEWAL_NOTICE.as_ptr().cast(),
            RENEWAL_NOTICE.len(),
        );
        *errno = before;
    }
}

// Does only what a handler may: atomics and async-signal-safe calls.
extern "C" fn arrived(signal: libc::c_int) {
    if ARRIVED
        .compare_exchange(0, signal, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        ARRIVED_AT.store(now_millis(), Ordering::SeqCst);
        if RENEWING.load(Ordering::SeqCst) {
            say_why_it_waits();
        }
        return;
    }
    let first = ARRIVED_AT.load(Ordering::SeqCst);
    if first != 0 && now_millis().saturating_sub(first) >= ONE_REQUEST_MILLIS {
        // SAFETY: both calls are async-signal-safe. The signal is blocked
        // while its handler runs, so it ends the process on the return.
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
    }
}

/// From here on, a Ctrl-C that ends the process writes `notice` to stderr first, one that `HeldSignals` held back included. Only the first call's words are kept.
pub fn say_when_interrupted(notice: &str) {
    if NOTICE.set(notice.to_string()).is_err() {
        return;
    }
    // SAFETY: both actions are initialized, and `interrupted` does only what
    // a handler may. An action the process was given is left as it is.
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        if libc::sigaction(libc::SIGINT, std::ptr::null(), &mut old) == 0
            && old.sa_sigaction == libc::SIG_DFL
        {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = says_and_ends();
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut());
        }
    }
}

fn says_and_ends() -> libc::sighandler_t {
    interrupted as extern "C" fn(libc::c_int) as usize
}

// Does only what a handler may: async-signal-safe calls and a read of words set before it was installed.
extern "C" fn interrupted(signal: libc::c_int) {
    if let Some(notice) = NOTICE.get() {
        // SAFETY: `write` reads only the notice, which is never changed.
        unsafe { libc::write(libc::STDERR_FILENO, notice.as_ptr().cast(), notice.len()) };
    }
    // SAFETY: as in `arrived`, the raised signal ends the process on the return.
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
}

/// While one is held, `SIGINT`, `SIGTERM` and `SIGHUP` do not end the process at once: dropping the last one raises the first that arrived again, and a second request to stop ends the process without waiting for that. A signal the process ignores or handles itself is left as it is.
///
/// `SA_RESTART` does not restart a socket read that has a timeout on Linux; ureq 3.6.1 retries one that has, and passes on `EINTR` from one that has none, so a request made under a hold needs a timeout.
pub struct HeldSignals(());

impl HeldSignals {
    pub fn hold() -> HeldSignals {
        let mut holds = holds();
        holds.count += 1;
        if holds.count > 1 {
            return HeldSignals(());
        }
        for signal in SIGNALS {
            // SAFETY: both actions are initialized, and `arrived` does only
            // what a handler may.
            unsafe {
                let mut old: libc::sigaction = std::mem::zeroed();
                if libc::sigaction(signal, std::ptr::null(), &mut old) != 0
                    || ![libc::SIG_DFL, says_and_ends()].contains(&old.sa_sigaction)
                {
                    continue;
                }
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = arrived as extern "C" fn(libc::c_int) as usize;
                action.sa_flags = libc::SA_RESTART;
                libc::sigemptyset(&mut action.sa_mask);
                if libc::sigaction(signal, &action, std::ptr::null_mut()) == 0 {
                    holds.before.push((signal, old));
                }
            }
        }
        HeldSignals(())
    }

    /// The first signal held says on stderr why the command does not end yet.
    pub fn hold_for_renewal() -> HeldSignals {
        RENEWING.store(true, Ordering::SeqCst);
        HeldSignals::hold()
    }

    pub fn arrived(&self) -> bool {
        ARRIVED.load(Ordering::SeqCst) != 0
    }
}

impl Drop for HeldSignals {
    fn drop(&mut self) {
        let mut holds = holds();
        holds.count -= 1;
        if holds.count > 0 {
            return;
        }
        for (signal, old) in holds.before.drain(..) {
            // SAFETY: `old` is the action `sigaction` handed back.
            unsafe { libc::sigaction(signal, &old, std::ptr::null_mut()) };
        }
        RENEWING.store(false, Ordering::SeqCst);
        ARRIVED_AT.store(0, Ordering::SeqCst);
        let signal = ARRIVED.swap(0, Ordering::SeqCst);
        if signal != 0 {
            // SAFETY: raising a signal has no memory effects of its own.
            unsafe { libc::raise(signal) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    const CHILD: &str = "MARFA_TEST_HELD_SIGNALS_CHILD";

    /// Each case runs in a process of its own, since it changes what signals do and may end by one.
    fn in_a_child(name: &str, case: impl FnOnce()) -> Option<(Option<i32>, String)> {
        if std::env::var_os(CHILD).is_some() {
            case();
            return None;
        }
        let ran = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("held_signals::tests::{name}"),
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&ran.stdout),
            String::from_utf8_lossy(&ran.stderr)
        );
        assert!(ran.status.code().is_none_or(|code| code == 0), "{said}");
        Some((ran.status.signal(), said))
    }

    fn raise(signal: libc::c_int) {
        // SAFETY: raising a signal has no memory effects of its own.
        assert_eq!(unsafe { libc::raise(signal) }, 0);
    }

    fn action_of(signal: libc::c_int) -> usize {
        // SAFETY: the action is initialized and only read back.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            assert_eq!(libc::sigaction(signal, std::ptr::null(), &mut action), 0);
            action.sa_sigaction
        }
    }

    #[test]
    fn a_signal_waits_for_the_last_of_two_holds() {
        let ran = in_a_child("a_signal_waits_for_the_last_of_two_holds", || {
            let first = HeldSignals::hold();
            let second = HeldSignals::hold();
            raise(libc::SIGTERM);
            assert!(second.arrived());
            drop(first);
            crate::errln!("one hold left");
            drop(second);
            crate::errln!("outlived the signal");
        });
        let Some((signal, said)) = ran else { return };
        assert_eq!(signal, Some(libc::SIGTERM), "{said}");
        assert!(said.contains("one hold left"), "{said}");
        assert!(!said.contains("outlived the signal"), "{said}");
        assert!(!said.contains(RENEWAL_NOTICE), "{said}");
    }

    #[test]
    fn a_hold_leaves_a_handled_or_ignored_signal_alone_and_puts_the_others_back() {
        extern "C" fn own(_: libc::c_int) {}
        let ran = in_a_child(
            "a_hold_leaves_a_handled_or_ignored_signal_alone_and_puts_the_others_back",
            || {
                let own = own as extern "C" fn(libc::c_int) as usize;
                // SAFETY: `own` does nothing, so it may run at any time.
                unsafe {
                    libc::signal(libc::SIGINT, own);
                    libc::signal(libc::SIGHUP, libc::SIG_IGN);
                }
                for _ in 0..2 {
                    let first = HeldSignals::hold();
                    let second = HeldSignals::hold();
                    assert_eq!(action_of(libc::SIGINT), own);
                    assert_eq!(action_of(libc::SIGHUP), libc::SIG_IGN);
                    assert_ne!(action_of(libc::SIGTERM), libc::SIG_DFL);
                    drop(first);
                    assert_ne!(action_of(libc::SIGTERM), libc::SIG_DFL);
                    drop(second);
                    assert_eq!(action_of(libc::SIGTERM), libc::SIG_DFL);
                    assert_eq!(action_of(libc::SIGINT), own);
                }
                crate::errln!("checked");
            },
        );
        let Some((signal, said)) = ran else { return };
        assert_eq!(signal, None, "{said}");
        assert!(said.contains("checked"), "{said}");
    }

    #[test]
    fn a_request_delivered_twice_counts_once_and_a_second_one_ends_the_process() {
        let ran = in_a_child(
            "a_request_delivered_twice_counts_once_and_a_second_one_ends_the_process",
            || {
                let _held = HeldSignals::hold_for_renewal();
                crate::errln!("held");
                raise(libc::SIGTERM);
                raise(libc::SIGHUP);
                crate::errln!("still held");
                std::thread::sleep(std::time::Duration::from_millis(ONE_REQUEST_MILLIS + 20));
                raise(libc::SIGINT);
                crate::errln!("outlived the signal");
            },
        );
        let Some((signal, said)) = ran else { return };
        assert_eq!(signal, Some(libc::SIGINT), "{said}");
        assert!(
            said.contains(&format!("held\n{RENEWAL_NOTICE}still held\n")),
            "{said}"
        );
        assert!(!said.contains("outlived the signal"), "{said}");
    }
}
