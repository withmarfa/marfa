use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread;

use super::PACE;
use crate::Result;
use crate::error::CoreError;
use crate::http::{EndsBy, Http};
use crate::priority::inheriting;

pub(crate) fn refuse_if_stopped(stop: &AtomicBool) -> Result<()> {
    if stop.load(Ordering::Relaxed) {
        Err(CoreError::Canceled)
    } else {
        Ok(())
    }
}

pub(crate) fn unless_stopped<T>(result: Result<T>, stop: &AtomicBool) -> Result<T> {
    refuse_if_stopped(stop)?;
    result
}

/// The request in flight may still reach the server after the call ends, its answer dropped: use only for a read, or a write marked sent first whose idempotency key or content lets it be sent again.
/// No request starts after the stop; a credential renewal started is finished first.
pub(crate) fn ask_unless_stopped<T: Send + 'static>(
    stop: &AtomicBool,
    http: &Http,
    read: impl FnOnce(&Http) -> Result<T> + Send + 'static,
) -> Result<T> {
    refuse_if_stopped(stop)?;
    Pending::start(http, read).answer(stop)
}

pub(crate) struct Pending<T> {
    http: Http,
    answer: Receiver<Sent<T>>,
    waiting: Arc<AtomicBool>,
    answered: bool,
}

enum Sent<T> {
    Answer(Result<T>),
    Wanted(SyncSender<bool>),
}

impl<T: Send + 'static> Pending<T> {
    pub(crate) fn start(
        http: &Http,
        read: impl FnOnce(&Http) -> Result<T> + Send + 'static,
    ) -> Self {
        let http = http.to_let_go();
        let (sender, answer) = mpsc::sync_channel::<Sent<T>>(1);
        let sender = Arc::new(sender);
        let waiting = Arc::new(AtomicBool::new(false));
        let reading = http.wanted_while({
            let (asks, waiting) = (Arc::downgrade(&sender), Arc::clone(&waiting));
            Arc::new(move || {
                // A caller not yet waiting checks `stop` itself; an ended read has none.
                let Some(asks) = asks.upgrade().filter(|_| waiting.load(Ordering::SeqCst)) else {
                    return true;
                };
                let (reply, replied) = mpsc::sync_channel(1);
                asks.send(Sent::Wanted(reply)).is_ok() && replied.recv().unwrap_or(false)
            })
        });
        let ends_by = EndsBy::here();
        thread::spawn(inheriting(move || {
            let _ends_by = EndsBy::hold(ends_by);
            if sender.send(Sent::Answer(read(&reading))).is_err() {
                #[cfg(debug_assertions)]
                crate::fault::hold(|| "answer-dropped");
            }
            #[cfg(debug_assertions)]
            crate::fault::hold(|| "request-ended");
        }));
        Self {
            http,
            answer,
            waiting,
            answered: false,
        }
    }

    pub(crate) fn answer(mut self, stop: &AtomicBool) -> Result<T> {
        self.waiting.store(true, Ordering::SeqCst);
        loop {
            refuse_if_stopped(stop)?;
            match self.answer.recv_timeout(PACE.stop_poll) {
                Ok(Sent::Answer(read)) => {
                    self.answered = true;
                    return read;
                }
                Ok(Sent::Wanted(reply)) => {
                    let _ = reply.send(!stop.load(Ordering::SeqCst));
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    self.answered = true;
                    return Err(CoreError::Network(
                        "the request ended with no answer".into(),
                    ));
                }
            }
        }
    }
}

impl<T> Drop for Pending<T> {
    fn drop(&mut self) {
        if !self.answered {
            #[cfg(debug_assertions)]
            crate::fault::hold(|| "request-let-go");
            // Closed first, so a read asking under the renewal lock hears no.
            drop(std::mem::replace(&mut self.answer, mpsc::sync_channel(0).1));
            self.http.let_go();
        }
    }
}
