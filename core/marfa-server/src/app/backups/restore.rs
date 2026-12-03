//! Restoring from a backup: the server reads the manifest and each part it names from where it
//! keeps backups, and hands the archive they make to the restore.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bytes::Bytes;
use futures_util::StreamExt;
use serde_json::{Value, json};

use super::Flagged;
use super::destination::{Destination, Got, Stored, blocking};
use super::parts::{self, Checked, Part};
use super::stock;
use super::wording::{counted, first_ten};
use super::{instance_of, parse};
use crate::app::App;
use crate::app::access::{Caller, Permission};
use crate::app::archive::tar::{BLOCK, END, header, padding};
use crate::app::archive::{self, MANIFEST};
use crate::app::blobs::Kept;
use crate::app::blobs::folder::{Area, Folder};
use crate::app::blobs::restore::{Named, Readable};
use crate::app::faults::HOLD_RESTORE_REFUSED;
use crate::app::refusal::{Code, Refusal, Result};

impl App {
    /// Restores the named backup of `instance`, read by the server itself from where it keeps
    /// backups. From the backup folder, every file the backup names is read from the folder too.
    /// Without `whole`, a file it needs that is held nowhere is left out instead of refusing.
    pub async fn restore_backup(
        self: &Arc<App>,
        caller: &Caller,
        started_at: String,
        instance: &str,
        name: &str,
        whole: bool,
    ) -> Result<Value> {
        caller.require_step_up(Permission::BackupsManage, &started_at)?;
        let attached = self.backup_stores().await?;
        let destination = Destination::required(&attached)?;
        if !instance_of(instance) || parse(name).is_none() {
            return Err(destination.not_found(instance, name));
        }
        // No backup prunes parts while they are read.
        let reading = self.backups.running.lock().await;
        // Flagged before any read, so a backup asked for meanwhile is told a restore runs.
        let restoring = Flagged::begin(&self.backups.restoring);
        if instance == self.instance_id {
            self.faults.hold(HOLD_RESTORE_REFUSED, None).await;
            if self.refused_in(&destination).await?.contains(name) {
                return Err(destination.not_found(instance, name));
            }
        }
        let mut received = self.receive_backup(&destination, instance, name).await?;
        drop(restoring);
        drop(reading);
        if let Destination::Folder(folder) = &destination {
            let reading = self
                .files_to_read(folder, instance, &received, whole)
                .await?;
            let needed = received.manifest.held_files();
            let wanted: Vec<String> = reading
                .iter()
                .map(|named| named.hash.as_str().to_string())
                .filter(|hash| needed.contains(hash))
                .collect();
            let copies = self.copies_in_folder(folder, instance, reading).await?;
            let read: HashSet<&str> = copies
                .iter()
                .map(|(sealed, _)| sealed.hash.as_str())
                .collect();
            let unread: Vec<String> = wanted
                .into_iter()
                .filter(|hash| !read.contains(hash.as_str()))
                .collect();
            if whole && !unread.is_empty() {
                return Err(archive::restore::files_missing(
                    unread,
                    Vec::new(),
                    Some(&Kept::Folder(folder.clone())),
                ));
            }
            received.carried.extend(copies);
        }
        let mut answer = self
            .restore(caller, started_at, received, whole, attached.kept())
            .await?;
        answer["backup"] = json!({ "name": name, "instance_id": instance });
        Ok(answer)
    }

