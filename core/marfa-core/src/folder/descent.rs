//! A later version was made from an earlier one only where the device has seen every event of the item between them. A purge breaks that, since an archive the owner restores can bring the item back as it was before. So do a fill or a catch-up whose log no longer holds the copy's last event, and a row read ahead of the log.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::AtomicBool;

use rusqlite::{Connection, params};

use super::pull::{NotWritten, PullReport};
use super::{CoreError, Folder, Item, Result, hold_to_judge, state};
use crate::catch_up::{RESTORED, ask_unless_stopped};
use crate::http::Http;
use crate::model::Subject;
use crate::store;
use crate::{Core, restored};

const BROKEN: &str = "folder_descent_broken/";

/// The mark of an item that the server is known to have kept as it was before the fill.
const KEPT: &str = "kept";

const UNASKED: &str = "Marfa can't tell yet whether the item's version on the server was made from the version in this file, so it leaves the file as it is and asks the server again at the next pull";

fn broken(item_id: &str) -> String {
    format!("{BROKEN}{item_id}")
}

/// Call in the transaction that takes a purge of the item.
pub(crate) fn descent_broken(conn: &Connection, item_id: &str) -> Result<()> {
    if state::item_in_folder(conn, item_id)? {
        // Another purge of the item changes the mark, so an answer from before it does not clear it.
        let purges = crate::reach::purge_revision(conn)?.to_string();
        store::meta_set(conn, &broken(item_id), &purges)?;
    }
    Ok(())
}

/// Call in the transaction that starts a fill, before it clears a row. `purged` holds the items purged since the copy's last event, or `None` where the log does not show them all. The log withholds the events of an item the key cannot read, so one the copy does not hold counts as purged. An earlier mark stays, since the file is known from before it.
pub(crate) fn descents_broken_by_fill(conn: &Connection, purged: Option<&[String]>) -> Result<()> {
    for item_id in purged.into_iter().flatten() {
        descent_broken(conn, item_id)?;
    }
    if purged.is_none() && store::hydration_complete(conn)? {
        // What was known of an earlier break says nothing across this one.
        conn.execute(
            "UPDATE meta SET value = 'true' WHERE key GLOB ?1 || '*'",
            [BROKEN],
        )?;
    }
    conn.execute(
        "INSERT OR IGNORE INTO meta (key, value)
         SELECT ?1 || item_id, COALESCE(
                  (SELECT COALESCE(row ->> 'updated_at', updated_at)
                     FROM items LEFT JOIN beneath ON subject = 'item' AND beneath.id = items.id
                    WHERE ?2 AND items.id = item_id
                      AND NOT EXISTS (SELECT 1 FROM meta WHERE key = ?3 || item_id)),
                  'true')
           FROM (SELECT item_id FROM folder_files UNION SELECT item_id FROM folder_carried)
          WHERE ?2 OR item_id NOT IN (SELECT id FROM items)",
        params![
            BROKEN,
            purged.is_none(),
            store::restored::read_ahead(Subject::Item, "")
        ],
    )?;
    Ok(())
}

/// `folder-setup/restored-descent-resumed`: call before a catch-up takes the first event after one the log no longer holds. Answers the items to give `descents_unshown`.
pub(crate) fn unshown_by_log(core: &Core, http: &Http, stop: &AtomicBool) -> Result<Vec<String>> {
    let item_ids = last_written_first(&*core.conn()?)?;
    let mut unshown = Vec::new();
    for item_id in item_ids {
        let (held, ahead) = {
            let conn = core.conn()?;
            let ahead = store::restored::read_ahead(Subject::Item, &item_id);
            let held = served(&conn, &item_id)?.filter(|item| item.version > 0);
            (held, store::meta_get(&conn, &ahead)?.is_some())
        };
        if let Some(held) = held
            && let Some(Some(server)) =
                restored::heard(restored::read_server_item(http, stop, &item_id))?
        {
            let shown = match held.version.cmp(&server.version) {
                Ordering::Less => Descent::Silent,
                Ordering::Equal => shown_as(server.fingerprint(), held.fingerprint().as_deref()),
                Ordering::Greater => Descent::Disproven,
            };
            if shown == Descent::Disproven {
                return Err(CoreError::expired(format!(
                    "the server no longer holds a version this copy took, {RESTORED}"
                )));
            }
            if shown == Descent::Proven && server.updated_at == held.updated_at && !ahead {
                break;
            }
        }
        unshown.push(item_id);
    }
    Ok(unshown)
}

fn last_written_first(conn: &Connection) -> Result<Vec<String>> {
    let mut read = conn.prepare(
        "SELECT item_id
           FROM (SELECT item_id FROM folder_files UNION SELECT item_id FROM folder_carried)
           LEFT JOIN items ON items.id = item_id
           LEFT JOIN beneath ON subject = 'item' AND beneath.id = item_id
          ORDER BY COALESCE(row ->> 'updated_at', updated_at) DESC",
    )?;
    let ids = read.query_map([], |row| row.get(0))?;
    Ok(ids.collect::<rusqlite::Result<_>>()?)
}

