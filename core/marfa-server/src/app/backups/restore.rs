use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bytes::Bytes;
use futures_util::StreamExt;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::Flagged;
use super::destination::{Destination, Got, Stored, on_folder};
use super::parts::{self, Checked, Manifest, Part};
use super::stock;
use super::wording::{counted, first_ten};
use super::{instance_of, parse};
use crate::app::App;
use crate::app::access::{Caller, Permission};
use crate::app::archive::restore::{Confirmed, Restoring, intake};
use crate::app::archive::tar::{BLOCK, END, header, padding};
use crate::app::archive::{self, FILES, INSTANCE, MANIFEST};
use crate::app::blobs::Kept;
use crate::app::blobs::folder::{Area, Folder};
use crate::app::blobs::restore::{Named, Readable};
use crate::app::catalog::{self, Snapshot};
use crate::app::faults::HOLD_RESTORE_REFUSED;
use crate::app::mcp::confirm;
use crate::app::mcp::guard::Guard;
use crate::app::refusal::{Code, Refusal, Result};

/// What a restore of one backup would read, as a preview shows it before anything is read whole.
pub struct BackupPreview {
    pub instance_id: String,
    pub name: String,
    pub archive: Map<String, Value>,
    pub size_bytes: u64,
    pub previous_instance: Option<Value>,
    /// `None` where backups go to an object store, which is asked only as a restore places files.
    pub missing_files: Option<Vec<String>>,
    /// The types and edge types whose definition here a restore would keep instead of the backup's.
    pub types_kept: Vec<String>,
    pub edge_types_kept: Vec<String>,
    manifest_digest: String,
}

impl BackupPreview {
    pub fn digest(&self, whole: bool) -> String {
        let left_out = if whole {
            None
        } else {
            self.missing_files.as_deref()
        };
        restore_digest(&self.manifest_digest, whole, left_out)
    }
}

/// What a confirmation of a restore names: one backup of one instance.
pub fn restore_target(instance: &str, name: &str) -> String {
    confirm::ids_digest(&[format!("backup {instance}/{name}")])
}

fn manifest_digest(manifest: &Manifest) -> Result<String> {
    Ok(hex::encode(Sha256::digest(manifest.to_bytes()?)))
}

fn restore_digest(manifest_digest: &str, whole: bool, left_out: Option<&[String]>) -> String {
    let mut bound = format!("{manifest_digest}\nwhole={whole}");
    if let Some(left_out) = left_out {
        bound.push_str("\nleft_out=");
        bound.push_str(&left_out.join(","));
    }
    hex::encode(Sha256::digest(bound.as_bytes()))
}

impl App {
    pub async fn restore_backup(
        self: &Arc<App>,
        caller: &Caller,
        started_at: String,
        instance: &str,
        name: &str,
        whole: bool,
        guard: Option<Guard>,
    ) -> Result<Restoring> {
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
        let (_, manifest) = self
            .read_backup_manifest(&destination, instance, name)
            .await?;
        let left_out = match (&guard, &destination) {
            (Some(_), Destination::Folder(folder)) if !whole => Some(
                self.lacking_in_folder(folder, &destination, instance, name, &manifest)
                    .await?,
            ),
            _ => None,
        };
        let confirmed = match guard {
            None => None,
            Some(guard) => {
                let digest =
                    restore_digest(&manifest_digest(&manifest)?, whole, left_out.as_deref());
                let (peeked, looked, now) = (guard.clone(), digest.clone(), self.clock.instant());
                let halt = self
                    .db
                    .read(move |tx| peeked.peek_at(tx, now, Some(&looked)))
                    .await?;
                if let Some(halt) = halt {
                    return Ok(Restoring::Halted(halt));
                }
                Some(Confirmed { guard, digest })
            }
        };
        let mut received = self
            .receive_backup(&destination, instance, name, &manifest)
            .await?;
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
        let restored = self
            .restore(
                caller,
                started_at,
                received,
                whole,
                attached.kept(),
                confirmed,
            )
            .await?;
        Ok(match restored {
            Restoring::Done(mut answer) => {
                answer["backup"] = json!({ "name": name, "instance_id": instance });
                Restoring::Done(answer)
            }
            halted => halted,
        })
    }

