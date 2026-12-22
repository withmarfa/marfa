use std::io;
use std::sync::Arc;

use tokio::sync::Semaphore;

use super::disk::Place;

const FOLDER_THREADS: usize = 16;

// Work on a disk that hangs keeps its thread for good, and the runtime's blocking threads are
// shared with everything else the server does.
#[derive(Clone, Debug, Default)]
pub struct Threads(Option<Arc<Semaphore>>);

impl Threads {
    pub fn of(place: Place) -> Threads {
        match place {
            Place::Blobs => Threads::default(),
            Place::BackupFiles => Threads::at_most(FOLDER_THREADS),
        }
    }

    pub fn at_most(count: usize) -> Threads {
        Threads(Some(Arc::new(Semaphore::new(count))))
    }

    // This waits for a free thread first, so the caller sets the deadline.
    pub async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let free = match &self.0 {
            Some(threads) => Some(
                threads
                    .clone()
                    .acquire_owned()
                    .await
                    .map_err(io::Error::other)?,
            ),
            None => None,
        };
        tokio::task::spawn_blocking(move || {
            let _held = free;
            work()
        })
        .await
        .map_err(io::Error::other)?
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    #[tokio::test]
    async fn work_that_never_answers_holds_no_more_threads_than_a_folder_may() {
        let threads = Threads::of(Place::BackupFiles);
        let (answer, held) = mpsc::channel::<()>();
        let (held, begun) = (Arc::new(Mutex::new(held)), Arc::new(AtomicUsize::new(0)));
        for _ in 0..FOLDER_THREADS + 4 {
            let (held, begun) = (held.clone(), begun.clone());
            let asked = threads.run(move || {
                begun.fetch_add(1, Ordering::SeqCst);
                let _ = held.lock().map(|held| held.recv());
                Ok(())
            });
            let given_up = tokio::time::timeout(Duration::from_millis(50), asked).await;
            assert!(given_up.is_err());
        }
        assert_eq!(begun.load(Ordering::SeqCst), FOLDER_THREADS);

        drop(answer);
        let freed = tokio::time::timeout(Duration::from_secs(10), threads.run(|| Ok(())));
        assert!(matches!(freed.await, Ok(Ok(()))));
    }
}
