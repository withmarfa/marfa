//! A later version was made from an earlier one only where the device has seen every event of the item between them. A purge breaks that, since an archive the owner restores can bring the item back as it was before. So do a fill that could not read the log since the copy's last event, and a row read ahead of the log.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};

use rusqlite::{Connection, params};

use super::bases::{How, print_at};
use super::pull::{NotWritten, PullReport};
use super::{CoreError, Folder, Item, Result, hold_to_judge, state};
use crate::catch_up::ask_unless_stopped;
use crate::http::Http;
use crate::model::Subject;
use crate::store;
use crate::wire::WireItemWithMetadata;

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
type Known = (i64, Option<String>);

/// What the copy shows of an item's descent from the versions its files are known as.
struct Held {
    version: i64,
    descent: Descent,
    /// The versions only the server can show.
    asked: Vec<Known>,
    /// `folder-setup/restored-sign-asked`: the copy holds less than a file is known as.
    sign: bool,
}

/// `folder-setup/restored-sign-asked`: whether the copy holds the version the file was last known as with other content, or holds none that high, as after a restore.
fn sign_of_restore(conn: &Connection, bound: &state::Bound, item: &Item) -> Result<bool> {
    let Some(known) = bound.bases.last_known().filter(|_| !bound.unproven()) else {
        return Ok(false);
    };
    if known.version != item.version {
        return Ok(known.version > item.version);
    }
    // Only content the folder wrote from the copy is compared: an answer's fingerprint is the server's word, not the copy's. Under an untaken create the copy's row is the create, never server content.
    if known.fingerprint.is_none()
        || known.how != How::Written
        || !store::untaken_creates_for_item(conn, &item.id)?.is_empty()
    {
        return Ok(false);
    }
    let held = print_at(conn, &item.id, item.version)?;
    Ok(held.is_some() && held != known.fingerprint)
}

