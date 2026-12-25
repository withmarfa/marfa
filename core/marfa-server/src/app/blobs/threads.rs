use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::{Instant, sleep, sleep_until, timeout};

use super::disk::Place;
use super::store::{CHECK_DEADLINE, stall_limit, write_deadline};

// As many as the connections one address may hold by default, so that a small read seldom waits
// behind the uploads of a slow disk, and half of the blocking threads a tokio 1 runtime has.
const BLOB_THREADS: usize = 256;
const BACKUP_THREADS: usize = 16;

// Work on a disk that hangs keeps its thread for good, and the runtime's blocking threads are
// shared with everything else the server does.
#[derive(Clone, Debug)]
pub struct Threads(Arc<Shared>);

#[derive(Debug)]
struct Shared {
    free: Arc<Semaphore>,
    moves: Mutex<Moves>,
    patience: Duration,
    runtime: Option<Handle>,
}

// When a thread was last taken, and when one last came back.
#[derive(Clone, Copy, Debug)]
struct Moves {
    taken: Instant,
    back: Instant,
}

#[derive(Debug)]
pub struct Thread {
    threads: Threads,
    _permit: OwnedSemaphorePermit,
}

impl Thread {
    fn taken(threads: &Threads, permit: OwnedSemaphorePermit) -> Thread {
        threads.moves().taken = Instant::now();
        Thread {
            threads: threads.clone(),
            _permit: permit,
        }
    }

    pub async fn run<T: Send + 'static>(
        self,
        work: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        tokio::task::spawn_blocking(move || {
            let _taken = self;
            work()
        })
        .await
        .map_err(io::Error::other)?
    }
}

impl Drop for Thread {
    fn drop(&mut self) {
        self.threads.moves().back = Instant::now();
    }
}

fn late() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "the folder did not answer in time")
}

impl Threads {
    pub fn of(place: Place) -> Threads {
        let count = match place {
            Place::Blobs => BLOB_THREADS,
            Place::BackupFiles => BACKUP_THREADS,
        };
        Threads::new(count, CHECK_DEADLINE)
    }

    fn new(count: usize, patience: Duration) -> Threads {
        let (taken, back) = (Instant::now(), Instant::now());
        Threads(Arc::new(Shared {
            free: Arc::new(Semaphore::new(count)),
            moves: Mutex::new(Moves { taken, back }),
            patience,
            runtime: Handle::try_current().ok(),
        }))
    }

    fn moves(&self) -> MutexGuard<'_, Moves> {
        self.0.moves.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // Ends once no thread has come back for `silence`, counted from `from` at the earliest, or
    // from when the last one was taken.
    async fn silent(&self, silence: Duration, from: Option<Instant>) {
        loop {
            let moves = *self.moves();
            let since = from.unwrap_or(moves.taken).max(moves.back);
            if since.elapsed() >= silence {
                return;
            }
            sleep_until(since + silence).await;
        }
    }

    // Refused only while the folder is silent. A slow disk gives threads back while others wait.
    pub async fn take(&self, silence: Duration) -> io::Result<Thread> {
        let free = self.0.free.clone();
        if let Ok(permit) = free.clone().try_acquire_owned() {
            return Ok(Thread::taken(self, permit));
        }
        tokio::select! {
            biased;
            permit = free.acquire_owned() => {
                Ok(Thread::taken(self, permit.map_err(io::Error::other)?))
            }
            () = self.silent(silence, None) => Err(late()),
        }
    }