    /// Reads backup `name` of `instance` as one archive: its manifest, then each part it names,
    /// each checked against the hash and size the manifest gives. A part missing or altered
    /// refuses the restore before it writes anything.
    async fn receive_backup(
        &self,
        destination: &Destination,
        instance: &str,
        name: &str,
    ) -> Result<archive::restore::intake::Received> {
        let idle = self.blob_read_idle();
        let read = destination
            .manifest(instance, name, idle)
            .await
            .map_err(|error| destination.unreachable("reading the backup", &error))?;
        let manifest = match read {
            None => return Err(destination.not_found(instance, name)),
            Some((_, Err(why))) => {
                return Err(Refusal::validation(format!(
                    "Nothing was restored: the manifest of the backup {name} from instance \
                     {instance} does not read, because {why}."
                )));
            }
            Some((_, Ok(manifest))) => manifest,
        };
        let stored = destination
            .parts_in(instance)
            .await
            .map_err(|error| destination.unreachable("listing the backup's parts", &error))?;
        let own = instance == self.instance_id;
        let absent = absent_parts(&manifest.parts, &stored);
        if !absent.is_empty() {
            if own {
                for part in &manifest.parts {
                    if stored
                        .get(&part.sha256)
                        .is_some_and(|stored| stored.size != part.size_bytes)
                    {
                        let tag = stored
                            .get(&part.sha256)
                            .and_then(|stored| stored.tag.clone());
                        stock::found_damaged(self, destination, &part.sha256, tag).await;
                    }
                }
            }
            return Err(parts_missing(name, absent));
        }
        let head = serde_json::to_vec(&manifest.archive)
            .map_err(|_| Refusal::internal("a backup's archive manifest did not print"))?;
        let entry = |size: u64| BLOCK as u64 + size + padding(size) as u64;
        let mut total = entry(head.len() as u64) + END.len() as u64;
        for run in runs(&manifest.parts) {
            total += entry(run.iter().map(|part| part.size_bytes).sum());
        }
        let mut assembly = Assembly {
            receiving: Some(self.begin_restore(Some(total)).await?),
            refused: None,
        };
        let result = async {
            assembly.header(MANIFEST, head.len() as u64).await?;
            let length = head.len() as u64;
            assembly.push(Bytes::from(head)).await;
            assembly.pad(length).await;
            for run in runs(&manifest.parts) {
                let size = run.iter().map(|part| part.size_bytes).sum();
                assembly.header(&run[0].entry, size).await?;
                for part in run {
                    let named = parts::name_of(&part.sha256);
                    let got = destination
                        .get(Area::Parts, instance, &named, idle)
                        .await
                        .map_err(|error| {
                            destination.unreachable("reading a part of the backup", &error)
                        })?;
                    let Some(Got { tag, mut bytes, .. }) = got else {
                        return Err(parts_missing(name, vec![named]));
                    };
                    let mut checked = Checked::default();
                    let mut over = false;
                    while let Some(chunk) = bytes.next().await {
                        let chunk = chunk.map_err(|error| {
                            destination.unreachable("reading a part of the backup", &error)
                        })?;
                        checked.update(&chunk);
                        if checked.size() > part.size_bytes {
                            over = true;
                            break;
                        }
                        assembly.push(chunk).await;
                    }
                    if over || !checked.matches(part) {
                        if own {
                            stock::found_damaged(self, destination, &part.sha256, tag).await;
                        }
                        return Err(parts_missing(name, vec![named]));
                    }
                    if let Some(refused) = assembly.refused.take() {
                        return Err(refused);
                    }
                }
                assembly.pad(size).await;
            }
            assembly.push(Bytes::from_static(&END)).await;
            Ok(())
        }
        .await;
        match result {
            Ok(()) => assembly.finish().await,
            Err(refused) => {
                assembly.abandon().await;
                Err(refused)
            }
        }
    }

