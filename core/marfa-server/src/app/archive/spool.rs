//! A gzip line file cut into segments that end on a line, each cut held to the disk reserve.

use std::io::Write;

use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha256};

use crate::app::blobs::files::{CHUNK, FolderFile};
use crate::app::blobs::{Room, Scratch, no_working_file};
use crate::app::refusal::Result;

const SEGMENT_BYTES: usize = 1024 * 1024;

pub struct Lines<N> {
    scratch: Scratch,
    room: Room,
    file: FolderFile,
    // What it holds is written only by `spill`, so an archive that is given up writes nothing more.
    encoder: GzEncoder<Vec<u8>>,
    digest: Sha256,
    written: u64,
    segments: Vec<(u64, N)>,
    open: N,
    pending: usize,
    pub lines: u64,
}

impl<N: Default> Lines<N> {
    pub fn new(scratch: Scratch, room: Room) -> Lines<N> {
        Lines {
            file: scratch.file(),
            scratch,
            room,
            encoder: GzEncoder::new(Vec::new(), Compression::default()),
            digest: Sha256::new(),
            written: 0,
            segments: Vec::new(),
            open: N::default(),
            pending: 0,
            lines: 0,
        }
    }

    pub fn push(&mut self, line: &str, need: impl FnOnce(&mut N)) -> Result<()> {
        self.encoder
            .write_all(line.as_bytes())
            .and_then(|()| self.encoder.write_all(b"\n"))
            .map_err(no_working_file)?;
        if self.encoder.get_ref().len() >= CHUNK {
            self.spill()?;
        }
        need(&mut self.open);
        self.pending += line.len() + 1;
        self.lines += 1;
        if self.pending >= SEGMENT_BYTES {
            self.cut()?;
        }
        Ok(())
    }

    fn spill(&mut self) -> Result<()> {
        let bytes = std::mem::take(self.encoder.get_mut());
        self.digest.update(&bytes);
        self.written += bytes.len() as u64;
        self.file.append(bytes).map_err(no_working_file)
    }

    fn cut(&mut self) -> Result<()> {
        self.encoder.flush().map_err(no_working_file)?;
        self.spill()?;
        self.room.check()?;
        let open = std::mem::take(&mut self.open);
        self.segments.push((self.written, open));
        self.pending = 0;
        Ok(())
    }

    pub fn finish(mut self) -> Result<Spooled<N>> {
        if self.pending > 0 || self.segments.is_empty() {
            self.cut()?;
        }
        self.encoder.try_finish().map_err(no_working_file)?;
        self.spill()?;
        if let Some(last) = self.segments.last_mut() {
            last.0 = self.written;
        }
        Ok(Spooled {
            scratch: self.scratch,
            size: self.written,
            sha256: hex::encode(self.digest.finalize()),
            segments: self.segments,
            lines: self.lines,
        })
    }
}

pub struct Spooled<N> {
    scratch: Scratch,
    pub size: u64,
    pub sha256: String,
    pub segments: Vec<(u64, N)>,
    pub lines: u64,
}

impl<N> Spooled<N> {
    pub fn file(&self) -> FolderFile {
        self.scratch.file()
    }

    pub fn sealed(self) -> Sealed {
        Sealed {
            scratch: self.scratch,
            size: self.size,
            sha256: self.sha256,
            lines: self.lines,
        }
    }
}

pub struct Sealed {
    scratch: Scratch,
    pub size: u64,
    pub sha256: String,
    pub lines: u64,
}

impl Sealed {
    pub fn file(&self) -> FolderFile {
        self.scratch.file()
    }
}

#[cfg(test)]
mod tests {
    use flate2::read::MultiGzDecoder;

    use std::io::{self, Read as _};
    use std::sync::Arc;

    use super::*;
    use crate::app::blobs::disk::{Disk, Place};
    use crate::app::blobs::files::Files;
    use crate::app::faults::Faults;
    use crate::app::refusal::Code;

    fn scratch(dir: &std::path::Path) -> Scratch {
        Scratch::at(dir.join("spool")).unwrap()
    }

