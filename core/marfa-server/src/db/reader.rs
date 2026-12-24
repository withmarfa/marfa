//! A read runs inside one read transaction, so it sees one snapshot, and never holds an async
//! worker. The pool has threads of its own: the runtime's can all wait for a file system that
//! does not answer.

use std::io;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rusqlite::{Connection, Transaction};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::Semaphore;

use crate::app::refusal::{Refusal, Result};

const CLOSE_WAIT: Duration = Duration::from_secs(1);

type Idle = Arc<Mutex<Vec<Connection>>>;

pub struct Pool {
    permits: Arc<Semaphore>,
    idle: Idle,
    size: u32,
    threads: Option<Runtime>,
}

impl Drop for Pool {
    // Dropping a runtime waits for its threads, which async code must not do.
    fn drop(&mut self) {
        if let Some(threads) = self.threads.take() {
            threads.shutdown_background();
        }
    }
}

struct Lease {
    conn: Option<Connection>,
    idle: Idle,
}

impl Lease {
    fn take(idle: Idle) -> Result<Lease> {
        let conn = idle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop()
            .ok_or_else(|| Refusal::internal("a read permit found no connection"))?;
        Ok(Lease {
            conn: Some(conn),
            idle,
        })
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            self.idle
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(conn);
        }
    }
}

impl Pool {
    pub fn new(connections: Vec<Connection>) -> io::Result<Pool> {
        let size = connections.len();
        let threads = Builder::new_current_thread()
            .thread_name("marfa-read")
            .max_blocking_threads(size)
            .build()?;
        Ok(Pool {
            permits: Arc::new(Semaphore::new(size)),
            idle: Arc::new(Mutex::new(connections)),
            size: size as u32,
            threads: Some(threads),
        })
    }

    pub async fn read<T, F>(&self, job: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
    {
        let closed = |_| Refusal::internal("the read pool has closed");
        let permit = self.permits.clone().acquire_owned().await.map_err(closed)?;
        let idle = self.idle.clone();
        let threads = self
            .threads
            .as_ref()
            .ok_or_else(|| Refusal::internal("the read pool has closed"))?;
        let read = threads.spawn_blocking(move || {
            let _permit = permit;
            let mut lease = Lease::take(idle)?;
            let conn = lease
                .conn
                .as_mut()
                .ok_or_else(|| Refusal::internal("a lease held no connection"))?;
            job(&conn.transaction()?)
        });
        read.await
            .unwrap_or_else(|_| Err(Refusal::internal("a read job panicked")))
    }

    pub async fn read_background<T, F>(&self, job: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
    {
        let closed = |_| Refusal::internal("the read pool has closed");
        let permit = self.permits.clone().acquire_owned().await.map_err(closed)?;
        let idle = self.idle.clone();
        let (answer, answered) = tokio::sync::oneshot::channel();
        std::thread::Builder::new()
            .name("marfa-background-read".into())
            .spawn(move || {
                lower_priority();
                let _permit = permit;
                let read = (|| {
                    let mut lease = Lease::take(idle)?;
                    let conn = lease
                        .conn
                        .as_mut()
                        .ok_or_else(|| Refusal::internal("a lease held no connection"))?;
                    job(&conn.transaction()?)
                })();
                let _ = answer.send(read);
            })
            .map_err(|error| {
                Refusal::internal(&format!("a background read did not start: {error}"))
            })?;
        answered
            .await
            .unwrap_or_else(|_| Err(Refusal::internal("a background read panicked")))
    }

    #[cfg(feature = "test-hooks")]
    pub async fn each<T>(&self, look: impl Fn(&Connection) -> T) -> Result<Vec<T>> {
        let closed = |_| Refusal::internal("the read pool has closed");
        let _all = self.permits.acquire_many(self.size).await.map_err(closed)?;
        let idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(idle.iter().map(look).collect())
    }

    pub async fn close(&self) {
        let all = self.permits.acquire_many(self.size);
        let _ = tokio::time::timeout(CLOSE_WAIT, all).await;
        self.permits.close();
        self.idle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

fn lower_priority() {
    #[cfg(target_os = "linux")]
    // SAFETY: `setpriority` reads only its arguments; a thread id names this thread alone.
    unsafe {
        let thread = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, thread, 10);
    }
    // `utility`, not `background`: the background class keeps a thread to the slow cores and
    // throttles its reads, which makes a backup take several times the CPU.
    #[cfg(target_os = "macos")]
    // SAFETY: the call changes only the calling thread's own class.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
}
