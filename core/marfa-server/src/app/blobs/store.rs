use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use futures_util::stream::{self, BoxStream};
use futures_util::{StreamExt, TryStreamExt};
use sha2::{Digest, Sha256};
use tokio::sync::OwnedMutexGuard;

use super::disk::Disk;
use super::files::{Files, FolderFile};
use super::hash::Hash;
use super::s3::S3;

pub type ByteStream = BoxStream<'static, io::Result<Bytes>>;

pub const CHECK_DEADLINE: Duration = Duration::from_secs(15);
const BYTES_PER_SECOND: u64 = 256 * 1024;

#[derive(Clone, Debug)]
pub enum Store {
    Disk(Files),
    Folder(Files),
    S3(Arc<S3>),
}

impl Store {
    pub fn id(&self) -> &str {
        match self {
            Store::Disk(disk) | Store::Folder(disk) => disk.id(),
            Store::S3(s3) => s3.id(),
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Store::Disk(_) => "disk",
            Store::Folder(_) => "folder",
            Store::S3(_) => "s3",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    Missing,
    Holds(u64),
    Foreign(u64),
    /// An object of this size that the store keeps archived: no read answers until it is
    /// restored, so its bytes are neither proved nor lost.
    Archived(u64),
}

#[derive(Debug)]
pub enum Failed {
    Late,
    Io(io::Error),
}

impl From<io::Error> for Failed {
    fn from(error: io::Error) -> Failed {
        match error.kind() {
            io::ErrorKind::TimedOut => Failed::Late,
            _ => Failed::Io(error),
        }
    }
}

pub fn write_deadline(check: Duration, size: u64) -> Duration {
    check + Duration::from_secs(size / BYTES_PER_SECOND)
}

pub fn stall_limit(deadline: Duration) -> Duration {
    deadline * 4
}

pub async fn within<T>(
    limit: Duration,
    work: impl Future<Output = io::Result<T>>,
) -> io::Result<T> {
    tokio::time::timeout(limit, work).await.unwrap_or_else(|_| {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "the object store stalled",
        ))
    })
}

pub async fn answered<T>(
    limit: Duration,
    work: impl Future<Output = io::Result<T>>,
) -> Result<T, Failed> {
    match tokio::time::timeout(limit, work).await {
        Ok(answer) => Ok(answer?),
        Err(_) => Err(Failed::Late),
    }
}

// The bytes one store gives another, and whether it still owes some or failed to give them, which
// is no failure of the store that takes them.
pub fn given(bytes: ByteStream) -> (ByteStream, Arc<AtomicBool>) {
    let owed = Arc::new(AtomicBool::new(false));
    let told = owed.clone();
    let bytes = stream::unfold((bytes, told), |(mut bytes, told)| async move {
        told.store(true, Ordering::Release);
        let chunk = bytes.next().await;
        told.store(matches!(chunk, Some(Err(_))), Ordering::Release);
        Some((chunk?, (bytes, told)))
    });
    (bytes.boxed(), owed)
}

pub fn idle_limited(bytes: ByteStream, idle: Duration) -> ByteStream {
    stream::unfold(Some(bytes), move |bytes| async move {
        let mut bytes = bytes?;
        match tokio::time::timeout(idle, bytes.next()).await {
            Ok(Some(chunk)) => Some((chunk, Some(bytes))),
            Ok(None) => None,
            Err(_) => Some((
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the store stopped sending",
                )),
                None,
            )),
        }
    })
    .boxed()
}

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One lock per blob for every change to its bytes, and the blobs with a write or a deletion
/// still running after the server stopped waiting for it.
#[derive(Debug, Default)]
pub struct Gate {
    locks: Mutex<HashMap<Hash, Arc<tokio::sync::Mutex<()>>>>,
    unfinished: Mutex<HashMap<Hash, u32>>,
}

pub struct Held {
    gate: Arc<Gate>,
    hash: Hash,
    guard: Option<OwnedMutexGuard<()>>,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.guard.take();
        let mut locks = held(&self.gate.locks);
        if locks
            .get(&self.hash)
            .is_some_and(|lock| Arc::strong_count(lock) == 1)
        {
            locks.remove(&self.hash);
        }
    }
}

impl Gate {
    pub async fn lock(self: &Arc<Gate>, hash: &Hash) -> Held {
        let lock = held(&self.locks).entry(hash.clone()).or_default().clone();
        let guard = lock.lock_owned().await;
        Held {
            gate: self.clone(),
            hash: hash.clone(),
            guard: Some(guard),
        }
    }

    pub fn unfinished(&self, hash: &Hash) -> bool {
        held(&self.unfinished).contains_key(hash)
    }

    fn mark(&self, hash: &Hash) {
        *held(&self.unfinished).entry(hash.clone()).or_default() += 1;
    }

