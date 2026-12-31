//! Backups in this instance's folder that the database never recorded, never deleted.

use std::collections::{HashMap, HashSet};

use rusqlite::{OptionalExtension, Transaction, params};

use super::destination::Destination;
use super::parts::{self, files_named};
use super::records::{OMISSIONS, last_thinned, refused};
use super::{Listing, parse};
use crate::app::App;
use crate::app::archive::FILES;
use crate::app::blobs::folder::Area;
use crate::app::blobs::{Hash, unavailable};
use crate::app::clock::Stamp;
use crate::app::refusal::Result;
use crate::db::Write;

const PAGE: usize = 5_000;

struct Found {
    seq: i64,
    name: String,
    files_read: bool,
    omissions: i64,
}

fn found(tx: &Transaction<'_>, store: &str) -> Result<Vec<Found>> {
    Ok(tx
        .prepare_cached(
            "SELECT seq, name, files_read, omissions FROM found_backups WHERE store_id = ?1",
        )?
        .query_map([store], |row| {
            Ok(Found {
                seq: row.get(0)?,
                name: row.get(1)?,
                files_read: row.get(2)?,
                omissions: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn recorded(tx: &Transaction<'_>, store: &str, name: &str) -> Result<bool> {
    Ok(tx
        .prepare_cached("SELECT 1 FROM found_backups WHERE store_id = ?1 AND name = ?2")?
        .exists(params![store, name])?)
}

pub fn names(tx: &Transaction<'_>, store: &str, hash: &str) -> Result<bool> {
    Ok(tx
        .prepare_cached(
            "SELECT 1 FROM found_backup_files f JOIN found_backups b ON b.seq = f.seq \
             WHERE b.store_id = ?1 AND f.hash = ?2",
        )?
        .exists(params![store, hash])?)
}

/// The parts are recorded with the backup in one write, so a found backup holds them all from the start.
pub(super) fn parts_held(
    tx: &Transaction<'_>,
    store: &str,
) -> Result<HashMap<String, Vec<String>>> {
    let mut parts = tx.prepare_cached("SELECT sha256 FROM found_backup_parts WHERE seq = ?1")?;
    let mut held = HashMap::new();
    for backup in found(tx, store)? {
        let named = parts
            .query_map([backup.seq], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        held.insert(backup.name, named);
    }
    Ok(held)
}

pub(super) fn named_in(tx: &Transaction<'_>, store: &str) -> Result<Vec<(i64, String)>> {
    Ok(tx
        .prepare_cached("SELECT seq, name FROM found_backups WHERE store_id = ?1 ORDER BY seq")?
        .query_map([store], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(super) fn files_in(tx: &Transaction<'_>, store: &str) -> Result<Vec<String>> {
    Ok(tx
        .prepare_cached(
            "SELECT DISTINCT f.hash FROM found_backup_files f JOIN found_backups b \
             ON b.seq = f.seq WHERE b.store_id = ?1",
        )?
        .query_map([store], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(super) fn forget_store(tx: &Transaction<'_>, store: &str) -> Result<usize> {
    for table in ["found_backup_files", "found_backup_parts"] {
        tx.prepare_cached(&format!(
            "DELETE FROM {table} WHERE seq IN (SELECT seq FROM found_backups WHERE store_id = ?1)"
        ))?
        .execute([store])?;
    }
    Ok(tx
        .prepare_cached("DELETE FROM found_backups WHERE store_id = ?1")?
        .execute([store])?)
}

fn forget(tx: &Transaction<'_>, seq: i64) -> Result<()> {
    tx.prepare_cached("DELETE FROM found_backup_files WHERE seq = ?1")?
        .execute([seq])?;
    tx.prepare_cached("DELETE FROM found_backup_parts WHERE seq = ?1")?
        .execute([seq])?;
    tx.prepare_cached("DELETE FROM found_backups WHERE seq = ?1")?
        .execute([seq])?;
    Ok(())
}

pub(super) fn settle(
    tx: &Transaction<'_>,
    store: &str,
    listed: &HashSet<String>,
    at: Option<Stamp>,
) -> Result<()> {
    let listing = Listing::of(listed);
    let mut counted =
        tx.prepare_cached("UPDATE found_backups SET omissions = ?2 WHERE seq = ?1")?;
    for backup in found(tx, store)? {
        if listed.contains(&backup.name) {
            if backup.omissions > 0 {
                counted.execute(params![backup.seq, 0])?;
            }
            continue;
        }
        let omissions = backup.omissions.saturating_add(1);
        if omissions >= OMISSIONS && at.is_some_and(|at| listing.would_thin(&backup.name, at)) {
            forget(tx, backup.seq)?;
        } else {
            counted.execute(params![backup.seq, omissions])?;
        }
    }
    Ok(())
}

fn begin(tx: &Transaction<'_>, store: &str, name: &str, parts: &[String]) -> Result<i64> {
    tx.prepare_cached(
        "INSERT INTO found_backups (store_id, name) VALUES (?1, ?2) \
         ON CONFLICT (store_id, name) DO NOTHING",
    )?
    .execute(params![store, name])?;
    let seq: i64 = tx
        .prepare_cached("SELECT seq FROM found_backups WHERE store_id = ?1 AND name = ?2")?
        .query_row(params![store, name], |row| row.get(0))
        .optional()?
        .ok_or_else(|| crate::app::refusal::Refusal::internal("a found backup was not kept"))?;
    let mut held = tx.prepare_cached(
        "INSERT INTO found_backup_parts (seq, sha256) VALUES (?1, ?2) \
         ON CONFLICT (seq, sha256) DO NOTHING",
    )?;
    for sha256 in parts {
        held.execute(params![seq, sha256])?;
    }
    Ok(seq)
}

fn hold(tx: &Transaction<'_>, seq: i64, files: &[Hash]) -> Result<()> {
    let mut held = tx.prepare_cached(
        "INSERT INTO found_backup_files (seq, hash) VALUES (?1, ?2) \
         ON CONFLICT (seq, hash) DO NOTHING",
    )?;
    for hash in files {
        held.execute(params![seq, hash.as_str()])?;
    }
    Ok(())
}

/// Records every part and file the found backup `name` names, the files a page per write, and
/// only then that its files are read, so an interrupted read is read again. A manifest that does
/// not read names none.
async fn read(app: &App, destination: &Destination, name: &str) -> Result<()> {
    let reading = "reading a backup this instance did not record";
    let own = &app.instance_id;
    let read = destination.manifest(own, name, app.blobs.check()).await;
    let (files, referenced) = match destination.told(reading, read).await? {
        None => return Ok(()),
        Some((_, Err(why))) => {
            tracing::warn!(backup = %name, %why, "A backup in this instance's folder does not read");
            (Vec::new(), Vec::new())
        }
        Some((_, Ok(manifest))) => {
            let referenced: Vec<String> = manifest.referenced().map(str::to_string).collect();
            let Some(part) = manifest.parts.iter().find(|part| part.entry == FILES) else {
                return Err(crate::app::refusal::Refusal::internal(
                    "a read manifest names no files part",
                ));
            };
            let got = destination
                .get(
                    Area::Parts,
                    own,
                    &parts::name_of(&part.sha256),
                    app.blobs.check(),
                )
                .await;
            let named = match destination.told(reading, got).await? {
                Some(got) => {
                    let named = files_named(part, got.bytes).await;
                    destination.told(reading, named).await?
                }
                None => None,
            };
            let files = named.unwrap_or_else(|| {
                tracing::warn!(backup = %name, "A backup in this instance's folder lacks its files part");
                Vec::new()
            });
            (files, referenced)
        }
    };
    let (store, named) = (destination.id().to_string(), name.to_string());
    let seq = app
        .db
        .write(Write::own(), move |tx| {
            begin(tx, &store, &named, &referenced)
        })
        .await?;
    for page in files.chunks(PAGE) {
        let page = page.to_vec();
        app.db
            .write(Write::own(), move |tx| hold(tx, seq, &page))
            .await?;
    }
    app.db
        .write(Write::own(), move |tx| {
            tx.prepare_cached("UPDATE found_backups SET files_read = 1 WHERE seq = ?1")?
                .execute([seq])?;
            Ok(())
        })
        .await
}

/// Found backups hold every file they name only once this has succeeded.
pub(super) async fn survey(
    app: &App,
    destination: &Destination,
    listed: &[String],
    taken: Option<Stamp>,
) -> Result<()> {
    let store = destination.id().to_string();
    let looked = store.clone();
    let (put, held) = app
        .db
        .read(move |tx| {
            let put: HashSet<String> = tx
                .prepare_cached("SELECT name FROM backups WHERE store_id = ?1")?
                .query_map([&looked], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let held: HashMap<String, bool> = found(tx, &looked)?
                .into_iter()
                .map(|found| (found.name, found.files_read))
                .collect();
            Ok((put, held))
        })
        .await?;
    let unread: Vec<&String> = listed
        .iter()
        .filter(|name| parse(name).is_some() && !put.contains(*name))
        .filter(|name| held.get(*name) != Some(&true))
        .collect();
    for name in unread {
        read(app, destination, name).await?;
        app.backups.progress.tick();
    }
    let (mut listed, now): (HashSet<String>, Stamp) =
        (listed.iter().cloned().collect(), app.clock.instant());
    app.db
        .write(Write::own(), move |tx| {
            let at = match taken {
                Some(taken) => Some(taken),
                None => last_thinned(tx, &store, now)?,
            };
            let withdrawn = refused(tx, &store)?;
            listed.retain(|name| !withdrawn.contains(name));
            settle(tx, &store, &listed, at)
        })
        .await
}

pub async fn survey_folder(app: &App) -> Result<()> {
    let Some(destination) = Destination::of(&app.blobs.attachment()) else {
        return Ok(());
    };
    // A backup missing from another folder at the path is not gone.
    let _lock = destination.lock().await?;
    if destination.astray(app).await {
        return Err(unavailable());
    }
    let listed = destination.list_in(Area::Backups, &app.instance_id).await;
    let listed: Vec<String> = destination
        .told("listing this instance's backups", listed)
        .await?
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    survey(app, &destination, &listed, None).await
}