impl Folder {
    /// `folder-setup/restored-descent-asked` and `folder-setup/restored-sign-asked`: answers the items it could not ask about, whose files the pull leaves, or `None` where what the pull read is stale, as after it put a row right. `bound` holds the items the pull read that a file is bound to.
    pub(super) fn ask_descents<'a>(
        &self,
        context: &crate::reach::Context,
        bound: impl Iterator<Item = &'a Item>,
        report: &mut PullReport,
    ) -> Result<Option<HashSet<String>>> {
        self.mark_kept()?;
        let mut unasked = HashSet::new();
        let mut out_of_reach = false;
        let mut stale = false;
        let mut asking: BTreeMap<String, Option<String>> = {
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
        let mut signs = HashSet::new();
        for item in bound {
            let conn = self.core.conn()?;
            let record = state::records_of(&conn, &item.id)?.into_iter().next();
            if let Some(record) = record
                && sign_of_restore(&conn, &record.bound, item)?
            {
                signs.insert(item.id.clone());
                asking.entry(item.id.clone()).or_default();
            }
        }
        for (item_id, mark) in asking {
            let held = self.descent_held(&item_id)?;
            if signs.contains(&item_id) && !held.as_ref().is_some_and(|held| held.sign) {
                // The copy took another row since the pull read this one.
                stale |= report.asked.insert(item_id.clone(), None).is_none();
                self.leave_unasked(&item_id, report)?;
                unasked.insert(item_id);
                continue;
            }
            let Some(held) = held else {
                continue;
            };
            let (mut descent, sign, mut current) = (held.descent, held.sign, None);
            // A row the fill kept and did not bring shows nothing of the server.
            if held.asked.is_empty()
                && descent == Descent::Proven
                && mark.is_some()
                && !crate::reach::answered(&*self.core.conn()?, &item_id)?
            {
                continue;
            }
            let earlier = report.asked.get(&item_id).copied();
            let cleared = !sign && earlier.flatten() == Some(held.version);
            if !held.asked.is_empty() && !cleared {
                report.asked.insert(item_id.clone(), None);
                let answer = match out_of_reach || earlier.is_some() {
                    true => None,
                    false => match self
                        .core
                        .http()
                        .and_then(|http| descent_on_server(http, &item_id, &held.asked, sign))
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
                let answer = answer.map(|(answer, item)| {
                    current = item;
                    match answer {
                        Descent::Silent if mark.as_deref() == Some(KEPT) => Descent::Proven,
                        answer => answer,
                    }
                });
                // `folder-setup/restored-sign-unanswered`
                let Some(answer) = answer.filter(|answer| !sign || *answer != Descent::Silent)
                else {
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
                Descent::Proven => {
                    let mut version = held.version;
                    if let Some(read) = current {
                        let catalog = crate::catalog::load(&tx)?;
                        let tags = Some(read.metadata.tags.as_slice());
                        store::take_server_item(&tx, &read.item, tags, &catalog)?;
                        version = read.item.version;
                        stale = true;
                    }
                    report
                        .asked
                        .entry(item_id.clone())
                        .and_modify(|cleared| *cleared = Some(version));
                }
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
        Ok((!stale).then_some(unasked))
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

    /// `None` where the copy holds no such item.
    fn descent_held(&self, item_id: &str) -> Result<Option<Held>> {
        let conn = self.core.conn()?;
        let Some(item) = served(&conn, item_id)? else {
            return Ok(None);
        };
        let mut held = Held {
            version: item.version,
            descent: Descent::Proven,
            asked: Vec::new(),
            sign: false,
        };
        for record in state::records_of(&conn, item_id)? {
            let bases = &record.bound.bases;
            let Some(known) = bases.last_known().filter(|_| !record.bound.unproven()) else {
                continue;
            };
            let shown = shown_as(item.fingerprint(), known.fingerprint.as_deref());
            held.descent = held.descent.max(match known.version.cmp(&item.version) {
                Ordering::Equal if shown != Descent::Disproven => shown,
                // Content that came back is the file's, whatever the item held between.
                Ordering::Less if shown == Descent::Proven => shown,
                Ordering::Less if known.fingerprint.is_none() => Descent::Silent,
                order => {
                    held.sign |= order != Ordering::Less;
                    held.asked.push((known.version, known.fingerprint.clone()));
                    Descent::Proven
                }
            });
        }
        Ok(Some(held))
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

/// Reads the item's history, oldest first, up to the latest version asked about, and the item too where a `sign` asks for it. `None` where the server holds no such item.
fn descent_on_server(
    http: &Http,
    item_id: &str,
    asked: &[Known],
    sign: bool,
) -> Result<Option<(Descent, Option<WireItemWithMetadata>)>> {
    let latest = asked.iter().map(|(version, _)| *version).max();
    let mut answers = vec![Descent::Silent; asked.len()];
    let mut current: Option<WireItemWithMetadata> = None;
    let mut cursor: Option<String> = None;
    loop {
        let (id, after) = (item_id.to_string(), cursor.clone());
        let read = ask_unless_stopped(&crate::NEVER_STOPPED, http, move |http| {
            let page = match sign && after.is_none() {
                true => None,
                false => http.version_page(&id, after.as_deref())?,
            };
            match page {
                None if after.is_none() => {
                    Ok((http.first_versions(&id)?).map(|(item, page)| (Some(item), page)))
                }
                page => Ok(page.map(|page| (None, page))),
            }
        });
        // `device/expire-write-unreadable`
        let Some(page) = crate::restored::heard(read)? else {
            return Ok((!sign).then_some((Descent::Silent, None)));
        };
        let Some((item, page)) = page else {
            // The server answers no later page of an item in the bin.
            let shown = cursor.and(answers.into_iter().max());
            return Ok(shown.map(|shown| (shown, current)));
        };
        current = current.or(item.filter(|_| sign));
        let now = current.as_ref().map(|read| &read.item);
        for ((version, print), answer) in asked.iter().zip(&mut answers) {
            // The history leaves out the version the item is at.
            let shown = match now {
                Some(now) if now.version < *version => Some(Descent::Disproven),
                Some(now) if now.version == *version => {
                    Some(shown_as(now.fingerprint(), print.as_deref()))
                }
                _ => (page.data.iter().rev())
                    .find(|snapshot| snapshot.version == *version)
                    .map(|snapshot| shown_as(snapshot.fingerprint(), print.as_deref())),
            };
            *answer = shown.unwrap_or(*answer);
        }
        let past = page.data.last().map(|snapshot| snapshot.version) >= latest
            || !answers.contains(&Descent::Silent);
        match page.next_cursor {
            Some(next) if !past => cursor = Some(next),
            _ => return Ok(answers.into_iter().max().map(|shown| (shown, current))),
        }
    }
}
