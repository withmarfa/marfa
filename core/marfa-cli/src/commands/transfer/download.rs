//! Fetches a finished export's file, as many times as it takes within the retry budget, and keeps it only when it is whole.

use std::fs::{File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use marfa_core::CoreError;

use super::super::owner_file::Partial;
use super::super::transfers::file_request;
use super::poll::{self, Patience};
use crate::error::CliError;
use crate::interrupt;
use crate::remote::Remote;

const CHUNK: usize = 64 * 1024;

pub(in crate::commands) enum Sink {
    Beside(Partial),
    Anonymous(File),
}

impl Sink {
    /// Opens where the file is held until it is whole, so a path that cannot be written is refused before anything is sent.
    pub(in crate::commands) fn open(output: Option<&Path>) -> Result<Sink, CliError> {
        if let Some(path) = output {
            if path.is_dir() {
                return Err(CliError::Invalid(format!(
                    "cannot write {}: it is a directory",
                    path.display()
                )));
            }
            return Ok(Sink::Beside(Partial::beside(path)?));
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

    fn file(&mut self) -> &mut File {
        match self {
            Sink::Beside(partial) => partial.writer(),
            Sink::Anonymous(file) => file,
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), CliError> {
        self.file()
            .write_all(bytes)
            .map_err(|error| CliError::Invalid(format!("cannot write the export: {error}")))
    }

    /// Empties the file, so a fetch from the start leaves nothing of an earlier one.
    fn reset(&mut self) -> Result<(), CliError> {
        let file = self.file();
        file.set_len(0)
            .and_then(|()| file.seek(SeekFrom::Start(0)).map(|_| ()))
            .map_err(|error| CliError::Invalid(format!("cannot write the export: {error}")))
    }

    /// Puts the file where it was asked for. Nothing is there before this.
    pub(in crate::commands) fn publish(self) -> Result<(), CliError> {
        match self {
            Sink::Beside(mut partial) => {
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

enum Attempt {
    /// The file did not arrive whole; fetching it again may.
    Dropped(CliError),
    /// Nothing a second fetch would change.
    Refused(CliError),
}

/// One fetch from the start: answers the content type of a whole file, or `None` once a Ctrl-C stopped it, at once even while the server is silent.
fn fetch(remote: &Remote, id: &str, size: u64, sink: &mut Sink) -> Result<Option<String>, Attempt> {
    let (content_type, mut reader) = remote
        .watched(&file_request(id))
        .map_err(Attempt::Dropped)?;
    let mut buffer = vec![0u8; CHUNK];
    let mut held = 0u64;
    loop {
        match reader.read_watching(&mut buffer, interrupt::stop()) {
            Ok(None) => return Ok(None),
            Ok(Some(0)) => break,
            Ok(Some(read)) => {
                held += read as u64;
                if held > size {
                    return Err(Attempt::Refused(CliError::Invalid(format!(
                        "the file is longer than the {size} bytes the export reported"
                    ))));
                }
                sink.write(&buffer[..read]).map_err(Attempt::Refused)?;
            }
            Err(error) => {
                return Err(Attempt::Dropped(CliError::Core(CoreError::Network(
                    format!("the file stopped arriving: {error}"),
                ))));
            }
        }
    }
    if held != size {
        return Err(Attempt::Dropped(CliError::Core(CoreError::Network(
            format!("the file ended after {held} of the {size} bytes the export reported"),
        ))));
    }
    Ok(Some(content_type))
}

/// Fetches the file of the export `id` into `sink`, which must come to exactly `size` bytes, the export's `size_bytes`. A dropped connection, a retryable status or a stream that ends early is fetched again from the start within the retry budget. Answers the file's content type, or `None` when a Ctrl-C stopped it. A failure names the export and the command that fetches it again.
pub(in crate::commands) fn download(
    remote: &Remote,
    id: &str,
    size: u64,
    sink: &mut Sink,
) -> Result<Option<String>, CliError> {
    let mut patience = Patience::new();
    loop {
        sink.reset()?;
        let error = match fetch(remote, id, size, sink) {
            Ok(fetched) => return Ok(fetched),
            Err(Attempt::Refused(error)) => {
                poll::file_not_written(id);
                return Err(error);
            }
            Err(Attempt::Dropped(error)) => error,
        };
        match patience.wait(error) {
            Ok(wait) => {
                if poll::pause(wait, true) {
                    return Ok(None);
                }
            }
            Err(error) => {
                poll::file_not_written(id);
                return Err(error);
            }
        }
    }
}