    /// The files a folder restore reads; with `whole`, refuses before any read where the folder
    /// lacks one it needs.
    async fn files_to_read(
        &self,
        folder: &Arc<Folder>,
        instance: &str,
        received: &archive::restore::intake::Received,
        whole: bool,
    ) -> Result<Vec<Named>> {
        let needed = received.manifest.held_files();
        let (mut reading, mut lacking) = (Vec::new(), Vec::new());
        for named in received.absent() {
            match self.readable(&named.hash).await? {
                Readable::Whole => continue,
                Readable::Silent => {
                    return Err(Refusal::new(
                        Code::BlobStoreUnavailable,
                        format!(
                            "A store did not answer whether it holds the file {}; try again.",
                            named.hash.as_str()
                        ),
                    ));
                }
                Readable::Nowhere => {}
            }
            let (looked, instance, hash) =
                (folder.clone(), instance.to_string(), named.hash.clone());
            let size = blocking(move || looked.copy_size(&instance, &hash))
                .await
                .map_err(|error| {
                    Destination::Folder(folder.clone()).unreachable("looking for the files", &error)
                })?;
            match (size, named.size_bytes) {
                (Some(found), Some(size)) if found != size => {}
                (Some(_), _) => {
                    reading.push(named);
                    continue;
                }
                (None, _) => {}
            }
            if needed.contains(named.hash.as_str()) {
                lacking.push(named.hash.as_str().to_string());
            }
        }
        if whole && !lacking.is_empty() {
            return Err(archive::restore::files_missing(
                lacking,
                Vec::new(),
                Some(&Kept::Folder(folder.clone())),
            ));
        }
        Ok(reading)
    }
}

/// Refuses a restore of backup `name` for the parts in `missing`, missing or altered where
/// backups go.
fn parts_missing(name: &str, missing: Vec<String>) -> Refusal {
    let shown = first_ten(&missing);
    let count = counted(missing.len(), "part", "parts");
    Refusal::new(
        Code::BackupPartsMissing,
        format!(
            "Nothing was restored: the backup {name} names {count} that {} missing where \
             backups go, or that no longer {} what the backup recorded: {shown}. Restore \
             another backup.",
            if missing.len() == 1 { "is" } else { "are" },
            if missing.len() == 1 { "holds" } else { "hold" },
        ),
    )
    .with_detail("missing_parts", missing)
}

fn runs(parts: &[Part]) -> Vec<&[Part]> {
    parts.chunk_by(|a, b| a.entry == b.entry).collect()
}

/// The archive a backup's parts make, handed to a restore's reader as it is read. Once the reader
/// refuses, the rest of a part is read only to check it.
struct Assembly {
    receiving: Option<archive::restore::Receiving>,
    refused: Option<Refusal>,
}

impl Assembly {
    async fn push(&mut self, bytes: Bytes) {
        if self.refused.is_some() {
            return;
        }
        if let Some(receiving) = self.receiving.as_mut()
            && let Err(refused) = receiving.push(bytes).await
        {
            self.receiving = None;
            self.refused = Some(refused);
        }
    }

    async fn header(&mut self, entry: &str, size: u64) -> Result<()> {
        let block = header(entry, size, 0)
            .ok_or_else(|| Refusal::internal("a backup's entry name does not fit a header"))?;
        self.push(Bytes::copy_from_slice(&block)).await;
        Ok(())
    }

    async fn pad(&mut self, size: u64) {
        let fill = padding(size);
        if fill > 0 {
            self.push(Bytes::from(vec![0u8; fill])).await;
        }
    }

    async fn abandon(mut self) {
        if let Some(receiving) = self.receiving.take() {
            receiving.abandon().await;
        }
    }

    async fn finish(mut self) -> Result<archive::restore::intake::Received> {
        if let Some(refused) = self.refused.take() {
            return Err(refused);
        }
        match self.receiving.take() {
            Some(receiving) => receiving.finish().await,
            None => Err(Refusal::internal("a restore's reader ended early")),
        }
    }
}

/// The parts `named` names that `present` does not hold at the size named.
fn absent_parts(named: &[Part], present: &HashMap<String, Stored>) -> Vec<String> {
    let mut absent: Vec<String> = named
        .iter()
        .filter(|part| present.get(&part.sha256).map(|stored| stored.size) != Some(part.size_bytes))
        .map(|part| parts::name_of(&part.sha256))
        .collect();
    absent.sort();
    absent.dedup();
    absent
}
