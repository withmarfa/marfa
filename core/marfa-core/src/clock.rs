//! A release build reads the system clock and sleeps; a debug build can be given a manual clock that moves only where `advance` moves it, so the device suite can read a retry wait without spending it.

use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

pub(crate) fn now() -> Instant {
    #[cfg(debug_assertions)]
    if let Some(manual) = manual::set() {
        return manual.now();
    }
    Instant::now()
}

pub(crate) fn system_time() -> std::time::SystemTime {
    #[cfg(debug_assertions)]
    if let Some(manual) = manual::set() {
        return manual.system_time();
    }
    std::time::SystemTime::now()
}

/// The manual clock polls only for external I/O and stop signals; elapsed wall time never reaches its deadline.
pub(crate) fn recv_timeout<T>(
    receiver: &std::sync::mpsc::Receiver<T>,
    stop: &AtomicBool,
    timeout: Duration,
) -> Result<T, std::sync::mpsc::RecvTimeoutError> {
    #[cfg(debug_assertions)]
    if let Some(manual) = manual::set() {
        return manual.recv_timeout(receiver, stop, timeout);
    }
    let _ = stop;
    receiver.recv_timeout(timeout)
}

/// A wait too long to add to the clock lasts until `stop` is set.
pub(crate) fn wait(stop: &AtomicBool, wait: Duration, poll: Duration) {
    #[cfg(debug_assertions)]
    if let Some(manual) = manual::set() {
        manual.wait(stop, wait, poll);
        return;
    }
    let until = Instant::now().checked_add(wait);
    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
        let left = until.map_or(poll, |until| {
            until.saturating_duration_since(Instant::now())
        });
        if left.is_zero() {
            return;
        }
        std::thread::sleep(poll.min(left));
    }
}

// Moving the manual clock wakes no thread that sleeps outside it, so under it a sleeper looks again after `poll`.
pub(crate) fn sleep_for(wait: Duration, poll: Duration) -> Duration {
    #[cfg(debug_assertions)]
    if manual::set().is_some() {
        return wait.min(poll);
    }
    let _ = poll;
    wait
}

#[cfg(debug_assertions)]
pub use manual::{Waiting, advance, set_manual, waits};

#[cfg(test)]
static GLOBAL_CLOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Held by a test that sets the process-wide manual clock, or needs the system clock left as it is.
#[cfg(test)]
pub(crate) fn alone() -> std::sync::MutexGuard<'static, ()> {
    GLOBAL_CLOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(all(test, debug_assertions))]
pub(crate) struct ManualClock {
    _alone: std::sync::MutexGuard<'static, ()>,
}

#[cfg(all(test, debug_assertions))]
impl ManualClock {
    pub(crate) fn set(alone: std::sync::MutexGuard<'static, ()>) -> Self {
        set_manual(true);
        Self { _alone: alone }
    }
}

#[cfg(all(test, debug_assertions))]
impl Drop for ManualClock {
    fn drop(&mut self) {
        set_manual(false);
    }
}

#[cfg(all(test, debug_assertions))]
pub(crate) fn waiting_on(thread: std::thread::ThreadId) -> bool {
    manual::set().is_some_and(|manual| manual.waiting_on(thread))
}

/// Moves the clock only when `thread` is inside a wait, so a step cannot land
/// between the check and the advance.
#[cfg(all(test, debug_assertions))]
pub(crate) fn advance_if_waiting(thread: std::thread::ThreadId, by: Duration) -> bool {
    manual::set().is_some_and(|manual| manual.advance_if_waiting(thread, by))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;
    use std::thread;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    #[test]
    fn a_wait_ends_when_stopped_and_one_too_long_for_the_clock_does_not_panic() {
        let _alone = alone();
        let stop = Arc::new(AtomicBool::new(false));
        let (ended, done) = mpsc::channel();
        let flag = Arc::clone(&stop);
        let started = Instant::now();
        thread::spawn(move || {
            wait(&flag, Duration::MAX, MS(10));
            let _ = ended.send(());
        });
        thread::sleep(MS(50));
        stop.store(true, Ordering::Relaxed);
        done.recv_timeout(Duration::from_secs(2))
            .expect("the wait outlasted its stop, or panicked");
        assert!(started.elapsed() < Duration::from_secs(1));
        // Witness: unstopped, a wait lasts as long as it was asked to.
        let started = Instant::now();
        wait(&AtomicBool::new(false), MS(60), MS(10));
        assert!(started.elapsed() >= MS(60));
    }
}

