//! A later version was made from an earlier one only where the device has seen every event of the item between them. A purge breaks that, since an archive the owner restores can bring the item back as it was before. So do a fill that could not read the log since the copy's last event, and a row read ahead of the log.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};

use rusqlite::{Connection, params};

use super::pull::{NotWritten, PullReport};
use super::{CoreError, Folder, Item, ItemState, Result, hold_to_judge, state};
use crate::catch_up::ask_unless_stopped;
use crate::http::Http;
use crate::store;

const BROKEN: &str = "folder_descent_broken/";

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

/// Call in the transaction that starts a fill, before it clears a row. `purged` holds the items purged since the copy's last event, or `None` where the log does not show them all. The log withholds the events of an item the key cannot read, so one the copy does not hold counts as purged.
pub(crate) fn descents_broken_by_fill(conn: &Connection, purged: Option<&[String]>) -> Result<()> {
    for item_id in purged.into_iter().flatten() {
        descent_broken(conn, item_id)?;
    }
    conn.execute(
        "INSERT OR REPLACE INTO meta (key, value)
         SELECT ?1 || item_id, 'true'
           FROM (SELECT item_id FROM folder_files UNION SELECT item_id FROM folder_carried)
          WHERE ?2 OR item_id NOT IN (SELECT id FROM items)",
        params![BROKEN, purged.is_none()],
    )?;
    Ok(())
}

/// For an item the server was just found to hold at this version, now or in its history, so the pull asks nothing of a file known as it.
pub(crate) fn descent_shown(conn: &Connection, item: &Item) -> Result<()> {
    let print = item.fingerprint();
    let shown = state::records_of(conn, &item.id)?.iter().all(|record| {
        record.bound.bases.last_known().is_some_and(|known| {
            known.version == item.version && print.is_some() && known.fingerprint == print
        })
    });
    if shown {
        store::meta_delete(conn, &broken(&item.id))?;
    }
    Ok(())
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
        let mut unasked = HashSet::new();
        let mut out_of_reach = false;
        let asking: BTreeMap<String, Option<String>> = {
            let conn = self.core.conn()?;
            let ahead = store::restored::items_read_ahead(&conn)?.into_iter();
            let marked = store::meta_under(&conn, BROKEN)?.into_iter();
            ahead
                .map(|id| (id, None))
                .chain(marked.map(|(id, mark)| (id, Some(mark))))
                .collect()
        };
        for (item_id, mark) in asking {
            let Some((mut descent, asked)) = self.descent_held(&item_id)? else {
                continue;
            };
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
                descent = descent.max(answer);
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

    /// What the copy shows of the item's descent from the version each file of it is known as, and the versions only the item's history can show. `None` where the copy holds no version from the server.
    fn descent_held(&self, item_id: &str) -> Result<Option<(Descent, Vec<Known>)>> {
        let conn = self.core.conn()?;
        let item = match store::beneath_item(&conn, item_id)? {
            Some(item) => Some(item),
            None => store::items_by_ids(&conn, &[item_id.to_string()])?.pop(),
        };
        let Some(item) = item.filter(|item| item.version > 0) else {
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
                    // The server answers no history of an item in the bin.
                    Some(print) if item.state != ItemState::Trashed => {
                        asked.push((known.version, print.clone()));
                        Descent::Proven
                    }
                    _ => Descent::Silent,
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
        let (id, after) = (item_id.to_string(), cursor.take());
        let read = ask_unless_stopped(&crate::NEVER_STOPPED, http, move |http| {
            http.version_page(&id, after.as_deref())
        });
        // `device/expire-write-unreadable`
        let Some(page) = crate::restored::heard(read)? else {
            return Ok(Some(Descent::Silent));
        };
        let Some(page) = page else {
            return Ok(None);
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