    /// Refuses as the restore would where a part is missing, without reading the backup whole.
    pub async fn backup_restore_preview(
        self: &Arc<App>,
        caller: &Caller,
        started_at: &str,
        instance: &str,
        name: &str,
    ) -> Result<BackupPreview> {
        caller.require_step_up(Permission::BackupsManage, started_at)?;
        let attached = self.backup_stores().await?;
        let destination = Destination::required(&attached)?;
        if !instance_of(instance) || parse(name).is_none() {
            return Err(destination.not_found(instance, name));
        }
        if instance == self.instance_id && self.refused_in(&destination).await?.contains(name) {
            return Err(destination.not_found(instance, name));
        }
        let (length, manifest) = self
            .read_backup_manifest(&destination, instance, name)
            .await?;
        self.check_parts(&destination, instance, name, &manifest)
            .await?;
        let missing_files = match &destination {
            Destination::Folder(folder) => Some(
                self.lacking_in_folder(folder, &destination, instance, name, &manifest)
                    .await?,
            ),
            Destination::Bucket(_) => None,
        };
        let (types_kept, edge_types_kept) = self
            .definitions_kept(&destination, instance, name, &manifest)
            .await?;
        let previous_instance = manifest
            .archive
            .get("instance_id")
            .and_then(Value::as_str)
            .filter(|id| *id != self.instance_id)
            .map(|id| archive::restore::previous_instance(attached.kept(), id));
        Ok(BackupPreview {
            instance_id: instance.to_string(),
            name: name.to_string(),
            size_bytes: manifest.size(length),
            manifest_digest: manifest_digest(&manifest)?,
            archive: manifest.archive,
            previous_instance,
            missing_files,
            types_kept,
            edge_types_kept,
        })
    }

    async fn definitions_kept(
        &self,
        destination: &Destination,
        instance: &str,
        name: &str,
        manifest: &Manifest,
    ) -> Result<(Vec<String>, Vec<String>)> {
        let Some(part) = manifest.parts.iter().find(|part| part.entry == INSTANCE) else {
            return Err(Refusal::internal("a read manifest names no instance part"));
        };
        let named = parts::name_of(&part.sha256);
        let reading = "reading the backup's registrations";
        let got = destination
            .get(Area::Parts, instance, &named, self.blob_read_idle())
            .await;
        let Some(Got { mut bytes, .. }) = destination.told(reading, got).await? else {
            return Err(parts_missing(name, vec![named]));
        };
        let mut checked = Checked::default();
        let mut held = Vec::new();
        while let Some(chunk) = bytes.next().await {
            let chunk = destination.told(reading, chunk).await?;
            checked.update(&chunk);
            if checked.size() > part.size_bytes {
                break;
            }
            held.push(chunk);
        }
        if !checked.matches(part) {
            return Err(parts_missing(name, vec![named]));
        }
        let archive = serde_json::to_vec(&manifest.archive)
            .map_err(|_| Refusal::internal("a backup's archive manifest did not print"))?;
        let (cache, line_cap) = (self.catalog_handle(), self.archive_line_cap());
        let committed = self
            .db
            .read(move |tx| catalog::current(&cache, tx, Snapshot::Committed))
            .await?;
        tokio::task::spawn_blocking(move || intake::kept(committed, line_cap, &archive, &held))
            .await
            .map_err(|_| Refusal::internal("a backup's registrations were not read"))?
    }

    async fn read_backup_manifest(
        &self,
        destination: &Destination,
        instance: &str,
        name: &str,
    ) -> Result<(u64, Manifest)> {
        let read = destination
            .manifest(instance, name, self.blob_read_idle())
            .await;
        match destination.told("reading the backup", read).await? {
            None => Err(destination.not_found(instance, name)),
            Some((_, Err(why))) => Err(Refusal::validation(format!(
                "Nothing was restored: the manifest of the backup {name} from instance \
                 {instance} does not read, because {why}."
            ))),
            Some((length, Ok(manifest))) => Ok((length, manifest)),
        }
    }

