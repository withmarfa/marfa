use std::fs::File;
use std::io::{self, Read};
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use super::disk::Disk;
use super::hash::Hash;
use super::store::CHECK_DEADLINE;
use super::threads::{Thread, Threads};

pub const CHUNK: usize = 256 * 1024;

// A folder of files as everything outside it sees it. Only its own threads are handed the `Disk`,
// whose every look and write can hang.
#[derive(Clone, Debug)]
pub struct Files(Arc<Disk>);

impl From<Arc<Disk>> for Files {
    fn from(disk: Arc<Disk>) -> Files {
        Files(disk)
    }
}

impl Files {
    pub fn id(&self) -> &str {
        self.0.id()
    }

    pub fn root(&self) -> &Path {
        self.0.root()
    }

    pub async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Disk) -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let disk = self.0.clone();
        self.0.threads().run(move || work(&disk)).await
    }

    pub async fn within<T: Send + 'static>(
        &self,
        check: Duration,
        size: u64,
        work: impl FnOnce(&Disk) -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let disk = self.0.clone();
        let work = move || work(&disk);
        self.0.threads().within(check, size, work).await
    }

    pub async fn unless_silent<T: Send + 'static>(
        &self,
        check: Duration,
        size: u64,
        work: impl FnOnce(&Disk) -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let disk = self.0.clone();
        let work = move || work(&disk);
        self.0.threads().unless_silent(check, size, work).await
    }

    pub async fn given_up(&self, check: Duration, size: u64) {
        self.0.threads().given_up(check, size).await;
    }

    pub fn wait<T: Send + 'static>(
        &self,
        size: u64,
        work: impl FnOnce(&Disk) -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let disk = self.0.clone();
        self.0.threads().wait(size, move || work(&disk))
    }

    // For work that something else times, which this keeps its wait for a thread out of.
    pub async fn turn(&self, check: Duration) -> io::Result<Turn> {
        Ok(Turn {
            thread: self.0.threads().take(check).await?,
            disk: self.0.clone(),
        })
    }

    pub async fn open(&self, check: Duration, hash: &Hash) -> io::Result<FolderFile> {
        let hash = hash.clone();
        self.within(check, 0, move |disk| Ok(disk.file(disk.open_blob(&hash)?)))
            .await
    }

    // Off its threads: a stop lets the folder go even while none of them is free.
    pub async fn let_go(&self, limit: Duration) -> bool {
        let disk = self.0.clone();
        let letting = tokio::task::spawn_blocking(move || drop(disk.let_go()));
        tokio::time::timeout(limit, letting).await.is_ok()
    }
}

pub struct Turn {
    thread: Thread,
    disk: Arc<Disk>,
}

impl Turn {
    pub async fn run<T: Send + 'static>(
        self,
        work: impl FnOnce(&Disk) -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let Turn { thread, disk } = self;
        thread.run(move || work(&disk)).await
    }
}

// An open file of a folder, whose reads, writes and closing run on that folder's threads.
// `Read` and `append` block, each from the start of the file for every clone.
#[derive(Debug)]
pub struct FolderFile {
    file: Option<Arc<File>>,
    at: u64,
    threads: Threads,
}

impl FolderFile {
    pub fn new(file: File, threads: Threads) -> FolderFile {
        FolderFile {
            file: Some(Arc::new(file)),
            at: 0,
            threads,
        }
    }

    fn file(&self) -> io::Result<Arc<File>> {
        self.file
            .clone()
            .ok_or_else(|| io::Error::other("a file was closed"))
    }

    pub async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&File) -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let file = self.file()?;
        self.threads.run(move || work(&file)).await
    }

    // Up to `CHUNK` bytes of the `left` that follow `at`; none is a file that ended early.
    pub async fn read_at(&self, at: u64, left: u64) -> io::Result<Vec<u8>> {
        let file = self.file()?;
        let read = move || {
            let read = read_from(&file, at, usize::try_from(left).unwrap_or(CHUNK))?;
            if read.is_empty() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            Ok(read)
        };
        self.threads
            .unless_silent(CHECK_DEADLINE, left.min(CHUNK as u64), read)
            .await
    }

    pub fn append(&mut self, bytes: Vec<u8>) -> io::Result<()> {
        let (file, at, size) = (self.file()?, self.at, bytes.len() as u64);
        self.threads
            .wait(size, move || file.write_all_at(&bytes, at))?;
        self.at += size;
        Ok(())
    }
}

fn read_from(file: &File, at: u64, want: usize) -> io::Result<Vec<u8>> {
    let mut buffer = vec![0; want.min(CHUNK)];
    let count = file.read_at(&mut buffer, at)?;
    buffer.truncate(count);
    Ok(buffer)
}

impl Clone for FolderFile {
    fn clone(&self) -> FolderFile {
        FolderFile {
            file: self.file.clone(),
            at: 0,
            threads: self.threads.clone(),
        }
    }
}

impl Drop for FolderFile {
    fn drop(&mut self) {
        if let Some(file) = self.file.take().and_then(Arc::into_inner) {
            self.threads.soon(move || drop(file));
        }
    }
}

impl Read for FolderFile {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let (file, at, want) = (self.file()?, self.at, buffer.len());
        let read = self
            .threads
            .wait(want as u64, move || read_from(&file, at, want))?;
        buffer[..read.len()].copy_from_slice(&read);
        self.at += read.len() as u64;
        Ok(read.len())
    }
}