/// Call in the transaction that moves the copy past the event the log no longer holds.
pub(crate) fn descents_unshown(conn: &Connection, item_ids: &[String]) -> Result<()> {
    for item_id in item_ids {
        store::meta_set(conn, &broken(item_id), "true")?;
    }
    Ok(())
}

/// When the server wrote the row that the log had given the copy before the fill. A row read ahead of the log leaves no time: a server put back can have written it since.
fn written_at(mark: &str) -> Option<i64> {
    marfa_rules::time::read(mark).ok()
}

/// For an item whose history the server was just found to hold this version in, so the pull asks nothing of a file known as it.
pub(crate) fn descent_shown(conn: &Connection, item: &Item) -> Result<()> {
    if files_known_as(conn, item)? {
        store::meta_delete(conn, &broken(&item.id))?;
    }
    Ok(())
}

fn files_known_as(conn: &Connection, item: &Item) -> Result<bool> {
    let print = item.fingerprint();
    Ok(state::records_of(conn, &item.id)?.iter().all(|record| {
        record.bound.bases.last_known().is_some_and(|known| {
            known.version == item.version && print.is_some() && known.fingerprint == print
        })
    }))
}

/// The item as the server gave it, without a waiting write laid over it.
fn served(conn: &Connection, item_id: &str) -> Result<Option<Item>> {
    Ok(match store::beneath_item(conn, item_id)? {
        Some(item) => Some(item),
        None => store::items_by_ids(conn, &[item_id.to_string()])?.pop(),
    })
}

pub(super) fn broken_count(conn: &Connection) -> Result<usize> {
    Ok(store::meta_under(conn, BROKEN)?.len())
}

/// Why no pull or command may take the item's file away yet.
pub(super) fn unasked(conn: &Connection, item_id: &str) -> Result<Option<&'static str>> {
    let marked = store::meta_get(conn, &broken(item_id))?.is_some();
    Ok((marked && store::item_held(conn, item_id)?).then_some(UNASKED))
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Descent {
    Proven,
    /// The history does not show whether the item held the file's version.
    Silent,
    /// The item never held the file's version: the server was put back to before it.
    Disproven,
}

/// A version a file is known as, with its fingerprint.
type Known = (i64, String);

impl Folder {
    /// `folder-setup/restored-descent-asked`: answers the items it could not ask about, whose files the pull leaves.
    pub(super) fn ask_descents(
        &self,
        context: &crate::reach::Context,
        report: &mut PullReport,
    ) -> Result<HashSet<String>> {
        self.mark_kept()?;
        let mut unasked = HashSet::new();
        let mut out_of_reach = false;
        let asking: BTreeMap<String, Option<String>> = {
            let conn = self.core.conn()?;
            let ahead = store::restored::read_ahead(Subject::Item, "");
            let ahead = store::meta_under(&conn, &ahead)?.into_iter();
            let mut asking: BTreeMap<_, _> = ahead.map(|(id, _)| (id, None)).collect();
            for (item_id, mark) in store::meta_under(&conn, BROKEN)? {
                if state::item_in_folder(&conn, &item_id)? {
                    asking.insert(item_id, Some(mark));
                } else {
                    store::meta_delete(&conn, &broken(&item_id))?;
                }
            }
            asking
        };
        for (item_id, mark) in asking {
            let Some((mut descent, asked)) = self.descent_held(&item_id)? else {
                continue;
            };
            // A row the fill kept and did not bring shows nothing of the server.
            if asked.is_empty()
                && descent == Descent::Proven
                && mark.is_some()
                && !crate::reach::answered(&*self.core.conn()?, &item_id)?
            {
                continue;
            }
            if !asked.is_empty() && descent != Descent::Disproven {
                let answer = match out_of_reach {
                    true => None,
                    false => match self
                        .core
                        .http()
                        .and_then(|http| descent_in_history(http, &item_id, &asked))
                    {
                        Err(error)
                            if matches!(error, CoreError::NoServer) || error.is_environmental() =>
                        {
                            crate::telemetry::degraded!(&error);
                            report.limited = report.limited.or(super::Limited::by(&error));
                            out_of_reach = super::judge::out_for_every_file(&error);
                            None
                        }
                        answer => answer?,
                    },
                };
                let Some(answer) = answer else {
                    self.leave_unasked(&item_id, report)?;
                    unasked.insert(item_id);
                    continue;
                };
                descent = descent.max(match answer {
                    Descent::Silent if mark.as_deref() == Some(KEPT) => Descent::Proven,
                    answer => answer,
                });
            }
            let mut conn = self.core.conn()?;
            let tx = conn.transaction()?;
            context.check(&tx)?;
            if store::meta_get(&tx, &broken(&item_id))? != mark {
                drop(tx);
                drop(conn);
                self.leave_unasked(&item_id, report)?;
                unasked.insert(item_id);
                continue;
            }
            match descent {
                Descent::Proven => {}
                Descent::Silent => hold_to_judge(&tx, &item_id)?,
                Descent::Disproven => {
                    if let Some(stopped) = store::restored::rolled_back(&tx)? {
                        tx.commit()?;
                        return Err(stopped);
                    }
                }
            }
            store::meta_delete(&tx, &broken(&item_id))?;
            tx.commit()?;
        }
        Ok(unasked)
    }