    fn room(dir: &std::path::Path, faults: Arc<Faults>, reserve: u64) -> Room {
        let root = dir.join("blobs");
        let disk = Disk::unmounted("disk".into(), root, Place::Blobs);
        Room::new(faults, Files::from(Arc::new(disk)), reserve)
    }

    fn unreserved(dir: &std::path::Path) -> Room {
        room(dir, Arc::default(), 0)
    }

    #[test]
    fn segments_end_on_lines_and_the_file_reads_back_whole() {
        let dir = tempfile::tempdir().unwrap();
        let mut lines: Lines<Vec<usize>> = Lines::new(scratch(dir.path()), unreserved(dir.path()));
        let long = "x".repeat(400 * 1024);
        for at in 0..7 {
            lines
                .push(&format!("{at}{long}"), |need| need.push(at))
                .unwrap();
        }
        let spooled = lines.finish().unwrap();
        assert_eq!(spooled.lines, 7);
        assert!(spooled.segments.len() >= 2);
        assert_eq!(spooled.segments.last().unwrap().0, spooled.size);
        let needs: Vec<usize> = spooled
            .segments
            .iter()
            .flat_map(|(_, n)| n.clone())
            .collect();
        assert_eq!(needs, (0..7).collect::<Vec<_>>());
        let mut whole = String::new();
        MultiGzDecoder::new(spooled.file())
            .read_to_string(&mut whole)
            .unwrap();
        assert_eq!(whole.lines().count(), 7);
        assert!(whole.ends_with('\n'));
    }

    #[test]
    fn the_same_lines_spool_to_the_same_bytes_and_their_hash_is_the_files() {
        let dir = tempfile::tempdir().unwrap();
        let spool = |name: &str| {
            let mut lines: Lines<()> = Lines::new(
                Scratch::at(dir.path().join(name)).unwrap(),
                unreserved(dir.path()),
            );
            for at in 0..3000 {
                lines
                    .push(
                        &format!("{{\"line\":{at},\"pad\":\"{}\"}}", "y".repeat(900)),
                        |_| (),
                    )
                    .unwrap();
            }
            lines.finish().unwrap().sealed()
        };
        let (first, second) = (spool("first"), spool("second"));
        let mut bytes = Vec::new();
        first.file().read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes.len() as u64, first.size);
        assert_eq!(first.sha256, hex::encode(Sha256::digest(&bytes)));
        assert_eq!((first.sha256, first.size), (second.sha256, second.size));
        assert_eq!(first.lines, 3000);
    }

    #[test]
    fn the_file_goes_with_the_spool() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("spool");
        let lines: Lines<()> =
            Lines::new(Scratch::at(path.clone()).unwrap(), unreserved(dir.path()));
        let spooled = lines.finish().unwrap();
        assert!(path.exists());
        drop(spooled);
        assert!(!path.exists());
    }

    #[test]
    fn a_segment_cut_below_the_reserve_is_refused_507_naming_both() {
        let dir = tempfile::tempdir().unwrap();
        let faults = Arc::new(Faults::default());
        let mut lines: Lines<()> =
            Lines::new(scratch(dir.path()), room(dir.path(), faults.clone(), 4096));
        let long = "x".repeat(SEGMENT_BYTES);
        lines.push(&long, |_| ()).unwrap();
        faults.set("free:blobs", Some("4095")).unwrap();
        let refused = lines.push(&long, |_| ()).unwrap_err();
        assert_eq!(refused.code, Code::InsufficientStorage);
        let details = refused.details.unwrap();
        assert_eq!(details["reserve_bytes"], 4096);
        assert_eq!(details["available_bytes"], 4095);
    }

    #[test]
    fn a_full_volume_is_507_and_a_folder_that_takes_no_file_503() {
        let full = no_working_file(io::ErrorKind::StorageFull.into());
        assert_eq!(full.code, Code::InsufficientStorage);
        let other = no_working_file(io::ErrorKind::TimedOut.into());
        assert_eq!(other.code, Code::BlobStoreUnavailable);
    }
}