    // Only the wait for a thread is bounded here, so the caller bounds the work.
    pub async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        self.take(self.0.patience).await?.run(work).await
    }

    // The time for work on `size` bytes starts once it has a thread.
    pub async fn within<T: Send + 'static>(
        &self,
        check: Duration,
        size: u64,
        work: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let thread = self.take(check).await?;
        timeout(write_deadline(check, size), thread.run(work))
            .await
            .unwrap_or_else(|_| Err(late()))
    }

    // Ends when to give up work on `size` bytes that begins now: once it has had its time and the
    // folder is silent, or after four times as long while other work ends, as a slow disk's does.
    pub async fn given_up(&self, check: Duration, size: u64) {
        let (begun, limit) = (Instant::now(), write_deadline(check, size));
        let silent = async {
            sleep(limit).await;
            self.silent(check, Some(begun)).await;
        };
        let _ = timeout(stall_limit(limit), silent).await;
    }

    pub async fn unless_silent<T: Send + 'static>(
        &self,
        check: Duration,
        size: u64,
        work: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let thread = self.take(check).await?;
        tokio::select! {
            biased;
            ended = thread.run(work) => ended,
            () = self.given_up(check, size) => Err(late()),
        }
    }

    // `unless_silent` for work on a thread of something else, such as the database's, which it blocks.
    // Never for work on one of these threads, which would wait for another of them.
    pub fn wait<T: Send + 'static>(
        &self,
        size: u64,
        work: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let Some(runtime) = &self.0.runtime else {
            return work();
        };
        let (threads, (answer, answered)) = (self.clone(), mpsc::channel());
        runtime.spawn(async move {
            let patience = threads.0.patience;
            let _ = answer.send(threads.unless_silent(patience, size, work).await);
        });
        // A runtime that stops drops the task, which ends this wait.
        answered.recv().unwrap_or_else(|_| Err(late()))
    }

    pub fn soon(&self, work: impl FnOnce() + Send + 'static) {
        let Some(runtime) = &self.0.runtime else {
            return work();
        };
        let threads = self.clone();
        runtime.spawn(async move {
            if let Ok(permit) = threads.0.free.clone().acquire_owned().await {
                let ended = Thread::taken(&threads, permit).run(move || {
                    work();
                    Ok(())
                });
                let _ = ended.await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    const SOON: Duration = Duration::from_millis(50);
    const LATER: Duration = Duration::from_secs(10);

    #[tokio::test]
    async fn work_that_never_answers_holds_no_more_threads_than_a_folder_may_and_the_rest_is_refused()
     {
        let threads = Threads::new(4, SOON);
        let (answer, held) = mpsc::channel::<()>();
        let (held, begun) = (Arc::new(Mutex::new(held)), Arc::new(AtomicUsize::new(0)));
        for _ in 0..8 {
            let (held, begun) = (held.clone(), begun.clone());
            let asked = threads.run(move || {
                begun.fetch_add(1, Ordering::SeqCst);
                let _ = held.lock().map(|held| held.recv());
                Ok(())
            });
            assert!(!matches!(timeout(SOON / 2, asked).await, Ok(Ok(()))));
        }
        assert_eq!(begun.load(Ordering::SeqCst), 4);
        let began = std::time::Instant::now();
        for _ in 0..40 {
            let refused = timeout(LATER, threads.run(|| Ok(()))).await.unwrap();
            assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::TimedOut);
        }
        // Only the first waits to learn that the folder is silent.
        assert!(began.elapsed() < SOON * 20);
        let other = threads.clone();
        let blocked = tokio::task::spawn_blocking(move || other.wait(0, || Ok(())));
        let refused = timeout(LATER, blocked).await.unwrap().unwrap();
        assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::TimedOut);

        drop(answer);
        let freed = async {
            while threads.run(|| Ok(())).await.is_err() {
                tokio::time::sleep(SOON / 50).await;
            }
        };
        assert!(timeout(LATER, freed).await.is_ok());
    }

    #[tokio::test]
    async fn work_waits_past_the_limit_while_the_work_before_it_ends() {
        let patience = SOON * 10;
        let threads = Threads::new(1, patience);
        let slow = || {
            threads.run(|| {
                std::thread::sleep(SOON * 3);
                Ok(())
            })
        };
        let began = std::time::Instant::now();
        let all = futures_util::future::join_all((0..8).map(|_| slow())).await;
        assert!(began.elapsed() > patience * 2);
        assert!(all.iter().all(Result::is_ok), "{all:?}");
    }

    #[tokio::test]
    async fn work_that_has_begun_is_given_up_past_a_limit_that_grows_with_its_size_and_with_silence()
     {
        let (limit, a_second_more) = (SOON * 10, 256 * 1024);
        for (size, takes, others_end, strictly, unless_silent) in [
            (0, SOON * 4, false, true, true),
            (0, SOON * 20, false, false, false),
            (a_second_more, SOON * 20, false, true, true),
            (0, SOON * 20, true, false, true),
        ] {
            let asked = ["within", "unless_silent", "wait"].map(|by| async move {
                let threads = Threads::new(2, limit);
                let work = move || {
                    std::thread::sleep(takes);
                    Ok(())
                };
                let other = async {
                    // The time spent behind other work is not the work's own.
                    let held = [threads.take(limit).await, threads.take(limit).await];
                    sleep(SOON * 8).await;
                    drop(held);
                    loop {
                        sleep(SOON).await;
                        if others_end {
                            threads.run(|| Ok(())).await.unwrap();
                        }
                    }
                };
                let waiting = threads.clone();
                let ended = async {
                    sleep(SOON).await;
                    match by {
                        "within" => threads.within(limit, size, work).await,
                        "unless_silent" => threads.unless_silent(limit, size, work).await,
                        _ => {
                            let waited = move || waiting.wait(size, work);
                            tokio::task::spawn_blocking(waited).await.unwrap()
                        }
                    }
                };
                tokio::select! {
                    ended = ended => ended.is_ok(),
                    () = other => false,
                }
            });
            let ended = futures_util::future::join_all(asked).await;
            let expected = [strictly, unless_silent, unless_silent];
            assert_eq!(ended, expected, "{size} bytes in {takes:?}, {others_end}");
        }
    }
}