    /// `folder-setup/restored-descent-witnessed`: finds the latest row from before the fill that the server still holds as it was. A server put back loses everything after one point, so it kept what it had written by then.
    fn mark_kept(&self) -> Result<()> {
        let mut conn = self.core.conn()?;
        let tx = conn.transaction()?;
        let mut rows: Vec<_> = store::meta_under(&tx, BROKEN)?
            .into_iter()
            .filter_map(|(item_id, mark)| Some((written_at(&mark)?, item_id, mark)))
            .collect();
        rows.sort_unstable();
        let mut kept_until = None;
        for (at, item_id, mark) in rows.iter().rev() {
            if let Some(item) = served(&tx, item_id)?
                && item.updated_at == *mark
                && crate::reach::answered(&tx, item_id)?
                && files_known_as(&tx, &item)?
            {
                kept_until = Some(*at);
                break;
            }
        }
        for (_, item_id, _) in rows.iter().take_while(|(at, ..)| Some(*at) <= kept_until) {
            // One the fill did not bring can have been purged, which an archive can undo.
            let given = crate::reach::answered(&tx, item_id)?;
            store::meta_set(&tx, &broken(item_id), if given { KEPT } else { "true" })?;
        }
        tx.commit()?;
        Ok(())
    }

    /// What the copy shows of the item's descent from the version each file of it is known as, and the versions only the item's history can show. `None` where the copy holds no version from the server.
    fn descent_held(&self, item_id: &str) -> Result<Option<(Descent, Vec<Known>)>> {
        let conn = self.core.conn()?;
        let Some(item) = served(&conn, item_id)?.filter(|item| item.version > 0) else {
            return Ok(None);
        };
        let (mut descent, mut asked) = (Descent::Proven, Vec::new());
        for record in state::records_of(&conn, item_id)? {
            let bases = &record.bound.bases;
            let Some(known) = bases.last_known().filter(|_| !record.bound.unproven()) else {
                continue;
            };
            let shown = shown_as(item.fingerprint(), known.fingerprint.as_deref());
            descent = descent.max(match known.version.cmp(&item.version) {
                Ordering::Greater => Descent::Disproven,
                Ordering::Equal => shown,
                // Content that came back is the file's, whatever the item held between.
                Ordering::Less if shown == Descent::Proven => shown,
                Ordering::Less => match &known.fingerprint {
                    Some(print) => {
                        asked.push((known.version, print.clone()));
                        Descent::Proven
                    }
                    None => Descent::Silent,
                },
            });
        }
        Ok(Some((descent, asked)))
    }

    fn leave_unasked(&self, item_id: &str, report: &mut PullReport) -> Result<()> {
        for record in state::records_of(&*self.core.conn()?, item_id)? {
            report.not_written(NotWritten::Unwritten, item_id, &record.bound.path, UNASKED);
        }
        report.unasked = true;
        Ok(())
    }
}

// A fingerprint either side lacks proves nothing.
fn shown_as(held: Option<String>, known: Option<&str>) -> Descent {
    match (held.as_deref(), known) {
        (Some(held), Some(known)) if held == known => Descent::Proven,
        (Some(_), Some(_)) => Descent::Disproven,
        _ => Descent::Silent,
    }
}

/// Reads the item's history, oldest first, up to the latest version asked about. `None` where the server holds no such item.
fn descent_in_history(http: &Http, item_id: &str, asked: &[Known]) -> Result<Option<Descent>> {
    let latest = asked.iter().map(|(version, _)| *version).max();
    let mut answers = vec![Descent::Silent; asked.len()];
    let mut cursor: Option<String> = None;
    loop {
        let (id, after) = (item_id.to_string(), cursor.clone());
        let read = ask_unless_stopped(&crate::NEVER_STOPPED, http, move |http| {
            match http.version_page(&id, after.as_deref())? {
                None if after.is_none() => http.first_versions(&id),
                page => Ok(page),
            }
        });
        // `device/expire-write-unreadable`
        let Some(page) = crate::restored::heard(read)? else {
            return Ok(Some(Descent::Silent));
        };
        let Some(page) = page else {
            // The server answers no later page of an item in the bin.
            return Ok(cursor.and(answers.into_iter().max()));
        };
        for snapshot in &page.data {
            for ((version, print), answer) in asked.iter().zip(&mut answers) {
                if snapshot.version == *version {
                    *answer = shown_as(snapshot.fingerprint(), Some(print));
                }
            }
        }
        let past = page.data.last().map(|snapshot| snapshot.version) >= latest;
        match page.next_cursor {
            Some(next) if !past => cursor = Some(next),
            _ => return Ok(answers.into_iter().max()),
        }
    }
}