    fn unmark(&self, hash: &Hash) {
        let mut unfinished = held(&self.unfinished);
        if let Some(count) = unfinished.get_mut(hash) {
            *count -= 1;
            if *count == 0 {
                unfinished.remove(hash);
            }
        }
    }

    /// A timed-out or dropped wait keeps the blob unfinished until the work ends.
    pub async fn outlast<T, W>(
        self: &Arc<Gate>,
        hash: &Hash,
        given_up: impl Future<Output = ()>,
        work: W,
    ) -> Result<T, Failed>
    where
        T: Send + 'static,
        W: Future<Output = io::Result<T>> + Send + 'static,
    {
        let phase = Arc::new(Mutex::new(Phase::Running));
        let ending = Ending {
            gate: self.clone(),
            hash: hash.clone(),
            phase: phase.clone(),
        };
        let mut task = tokio::spawn(async move {
            let _ending = ending;
            work.await
        });
        let waiting = Waiting {
            gate: self.clone(),
            hash: hash.clone(),
            phase,
        };
        let joined = tokio::select! {
            biased;
            joined = &mut task => joined,
            () = given_up => {
                if waiting.leave() {
                    return Err(Failed::Late);
                }
                task.await
            }
        };
        Ok(joined.map_err(io::Error::other)??)
    }
}

#[derive(PartialEq)]
enum Phase {
    Running,
    Late,
    Done,
}

struct Ending {
    gate: Arc<Gate>,
    hash: Hash,
    phase: Arc<Mutex<Phase>>,
}

impl Drop for Ending {
    fn drop(&mut self) {
        let mut phase = held(&self.phase);
        if *phase == Phase::Late {
            self.gate.unmark(&self.hash);
        }
        *phase = Phase::Done;
    }
}

struct Waiting {
    gate: Arc<Gate>,
    hash: Hash,
    phase: Arc<Mutex<Phase>>,
}

impl Waiting {
    fn leave(&self) -> bool {
        let mut phase = held(&self.phase);
        if *phase == Phase::Running {
            *phase = Phase::Late;
            self.gate.mark(&self.hash);
        }
        *phase != Phase::Done
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.leave();
    }
}

#[derive(Default)]
pub struct Hasher {
    digest: Sha256,
    size: u64,
}

impl Hasher {
    pub fn update(&mut self, bytes: &[u8]) {
        self.digest.update(bytes);
        self.size += bytes.len() as u64;
    }

    pub fn matches(&self, hash: &Hash, size: u64) -> io::Result<()> {
        if self.size == size && Hash::from_digest(&self.digest.clone().finalize()) == *hash {
            return Ok(());
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the bytes do not hash to the blob's name",
        ))
    }
}

pub fn unreadable() -> io::Error {
    io::Error::other("EIO: the disk could not read the blob")
}

pub fn first_byte_changed(bytes: ByteStream) -> ByteStream {
    let mut first = true;
    bytes
        .map(move |chunk| {
            let chunk = chunk?;
            if !std::mem::take(&mut first) || chunk.is_empty() {
                return Ok(chunk);
            }
            let mut changed = chunk.to_vec();
            changed[0] ^= 0xff;
            Ok(Bytes::from(changed))
        })
        .boxed()
}

pub fn ended_short(bytes: ByteStream, length: u64) -> ByteStream {
    let mut left = length / 2;
    bytes
        .map(move |chunk| {
            let chunk = chunk?;
            let keep = usize::try_from(left).map_or(chunk.len(), |left| left.min(chunk.len()));
            left -= keep as u64;
            Ok(chunk.slice(..keep))
        })
        .try_filter(|chunk| std::future::ready(!chunk.is_empty()))
        .boxed()
}

pub fn file_stream(file: FolderFile, first: u64, length: u64) -> ByteStream {
    stream::unfold((file, first, length), |(file, at, left)| async move {
        if left == 0 {
            return None;
        }
        match file.read_at(at, left).await {
            Ok(chunk) => {
                let count = chunk.len() as u64;
                Some((Ok(Bytes::from(chunk)), (file, at + count, left - count)))
            }
            Err(error) => Some((Err(error), (file, at, 0))),
        }
    })
    .boxed()
}

pub fn not_the_blob() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "the bytes do not hash to the blob's name",
    )
}

/// Writes a stream to the disk store, and places it only once it hashes to `hash`.
pub async fn place_on_disk(
    files: Files,
    hash: Hash,
    size: u64,
    mut bytes: ByteStream,
) -> io::Result<()> {
    let mut staged = files.run(Disk::stage).await?;
    while let Some(chunk) = bytes.next().await {
        let chunk = chunk?;
        staged = files
            .run(move |_| staged.append(&chunk).map(|()| staged))
            .await?;
    }
    files
        .run(move |disk| {
            let sealed = staged.seal()?;
            if sealed != hash || staged.size() != size {
                return Err(not_the_blob());
            }
            disk.publish(&mut staged, &hash)
        })
        .await
}

