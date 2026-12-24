use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::{Instant, timeout, timeout_at};

use super::disk::Place;
use super::store::{CHECK_DEADLINE, write_deadline};

// Half of the runtime's blocking threads. With fewer, a small read waits behind the uploads of a
// slow disk.
const BLOB_THREADS: usize = 256;
const BACKUP_THREADS: usize = 16;

// Work on a disk that hangs keeps its thread for good, and the runtime's blocking threads are
// shared with everything else the server does.
#[derive(Clone, Debug)]
pub struct Threads(Arc<Shared>);

#[derive(Debug)]
struct Shared {
    free: Arc<Semaphore>,
    // When a thread was last taken or given back.
    moved: Mutex<Instant>,
    patience: Duration,
    runtime: Option<Handle>,
}

#[derive(Debug)]
pub struct Thread {
    threads: Threads,
    _permit: OwnedSemaphorePermit,
}

impl Thread {
    fn taken(threads: &Threads, permit: OwnedSemaphorePermit) -> Thread {
        *threads.moved() = Instant::now();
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
        *self.threads.moved() = Instant::now();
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
        Threads(Arc::new(Shared {
            free: Arc::new(Semaphore::new(count)),
            moved: Mutex::new(Instant::now()),
            patience,
            runtime: Handle::try_current().ok(),
        }))
    }

    fn moved(&self) -> MutexGuard<'_, Instant> {
        self.0.moved.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // Refused only while the folder is silent: every thread is taken, and none has come back for
    // `silence`. A slow disk gives them back while others wait.
    pub async fn take(&self, silence: Duration) -> io::Result<Thread> {
        let mut free = Box::pin(self.0.free.clone().acquire_owned());
        loop {
            let moved = *self.moved();
            match timeout_at(moved + silence, &mut free).await {
                Ok(permit) => return Ok(Thread::taken(self, permit.map_err(io::Error::other)?)),
                Err(_) if *self.moved() != moved => {}
                Err(_) => return Err(late()),
            }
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

    // `within` for work on a thread of something else, such as the database's, which it blocks.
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
            let _ = answer.send(threads.within(threads.0.patience, size, work).await);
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
    async fn work_that_has_begun_is_given_up_only_past_a_limit_that_grows_with_its_size() {
        let (limit, a_second_more) = (SOON * 10, 256 * 1024);
        for (size, takes, ends) in [
            (0, SOON * 6, true),
            (0, SOON * 20, false),
            (a_second_more, SOON * 20, true),
        ] {
            let work = move || {
                std::thread::sleep(takes);
                Ok(())
            };
            let threads = Threads::new(1, limit);
            // The time spent behind other work is not the work's own.
            let before = threads.take(limit).await.unwrap();
            let after = async {
                tokio::time::sleep(SOON * 8).await;
                drop(before);
            };
            let (ended, ()) = tokio::join!(threads.within(limit, size, work), after);
            let blocking = Threads::new(1, limit);
            let waited = tokio::task::spawn_blocking(move || blocking.wait(size, work));
            let ended = [ended, waited.await.unwrap()].map(|ended| ended.is_ok());
            assert_eq!(ended, [ends; 2], "{size} bytes in {takes:?}");
        }
    }
}