#[cfg(debug_assertions)]
mod manual {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock};
    use std::time::{Duration, Instant};

    /// A wait the engine asked the manual clock for and has not had.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Waiting {
        /// What the engine asked to wait.
        pub asked: Duration,
        /// How much of it the clock has yet to be advanced by, or `None` for
        /// a wait too long to add to the clock.
        pub left: Option<Duration>,
    }

    struct Pending {
        id: u64,
        asked: Duration,
        until: Option<Duration>,
        #[cfg(test)]
        thread: std::thread::ThreadId,
    }

    #[derive(Default)]
    struct State {
        elapsed: Duration,
        waits: Vec<Pending>,
        next: u64,
        closed: bool,
    }

    pub(super) struct Manual {
        base: Instant,
        wall: std::time::SystemTime,
        state: Mutex<State>,
        moved: Condvar,
    }

    static SET: RwLock<Option<Arc<Manual>>> = RwLock::new(None);
    static ACTIVE: AtomicBool = AtomicBool::new(false);

    #[inline]
    pub(super) fn set() -> Option<Arc<Manual>> {
        if !ACTIVE.load(Ordering::Acquire) {
            return None;
        }
        SET.read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Switches to the manual clock. Set it before the calls whose waits it is to read: a wait asked of one clock is not moved to the other.
    pub fn set_manual(on: bool) {
        let next = on.then(|| Arc::new(Manual::new()));
        let before = {
            let mut held = SET.write().unwrap_or_else(|poisoned| poisoned.into_inner());
            let before = std::mem::replace(&mut *held, next);
            ACTIVE.store(on, Ordering::Release);
            before
        };
        if let Some(before) = before {
            before.close();
        }
    }

    /// Moves the manual clock forward, and ends the waits it reaches. Does
    /// nothing where no manual clock is set.
    pub fn advance(by: Duration) {
        if let Some(manual) = set() {
            manual.advance(by);
        }
    }

    /// The waits asked of the manual clock that it has not reached, in the
    /// order they were asked.
    pub fn waits() -> Vec<Waiting> {
        set().map_or_else(Vec::new, |manual| manual.waits())
    }

    fn held(state: &Mutex<State>) -> MutexGuard<'_, State> {
        state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    impl Manual {
        pub(super) fn new() -> Self {
            Self {
                base: Instant::now(),
                wall: std::time::SystemTime::now(),
                state: Mutex::new(State::default()),
                moved: Condvar::new(),
            }
        }

        pub(super) fn now(&self) -> Instant {
            self.base
                .checked_add(held(&self.state).elapsed)
                .unwrap_or(self.base)
        }

        pub(super) fn system_time(&self) -> std::time::SystemTime {
            self.wall
                .checked_add(held(&self.state).elapsed)
                .unwrap_or(self.wall)
        }

        pub(super) fn advance(&self, by: Duration) {
            let mut state = held(&self.state);
            state.elapsed = state.elapsed.saturating_add(by);
            let elapsed = state.elapsed;
            // Removed here rather than by the waiter, so a caller that reads
            // `waits` after `advance` returns sees only what is still pending.
            state
                .waits
                .retain(|wait| wait.until.is_none_or(|until| elapsed < until));
            drop(state);
            self.moved.notify_all();
        }

        pub(super) fn waits(&self) -> Vec<Waiting> {
            let state = held(&self.state);
            state
                .waits
                .iter()
                .map(|wait| Waiting {
                    asked: wait.asked,
                    left: wait.until.map(|until| until.saturating_sub(state.elapsed)),
                })
                .collect()
        }

        #[cfg(test)]
        pub(super) fn waiting_on(&self, thread: std::thread::ThreadId) -> bool {
            let state = held(&self.state);
            state.waits.iter().any(|wait| {
                wait.thread == thread && wait.until.is_none_or(|until| state.elapsed < until)
            })
        }

        #[cfg(test)]
        pub(super) fn advance_if_waiting(
            &self,
            thread: std::thread::ThreadId,
            by: Duration,
        ) -> bool {
            let mut state = held(&self.state);
            let waiting = state.waits.iter().any(|wait| {
                wait.thread == thread && wait.until.is_none_or(|until| state.elapsed < until)
            });
            if !waiting {
                return false;
            }
            state.elapsed = state.elapsed.saturating_add(by);
            let elapsed = state.elapsed;
            state
                .waits
                .retain(|wait| wait.until.is_none_or(|until| elapsed < until));
            drop(state);
            self.moved.notify_all();
            true
        }

        fn close(&self) {
            held(&self.state).closed = true;
            self.moved.notify_all();
        }

        pub(super) fn recv_timeout<T>(
            &self,
            receiver: &std::sync::mpsc::Receiver<T>,
            stop: &AtomicBool,
            timeout: Duration,
        ) -> Result<T, std::sync::mpsc::RecvTimeoutError> {
            use std::sync::mpsc::{RecvTimeoutError, TryRecvError};
            let mut state = held(&self.state);
            let until = state
                .elapsed
                .checked_add(timeout)
                .filter(|until| self.base.checked_add(*until).is_some());
            let id = state.next;
            state.next += 1;
            state.waits.push(Pending {
                id,
                asked: timeout,
                until,
                #[cfg(test)]
                thread: std::thread::current().id(),
            });
            let result = loop {
                match receiver.try_recv() {
                    Ok(event) => break Ok(event),
                    Err(TryRecvError::Disconnected) => break Err(RecvTimeoutError::Disconnected),
                    Err(TryRecvError::Empty) => {}
                }
                if stop.load(Ordering::Relaxed)
                    || state.closed
                    || until.is_some_and(|until| state.elapsed >= until)
                {
                    break Err(RecvTimeoutError::Timeout);
                }
                state = self
                    .moved
                    .wait_timeout(state, Duration::from_millis(5))
                    .unwrap_or_else(|error| error.into_inner())
                    .0;
            };
            state.waits.retain(|pending| pending.id != id);
            result
        }

        pub(super) fn wait(&self, stop: &AtomicBool, wait: Duration, poll: Duration) {
            if wait.is_zero() {
                return;
            }
            let mut state = held(&self.state);
            // As the system clock's, a wait that does not fit in an `Instant`
            // has no end.
            let until = state
                .elapsed
                .checked_add(wait)
                .filter(|until| self.base.checked_add(*until).is_some());
            let id = state.next;
            state.next += 1;
            state.waits.push(Pending {
                id,
                asked: wait,
                until,
                #[cfg(test)]
                thread: std::thread::current().id(),
            });
            while !stop.load(Ordering::Relaxed)
                && !state.closed
                && state.waits.iter().any(|pending| pending.id == id)
            {
                state = self
                    .moved
                    .wait_timeout(state, poll)
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .0;
            }
            state.waits.retain(|pending| pending.id != id);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::thread;

        const MS: fn(u64) -> Duration = Duration::from_millis;

        fn until(what: &str, mut done: impl FnMut() -> bool) {
            let hung = Instant::now() + Duration::from_secs(10);
            while !done() {
                assert!(Instant::now() < hung, "{what}");
                thread::sleep(MS(2));
            }
        }

        #[test]
        fn a_channel_wait_ends_on_an_event_or_manual_deadline_and_stop() {
            let clock = Arc::new(Manual::new());
            let stop = Arc::new(AtomicBool::new(false));
            for finish in ["event", "deadline", "stop"] {
                let (send, receive) = std::sync::mpsc::channel();
                let (wait_clock, wait_stop) = (Arc::clone(&clock), Arc::clone(&stop));
                let waiting =
                    thread::spawn(move || wait_clock.recv_timeout(&receive, &wait_stop, MS(1_000)));
                until("the receive deadline was not registered", || {
                    !clock.waits().is_empty()
                });
                clock.advance(MS(999));
                assert!(
                    !waiting.is_finished(),
                    "the receive timed out before its deadline"
                );
                match finish {
                    "event" => send.send(42).unwrap(),
                    "deadline" => clock.advance(MS(1)),
                    _ => stop.store(true, Ordering::Relaxed),
                }
                assert_eq!(
                    waiting.join().unwrap(),
                    if finish == "event" {
                        Ok(42)
                    } else {
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    }
                );
                assert!(
                    clock.waits().is_empty(),
                    "a completed receive kept its deadline"
                );
            }
        }

        #[test]
        fn a_wait_lasts_until_the_clock_is_moved_past_it_and_is_reported_meanwhile() {
            let clock = Arc::new(Manual::new());
            let stop = Arc::new(AtomicBool::new(false));
            let waiting = {
                let (clock, stop) = (Arc::clone(&clock), Arc::clone(&stop));
                thread::spawn(move || clock.wait(&stop, MS(1_000), MS(5)))
            };
            until("the wait was never reported", || !clock.waits().is_empty());
            assert_eq!(
                clock.waits(),
                [Waiting {
                    asked: MS(1_000),
                    left: Some(MS(1_000))
                }]
            );
            thread::sleep(MS(60));
            assert!(!waiting.is_finished(), "the wait ended with no advance");
            clock.advance(MS(400));
            assert_eq!(clock.waits()[0].left, Some(MS(600)));
            assert!(!waiting.is_finished(), "the wait ended before its time");
            clock.advance(MS(600));
            assert!(clock.waits().is_empty(), "a reached wait is still reported");
            waiting.join().unwrap();
        }

        #[test]
        fn the_time_moves_only_where_the_clock_is_advanced() {
            let clock = Manual::new();
            let first = clock.now();
            thread::sleep(MS(30));
            assert_eq!(clock.now(), first);
            clock.advance(MS(2_500));
            assert_eq!(clock.now() - first, MS(2_500));
        }

        #[test]
        fn a_wait_ends_when_stopped_without_the_clock_moving() {
            let clock = Arc::new(Manual::new());
            let stop = Arc::new(AtomicBool::new(false));
            let waiting = {
                let (clock, stop) = (Arc::clone(&clock), Arc::clone(&stop));
                thread::spawn(move || clock.wait(&stop, Duration::MAX, MS(5)))
            };
            until("the wait was never reported", || !clock.waits().is_empty());
            assert_eq!(
                clock.waits(),
                [Waiting {
                    asked: Duration::MAX,
                    left: None
                }],
                "a wait too long to add to the clock was not reported as one"
            );
            clock.advance(Duration::MAX);
            thread::sleep(MS(30));
            assert!(
                !waiting.is_finished(),
                "a wait with no end ended on an advance"
            );
            stop.store(true, Ordering::Relaxed);
            waiting.join().unwrap();
            assert!(clock.waits().is_empty());
        }

        #[test]
        fn a_wait_of_nothing_returns_at_once_and_is_not_reported() {
            let clock = Manual::new();
            clock.wait(&AtomicBool::new(false), Duration::ZERO, MS(5));
            assert!(clock.waits().is_empty());
        }

        #[test]
        fn waits_are_reported_in_the_order_asked_and_each_ends_at_its_own_time() {
            let clock = Arc::new(Manual::new());
            let stop = Arc::new(AtomicBool::new(false));
            let mut waiting = Vec::new();
            for asked in [3_000, 1_000, 2_000] {
                let (waiter, stop) = (Arc::clone(&clock), Arc::clone(&stop));
                let before = clock.waits().len();
                waiting.push(thread::spawn(move || waiter.wait(&stop, MS(asked), MS(5))));
                until("a wait was never reported", || clock.waits().len() > before);
            }
            assert_eq!(
                clock.waits().iter().map(|w| w.asked).collect::<Vec<_>>(),
                [MS(3_000), MS(1_000), MS(2_000)]
            );
            clock.advance(MS(1_500));
            assert_eq!(
                clock.waits().iter().map(|w| w.asked).collect::<Vec<_>>(),
                [MS(3_000), MS(2_000)]
            );
            until("the wait the clock reached did not end", || {
                waiting[1].is_finished()
            });
            assert!(!waiting[0].is_finished() && !waiting[2].is_finished());
            clock.advance(MS(1_500));
            for one in waiting {
                one.join().unwrap();
            }
        }

        #[test]
        fn unsetting_the_clock_ends_the_waits_it_held() {
            let clock = Arc::new(Manual::new());
            let stop = Arc::new(AtomicBool::new(false));
            let waiting = {
                let (clock, stop) = (Arc::clone(&clock), Arc::clone(&stop));
                thread::spawn(move || clock.wait(&stop, MS(60_000), MS(5)))
            };
            until("the wait was never reported", || !clock.waits().is_empty());
            clock.close();
            waiting.join().unwrap();
        }

        /// Sets the clock for the whole process, as the folder watch's backoff tests do; the others here hold a clock of their own.
        #[test]
        fn the_engine_waits_by_the_manual_clock_while_one_is_set_and_by_the_system_clock_after() {
            let _clock = crate::clock::ManualClock::set(crate::clock::alone());
            let stop = Arc::new(AtomicBool::new(false));
            let waiting = {
                let stop = Arc::clone(&stop);
                thread::spawn(move || super::super::wait(&stop, MS(30_000), MS(5)))
            };
            until(
                "the engine's wait was not asked of the manual clock",
                || !waits().is_empty(),
            );
            let at = super::super::now();
            assert_eq!(waits()[0].asked, MS(30_000));
            advance(MS(30_000));
            waiting.join().unwrap();
            assert_eq!(super::super::now() - at, MS(30_000));
            set_manual(false);
            assert!(waits().is_empty());
            let started = Instant::now();
            super::super::wait(&AtomicBool::new(false), MS(40), MS(5));
            assert!(started.elapsed() >= MS(40), "the system clock did not wait");
        }

        #[test]
        fn advance_if_waiting_moves_the_clock_only_while_that_thread_waits() {
            let clock = Arc::new(Manual::new());
            let stop = Arc::new(AtomicBool::new(false));
            let (send, receive) = std::sync::mpsc::channel::<()>();
            let waiting = {
                let (clock, stop) = (Arc::clone(&clock), Arc::clone(&stop));
                thread::spawn(move || clock.recv_timeout(&receive, &stop, MS(10_000)))
            };
            until("the wait was never reported", || !clock.waits().is_empty());
            assert!(!clock.advance_if_waiting(thread::current().id(), MS(1_000)));
            assert_eq!(clock.waits()[0].left, Some(MS(10_000)));
            assert!(clock.advance_if_waiting(waiting.thread().id(), MS(10_000)));
            assert!(clock.waits().is_empty());
            assert!(waiting.join().unwrap().is_err());
            drop(send);
        }
    }
}