    /// Refuses a backup whose parts are missing or held at another size than the manifest's.
    async fn check_parts(
        &self,
        destination: &Destination,
        instance: &str,
        name: &str,
        manifest: &Manifest,
    ) -> Result<()> {
        let stored = destination.parts_in(instance).await;
        let stored = destination
            .told("listing the backup's parts", stored)
            .await?;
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
        Ok(())
    }

    /// Reads backup `name` of `instance` as one archive: its manifest, then each part it names,
    /// each checked against the hash and size the manifest gives. A part missing or altered
    /// refuses the restore before it writes anything.
    async fn receive_backup(
        &self,
        destination: &Destination,
        instance: &str,
        name: &str,
        manifest: &Manifest,
    ) -> Result<archive::restore::intake::Received> {
        let idle = self.blob_read_idle();
        let own = instance == self.instance_id;
        self.check_parts(destination, instance, name, manifest)
            .await?;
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
                    let got = destination.get(Area::Parts, instance, &named, idle).await;
                    let reading = "reading a part of the backup";
                    let Some(Got { tag, mut bytes, .. }) = destination.told(reading, got).await?
                    else {
                        return Err(parts_missing(name, vec![named]));
                    };
                    let mut checked = Checked::default();
                    let mut over = false;
                    while let Some(chunk) = bytes.next().await {
                        let chunk = destination.told(reading, chunk).await?;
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

    async fn files_to_read(
        &self,
        folder: &Arc<Folder>,
        instance: &str,
        received: &archive::restore::intake::Received,
        whole: bool,
    ) -> Result<Vec<Named>> {
        let needed = received.manifest.held_files();
        let (reading, lacking) = self
            .folder_lacks(folder, instance, received.absent(), &needed)
            .await?;
        if whole && !lacking.is_empty() {
            return Err(archive::restore::files_missing(
                lacking,
                Vec::new(),
                Some(&Kept::Folder(folder.clone())),
            ));
        }
        Ok(reading)
    }

    /// The files of `manifest`'s files part a whole restore needs and the folder cannot give.
    async fn lacking_in_folder(
        &self,
        folder: &Arc<Folder>,
        destination: &Destination,
        instance: &str,
        name: &str,
        manifest: &Manifest,
    ) -> Result<Vec<String>> {
        let reading = "reading the backup's files";
        let Some(part) = manifest.parts.iter().find(|part| part.entry == FILES) else {
            return Err(Refusal::internal("a read manifest names no files part"));
        };
        let named = parts::name_of(&part.sha256);
        let got = destination
            .get(Area::Parts, instance, &named, self.blob_read_idle())
            .await;
        let listed = match destination.told(reading, got).await? {
            Some(got) => {
                let listed = parts::files_listed(part, got.bytes).await;
                destination.told(reading, listed).await?
            }
            None => None,
        };
        let Some(lines) = listed else {
            return Err(parts_missing(name, vec![named]));
        };
        let needed: HashSet<String> = lines
            .iter()
            .filter(|line| line.held)
            .map(|line| line.hash.as_str().to_string())
            .collect();
        let absent = lines
            .into_iter()
            .map(|line| Named {
                hash: line.hash,
                mime_type: None,
                size_bytes: line.size_bytes,
            })
            .collect();
        let (_, mut lacking) = self.folder_lacks(folder, instance, absent, &needed).await?;
        lacking.sort();
        lacking.dedup();
        Ok(lacking)
    }

    /// The files to read from the folder, and the hashes of those `needed` that it lacks.
    async fn folder_lacks(
        &self,
        folder: &Arc<Folder>,
        instance: &str,
        absent: Vec<Named>,
        needed: &HashSet<String>,
    ) -> Result<(Vec<Named>, Vec<String>)> {
        let (mut reading, mut lacking) = (Vec::new(), Vec::new());
        for named in absent {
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
            let (instance, hash) = (instance.to_string(), named.hash.clone());
            let size = on_folder(folder, move |folder| folder.copy_size(&instance, &hash)).await;
            let size = Destination::Folder(folder.clone())
                .told("looking for the files", size)
                .await?;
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
        Ok((reading, lacking))
    }
}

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

/// Once the reader refuses, the rest of a part is read only to check it.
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
