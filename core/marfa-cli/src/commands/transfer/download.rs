//! Fetches a finished export's file, as many times as it takes within the retry budget, and keeps it only when it is whole.

use std::fs::{File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use marfa_core::CoreError;

use super::super::owner_file::Partial;
use super::super::transfers::file_request;
use super::poll::{self, Patience};
use crate::error::CliError;
use crate::interrupt;
use crate::remote::Remote;

const CHUNK: usize = 64 * 1024;

pub(in crate::commands) enum Sink {
    Beside {
        target: PathBuf,
        partial: Option<Partial>,
    },
    Anonymous(File),
}

impl Sink {
    /// Proves the path can be written with a file made and removed at once, so a path that cannot be written is refused before anything is sent. The file held until it is whole is made when the download begins.
    pub(in crate::commands) fn open(output: Option<&Path>) -> Result<Sink, CliError> {
        if let Some(path) = output {
            if path.is_dir() {
                return Err(CliError::Invalid(format!(
                    "cannot write {}: it is a directory",
                    path.display()
                )));
            }
            drop(Partial::beside(path)?);
            return Ok(Sink::Beside {
                target: path.to_path_buf(),
                partial: None,
            });
        }
        let cannot = |error: std::io::Error| {
            CliError::Invalid(format!("cannot make a file to hold the export: {error}"))
        };
        let mut attempt = 0u32;
        loop {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.subsec_nanos());
            let path = std::env::temp_dir().join(format!(
                "marfa-export-{}-{nanos}-{attempt}",
                std::process::id()
            ));
            match OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
            {
                Ok(file) => {
                    std::fs::remove_file(&path).map_err(cannot)?;
                    return Ok(Sink::Anonymous(file));
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && attempt < 8 => {
                    attempt += 1;
                }
                Err(error) => return Err(cannot(error)),
            }
        }
    }

    fn file(&mut self) -> Result<&mut File, CliError> {
        match self {
            Sink::Beside { target, partial } => {
                let held = match partial.take() {
                    Some(held) => held,
                    None => Partial::beside(target)?,
                };
                Ok(partial.insert(held).writer())
            }
            Sink::Anonymous(file) => Ok(file),
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), CliError> {
        self.file()?
            .write_all(bytes)
            .map_err(|error| CliError::Invalid(format!("cannot write the export: {error}")))
    }

    fn reset(&mut self) -> Result<(), CliError> {
        let file = self.file()?;
        file.set_len(0)
            .and_then(|()| file.seek(SeekFrom::Start(0)).map(|_| ()))
            .map_err(|error| CliError::Invalid(format!("cannot write the export: {error}")))
    }

    /// Puts the file where it was asked for. Nothing is there before this.
    pub(in crate::commands) fn publish(self) -> Result<(), CliError> {
        match self {
            Sink::Beside { target, partial } => {
                let mut partial = match partial {
                    Some(partial) => partial,
                    None => Partial::beside(&target)?,
                };
                partial.writer().sync_all()?;
                partial.publish()
            }
            Sink::Anonymous(mut file) => {
                file.seek(SeekFrom::Start(0))?;
                let mut out = crate::output::stdout_bytes();
                std::io::copy(&mut file, &mut out)?;
                out.flush()?;
                Ok(())
            }
        }
    }
}

/// Why an attempt to fetch the file stopped: writing it here, or the fetch itself.
enum Stopped {
    Writing(Box<CliError>),
    Fetching(Box<CliError>),
}

impl Stopped {
    fn writing(error: CliError) -> Stopped {
        Stopped::Writing(Box::new(error))
    }

    fn fetching(error: CliError) -> Stopped {
        Stopped::Fetching(Box::new(error))
    }
}

// A file that ends short is a network error, which `download` fetches again; one too long is not.
fn fetch(remote: &Remote, id: &str, size: u64, sink: &mut Sink) -> Result<Option<String>, Stopped> {
    let (content_type, mut reader) = remote
        .watched(&file_request(id))
        .map_err(Stopped::fetching)?;
    let mut buffer = vec![0u8; CHUNK];
    let mut held = 0u64;
    loop {
        match reader.read_watching(&mut buffer, interrupt::stop()) {
            Ok(None) => return Ok(None),
            Ok(Some(0)) => break,
            Ok(Some(read)) => {
                held += read as u64;
                if held > size {
                    return Err(Stopped::fetching(CliError::Invalid(format!(
                        "the file is longer than the {size} bytes the export reported"
                    ))));
                }
                sink.write(&buffer[..read]).map_err(Stopped::writing)?;
            }
            Err(error) => {
                return Err(Stopped::fetching(CliError::Core(CoreError::Network(
                    format!("the file stopped arriving: {error}"),
                ))));
            }
        }
    }
    if held != size {
        return Err(Stopped::fetching(CliError::Core(CoreError::Network(
            format!("the file ended after {held} of the {size} bytes the export reported"),
        ))));
    }
    Ok(Some(content_type))
}

/// Fetches the file of the export `id` into `sink`, which must come to exactly `size`, the export's `size_bytes`. A dropped connection, a retryable status or a stream that ends early is fetched again from the start within the retry budget. Answers the file's content type, or `None` when a Ctrl-C stopped it. A failure that another fetch can get past, such as the connection, the budget or writing the file, names the export and the command that fetches it again.
pub(in crate::commands) fn download(
    remote: &Remote,
    id: &str,
    size: u64,
    sink: &mut Sink,
) -> Result<Option<String>, CliError> {
    let mut patience = Patience::new();
    loop {
        let attempt = sink
            .reset()
            .map_err(Stopped::writing)
            .and_then(|()| fetch(remote, id, size, sink));
        let error = match attempt {
            Ok(fetched) => return Ok(fetched),
            Err(Stopped::Writing(error)) => {
                poll::file_not_written(id);
                return Err(*error);
            }
            Err(Stopped::Fetching(error)) => *error,
        };
        let worth_fetching_again = poll::is_retried(&error);
        match patience.wait(error) {
            Ok(wait) => {
                if poll::pause(wait, true) {
                    return Ok(None);
                }
            }
            Err(error) => {
                if worth_fetching_again {
                    poll::file_not_written(id);
                }
                return Err(error);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_beside_the_path_is_made_when_the_download_begins_and_the_probe_leaves_none() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out.csv");
        let mut sink = Sink::open(Some(&target)).unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

        sink.reset().unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        sink.write(b"whole").unwrap();
        drop(sink);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

        let mut sink = Sink::open(Some(&target)).unwrap();
        sink.reset().unwrap();
        sink.write(b"whole").unwrap();
        sink.publish().unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"whole");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_path_that_cannot_be_written_is_refused_when_the_sink_opens() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("none").join("out.csv");
        assert!(Sink::open(Some(&missing)).is_err());
        assert!(Sink::open(Some(dir.path())).is_err());
    }
}