#[cfg(test)]
mod tests {
    use tokio::sync::oneshot;
    use tokio::time::sleep;

    use super::*;

    #[tokio::test]
    async fn work_that_outlasts_its_deadline_leaves_its_blob_unfinished_until_it_ends() {
        let gate = Arc::new(Gate::default());
        let hash = Hash::from_digest(&Sha256::digest(b"slow"));
        let (finish, finished) = oneshot::channel::<()>();
        let (ended, end) = oneshot::channel::<()>();
        let work = async move {
            let _ = finished.await;
            let _ = ended.send(());
            Ok(())
        };

        let late = gate
            .outlast(&hash, sleep(Duration::from_millis(20)), work)
            .await;
        assert!(matches!(late, Err(Failed::Late)));
        assert!(gate.unfinished(&hash));

        finish.send(()).unwrap();
        end.await.unwrap();
        tokio::task::yield_now().await;
        let began = std::time::Instant::now();
        while gate.unfinished(&hash) && began.elapsed() < Duration::from_secs(2) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert!(!gate.unfinished(&hash));
    }

    #[tokio::test]
    async fn work_whose_wait_is_dropped_leaves_its_blob_unfinished_until_it_ends() {
        let gate = Arc::new(Gate::default());
        let hash = Hash::from_digest(&Sha256::digest(b"abandoned"));
        let (finish, finished) = oneshot::channel::<()>();
        let (ended, end) = oneshot::channel::<()>();
        let work = async move {
            let _ = finished.await;
            let _ = ended.send(());
            Ok(())
        };

        let waited = tokio::time::timeout(
            Duration::from_millis(20),
            gate.outlast(&hash, sleep(Duration::from_secs(60)), work),
        )
        .await;
        assert!(waited.is_err());
        assert!(gate.unfinished(&hash));

        finish.send(()).unwrap();
        end.await.unwrap();
        let began = std::time::Instant::now();
        while gate.unfinished(&hash) && began.elapsed() < Duration::from_secs(2) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert!(!gate.unfinished(&hash));
    }

    #[tokio::test]
    async fn work_within_its_deadline_answers_and_marks_nothing() {
        let gate = Arc::new(Gate::default());
        let hash = Hash::from_digest(&Sha256::digest(b"quick"));
        let answer = gate
            .outlast(&hash, sleep(Duration::from_secs(5)), async { Ok(7) })
            .await;
        assert!(matches!(answer, Ok(7)));
        assert!(!gate.unfinished(&hash));

        let failed = gate
            .outlast(&hash, sleep(Duration::from_secs(5)), async {
                Err::<(), _>(io::Error::other("refused"))
            })
            .await;
        assert!(matches!(failed, Err(Failed::Io(_))));
        assert!(!gate.unfinished(&hash));
    }

    #[tokio::test]
    async fn a_store_that_stalls_ends_its_work_and_frees_its_blob() {
        let gate = Arc::new(Gate::default());
        let hash = Hash::from_digest(&Sha256::digest(b"stalled"));
        let stalled = within(
            Duration::from_millis(60),
            std::future::pending::<io::Result<()>>(),
        );
        let late = gate
            .outlast(&hash, sleep(Duration::from_millis(20)), stalled)
            .await;
        assert!(matches!(late, Err(Failed::Late)));
        let began = std::time::Instant::now();
        while gate.unfinished(&hash) && began.elapsed() < Duration::from_secs(2) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(!gate.unfinished(&hash));
    }

    #[tokio::test]
    async fn bytes_one_store_owes_another_are_told_from_those_it_gave() {
        let failed = stream::once(async { Err(io::Error::other("unread")) });
        for (source, given_first, owes) in [
            (stream::empty().boxed(), 2, false),
            (failed.boxed(), 2, true),
            (stream::pending().boxed(), 2, true),
            (stream::pending().boxed(), 1, false),
        ] {
            let first = stream::once(async { Ok(Bytes::from_static(b"some")) });
            let (mut bytes, owed) = given(first.chain(source).boxed());
            for _ in 0..given_first {
                let _ = tokio::time::timeout(Duration::from_millis(10), bytes.next()).await;
            }
            assert_eq!(owed.load(Ordering::Acquire), owes);
        }
    }

    #[tokio::test]
    async fn a_source_that_stops_sending_fails_the_stream_after_the_idle_limit() {
        let first = stream::once(async { Ok(Bytes::from_static(b"some")) });
        let bytes = idle_limited(
            first.chain(stream::pending()).boxed(),
            Duration::from_millis(30),
        );
        let read: Vec<io::Result<Bytes>> = bytes.collect().await;
        assert_eq!(read.len(), 2);
        assert!(matches!(&read[0], Ok(chunk) if chunk.as_ref() == b"some"));
        assert!(matches!(&read[1], Err(error) if error.kind() == io::ErrorKind::TimedOut));
    }
}
