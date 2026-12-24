use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::timeout;

use super::disk::Place;
use super::store::CHECK_DEADLINE;

const BLOB_THREADS: usize = 64;
const BACKUP_THREADS: usize = 16;
const LATE: &str = "the folder did not answer in time";

// Work on a disk that hangs keeps its thread for good, and the runtime's blocking threads are
// shared with everything else the server does.
#[derive(Clone, Debug)]
pub struct Threads(Arc<Shared>);

#[derive(Debug)]
struct Shared {
    free: Arc<Semaphore>,
    ended: AtomicU64,
    patience: Duration,
    runtime: Option<Handle>,
}

struct Taken {
    threads: Threads,
    _permit: OwnedSemaphorePermit,
}

impl Drop for Taken {
    fn drop(&mut self) {
        self.threads.0.ended.fetch_add(1, Ordering::AcqRel);
    }
}

fn silent(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, why)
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
            ended: AtomicU64::new(0),
            patience,
            runtime: Handle::try_current().ok(),
        }))
    }

    fn taken(&self, permit: OwnedSemaphorePermit) -> Taken {
        Taken {
            threads: self.clone(),
            _permit: permit,
        }
    }

    // A slow disk ends work while others wait, so only one on which nothing ends refuses.
    async fn take(&self) -> io::Result<Taken> {
        let mut free = Box::pin(self.0.free.clone().acquire_owned());
        loop {
            let ended = self.0.ended.load(Ordering::Acquire);
            match timeout(self.0.patience, &mut free).await {
                Ok(permit) => return Ok(self.taken(permit.map_err(io::Error::other)?)),
                Err(_) if self.0.ended.load(Ordering::Acquire) != ended => {}
                Err(_) => {
                    return Err(silent(
                        "every thread the folder may use waits for it to answer",
                    ));
                }
            }
        }
    }

    // Only the wait for a thread is bounded here, so the caller bounds the work.
    pub async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let taken = self.take().await?;
        tokio::task::spawn_blocking(move || {
            let _taken = taken;
            work()
        })
        .await
        .map_err(io::Error::other)?
    }

    pub async fn within<T: Send + 'static>(
        &self,
        limit: Duration,
        work: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        timeout(limit, self.run(work))
            .await
            .unwrap_or_else(|_| Err(silent(LATE)))
    }

    // For work on a thread of something else, such as the database's, which must get it back.
    // Never for work on one of these threads, which would wait for another of them.
    pub fn wait<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let Some(runtime) = &self.0.runtime else {
            return work();
        };
        let (threads, (answer, answered)) = (self.clone(), mpsc::channel());
        runtime.spawn(async move { answer.send(threads.run(work).await) });
        answered
            .recv_timeout(self.0.patience)
            .unwrap_or_else(|_| Err(silent(LATE)))
    }

    pub fn soon(&self, work: impl FnOnce() + Send + 'static) {
        let Some(runtime) = &self.0.runtime else {
            return work();
        };
        let threads = self.clone();
        runtime.spawn(async move {
            if let Ok(permit) = threads.0.free.clone().acquire_owned().await {
                let taken = threads.taken(permit);
                tokio::task::spawn_blocking(move || {
                    let _taken = taken;
                    work();
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;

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
            assert!(timeout(SOON / 2, asked).await.is_err());
        }
        assert_eq!(begun.load(Ordering::SeqCst), 4);
        let refused = timeout(LATER, threads.run(|| Ok(()))).await.unwrap();
        assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::TimedOut);
        let other = threads.clone();
        let blocked = tokio::task::spawn_blocking(move || other.wait(|| Ok(())));
        let refused = timeout(LATER, blocked).await.unwrap().unwrap();
        assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::TimedOut);

        drop(answer);
        let freed = timeout(LATER, threads.run(|| Ok(())));
        assert!(matches!(freed.await, Ok(Ok(()))));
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
}
