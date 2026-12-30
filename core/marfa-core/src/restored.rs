use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::AtomicBool;

use rusqlite::Connection;

use crate::catch_up::{RESTORED, ask_unless_stopped};
use crate::error::CoreError;
use crate::http::Http;
use crate::model::{
    BlockedReason, Draft, Edge, EdgeDraft, EdgeEdit, Edit, Item, ItemState, Subject, Verdict,
    WriteKind,
};
use crate::store::{
    self, Stamp,
    restored::{Receipt, TrashBack},
};
use crate::wire::{EventPayload, WireEdge, WireItemWithMetadata};
use crate::{Core, Result};
use marfa_rules::catalog::Catalog;

mod answers;
mod order;
mod reads;

use order::LostRow;
pub(crate) use order::rows_behind_restore;
use reads::Reads;

pub(crate) struct Opening {
    cursor: u64,
    /// The event fingerprint of the event at the cursor, which the server compares (`device/resume-names-fingerprint`).
    fingerprint: Option<String>,
    /// Compared here only where the copy holds no fingerprint (`device/fingerprint-missing-last-event-other`).
    anchor: Option<(u64, String)>,
    settled: bool,
    /// When the stream was asked for, on the store's clock: a receipt
    /// answered before it is one the stream had the chance to show.
    opened: i64,
    /// The copy's, when the stream was asked for.
    generation: u64,
    /// The tables set aside that were whole when the stream was asked for.
    whole: Vec<crate::restored_rows::aside::Whole>,
    /// The log holds the event at the cursor, or the last the copy took.
    proven: bool,
    checked: bool,
    folder: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Heard {
    Take,
    Again,
    Went(String),
    AgedOut,
    /// The stream did not say it compared the fingerprint sent (`device/resume-checked-required`).
    Unchecked,
}

impl Opening {
    /// A fill's own replay is not `anchored`: it compares what the copy set
    /// aside with the server instead, and asks from its cursor alone.
    pub(crate) fn read(conn: &Connection, cursor: &str, anchored: bool) -> Result<Self> {
        let anchor = match anchored {
            true => store::restored::anchor(conn)?,
            false => None,
        };
        Ok(Self {
            generation: crate::reach::generation(conn)?,
            whole: crate::restored_rows::aside::whole(conn)?,
            ..Self::compared(conn, cursor, store::cursor_fingerprint(conn)?, anchor)?
        })
    }

    /// Compares a cursor with the fingerprint or anchor kept beside it, as an expiry keeps them.
    pub(crate) fn compared(
        conn: &Connection,
        cursor: &str,
        fingerprint: Option<String>,
        anchor: Option<(u64, String)>,
    ) -> Result<Self> {
        let cursor = crate::reach::cursor(cursor).ok_or_else(crate::reach::invalid)?;
        let anchor = anchor.filter(|(id, _)| fingerprint.is_none() && (1..=cursor).contains(id));
        Ok(Self {
            cursor,
            fingerprint,
            settled: anchor.is_none(),
            anchor,
            opened: store::now_millis(),
            generation: 0,
            whole: Vec::new(),
            proven: false,
            checked: false,
            folder: store::restored::in_folder(conn)?,
        })
    }

    #[cfg(test)]
    pub(crate) fn unanchored() -> Self {
        Self {
            cursor: 0,
            fingerprint: None,
            anchor: None,
            settled: true,
            opened: 0,
            generation: 0,
            whole: Vec::new(),
            proven: false,
            checked: true,
            folder: false,
        }
    }

    pub(crate) fn settled(&self) -> bool {
        self.settled
    }

    pub(crate) fn opened(&self) -> i64 {
        self.opened
    }

    pub(crate) fn checked(&self) -> bool {
        self.checked
    }

    pub(crate) fn compares(&self) -> bool {
        self.anchor.is_some() || self.fingerprint.is_some()
    }

    /// Whether the log it opened is the one the copy read, as every log is from before its first event.
    pub(crate) fn proven(&self) -> bool {
        self.proven || self.cursor == 0
    }

    /// `device/fingerprint-missing-resumes-before-last`.
    pub(crate) fn from(&self) -> String {
        match &self.anchor {
            Some((id, _)) => (id - 1).to_string(),
            None => self.cursor.to_string(),
        }
    }

    pub(crate) fn fingerprint(&self) -> Option<&str> {
        self.fingerprint.as_deref()
    }

    pub(crate) fn heard(&mut self, kind: &str, id: Option<&str>, payload: &EventPayload) -> Heard {
        if kind == "stream_cursor" && self.fingerprint.is_some() {
            self.proven = match payload.resume_checked {
                None => return Heard::Unchecked,
                // `folder-setup/restored-last-event-gone`
                Some(false) if self.folder => {
                    return Heard::Went(crate::catch_up::log_aged_past(self.cursor));
                }
                Some(proven) => proven,
            };
        }
        let Some((anchor, print)) = &self.anchor else {
            return match id.and_then(crate::reach::cursor) {
                Some(at) if at <= self.cursor => Heard::Again,
                _ => Heard::Take,
            };
        };
        if !self.settled && kind == "catchup_too_old" {
            let oldest = payload
                .min_retained_id
                .as_deref()
                .and_then(|oldest| oldest.parse::<u64>().ok());
            return if oldest.is_some_and(|oldest| oldest <= self.cursor.saturating_add(1)) {
                Heard::AgedOut
            } else {
                Heard::Take
            };
        }
        let Some(at) = id.and_then(crate::reach::cursor) else {
            if kind == "stream_live" {
                self.settled = true;
            }
            return Heard::Take;
        };
        if !self.settled && at >= *anchor {
            self.settled = true;
            self.proven = at == *anchor
                && store::restored::same_print(print, &store::restored::event_print(kind, payload));
            if at == *anchor && !self.proven {
                return Heard::Went(format!(
                    "the server's event log holds another event at {at}, the last this copy took, {RESTORED}"
                ));
            }
        }
        if at <= self.cursor {
            Heard::Again
        } else {
            Heard::Take
        }
    }
}

pub(crate) fn forget_anchor(core: &Core) -> Result<()> {
    store::restored::forget_anchor(&*core.conn()?)
}

const LOST_WRITE: &str = "the server no longer holds a write it took from this copy";

/// What was read of the log before the check at its head.
pub(crate) enum LogRead {
    /// Each event was taken, so the cursor is past them all.
    Taken,
    /// None was taken. `shown` holds the writes an event showed; `marks`, whether each write read alone is recorded as held, so that a check a limit ended has fewer to read the next time.
    Looked { shown: HashSet<String>, marks: bool },
}

impl LogRead {
    // A mark lasts, and only a later check of a write finds a server put back to between the cursor and that write. An event the log still holds past the cursor shows such a write, so none is marked unless the stream broke off before its event.
    fn marks(&self) -> bool {
        match self {
            LogRead::Taken => true,
            LogRead::Looked { marks, .. } => *marks,
        }
    }
}

pub(crate) fn went_back(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    opening: &mut Opening,
    read: &LogRead,
) -> Result<()> {
    if std::mem::replace(&mut opening.checked, true) {
        return Ok(());
    }
    let mut receipts = store::restored::unseen_receipts(&*core.conn()?, opening.opened)?;
    if let LogRead::Looked { shown, .. } = read {
        receipts.retain(|receipt| !shown.contains(&receipt.write_id));
    }
    let folder = store::restored::in_folder(&*core.conn()?)?;
    let mut set_aside: HashSet<(Subject, String)> = HashSet::new();
    for receipt in receipts {
        if set_aside.contains(&(receipt.subject, receipt.id.clone())) {
            continue;
        }
        if store::restored::edge_write_followed(&*core.conn()?, &receipt)? {
            if read.marks() {
                store::restored::mark_seen(&*core.conn()?, &receipt.write_id)?;
            }
            continue;
        }
        match judged(http, stop, &receipt, folder)? {
            Judged::Lost => return Err(CoreError::expired(format!("{LOST_WRITE}, {RESTORED}"))),
            found @ (Judged::Held | Judged::Unproven) => {
                let taken = matches!(read, LogRead::Taken);
                if found == Judged::Unproven && taken {
                    crate::folder::hold_to_judge(&*core.conn()?, &receipt.id)?;
                }
                if taken || (read.marks() && found == Judged::Held) {
                    store::restored::receipt_confirmed(&*core.conn()?, &receipt)?;
                }
            }
            Judged::Unheard => {
                if read.marks() {
                    store::restored::set_aside(&*core.conn()?, receipt.subject, &receipt.id)?;
                }
                set_aside.insert((receipt.subject, receipt.id));
            }
        }
    }
    let marks_rows = matches!(read, LogRead::Taken);
    if crate::restored_rows::lost(core, http, stop, opening.opened, marks_rows)? {
        return Err(CoreError::expired(format!("{LOST_WRITE}, {RESTORED}")));
    }
    {
        let conn = core.conn()?;
        store::restored::stream_checked(&conn)?;
        if matches!(read, LogRead::Taken) {
            store::restored::caught_up(&conn, opening.opened)?;
            store::restored::log_compared(&conn, opening.proven())?;
        }
    }
    if !opening.proven {
        return Ok(());
    }
    crate::busy::retrying(&core.conn, stop, || {
        let mut conn = core.conn()?;
        let tx = conn.transaction()?;
        // What a hydration begun since the stream opened set aside waits for its comparison.
        if crate::reach::generation(&tx)? != opening.generation {
            return Ok(());
        }
        crate::restored_rows::aside::let_go_proven(&tx, &opening.whole)?;
        crate::restored_rows::let_go_shown(&tx, None)?;
        store::restored::let_go_shown(&tx)?;
        if matches!(read, LogRead::Taken) {
            store::restored::read_ahead_passed(&tx, opening.opened)?;
        }
        Ok(tx.commit()?)
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Judged {
    Held,
    Lost,
    /// `folder-setup/restored-history-silent`
    Unproven,
    /// The answer was about that row alone (`device/expire-write-unreadable`).
    Unheard,
}

impl Judged {
    fn lost(lost: bool) -> Self {
        if lost { Judged::Lost } else { Judged::Held }
    }
}

fn judged(http: &Http, stop: &AtomicBool, receipt: &Receipt, folder: bool) -> Result<Judged> {
    match receipt.subject {
        Subject::Item => match heard(read_item(http, stop, &receipt.id))? {
            Some(row) => item_judged(
                http,
                stop,
                receipt,
                folder,
                row.map(|row| HeldItem::read(&row)),
            ),
            None => Ok(Judged::Unheard),
        },
        Subject::Edge => Ok(match heard(read_edge(http, stop, &receipt.id))? {
            Some(edge) => edge_judged(
                receipt,
                folder,
                edge.map(|edge| HeldEdge::of(&Edge::from(edge))),
            ),
            None => Judged::Unheard,
        }),
    }
}

fn item_judged(
    http: &Http,
    stop: &AtomicBool,
    receipt: &Receipt,
    folder: bool,
    server: Option<HeldItem>,
) -> Result<Judged> {
    // In a folder, another client's purge leaves the same absence a rollback does.
    if folder && server.is_none() && !receipt.removal {
        return Ok(Judged::Held);
    }
    let lost = item_lost(receipt, server.as_ref());
    match (lost, server, receipt.content_answered()) {
        // The history holds only versions the item has left.
        (true, Some(server), Some((version, print))) if server.stamp.version > version => {
            let held = heard(history_holds(http, stop, &receipt.id, &[(version, print)]))?;
            Ok(match held.map(|held| held[0]) {
                None | Some(None) if folder => Judged::Unproven,
                None => Judged::Unheard,
                Some(held) => Judged::lost(held != Some(true)),
            })
        }
        _ => Ok(Judged::lost(lost)),
    }
}

fn edge_judged(receipt: &Receipt, folder: bool, server: Option<HeldEdge>) -> Judged {
    // In a folder, another writer's delete leaves the same absence a rollback does, and an edge keeps no history, so a later version is another writer's.
    let another_writers = match (&server, receipt.answered()) {
        (None, _) => true,
        (Some(server), Some((version, _))) => server.stamp.version > version,
        (Some(_), None) => false,
    };
    Judged::lost(
        !(folder && another_writers && !receipt.removal) && edge_lost(receipt, server.as_ref()),
    )
}

/// `folder-setup/restored-refill-judged`: whether the server a folder's copy was filled from again lost a write no event has shown. What the server is found to hold is recorded at once, so a fill that a limit ends asks for less when it goes on.
pub(crate) fn unshown_lost(core: &Core, http: &Http, stop: &AtomicBool) -> Result<bool> {
    let mut open = Vec::new();
    {
        let mut conn = core.conn()?;
        if !store::restored::in_folder(&conn)? {
            return Ok(false);
        }
        let tx = conn.transaction()?;
        store::restored::leave_to_later(&tx)?;
        // A folder puts no edge back, and an edge set aside stops none.
        store::restored::let_go_of_edges(&tx)?;
        for receipt in store::restored::unjudged_receipts(&tx)? {
            // Another client's restore from the bin reads as a removal lost, where no event before it was taken.
            if receipt.removal || store::restored::edge_write_followed(&tx, &receipt)? {
                continue;
            }
            match filled(&tx, &receipt)? {
                Filled::Judged(Judged::Lost) => return Ok(true),
                Filled::Judged(_) => store::restored::receipt_judged(&tx, &receipt)?,
                Filled::Absent if store::restored::waits_for_item(&tx, &receipt)? => {}
                Filled::Absent | Filled::Later => open.push(receipt),
            }
        }
        tx.commit()?;
    }
    let log = read_since(core, http, stop, &open)?;
    let (shown, open): (Vec<_>, Vec<_>) = open.into_iter().partition(|receipt| log.shows(receipt));
    {
        let mut conn = core.conn()?;
        let tx = conn.transaction()?;
        for receipt in &shown {
            store::restored::receipt_judged(&tx, receipt)?;
        }
        tx.commit()?;
    }
    let mut items: BTreeMap<String, Vec<Receipt>> = BTreeMap::new();
    for receipt in open {
        if receipt.subject == Subject::Item {
            items.entry(receipt.id.clone()).or_default().push(receipt);
            continue;
        }
        let found = match log.removed(Subject::Edge, &receipt.id) {
            true => Judged::Held,
            false => judged(http, stop, &receipt, true)?,
        };
        if found == Judged::Lost {
            return Ok(true);
        }
        store::restored::receipt_judged(&*core.conn()?, &receipt)?;
    }
    for (id, answers) in items {
        // A write answered since the fill read its row can have left an earlier one.
        let filled = filled_item(&*core.conn()?, &id)?.filter(|item| {
            answers
                .iter()
                .all(|answer| answer.version <= Some(item.version))
        });
        let server = match filled {
            Some(item) => Some(HeldItem::of(&item)),
            None if log.removed(Subject::Item, &id) => None,
            None => match heard(read_item(http, stop, &id))? {
                Some(row) => row.map(|row| HeldItem::read(&row)),
                None => {
                    let conn = core.conn()?;
                    for answer in &answers {
                        store::restored::receipt_judged(&conn, answer)?;
                    }
                    continue;
                }
            },
        };
        match server {
            Some(server) => {
                if item_answers_lost(core, http, stop, &server, &answers)? {
                    return Ok(true);
                }
            }
            None => {
                let conn = core.conn()?;
                for answer in &answers {
                    store::restored::wait_for_item(&conn, answer)?;
                }
            }
        }
    }
    Ok(false)
}

/// Judges the answers to one item, and the row set aside for it, by one read of its history.
fn item_answers_lost(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    server: &HeldItem,
    answers: &[Receipt],
) -> Result<bool> {
    let id = &answers[0].id;
    let row = store::restored::held_item(&*core.conn()?, id)?
        .and_then(|row| Some((row.version, row.fingerprint()?)))
        .filter(|(version, _)| *version < server.stamp.version);
    let mut asked: Vec<(i64, &str)> = Vec::new();
    for receipt in answers {
        match (item_lost(receipt, Some(server)), receipt.content_answered()) {
            (false, _) => {}
            (true, Some((version, print))) if version < server.stamp.version => {
                asked.push((version, print));
            }
            (true, _) => return Ok(true),
        }
    }
    let answered = asked.len();
    asked.extend(
        row.as_ref()
            .map(|(version, print)| (*version, print.as_str())),
    );
    let held = match answered {
        0 => Vec::new(),
        _ => heard(history_holds(http, stop, id, &asked))?.unwrap_or(vec![None; asked.len()]),
    };
    if held.contains(&Some(false)) {
        return Ok(true);
    }
    let mut conn = core.conn()?;
    let tx = conn.transaction()?;
    let row_unproven = match (&row, held.get(answered)) {
        (Some((version, print)), Some(None)) => {
            // A later save the server holds took the place of the row's text.
            let replaced = asked[..answered]
                .iter()
                .zip(&held)
                .any(|((saved, _), held)| saved > version && *held == Some(true));
            !replaced && answered_as(&tx, id, *version, print)?
        }
        _ => false,
    };
    if row_unproven || held[..answered].contains(&None) {
        store::restored::item_unproven(&tx, id)?;
    }
    for receipt in answers {
        store::restored::receipt_judged(&tx, receipt)?;
    }
    if held.len() > answered {
        store::restored::row_judged(&tx, id)?;
    }
    tx.commit()?;
    Ok(false)
}

enum Filled {
    Judged(Judged),
    /// Brought at a later version, or at none that settles the write.
    Later,
    Absent,
}

fn filled(conn: &Connection, receipt: &Receipt) -> Result<Filled> {
    Ok(match receipt.subject {
        Subject::Item => match filled_item(conn, &receipt.id)? {
            Some(item) if !item_lost(receipt, Some(&HeldItem::of(&item))) => {
                Filled::Judged(Judged::Held)
            }
            Some(item)
                if receipt
                    .content_answered()
                    .is_some_and(|(at, _)| at == item.version) =>
            {
                Filled::Judged(Judged::Lost)
            }
            Some(_) => Filled::Later,
            None => Filled::Absent,
        },
        Subject::Edge => match filled_edge(conn, &receipt.id)? {
            Some(edge) if receipt.version <= Some(edge.version) => {
                Filled::Judged(edge_judged(receipt, true, Some(HeldEdge::of(&edge))))
            }
            Some(_) => Filled::Later,
            None => Filled::Absent,
        },
    })
}

struct HeldItem {
    stamp: Stamp,
    trashed: bool,
    restored_at: Option<String>,
    fingerprint: Option<String>,
}

impl HeldItem {
    fn read(row: &WireItemWithMetadata) -> Self {
        Self {
            stamp: Stamp {
                version: row.item.version,
                updated_at: row.item.updated_at.clone(),
            },
            trashed: row.item.state == ItemState::Trashed.as_str(),
            restored_at: row.item.restored_at.clone(),
            fingerprint: row.item.fingerprint(),
        }
    }

    fn of(item: &Item) -> Self {
        Self {
            stamp: Stamp {
                version: item.version,
                updated_at: item.updated_at.clone(),
            },
            trashed: item.state == ItemState::Trashed,
            restored_at: item.restored_at.clone(),
            fingerprint: item.fingerprint(),
        }
    }
}

struct HeldEdge {
    stamp: Stamp,
    fingerprint: String,
}

impl HeldEdge {
    fn of(edge: &Edge) -> Self {
        Self {
            stamp: Stamp {
                version: edge.version,
                updated_at: edge.updated_at.clone(),
            },
            fingerprint: edge.fingerprint(),
        }
    }
}

/// Whether the server's history holds each version `asked` with its fingerprint, read oldest first up to the latest (`device/restored-same-content`); `None` where it holds no snapshot of that version.
fn history_holds(
    http: &Http,
    stop: &AtomicBool,
    id: &str,
    asked: &[(i64, &str)],
) -> Result<Vec<Option<bool>>> {
    let latest = asked.iter().map(|(version, _)| *version).max();
    let mut held = vec![None; asked.len()];
    let mut cursor: Option<String> = None;
    loop {
        let (id, after) = (id.to_string(), cursor.clone());
        let page = ask_unless_stopped(stop, http, move |http| {
            http.version_page(&id, after.as_deref())
        })?;
        let Some(page) = page else {
            return Ok(held);
        };
        for snapshot in &page.data {
            for ((version, print), held) in asked.iter().zip(&mut held) {
                if snapshot.version == *version {
                    *held = Some(snapshot.fingerprint().as_deref() == Some(*print));
                }
            }
        }
        let past = page.data.last().map(|snapshot| snapshot.version) >= latest;
        match page.next_cursor {
            Some(next) if !past => cursor = Some(next),
            _ => return Ok(held),
        }
    }
}

/// `None` where the answer was about that row alone: a body that does not read, or a refusal of the read itself (`device/expire-write-unreadable`).
pub(crate) fn heard<T>(read: Result<T>) -> Result<Option<T>> {
    match read {
        Ok(read) => Ok(Some(read)),
        Err(error) if says_nothing(&error) => {
            crate::telemetry::degraded!(&error);
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn says_nothing(error: &CoreError) -> bool {
    match error {
        CoreError::Decoding(_)
        | CoreError::Validation { .. }
        | CoreError::Forbidden { .. }
        | CoreError::UnknownType { .. } => true,
        CoreError::Server { .. } => !error.is_environmental(),
        _ => false,
    }
}

// Any write moves `updated_at`, and only leaving the bin moves `restored_at` (`items/restored-at`).
fn undone(removal: &Receipt, restored_at: Option<&str>) -> bool {
    matches!((restored_at, removal.changed_at()), (Some(left), Some(moved)) if later(left, moved))
}

// `device/expire-write-lost`: a content write is held where the server holds the answered version and fingerprint, now or in its history, which the caller reads where this finds it lost.
fn item_lost(receipt: &Receipt, held: Option<&HeldItem>) -> bool {
    match (receipt.removal, held) {
        (false, None) => true,
        (false, Some(server)) => match receipt.content_answered() {
            Some((version, print)) => {
                server.stamp.version != version || server.fingerprint.as_deref() != Some(print)
            }
            None => receipt
                .stamp()
                .is_some_and(|taken| taken.later_than(&server.stamp)),
        },
        (true, Some(server)) => {
            !server.trashed
                && match receipt.version.cmp(&Some(server.stamp.version)) {
                    Ordering::Less => false,
                    Ordering::Equal => !undone(receipt, server.restored_at.as_deref()),
                    Ordering::Greater => true,
                }
        }
        (true, None) => false,
    }
}

// `device/lost-edge-write` and `device/lost-edge-delete`.
fn edge_lost(receipt: &Receipt, held: Option<&HeldEdge>) -> bool {
    match (receipt.removal, held) {
        (false, None) => true,
        (false, Some(server)) => match receipt.answered() {
            Some((_, print)) => server.fingerprint != print,
            None => receipt
                .stamp()
                .is_some_and(|taken| taken.later_than(&server.stamp)),
        },
        (true, held) => held.is_some(),
    }
}

fn read_item(http: &Http, stop: &AtomicBool, id: &str) -> Result<Option<WireItemWithMetadata>> {
    let id = id.to_string();
    let read = ask_unless_stopped(stop, http, move |http| {
        http.read_whole_with(
            &["items", &id],
            &[("include", "metadata"), ("state", "any")],
        )
    })?;
    Ok(read.map(serde_json::from_value).transpose()?)
}

fn read_edge(http: &Http, stop: &AtomicBool, id: &str) -> Result<Option<WireEdge>> {
    let id = id.to_string();
    ask_unless_stopped(stop, http, move |http| http.edge(&id))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Against {
    Same,
    Later,
    Gone,
    Behind,
    /// Behind as far as the server shows: its history no longer holds the version the copy held.
    Unheld,
}

// `device/fingerprint-missing-compared`: a write that keeps the version changes no field, so a row at the same version with a later time and the same fields has moved on through another writer.
fn by_time(held: (i64, &str), server: (i64, &str), same_fields: bool) -> Against {
    let ((held_version, held_at), (version, updated_at)) = (held, server);
    if version == held_version && updated_at == held_at {
        return Against::Same;
    }
    if later(updated_at, held_at)
        && (version > held_version || version == held_version && same_fields)
    {
        Against::Later
    } else {
        Against::Behind
    }
}

fn later(at: &str, than: &str) -> bool {
    match (marfa_rules::time::read(at), marfa_rules::time::read(than)) {
        (Ok(at), Ok(than)) => at > than,
        _ => false,
    }
}

fn same_item_fields(held: &Item, server: &Item) -> bool {
    held.properties == server.properties
        && held.r#type == server.r#type
        && held.tier == server.tier
        && held.occurred_at == server.occurred_at
        && held.source_id == server.source_id
}

fn same_edge_fields(held: &Edge, server: &Edge) -> bool {
    held.properties == server.properties
        && held.from_id == server.from_id
        && held.to_id == server.to_id
}

/// `device/restored-same-content`; `None` where the history read said nothing.
fn item_against(
    http: &Http,
    stop: &AtomicBool,
    held: &Item,
    server: Option<&Item>,
    own: &[Receipt],
) -> Result<Option<Against>> {
    let Some(server) = server else {
        return Ok(Some(Against::Gone));
    };
    // Version 0 is the create as it was sent, shown until the item is read back; the server holds it as it answered.
    let answered = own.iter().rev().find_map(Receipt::content_answered);
    let (held_version, print) = match answered.filter(|_| held.version == 0) {
        Some((version, print)) => (version, Some(print.to_string())),
        None => (held.version, held.fingerprint()),
    };
    let Some(print) = print else {
        return Ok(Some(by_time(
            (held.version, &held.updated_at),
            (server.version, &server.updated_at),
            same_item_fields(held, server),
        )));
    };
    if server.version == held_version && server.fingerprint().as_deref() == Some(print.as_str()) {
        return Ok(Some(Against::Same));
    }
    // The history holds only versions the item has left.
    if server.version <= held_version {
        return Ok(Some(Against::Behind));
    }
    let asked = [(held_version, print.as_str())];
    Ok(
        heard(history_holds(http, stop, &held.id, &asked))?.map(|holds| match holds[0] {
            Some(true) => Against::Later,
            Some(false) => Against::Behind,
            None => Against::Unheld,
        }),
    )
}

/// `device/restored-edge-held` and `device/restored-edge-observed`; `restore_found` where a catch-up or a fill found the server restored.
fn edge_against(
    conn: &Connection,
    held: &Edge,
    server: Option<&Edge>,
    restore_found: bool,
) -> Result<Against> {
    let Some(server) = server else {
        return Ok(Against::Gone);
    };
    let print = server.fingerprint();
    let held_there = if server.version == held.version {
        Against::Same
    } else {
        Against::Later
    };
    let observed = print == held.fingerprint() || server.version > held.version;
    let written = store::restored::edge_answer(conn, &held.id)?;
    let at_answer = match written.as_ref().and_then(Receipt::answered) {
        Some((version, own)) if held.version <= version => {
            Some(print == own || !restore_found && server.version > version)
        }
        Some(_) => Some(observed),
        None => None,
    };
    if let Some(kept) = at_answer {
        return Ok(if kept { held_there } else { Against::Behind });
    }
    if written.is_some() && held.fingerprint() != print {
        return Ok(by_time(
            (held.version, &held.updated_at),
            (server.version, &server.updated_at),
            same_edge_fields(held, server),
        ));
    }
    Ok(if observed {
        held_there
    } else {
        Against::Behind
    })
}

enum LostItem {
    Create(Item),
    /// `content` where the server lost what the copy holds, else only tags or a state.
    Update {
        held: Item,
        server: Box<Item>,
        content: bool,
    },
    Remove(Item),
}

enum LostEdge {
    Create(Edge),
    Update { held: Edge, server: Box<Edge> },
    Remove(Edge),
}

impl LostItem {
    fn content(&self) -> Option<&Item> {
        match self {
            LostItem::Create(held)
            | LostItem::Update {
                held,
                content: true,
                ..
            } => Some(held),
            _ => None,
        }
    }
}

impl LostEdge {
    fn content(&self) -> Option<&Edge> {
        match self {
            LostEdge::Create(held) | LostEdge::Update { held, .. } => Some(held),
            LostEdge::Remove(_) => None,
        }
    }
}

pub(crate) struct Lost {
    items: Vec<LostItem>,
    /// Items judged behind only because the history no longer holds the version the copy held.
    unproven: HashSet<String>,
    /// Items put back as lost writes laid on what the server holds, with the version and fingerprint the earliest was made from.
    laid: HashMap<String, (i64, Option<String>)>,
    /// Answers of a row put back that the server holds and what is put back does not carry.
    held: Vec<String>,
    /// The answers the server lost, each with the item as the server holds it. The copy lets go of one it has yet to take only as what it changed is kept: a comparison cut short judges it again.
    owed: Vec<(Receipt, Option<Item>)>,
    edges: Vec<LostEdge>,
    uploads: Vec<(String, String)>,
    taken_items: Vec<Item>,
    taken_edges: Vec<Edge>,
}

impl Lost {
    /// `folder-setup/restored-stops`: whether the server holds an item the copy held from it at a version it holds with other content, or none that high. An item the server lacks, as another client's purge leaves it, and a history that no longer holds the version, as the version thinner leaves it, prove nothing.
    pub(crate) fn went_back(&self) -> bool {
        self.items.iter().any(|item| match item {
            LostItem::Update {
                held,
                content: true,
                ..
            } => held.version > 0 && !self.unproven.contains(&held.id),
            _ => false,
        })
    }

    /// `device/restored-aged-removed-let-go`
    fn let_go_removed(
        &mut self,
        core: &Core,
        http: &Http,
        answers_held: Vec<String>,
        stop: &AtomicBool,
    ) -> Result<()> {
        let before = store::restored::rows_before(&*core.conn()?)?;
        if before.is_empty() || (self.items.is_empty() && self.edges.is_empty()) {
            return Ok(());
        }
        let ids: Vec<String> = before.iter().map(|(id, ..)| id.clone()).collect();
        let read = ask_unless_stopped(stop, http, move |http| http.items_by_id_each(&ids));
        let mut rows = heard(read)?.unwrap_or_default();
        let kept = before.into_iter().filter_map(|(id, version, print, at)| {
            let item = rows.remove(&id)??.item;
            let same = item.version == version
                && item.updated_at == at
                && item.fingerprint() == Some(print);
            same.then_some(at)
        });
        let newest = |a: String, b: String| if later(&b, &a) { b } else { a };
        let Some(kept) = kept.chain(answers_held).reduce(newest) else {
            return Ok(());
        };
        let conn = core.conn()?;
        let earlier = |answer: &Receipt| {
            let at = answer.updated_at.as_deref();
            // A row that came after an answer no event has shown came from a log without that write.
            answer.seen && at.is_some_and(|at| later(&kept, at))
        };
        let mut let_go = HashSet::new();
        for held in self.items.iter().filter_map(LostItem::content) {
            let own = store::restored::item_receipts(&conn, &held.id)?;
            let mut own = own.iter().filter(|answer| !answer.removal).peekable();
            if own.peek().is_some() && own.all(earlier) {
                let_go.insert(held.id.clone());
            }
        }
        for held in self.edges.iter().filter_map(LostEdge::content) {
            if store::restored::edge_answer(&conn, &held.id)?.is_some_and(|own| earlier(&own)) {
                let_go.insert(held.id.clone());
            }
        }
        let stays = |held: Option<&String>| held.is_none_or(|id| !let_go.contains(id));
        self.items
            .retain(|item| stays(item.content().map(|held| &held.id)));
        self.edges
            .retain(|edge| stays(edge.content().map(|held| &held.id)));
        self.owed
            .retain(|(receipt, _)| !let_go.contains(&receipt.id));
        Ok(())
    }
}

#[cfg(test)]
impl Lost {
    pub(crate) fn updating(held: Item, server: Item) -> Self {
        Self {
            items: vec![LostItem::Update {
                held,
                server: Box::new(server),
                content: true,
            }],
            ..Self::creating(Vec::new())
        }
    }

    pub(crate) fn removing(server: Item) -> Self {
        Self {
            items: vec![LostItem::Remove(server)],
            ..Self::creating(Vec::new())
        }
    }

    pub(crate) fn updating_edge(held: Edge, server: Edge) -> Self {
        Self {
            edges: vec![LostEdge::Update {
                held,
                server: Box::new(server),
            }],
            ..Self::creating(Vec::new())
        }
    }

    pub(crate) fn creating(items: Vec<Item>) -> Self {
        Self {
            items: items.into_iter().map(LostItem::Create).collect(),
            unproven: HashSet::new(),
            laid: HashMap::new(),
            held: Vec::new(),
            owed: Vec::new(),
            edges: Vec::new(),
            uploads: Vec::new(),
            taken_items: Vec::new(),
            taken_edges: Vec::new(),
        }
    }
}

fn filled_item(conn: &Connection, id: &str) -> Result<Option<Item>> {
    if !store::untaken_creates_for_item(conn, id)?.is_empty()
        || store::refused_older(conn, Subject::Item, id)?
        || (store::refilling(conn)? && !crate::reach::answered(conn, id)?)
    {
        return Ok(None);
    }
    Ok(match store::beneath_item(conn, id)? {
        Some(item) => Some(item),
        None => store::items_by_ids(conn, std::slice::from_ref(&id.to_string()))?.pop(),
    })
}

fn filled_edge(conn: &Connection, id: &str) -> Result<Option<Edge>> {
    if !store::untaken_create_for_edge(conn, id)?.is_empty()
        || store::refused_older(conn, Subject::Edge, id)?
        || (store::refilling(conn)? && !store::refill_brought_edge(conn, id)?)
    {
        return Ok(None);
    }
    Ok(match store::beneath_edge(conn, id)? {
        Some(edge) => Some(edge),
        None => store::edge_by_id(conn, id)?,
    })
}

fn read_server_item(http: &Http, stop: &AtomicBool, id: &str) -> Result<Option<Item>> {
    match read_item(http, stop, id)? {
        Some(row) => Ok(Some(Item::from_wire(row.item, row.metadata.tags)?)),
        None => Ok(None),
    }
}

fn read_server_edge(http: &Http, stop: &AtomicBool, id: &str) -> Result<Option<Edge>> {
    Ok(read_edge(http, stop, id)?.map(Edge::from))
}

fn copy_item(conn: &Connection, id: &str) -> Result<Option<Item>> {
    if !store::untaken_creates_for_item(conn, id)?.is_empty() {
        return Ok(None);
    }
    let Some(held) = store::items_by_ids(conn, std::slice::from_ref(&id.to_string()))?.pop() else {
        return Ok(None);
    };
    if held.r#type.starts_with("system.")
        || (held.read_only && !store::restored::written_here(conn, id)?)
    {
        return Ok(None);
    }
    Ok(Some(store::beneath_item(conn, id)?.unwrap_or(held)))
}

fn copy_edge(conn: &Connection, id: &str) -> Result<Option<Edge>> {
    let Some(held) = store::edge_by_id(conn, id)? else {
        return Ok(None);
    };
    if !store::untaken_create_for_edge(conn, id)?.is_empty()
        || !store::untaken_creates_for_item(conn, &held.from_id)?.is_empty()
        || !store::untaken_creates_for_item(conn, &held.to_id)?.is_empty()
    {
        return Ok(None);
    }
    Ok(Some(store::beneath_edge(conn, id)?.unwrap_or(held)))
}

fn lost_item(lost: &mut Lost, against: Against, held: Item, server: Option<Item>) {
    if against == Against::Unheld {
        lost.unproven.insert(held.id.clone());
    }
    let against = match against {
        Against::Unheld => Against::Behind,
        against => against,
    };
    match (against, server) {
        (Against::Gone, _) if matches!(held.state, ItemState::Active | ItemState::Archived) => {
            lost.items.push(LostItem::Create(held));
        }
        (Against::Behind, Some(server)) => lost.items.push(LostItem::Update {
            held,
            server: Box::new(server),
            content: true,
        }),
        _ => {}
    }
}

fn lost_edge(lost: &mut Lost, against: Against, held: Edge, server: Option<Edge>) {
    match (against, server) {
        (Against::Gone, _) => lost.edges.push(LostEdge::Create(held)),
        (Against::Behind, Some(server)) => lost.edges.push(LostEdge::Update {
            held,
            server: Box::new(server),
        }),
        _ => {}
    }
}

fn missing_tags(held: &Item, server: &Item) -> Vec<String> {
    let mut missing: Vec<String> = held
        .tags
        .iter()
        .filter(|tag| !server.tags.contains(tag))
        .cloned()
        .collect();
    missing.sort_unstable();
    missing.dedup();
    missing
}

/// The state of an item set aside, or the one this device gave it since where the copy had not read that back.
fn own_state_since(conn: &Connection, held: &Item) -> Result<ItemState> {
    if store::restored::binned_unshown(conn, &held.id)?.is_some_and(|binned| {
        Some(held.version) <= binned.version
            && binned.changed_at().is_some()
            && !undone(&binned, held.restored_at.as_deref())
    }) {
        return Ok(ItemState::Trashed);
    }
    let since = match held.state {
        ItemState::Trashed => store::restored::own_state_change(conn, &held.id)?,
        _ => None,
    };
    Ok(match since {
        Some((state, at)) if later(&at, &held.updated_at) => state,
        _ => held.state,
    })
}

/// The state this device's own kept change gave the item, where the server lost it by time (`device/restored-own-metadata`).
fn own_state_lost(conn: &Connection, held: &Item, server: &Item) -> Result<Option<ItemState>> {
    if held.state == server.state
        || held.state == ItemState::Revoked
        || server.state == ItemState::Revoked
    {
        return Ok(None);
    }
    let Some((state, at)) = store::restored::own_state_change(conn, &held.id)? else {
        return Ok(None);
    };
    Ok((state == held.state && later(&at, &server.updated_at)).then_some(state))
}

// Tags and the state keep no fingerprint, so a loss of either is judged by time (`device/restored-kept`).
fn metadata_lost(conn: &Connection, held: &Item, server: &Item) -> Result<bool> {
    Ok(
        (!missing_tags(held, server).is_empty() && later(&held.updated_at, &server.updated_at))
            || own_state_lost(conn, held, server)?.is_some(),
    )
}

const LOG_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

#[derive(Default)]
struct Unfilled {
    items: HashMap<String, store::restored::RowAt>,
    edges: HashMap<String, store::restored::RowAt>,
}

impl Unfilled {
    fn get(&self, subject: Subject, id: &str) -> Option<&store::restored::RowAt> {
        match subject {
            Subject::Item => self.items.get(id),
            Subject::Edge => self.edges.get(id),
        }
    }
}

/// What the log after the copy's last event shows of the rows asked about, where it was read to its head.
#[derive(Default)]
struct Since {
    /// The writes shown since the last event that removed their row.
    shown: HashMap<(Subject, String), HashSet<String>>,
    /// The rows whose last event removed them.
    removed: HashSet<(Subject, String)>,
}

impl Since {
    fn shows(&self, receipt: &Receipt) -> bool {
        self.shown
            .get(&(receipt.subject, receipt.id.clone()))
            .is_some_and(|shown| shown.contains(&receipt.write_id))
    }

    fn removed(&self, subject: Subject, id: &str) -> bool {
        self.removed.contains(&(subject, id.to_string()))
    }
}

// `device/restored-purge-read`: a read that fails or proves nothing leaves what was set aside.
fn read_since(core: &Core, http: &Http, stop: &AtomicBool, open: &[Receipt]) -> Result<Since> {
    let mut since = Since::default();
    let (check, unfilled, folder) = {
        let conn = core.conn()?;
        let Some(check) = store::restored::log_check(&conn)? else {
            return Ok(since);
        };
        let (items, edges) = store::restored::held_back(&conn)?;
        let mut unfilled = Unfilled::default();
        for item in items {
            if filled_item(&conn, &item.id)?.is_none() {
                let at = store::restored::RowAt::of_item(&item);
                unfilled.items.insert(item.id, at);
            }
        }
        for edge in edges {
            if filled_edge(&conn, &edge.id)?.is_none() {
                let at = store::restored::RowAt::of_edge(&edge);
                unfilled.edges.insert(edge.id, at);
            }
        }
        (check, unfilled, store::restored::in_folder(&conn)?)
    };
    if open.is_empty() && unfilled.items.is_empty() && unfilled.edges.is_empty() {
        return Ok(since);
    }
    let asked: HashSet<(Subject, &str)> = open
        .iter()
        .map(|receipt| (receipt.subject, receipt.id.as_str()))
        .collect();
    let mut purges = Vec::new();
    let mut held_shown = HashSet::new();
    let named = |subject: Subject, id: &str| {
        asked.contains(&(subject, id)) || unfilled.get(subject, id).is_some()
    };
    let read = read_log_naming(core, http, stop, check, &named, &mut |logged| {
        let (kind, payload) = match logged {
            Logged::Afresh => {
                since = Since::default();
                purges.clear();
                held_shown.clear();
                return Ok(());
            }
            Logged::Event(kind, payload) => (kind, payload),
        };
        let row = match (&payload.item, &payload.edge) {
            (Some(item), _) => (Subject::Item, item.id.clone()),
            (None, Some(edge)) => (Subject::Edge, edge.id.clone()),
            (None, None) => return Ok(()),
        };
        let removes = store::restored::removes_row(&kind);
        if removes {
            since.shown.remove(&row);
            since.removed.insert(row.clone());
        } else if asked.contains(&(row.0, row.1.as_str())) {
            since.removed.remove(&row);
            let shown = store::restored::shown_by(&*core.conn()?, &kind, &payload, None)?;
            let writes = shown.into_iter().map(|receipt| receipt.write_id);
            since.shown.entry(row.clone()).or_default().extend(writes);
        }
        let (Some(held), Some(carried)) = (
            unfilled.get(row.0, &row.1),
            store::restored::RowAt::carried(&payload),
        ) else {
            return Ok(());
        };
        if removes {
            let shown_first = held_shown.contains(&row);
            purges.push((kind, *payload, shown_first));
        } else if held.same_as(&carried) {
            held_shown.insert(row);
        }
        Ok(())
    });
    match read {
        Ok(true) => {}
        // A purge can stand in the part not read.
        Ok(false) => since = Since::default(),
        Err(error) if matches!(error, CoreError::Canceled) || error.is_rate_limited() => {
            return Err(error);
        }
        Err(error) => {
            crate::telemetry::degraded!(&error);
            since = Since::default();
        }
    }
    if purges.is_empty() {
        return Ok(since);
    }
    let mut conn = core.conn()?;
    let tx = conn.transaction()?;
    for (kind, payload, held_shown) in &purges {
        let life = store::restored::life_before(&tx, kind, payload)?;
        // `folder-setup/restored-item-not-given`: in a folder a purge shows no write.
        if store::restored::release_purged(&tx, kind, payload, *held_shown)? && !folder {
            store::restored::receipts_seen_in(&tx, kind, payload, life.as_deref())?;
        }
    }
    tx.commit()?;
    Ok(since)
}

#[derive(serde::Deserialize)]
struct Names<'a> {
    #[serde(borrow, default)]
    item: Option<Named<'a>>,
    #[serde(borrow, default)]
    edge: Option<Named<'a>>,
}

#[derive(serde::Deserialize)]
struct Named<'a> {
    #[serde(borrow)]
    id: std::borrow::Cow<'a, str>,
}

// Whether a frame can name a row asked for, read without decoding the rest of it.
fn may_name(data: &str, named: &dyn Fn(Subject, &str) -> bool) -> bool {
    match serde_json::from_str::<Names>(data) {
        Ok(Names {
            item: Some(item), ..
        }) => named(Subject::Item, item.id.as_ref()),
        Ok(Names {
            edge: Some(edge), ..
        }) => named(Subject::Edge, edge.id.as_ref()),
        Ok(_) => false,
        // Decoded whole, which refuses it.
        Err(_) => true,
    }
}

pub(crate) fn brought_as_set_aside(conn: &Connection, payload: &EventPayload) -> Result<bool> {
    Ok(match (&payload.item, &payload.edge) {
        (Some(item), _) => match (
            store::restored::held_item(conn, &item.id)?,
            filled_item(conn, &item.id)?,
        ) {
            (Some(held), Some(filled)) => {
                held.version == filled.version
                    && held.fingerprint().is_some()
                    && held.fingerprint() == filled.fingerprint()
            }
            _ => false,
        },
        (None, Some(edge)) => match (
            store::restored::held_edge(conn, &edge.id)?,
            filled_edge(conn, &edge.id)?,
        ) {
            (Some(held), Some(filled)) => {
                held.version == filled.version && held.fingerprint() == filled.fingerprint()
            }
            _ => false,
        },
        (None, None) => false,
    })
}

enum Logged {
    /// What was told so far proves nothing.
    Afresh,
    Event(String, Box<EventPayload>),
}

// Only events after the copy's own last event prove anything, read in one stream that starts with it, or in several that each start with the last event of the one before. Answers whether it read the log to its head.
fn read_log_naming(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    mut check: store::restored::LogCheck,
    named: &dyn Fn(Subject, &str) -> bool,
    tell: &mut dyn FnMut(Logged) -> Result<()>,
) -> Result<bool> {
    #[cfg(debug_assertions)]
    if crate::fault::fails(|| "restore-check-log-read")
        || crate::fault::named("restore-check-log-read").is_some()
    {
        return Err(CoreError::Network("restore-check-log-read".into()));
    }
    let bound = LOG_READ_TIMEOUT.min(crate::catch_up::whole_stream(core));
    let mut renewed = false;
    'read: loop {
        let asked = (check.anchor - 1).to_string();
        let reader = ask_unless_stopped(stop, http, move |http| {
            http.open_events(Some(&asked), None, bound)
        })?;
        let mut last = None;
        let opened_under = http.authorization();
        let mut frames = crate::sse::Frames::new(std::io::BufReader::new(reader));
        let mut head = None;
        let mut anchored = false;
        loop {
            crate::catch_up::refuse_if_stopped(stop)?;
            let frame = match frames.next_frame() {
                Ok(frame) => frame,
                Err(error) => match last {
                    Some(read) if crate::catch_up::past_its_bound(&error) => {
                        check = read_to(read)?;
                        continue 'read;
                    }
                    _ => return Err(CoreError::Network(error.to_string())),
                },
            };
            crate::catch_up::refuse_if_stopped(stop)?;
            let (id, name, data) = match frame {
                Some(crate::sse::Frame::Event { id, name, data }) => (id, name, data),
                Some(_) => continue,
                None => return Ok(false),
            };
            let Some(at) = id.as_deref() else {
                let payload = crate::reach::event_payload(name.as_deref(), None, &data)?;
                let kind = name.as_deref().unwrap_or(&payload.event_type);
                match (kind, head) {
                    ("stream_cursor", None) => {
                        head = Some(
                            payload
                                .cursor
                                .as_deref()
                                .and_then(crate::reach::cursor)
                                .ok_or_else(crate::reach::invalid)?,
                        );
                        continue;
                    }
                    ("stream_incomplete", _) => {
                        let ended = crate::catch_up::stream_ended(&payload);
                        if renewed || !crate::catch_up::credential_ended_the_stream(&ended) {
                            return Err(ended);
                        }
                        crate::catch_up::renew_for_ended_stream(http, stop, opened_under, ended)?;
                        renewed = true;
                        if let Some(read) = last {
                            check = read_to(read)?;
                        }
                        continue 'read;
                    }
                    // Aged out, behind or reached anew, where it is not live.
                    _ => return Ok(kind == "stream_live"),
                }
            };
            let at = crate::reach::cursor(at).ok_or_else(crate::reach::invalid)?;
            let head = head.ok_or_else(crate::reach::invalid)?;
            if at > head {
                return Ok(anchored);
            }
            if !anchored {
                let payload = crate::reach::event_payload(name.as_deref(), id.as_deref(), &data)?;
                let kind = name.as_deref().unwrap_or(&payload.event_type);
                if at != check.anchor
                    || !store::restored::same_print(
                        &check.print,
                        &store::restored::event_print(kind, &payload),
                    )
                {
                    tell(Logged::Afresh)?;
                    return Ok(false);
                }
                anchored = true;
                continue;
            }
            // An event the copy would have taken: this log is not the one it read.
            if at <= check.cursor {
                tell(Logged::Afresh)?;
                return Ok(false);
            }
            // Decoding every frame of a long log costs more than reading it.
            if name.as_deref().is_none_or(|name| {
                name.starts_with("item.") || name.starts_with("edge.") || name == "metadata.changed"
            }) && may_name(&data, named)
            {
                let payload = crate::reach::event_payload(name.as_deref(), id.as_deref(), &data)?;
                let kind = name.clone().unwrap_or_else(|| payload.event_type.clone());
                tell(Logged::Event(kind, Box::new(payload)))?;
            }
            last = Some((at, name, data));
        }
    }
}

fn read_to((at, name, data): (u64, Option<String>, String)) -> Result<store::restored::LogCheck> {
    let payload = crate::reach::event_payload(name.as_deref(), Some(&at.to_string()), &data)?;
    let kind = name.as_deref().unwrap_or(&payload.event_type);
    Ok(store::restored::LogCheck {
        cursor: at,
        anchor: at,
        print: store::restored::event_print(kind, &payload),
    })
}

pub(crate) fn compare(
    core: &Core,
    context: &mut crate::reach::Context,
    http: &Http,
    stop: &AtomicBool,
) -> Result<Option<Lost>> {
    let http = &context.http(http);
    let folder = store::restored::in_folder(&*core.conn()?)?;
    if !folder {
        {
            let mut conn = core.conn()?;
            let tx = conn.transaction()?;
            if store::restored::comparing(&tx)? {
                // The pin of each create moves with it.
                context.change_pins(&tx, || store::restored::take_answered_ids(&tx))?;
            }
            tx.commit()?;
        }
        read_since(core, http, stop, &[])?;
    }
    let (held_items, held_edges, removals, restored) = {
        let conn = core.conn()?;
        if !store::restored::comparing(&conn)? {
            return Ok(None);
        }
        let (items, edges) = store::restored::held_back(&conn)?;
        let removals = match folder {
            true => Vec::new(),
            false => store::restored::removal_receipts(&conn)?,
        };
        let restored = store::restored::restore_held(&conn)?;
        (items, edges, removals, restored)
    };
    let mut lost = Lost {
        items: Vec::new(),
        unproven: HashSet::new(),
        laid: HashMap::new(),
        held: Vec::new(),
        owed: Vec::new(),
        edges: Vec::new(),
        uploads: Vec::new(),
        taken_items: Vec::new(),
        taken_edges: Vec::new(),
    };
    let unheard = |subject: Subject, id: &str| -> Result<()> {
        let conn = core.conn()?;
        match folder {
            true => store::restored::row_judged(&conn, id)?,
            false => store::restored::set_aside(&conn, subject, id)?,
        }
        Ok(())
    };
    let mut reads = Reads::new(core, http, stop)?;
    let mut named: HashSet<(Subject, String)> = HashSet::new();
    let mut answers_held: Vec<String> = Vec::new();
    let reached = store::restored::last_reached(&*core.conn()?)?;
    reads.expect(
        held_items
            .iter()
            .map(|held| (held.id.as_str(), Some(held.r#type.as_str()))),
    );
    for mut held in held_items {
        named.insert((Subject::Item, held.id.clone()));
        if !folder {
            held.state = own_state_since(&*core.conn()?, &held)?;
        }
        if !store::untaken_creates_for_item(&*core.conn()?, &held.id)?.is_empty() {
            continue;
        }
        let Some(server) = heard(reads.item(&held.id))? else {
            unheard(Subject::Item, &held.id)?;
            continue;
        };
        let own = store::restored::item_receipts(&*core.conn()?, &held.id)?;
        let against = item_against(http, stop, &held, server.as_ref(), &own)?;
        let Some(against) = against.or(folder.then_some(Against::Unheld)) else {
            unheard(Subject::Item, &held.id)?;
            continue;
        };
        // Answered before the device was last up to date, so not by a restored server.
        if matches!(against, Against::Same | Against::Later)
            && let Some(answer) = own
                .iter()
                .rev()
                .find(|answer| answer.content_answered().is_some())
            && answer.seen
            && reached.is_some_and(|reached| answer.answered_at <= reached)
            && answer
                .content_answered()
                .map(|(version, print)| (version, Some(print.to_string())))
                == Some((held.version, held.fingerprint()))
        {
            answers_held.extend(answer.updated_at.clone());
        }
        if folder && against != Against::Behind {
            let conn = core.conn()?;
            if against == Against::Unheld
                && let Some(print) = held.fingerprint()
                && answered_as(&conn, &held.id, held.version, &print)?
            {
                store::restored::item_unproven(&conn, &held.id)?;
            }
            if against == Against::Later {
                crate::folder::descent_shown(&conn, &held)?;
            }
            store::restored::row_judged(&conn, &held.id)?;
        }
        match (against, server) {
            (Against::Same | Against::Later, Some(server))
                if metadata_lost(&*core.conn()?, &held, &server)? =>
            {
                lost.items.push(LostItem::Update {
                    held,
                    server: Box::new(server),
                    content: false,
                });
            }
            (Against::Later, Some(server))
                if store::refused_older(&*core.conn()?, Subject::Item, &held.id)? =>
            {
                lost.taken_items.push(server);
            }
            (Against::Same | Against::Later, _) => {}
            (against, server) => lost_item(&mut lost, against, held, server),
        }
    }
    reads.expect(
        held_edges
            .iter()
            .flat_map(|held| [&held.from_id, &held.to_id])
            .map(|end| (end.as_str(), None)),
    );
    for held in held_edges {
        named.insert((Subject::Edge, held.id.clone()));
        if !store::untaken_create_for_edge(&*core.conn()?, &held.id)?.is_empty() {
            continue;
        }
        let Some(server) = heard(reads.edge(&held))? else {
            unheard(Subject::Edge, &held.id)?;
            continue;
        };
        let against = edge_against(&*core.conn()?, &held, server.as_ref(), restored)?;
        match (against, server) {
            (Against::Later, Some(server))
                if store::refused_older(&*core.conn()?, Subject::Edge, &held.id)? =>
            {
                lost.taken_edges.push(server);
            }
            (Against::Same | Against::Later, _) => {}
            (against, server) => lost_edge(&mut lost, against, held, server),
        }
    }
    // A row the fill refused as older than the copy's is judged by the
    // copy's own row, set aside or not: the stream may have shown the write
    // that made it before the server went back.
    let refused = store::refused_older_rows(&*core.conn()?)?;
    let items = refused
        .iter()
        .filter(|(subject, _)| *subject == Subject::Item);
    reads.expect(items.map(|(_, id)| (id.as_str(), None)));
    for (subject, id) in refused {
        if !named.insert((subject, id.clone())) {
            continue;
        }
        match subject {
            Subject::Item => {
                let Some(held) = copy_item(&*core.conn()?, &id)? else {
                    continue;
                };
                let Some(server) = heard(reads.served_item(&id))? else {
                    unheard(Subject::Item, &id)?;
                    continue;
                };
                let own = store::restored::item_receipts(&*core.conn()?, &id)?;
                let Some(against) = item_against(http, stop, &held, server.as_ref(), &own)? else {
                    unheard(Subject::Item, &id)?;
                    continue;
                };
                match (against, server) {
                    (Against::Same | Against::Later, Some(server))
                        if metadata_lost(&*core.conn()?, &held, &server)? =>
                    {
                        lost.items.push(LostItem::Update {
                            held,
                            server: Box::new(server),
                            content: false,
                        });
                    }
                    (Against::Same | Against::Later, Some(server)) => {
                        lost.taken_items.push(server);
                    }
                    (against, server) => lost_item(&mut lost, against, held, server),
                }
            }
            Subject::Edge => {
                let Some(held) = copy_edge(&*core.conn()?, &id)? else {
                    continue;
                };
                let Some(server) = heard(reads.served_edge(&id))? else {
                    unheard(Subject::Edge, &id)?;
                    continue;
                };
                let against = edge_against(&*core.conn()?, &held, server.as_ref(), restored)?;
                match (against, server) {
                    (Against::Same | Against::Later, Some(server)) => {
                        lost.taken_edges.push(server);
                    }
                    (against, server) => lost_edge(&mut lost, against, held, server),
                }
            }
        }
    }
    if !folder && (restored || store::restored::checking(&*core.conn()?)?) {
        answers::judge(core, &mut reads, &mut lost, restored)?;
    }
    if !restored && !lost.went_back() {
        lost.let_go_removed(core, http, answers_held, stop)?;
    }
    let went_back = restored || !lost.items.is_empty() || !lost.edges.is_empty();
    // A removal is judged apart from the content: keeping content queues no state (`device/restored-state-kept`).
    let mut removed: HashSet<(Subject, String)> = HashSet::new();
    let items = removals
        .iter()
        .filter(|receipt| receipt.subject == Subject::Item);
    reads.expect(items.map(|receipt| (receipt.id.as_str(), None)));
    for receipt in removals {
        if (receipt.seen && !went_back) || !removed.insert((receipt.subject, receipt.id.clone())) {
            continue;
        }
        match receipt.subject {
            Subject::Item => {
                let Some(server) = heard(reads.item(&receipt.id))? else {
                    unheard(Subject::Item, &receipt.id)?;
                    continue;
                };
                let Some(server) = server else { continue };
                if item_lost(&receipt, Some(&HeldItem::of(&server)))
                    && !removal_waits(&*core.conn()?, &server.id, WriteKind::DeleteItem)?
                {
                    lost.items.push(LostItem::Remove(server));
                }
            }
            Subject::Edge => {
                let Some(server) = heard(reads.removed_edge(&receipt.id))? else {
                    unheard(Subject::Edge, &receipt.id)?;
                    continue;
                };
                let Some(server) = server else { continue };
                if !removal_waits(&*core.conn()?, &server.id, WriteKind::DeleteEdge)? {
                    lost.edges.push(LostEdge::Remove(server));
                }
            }
        }
    }
    let catalog = crate::catalog::load(&*core.conn()?)?;
    let cache = core.cache().ok();
    for item in &lost.items {
        let Some(held) = item.content() else {
            continue;
        };
        let Some(hash) = crate::body::embed::blob_ref_of(&catalog, &held.r#type, &held.properties)
        else {
            continue;
        };
        if let LostItem::Update { server, .. } = item
            && crate::body::embed::blob_ref_of(&catalog, &server.r#type, &server.properties)
                == Some(hash)
        {
            continue;
        }
        if cache.is_some_and(|cache| cache.held(hash).is_ok_and(|held| held.is_some()))
            && !lost.uploads.iter().any(|(kept, _)| kept == hash)
        {
            let mime_type = held
                .properties
                .get("mime_type")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("application/octet-stream");
            lost.uploads.push((hash.to_string(), mime_type.to_string()));
        }
    }
    Ok(Some(lost))
}

/// Whether the server answered a write of this device with this version of the item.
fn answered_as(conn: &Connection, id: &str, version: i64, print: &str) -> Result<bool> {
    let own = store::restored::receipt_fingerprint(conn, Subject::Item, id, version)?;
    Ok(own.as_deref() == Some(print))
}

fn removal_waits(conn: &Connection, id: &str, kind: WriteKind) -> Result<bool> {
    let waiting = match kind {
        WriteKind::DeleteEdge => store::waiting_writes(conn)?
            .into_iter()
            .filter(|row| row.edge_id.as_deref() == Some(id))
            .collect(),
        _ => store::waiting_writes_for_item(conn, id)?,
    };
    Ok(waiting
        .iter()
        .any(|row| row.kind == kind || (kind == WriteKind::DeleteItem && row.trashes())))
}

/// A folder's store queues nothing to put back (`folder-setup/restored-stops`): it takes what the server holds of rows the fill refused as older, and lets the rest go.
pub(crate) fn keep_taken(tx: &Connection, catalog: &Catalog, lost: Option<Lost>) -> Result<()> {
    for id in store::restored::unproven_items(tx)? {
        crate::folder::hold_to_judge(tx, &id)?;
    }
    for item in lost.iter().flat_map(|lost| &lost.taken_items) {
        store::take_server_item(tx, &item.as_wire(), Some(&item.tags), catalog)?;
    }
    for edge in lost.iter().flat_map(|lost| &lost.taken_edges) {
        store::take_server_edge(tx, &edge.as_wire())?;
    }
    keep(tx, catalog, None)
}

/// Queued in the transaction that completes the fill and before the queue is laid over the copy.
pub(crate) fn keep(tx: &Connection, catalog: &Catalog, lost: Option<Lost>) -> Result<()> {
    // Before the writes kept here are queued.
    let loses = |lost: &Lost| !lost.items.is_empty() || !lost.edges.is_empty();
    if store::restored::restore_held(tx)? || lost.as_ref().is_some_and(loses) {
        store::forget_own_text(tx)?;
    }
    let Some(lost) = lost else {
        store::restored::release_held_states(tx)?;
        store::forget_refused_older(tx)?;
        return store::restored::forget_change_receipts(tx);
    };
    answers::let_go_of_owed(tx, &lost)?;
    for item in &lost.taken_items {
        store::take_server_item(tx, &item.as_wire(), Some(&item.tags), catalog)?;
    }
    for edge in &lost.taken_edges {
        store::take_server_edge(tx, &edge.as_wire())?;
    }
    let mut kept: Vec<String> = Vec::new();
    let mut uploads: HashMap<String, String> = HashMap::new();
    for (hash, mime_type) in &lost.uploads {
        let upload = crate::files::queue_upload(tx, hash, mime_type)?;
        uploads.insert(hash.clone(), upload.id.clone());
        kept.push(upload.id);
    }
    let bytes_of = |item: &Item| -> Vec<String> {
        crate::body::embed::blob_ref_of(catalog, &item.r#type, &item.properties)
            .and_then(|hash| uploads.get(hash))
            .cloned()
            .into_iter()
            .collect()
    };
    let mut created: HashMap<String, String> = HashMap::new();
    let mut made_print: HashMap<String, Option<String>> = HashMap::new();
    for item in lost.items.iter().filter_map(LostItem::content) {
        store::restored::note_put_back(tx, &item.id)?;
    }
    for edge in lost.edges.iter().filter_map(LostEdge::content) {
        store::restored::note_put_back(tx, &edge.id)?;
    }
    for write in &lost.held {
        store::restored::forget_put_back(tx, write)?;
    }
    // Before the loop, which writes into the copy the order reads.
    let (steps, order, waits) = order::of(tx, lost.items, lost.edges)?;
    let mut writes: Vec<Vec<String>> = vec![Vec::new(); steps.len()];
    let mut edge_created: HashMap<String, String> = HashMap::new();
    for at in order {
        let from = kept.len();
        let mut rows_ahead = Vec::new();
        match &steps[at].row {
            LostRow::Item(LostItem::Create(held)) => {
                let create = keep_create(tx, catalog, held, &bytes_of(held), &mut kept)?;
                created.insert(held.id.clone(), create);
                made_print.insert(held.id.clone(), held.fingerprint());
            }
            LostRow::Item(LostItem::Update {
                held,
                server,
                content,
            }) => {
                keep_update(
                    tx,
                    catalog,
                    (held, lost.laid.get(&held.id)),
                    server,
                    *content,
                    &bytes_of(held),
                    &mut kept,
                )?;
            }
            LostRow::Item(LostItem::Remove(_)) if steps[at].back == TrashBack::Nothing => {}
            LostRow::Item(LostItem::Remove(server)) => {
                let alone = steps[at].back != TrashBack::Whole;
                let taken = &steps[at].takes;
                crate::restored_rows::keep_undeclared(tx, catalog, Some(taken))?;
                rows_ahead = store::restored::kept_rows_of(tx, taken)?;
                show_item(tx, catalog, server)?;
                kept.extend(queue_state(tx, server, ItemState::Trashed, alone)?);
                for held in &steps[at].named {
                    kept.extend(queue_state(tx, held, ItemState::Trashed, true)?);
                }
            }
            LostRow::Edge(LostEdge::Create(held)) => {
                let create = keep_edge_create(tx, held)?;
                edge_created.insert(held.id.clone(), create.clone());
                made_print.insert(held.id.clone(), Some(held.fingerprint()));
                kept.push(create);
            }
            LostRow::Edge(LostEdge::Update { held, server }) => {
                if let Some(id) = keep_edge_update(tx, held, server)? {
                    kept.push(id);
                }
            }
            LostRow::Edge(LostEdge::Remove(server)) => {
                show_edge(tx, server)?;
                let delete = crate::edge_writes::queue_edge_delete(tx, server, &[])?.id;
                store::set_base(tx, &delete, server.version, Some(&server.fingerprint()))?;
                kept.push(delete);
            }
        }
        writes[at] = kept[from..].to_vec();
        let writes_ahead = waits[at].iter().flat_map(|at| &writes[*at]);
        let ahead: Vec<&String> = writes_ahead.chain(&rows_ahead).collect();
        for write in writes[at].iter().filter(|_| !ahead.is_empty()) {
            store::restored::go_after(tx, write, &ahead)?;
        }
    }
    // A write waiting on a row the server no longer holds is sent only once the create that puts the row back is answered.
    let kept_ids: HashSet<String> = kept.iter().cloned().collect();
    for row in store::queued_writes(tx)? {
        if kept_ids.contains(&row.id) {
            continue;
        }
        let waiting = matches!(row.verdict, None | Some(Verdict::Blocked | Verdict::Dead));
        let refused_missing = row.verdict == Some(Verdict::Refused)
            && !row.kind.rows()
            && matches!(
                row.reason.as_deref(),
                Some("item_not_found" | "edge_not_found")
            );
        if !waiting && !refused_missing {
            continue;
        }
        let edge_create = row.edge_id.as_ref().and_then(|edge| edge_created.get(edge));
        let creates: Vec<&String> = [&row.item_id, &row.to_id]
            .into_iter()
            .flatten()
            .filter_map(|named| created.get(named))
            .chain(edge_create)
            .collect();
        // The server lacks the edge, so with none made again there is nothing to remove.
        let removed = refused_missing && row.kind == WriteKind::DeleteEdge && edge_create.is_none();
        if creates.is_empty() || removed {
            continue;
        }
        let mut depends_on = row.depends_on.clone();
        for create in creates {
            if !depends_on.contains(create) {
                depends_on.push(create.clone());
            }
        }
        if depends_on != row.depends_on {
            store::restored::wait_on(tx, &row.id, &depends_on)?;
        }
        if row.kind.rows() {
            continue;
        }
        store::restored::send_afresh(tx, &row.id)?;
        if row.kind == WriteKind::ReplaceTags {
            store::forget_read_tags(tx, &row.id)?;
        }
        store::forget_read_revision(tx, &row.id)?;
        let over_create = match row.kind {
            WriteKind::UpdateItem | WriteKind::DeleteItem | WriteKind::TrashNamedItem => row
                .item_id
                .as_ref()
                .is_some_and(|item| created.contains_key(item)),
            WriteKind::UpdateEdge => row
                .edge_id
                .as_ref()
                .is_some_and(|edge| edge_created.contains_key(edge)),
            _ => false,
        };
        if over_create && row.base_version.is_some() {
            let print = row
                .edge_id
                .as_ref()
                .filter(|_| row.kind == WriteKind::UpdateEdge)
                .or(row.item_id.as_ref())
                .and_then(|made| made_print.get(made).cloned().flatten());
            store::rebase(tx, &row.id, 1, print.as_deref())?;
        }
        if refused_missing {
            kept.push(row.id);
        }
    }
    for id in &kept {
        if store::restored::recovery(tx, id)?.is_none()
            && let Some(row) = store::queued_write(tx, id)?
            && let Some(subject) = row.item_id.as_deref().or(row.edge_id.as_deref())
        {
            store::restored::keep_recovery(tx, id, subject, None)?;
        }
        store::record_verdict(
            tx,
            id,
            &store::Answered {
                verdict: Verdict::Blocked,
                reason: Some(BlockedReason::ServerRestored.as_str()),
                answer: None,
                conflicted_copy_id: None,
            },
        )?;
    }
    store::restored::release_held_back(tx)?;
    store::forget_refused_older(tx)?;
    store::restored::forget_change_receipts(tx)
}

fn show_item(tx: &Connection, catalog: &Catalog, item: &Item) -> Result<()> {
    if !store::item_held(tx, &item.id)? {
        store::upsert_item(
            tx,
            &item.as_wire(),
            Some(&item.tags),
            &catalog.indexing(&item.r#type),
        )?;
    } else if store::refused_older(tx, Subject::Item, &item.id)? {
        store::place_server_item(tx, &item.as_wire(), Some(&item.tags), catalog)?;
    }
    crate::write::pin_unless_declared(tx, catalog, &item.r#type, item.tier, &item.id)
}

fn show_edge(tx: &Connection, edge: &Edge) -> Result<()> {
    if store::edge_by_id(tx, &edge.id)?.is_none() {
        store::upsert_edge(tx, &edge.as_wire())?;
    } else if store::refused_older(tx, Subject::Edge, &edge.id)? {
        store::place_server_edge(tx, &edge.as_wire())?;
    }
    Ok(())
}

fn enqueue(
    tx: &Connection,
    kind: WriteKind,
    subject: &Item,
    base_version: Option<i64>,
    payload: &str,
    depends_on: &[String],
) -> Result<String> {
    Ok(store::enqueue(
        tx,
        &store::NewWrite {
            kind,
            item_id: Some(&subject.id),
            to_id: None,
            edge_id: None,
            namespace: None,
            tag: None,
            blob: None,
            base_version,
            payload,
            depends_on,
        },
    )?
    .id)
}

fn keep_create(
    tx: &Connection,
    catalog: &Catalog,
    held: &Item,
    bytes: &[String],
    kept: &mut Vec<String>,
) -> Result<String> {
    let draft = Draft {
        r#type: held.r#type.clone(),
        id: Some(held.id.clone()),
        properties: held.properties.clone(),
        tags: Vec::new(),
        tier: held.tier,
        state: (held.state == ItemState::Archived).then_some(ItemState::Archived),
        source: store::restored::source_named(tx, held)?,
        source_id: held.source_id.clone(),
        occurred_at: Some(held.occurred_at.clone()),
        capture_latitude: held.capture_latitude,
        capture_longitude: held.capture_longitude,
        edges: Default::default(),
        base_version: None,
    };
    let payload = draft.payload(&held.id)?;
    // At version 0, as every row a waiting create shows (`Draft::wire`).
    let mut row = held.as_wire();
    row.version = 0;
    store::upsert_item(tx, &row, Some(&held.tags), &catalog.indexing(&held.r#type))?;
    crate::write::pin_unless_declared(tx, catalog, &held.r#type, held.tier, &held.id)?;
    let mut payload: serde_json::Value = serde_json::from_str(&payload)?;
    payload["mode"] = "create_only".into();
    // The create goes first: a write already waiting on the item is made to wait on it, and a create that followed that write would wait forever.
    let create = store::enqueue_first(
        tx,
        &store::NewWrite {
            kind: WriteKind::CreateItem,
            item_id: Some(&held.id),
            to_id: None,
            edge_id: None,
            namespace: None,
            tag: None,
            blob: None,
            base_version: None,
            payload: &payload.to_string(),
            depends_on: bytes,
        },
    )?
    .id;
    store::restored::keep_recovery(tx, &create, &held.id, Some(held))?;
    store::restored::set_phase(tx, &create, store::restored::Phase::Create)?;
    kept.push(create.clone());
    for tag in missing_tags(
        held,
        &Item {
            tags: Vec::new(),
            ..held.clone()
        },
    ) {
        kept.push(queue_tag(tx, held, &tag, std::slice::from_ref(&create))?);
    }
    Ok(create)
}

fn keep_update(
    tx: &Connection,
    catalog: &Catalog,
    (held, laid): (&Item, Option<&(i64, Option<String>)>),
    server: &Item,
    content: bool,
    bytes: &[String],
    kept: &mut Vec<String>,
) -> Result<()> {
    show_item(tx, catalog, server)?;
    let mut edit = Edit {
        properties: held.properties.clone(),
        base_version: Some(server.version),
        source_id: held
            .source_id
            .clone()
            .filter(|key| server.source_id.as_ref() != Some(key)),
        r#type: (held.r#type != server.r#type).then(|| held.r#type.clone()),
        tier: held.tier.filter(|tier| server.tier != Some(*tier)),
        occurred_at: (held.occurred_at != server.occurred_at).then(|| held.occurred_at.clone()),
        clear_occurred_at: false,
        replace_properties: true,
        clear_properties: Vec::new(),
        exact: false,
    };
    let changed = edit.properties != server.properties
        || edit.source_id.is_some()
        || edit.r#type.is_some()
        || edit.tier.is_some()
        || edit.occurred_at.is_some();
    // Whole, it would meet each change since that base as a conflict (`device/restored-answer-base`).
    if laid.is_some() {
        edit.replace_properties = false;
        edit.properties
            .retain(|name, value| server.properties.get(name) != Some(value));
        let lacks = |name: &&String| !held.properties.contains_key(*name);
        edit.clear_properties = server.properties.keys().filter(lacks).cloned().collect();
    }
    let edit = (content && changed).then_some(edit);
    let tags = missing_tags(held, server);
    match own_state_lost(tx, held, server)? {
        // `device/restored-tags-after-restore` and `device/restored-edit-after-restore`.
        Some(state) if server.state == ItemState::Trashed => {
            let queued = queue_state_with(tx, server, state, false, |restore| {
                tags.iter()
                    .map(|tag| queue_tag(tx, held, tag, &[restore.to_string()]))
                    .collect()
            })?;
            let edit = match (&edit, queued.first()) {
                (Some(edit), Some(restore)) => {
                    let mut after = bytes.to_vec();
                    after.push(restore.clone());
                    Some(keep_edit(tx, (held, laid), server, edit, &after)?)
                }
                _ => None,
            };
            kept.extend(queued);
            kept.extend(edit);
        }
        state => {
            if let Some(edit) = &edit {
                kept.push(keep_edit(tx, (held, laid), server, edit, bytes)?);
            }
            for tag in &tags {
                kept.push(queue_tag(tx, held, tag, &[])?);
            }
            if let Some(state) = state {
                kept.extend(queue_state(tx, server, state, false)?);
            }
        }
    }
    Ok(())
}

fn keep_edit(
    tx: &Connection,
    (held, laid): (&Item, Option<&(i64, Option<String>)>),
    server: &Item,
    edit: &Edit,
    depends_on: &[String],
) -> Result<String> {
    store::hold_beneath_item(tx, &held.id)?;
    let (version, print) = laid
        .cloned()
        .unwrap_or_else(|| (server.version, server.fingerprint()));
    let update = enqueue(
        tx,
        WriteKind::UpdateItem,
        held,
        Some(version),
        &edit.payload(version)?,
        depends_on,
    )?;
    store::set_base_fingerprint(tx, &update, print.as_deref())?;
    // What the edit changes is what a later edit waits with.
    let read = serde_json::json!({ "properties": server.properties });
    store::record_read(tx, &update, &read)?;
    store::restored::keep_recovery(tx, &update, &held.id, Some(held))?;
    if laid.is_some() {
        store::restored::set_phase(tx, &update, store::restored::Phase::Merge)?;
    }
    Ok(update)
}

// `device/restored-tags-add-only`.
fn queue_tag(tx: &Connection, held: &Item, tag: &str, depends_on: &[String]) -> Result<String> {
    let payload = serde_json::json!({ "tags": [tag] }).to_string();
    store::hold_beneath_item(tx, &held.id)?;
    store::add_tags(tx, &held.id, &[tag.to_string()])?;
    store::reindex_item(tx, &held.id)?;
    Ok(store::enqueue(
        tx,
        &store::NewWrite {
            kind: WriteKind::AddTag,
            item_id: Some(&held.id),
            to_id: None,
            edge_id: None,
            namespace: None,
            tag: Some(tag),
            blob: None,
            base_version: None,
            payload: &payload,
            depends_on,
        },
    )?
    .id)
}

// Every lifecycle write names the state, version and fingerprint the server held when the copy was compared, or for an archive behind a restore the state the restore leaves (`device/restored-own-metadata`, `device/restored-archive-from-bin`, `device/restored-delete-transition`, `device/restored-restore-guarded`, `device/restored-state-guarded`).
fn queue_state(
    tx: &Connection,
    server: &Item,
    state: ItemState,
    alone: bool,
) -> Result<Vec<String>> {
    queue_state_with(tx, server, state, alone, |_| Ok(Vec::new()))
}

/// `queue_state`, queuing what `after_restore` queues between a restore and the archive behind it.
fn queue_state_with(
    tx: &Connection,
    server: &Item,
    state: ItemState,
    alone: bool,
    after_restore: impl FnOnce(&str) -> Result<Vec<String>>,
) -> Result<Vec<String>> {
    if server.state != ItemState::Trashed
        || !matches!(state, ItemState::Active | ItemState::Archived)
    {
        return Ok(vec![queue_step(tx, server, state, alone, None)?]);
    }
    let restore = queue_step(tx, server, ItemState::Active, false, None)?;
    let mut queued = vec![restore.clone()];
    queued.extend(after_restore(&restore)?);
    // `device/restored-archive-from-bin`: the bin has no transition to archived.
    if state == ItemState::Archived {
        let restored = Item {
            state: ItemState::Active,
            ..server.clone()
        };
        queued.push(queue_step(tx, &restored, state, false, Some(&restore))?);
    }
    Ok(queued)
}

fn queue_step(
    tx: &Connection,
    server: &Item,
    state: ItemState,
    alone: bool,
    after: Option<&str>,
) -> Result<String> {
    let from = server.state.as_str();
    let (kind, payload) = match (server.state, state) {
        (_, ItemState::Trashed) if alone => (
            WriteKind::TrashNamedItem,
            serde_json::json!({ "version": server.version, "from": from }).to_string(),
        ),
        (ItemState::Trashed, ItemState::Active) => (WriteKind::RestoreItem, "{}".to_string()),
        _ => (
            WriteKind::TransitionItem,
            serde_json::json!({ "state": state.as_str(), "from": from }).to_string(),
        ),
    };
    let mut depends_on = store::untaken_creates_for_item(tx, &server.id)?;
    depends_on.extend(after.map(str::to_string));
    store::hold_beneath_item(tx, &server.id)?;
    let queued = store::enqueue(
        tx,
        &store::NewWrite {
            kind,
            item_id: Some(&server.id),
            to_id: None,
            edge_id: None,
            namespace: None,
            tag: None,
            blob: None,
            base_version: Some(server.version),
            payload: &payload,
            depends_on: &depends_on,
        },
    )?;
    store::set_base_fingerprint(tx, &queued.id, server.fingerprint().as_deref())?;
    store::set_item_state(tx, &server.id, state, &queued.queued_at)?;
    if kind.deletes_item() || state == ItemState::Trashed {
        store::record_read(tx, &queued.id, &serde_json::to_value(server)?)?;
    }
    Ok(queued.id)
}

fn keep_edge_create(tx: &Connection, held: &Edge) -> Result<String> {
    let draft = EdgeDraft {
        from_id: held.from_id.clone(),
        to_id: held.to_id.clone(),
        edge_type: held.edge_type.clone(),
        properties: held.properties.clone(),
        id: Some(held.id.clone()),
    };
    let payload = draft.payload(&held.id)?;
    let mut depends_on: Vec<String> = Vec::new();
    for end in [&held.from_id, &held.to_id] {
        for create in store::untaken_creates_for_item(tx, end)? {
            if !depends_on.contains(&create) {
                depends_on.push(create);
            }
        }
    }
    let mut row = held.as_wire();
    row.version = 0;
    store::upsert_edge(tx, &row)?;
    let queued = store::enqueue_first(
        tx,
        &store::NewWrite {
            kind: WriteKind::CreateEdge,
            item_id: Some(&held.from_id),
            to_id: Some(&held.to_id),
            edge_id: Some(&held.id),
            namespace: None,
            tag: None,
            blob: None,
            base_version: None,
            payload: &payload,
            depends_on: &depends_on,
        },
    )?;
    Ok(queued.id)
}

fn keep_edge_update(tx: &Connection, held: &Edge, server: &Edge) -> Result<Option<String>> {
    // `device/restored-edge-lost-only`
    let mut lost = held.properties.clone();
    lost.retain(|key, value| server.properties.get(key) != Some(value));
    let edit = EdgeEdit {
        properties: lost,
        base_version: Some(server.version),
        from_id: (held.from_id != server.from_id).then(|| held.from_id.clone()),
        to_id: (held.to_id != server.to_id).then(|| held.to_id.clone()),
    };
    if edit.is_empty() {
        if store::refused_older(tx, Subject::Edge, &server.id)? {
            store::place_server_edge(tx, &server.as_wire())?;
        }
        return Ok(None);
    }
    show_edge(tx, server)?;
    let mut depends_on = store::untaken_create_for_edge(tx, &server.id)?;
    for end in [&edit.from_id, &edit.to_id].into_iter().flatten() {
        for create in store::untaken_creates_for_item(tx, end)? {
            if !depends_on.contains(&create) {
                depends_on.push(create);
            }
        }
    }
    store::hold_beneath_edge(tx, &server.id)?;
    let queued = store::enqueue(
        tx,
        &store::NewWrite {
            kind: WriteKind::UpdateEdge,
            item_id: Some(&server.from_id),
            to_id: Some(&server.to_id),
            edge_id: Some(&server.id),
            namespace: None,
            tag: None,
            blob: None,
            base_version: Some(server.version),
            payload: &edit.payload(server.version)?,
            depends_on: &depends_on,
        },
    )?;
    store::set_base_fingerprint(tx, &queued.id, Some(&server.fingerprint()))?;
    Ok(Some(queued.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEN: &str = "2026-11-19T10:00:00.000Z";
    const PAST_TEN: &str = "2026-11-19T10:05:00.000Z";

    fn receipt(removal: bool, version: Option<i64>, at: Option<&str>) -> Receipt {
        Receipt {
            write_id: "w".into(),
            subject: Subject::Item,
            id: "i".into(),
            version,
            updated_at: at.map(str::to_string),
            known_at_send: None,
            removal,
            answered_at: 0,
            seen: false,
            fingerprint: None,
            kind: None,
            base: store::restored::Base::Unproven,
        }
    }

    fn at(version: i64, at: &str) -> Stamp {
        Stamp {
            version,
            updated_at: at.into(),
        }
    }

    fn item_at(version: i64, when: &str, trashed: bool, print: Option<&str>) -> HeldItem {
        HeldItem {
            stamp: at(version, when),
            trashed,
            restored_at: (!trashed).then(|| when.into()),
            fingerprint: print.map(str::to_string),
        }
    }

    fn edge_at(version: i64, when: &str, print: &str) -> HeldEdge {
        HeldEdge {
            stamp: at(version, when),
            fingerprint: print.into(),
        }
    }

    fn answered(version: i64, print: &str) -> Receipt {
        Receipt {
            fingerprint: Some(print.into()),
            kind: Some(WriteKind::UpdateItem),
            ..receipt(false, Some(version), Some(PAST_TEN))
        }
    }

    #[test]
    fn a_change_kept_with_no_fingerprint_is_lost_where_the_server_lacks_it_or_holds_an_earlier_stamp()
     {
        let taken = receipt(false, Some(3), Some(PAST_TEN));
        assert!(item_lost(&taken, None));
        assert!(item_lost(&taken, Some(&item_at(2, PAST_TEN, false, None))));
        assert!(item_lost(&taken, Some(&item_at(3, TEN, false, None))));
        assert!(!item_lost(&taken, Some(&item_at(3, PAST_TEN, false, None))));
        assert!(!item_lost(&taken, Some(&item_at(4, TEN, true, None))));
        assert!(edge_lost(&taken, None));
        assert!(edge_lost(&taken, Some(&edge_at(2, PAST_TEN, "1:a"))));
        assert!(!edge_lost(&taken, Some(&edge_at(3, PAST_TEN, "1:a"))));
        let missing = receipt(false, None, None);
        assert!(item_lost(&missing, None));
        assert!(!item_lost(&missing, Some(&item_at(1, TEN, false, None))));
        assert!(!edge_lost(&missing, Some(&edge_at(1, TEN, "1:a"))));
    }

    #[test]
    fn a_change_is_held_only_at_the_version_and_fingerprint_its_answer_gave_whatever_the_time() {
        let taken = answered(3, "1:a");
        assert!(!item_lost(
            &taken,
            Some(&item_at(3, TEN, false, Some("1:a")))
        ));
        // Another text under the same number, at a later time: a restore gave version 3 again.
        assert!(item_lost(
            &taken,
            Some(&item_at(3, "2026-11-19T11:00:00.000Z", false, Some("1:b")))
        ));
        // A later version is held only where the history holds the answer's, which the caller reads.
        assert!(item_lost(
            &taken,
            Some(&item_at(4, "2026-11-19T11:00:00.000Z", false, Some("1:a")))
        ));
        assert!(item_lost(&taken, Some(&item_at(3, PAST_TEN, false, None))));
        let mut edge = answered(3, "1:a");
        edge.subject = Subject::Edge;
        assert!(!edge_lost(&edge, Some(&edge_at(5, TEN, "1:a"))));
        assert!(edge_lost(
            &edge,
            Some(&edge_at(4, "2026-11-19T11:00:00.000Z", "1:c"))
        ));
        // A restore or a transition keeps the version, so it is judged by time.
        let moved = Receipt {
            kind: Some(WriteKind::TransitionItem),
            ..answered(3, "1:a")
        };
        assert!(moved.content_answered().is_none());
        assert!(item_lost(
            &moved,
            Some(&item_at(3, TEN, false, Some("1:a")))
        ));
        assert!(!item_lost(
            &moved,
            Some(&item_at(3, PAST_TEN, false, Some("1:a")))
        ));
    }

    #[test]
    fn a_removal_is_lost_only_where_the_row_stands_again_as_it_was_removed_over() {
        let removed = receipt(true, Some(3), Some(TEN));
        assert!(item_lost(&removed, Some(&item_at(3, TEN, false, None))));
        assert!(item_lost(
            &removed,
            Some(&item_at(3, "2026-11-19T09:00:00.000Z", false, None))
        ));
        assert!(item_lost(
            &removed,
            Some(&item_at(2, PAST_TEN, false, None))
        ));
        assert!(!item_lost(
            &removed,
            Some(&item_at(3, PAST_TEN, false, None))
        ));
        assert!(!item_lost(&removed, Some(&item_at(4, TEN, false, None))));
        // Another client's tag on the restored server.
        let tagged = HeldItem {
            restored_at: None,
            ..item_at(3, PAST_TEN, false, None)
        };
        assert!(item_lost(&removed, Some(&tagged)));
        assert!(!item_lost(&removed, Some(&item_at(3, TEN, true, None))));
        assert!(!item_lost(&removed, None));
        let unseen = receipt(true, Some(3), None);
        assert!(item_lost(&unseen, Some(&item_at(3, PAST_TEN, false, None))));
        let edge = receipt(true, None, None);
        assert!(edge_lost(&edge, Some(&edge_at(1, TEN, "1:a"))));
        assert!(!edge_lost(&edge, None));
    }

    fn edge(version: i64, weight: i64) -> Edge {
        Edge {
            id: "e".into(),
            from_id: "a".into(),
            to_id: "b".into(),
            edge_type: "references".into(),
            properties: serde_json::json!({ "weight": weight })
                .as_object()
                .unwrap()
                .clone(),
            version,
            created_at: TEN.into(),
            updated_at: TEN.into(),
        }
    }

    #[test]
    fn an_edge_this_device_wrote_is_lost_at_or_below_its_answer_s_version_with_other_content() {
        let conn = store::testing::conn();
        let mine = edge(2, 2);
        conn.execute(
            "INSERT INTO answer_receipts
               (write_id, subject, id, version, removal, answered_at, seen, fingerprint, kind, base)
             VALUES ('w', 'edge', 'e', 2, 0, ?1, 0, ?2, 'update_edge', 'unproven')",
            rusqlite::params![store::now_millis(), mine.fingerprint()],
        )
        .unwrap();
        let against = |held: &Edge, server: Edge, restore_found: bool| {
            edge_against(&conn, held, Some(&server), restore_found).unwrap()
        };

        for restore_found in [false, true] {
            assert_eq!(against(&mine, edge(2, 2), restore_found), Against::Same);
            assert_eq!(against(&mine, edge(3, 2), restore_found), Against::Later);
            assert_eq!(against(&mine, edge(2, 3), restore_found), Against::Behind);
            assert_eq!(against(&mine, edge(1, 1), restore_found), Against::Behind);
            // The copy took another writer's later change: judged as an edge it only took.
            let theirs = edge(4, 4);
            assert_eq!(against(&theirs, edge(3, 3), restore_found), Against::Behind);
            assert_eq!(against(&theirs, edge(3, 2), restore_found), Against::Behind);
            assert_eq!(against(&theirs, edge(4, 4), restore_found), Against::Same);
            assert_eq!(against(&theirs, edge(5, 5), restore_found), Against::Later);
            assert_eq!(
                edge_against(&conn, &mine, None, restore_found).unwrap(),
                Against::Gone
            );
        }
        // Another writer moved the edge past this device's answer, unless a restore was found.
        assert_eq!(against(&mine, edge(3, 3), false), Against::Later);
        assert_eq!(against(&mine, edge(3, 3), true), Against::Behind);
    }

    #[test]
    fn a_row_moved_on_by_another_writer_is_later_and_one_behind_is_not_where_no_fingerprint_is_held()
     {
        let held = (3, TEN);
        assert_eq!(by_time(held, (3, TEN), false), Against::Same);
        assert_eq!(
            by_time(held, (4, "2026-11-19T10:00:01.000Z"), false),
            Against::Later
        );
        assert_eq!(
            by_time(held, (2, "2026-11-19T09:00:00.000Z"), true),
            Against::Behind
        );
        assert_eq!(by_time(held, (3, PAST_TEN), true), Against::Later);
        assert_eq!(by_time(held, (3, PAST_TEN), false), Against::Behind);
        assert_eq!(
            by_time(held, (4, "2026-11-19T09:00:00.000Z"), true),
            Against::Behind
        );
        assert_eq!(by_time(held, (3, "not a time"), true), Against::Behind);
    }

    #[test]
    fn a_read_that_answers_about_its_row_alone_says_nothing_of_a_loss() {
        let server = |status: u16| CoreError::Server {
            status,
            code: "x".into(),
            message: String::new(),
            details: None,
            request_id: None,
        };
        assert!(says_nothing(&CoreError::Decoding("x".into())));
        assert!(says_nothing(&CoreError::Forbidden {
            code: "forbidden".into(),
            message: String::new(),
            server: None,
        }));
        assert!(says_nothing(&server(409)));
        // The witness: the server, the network or the credential failing still ends the catch-up.
        assert!(!says_nothing(&server(503)));
        assert!(!says_nothing(&CoreError::Network("x".into())));
        assert!(!says_nothing(&CoreError::Unauthorized {
            code: "unauthorized".into(),
            message: String::new(),
            server: None,
        }));
    }

    fn payload(item: Option<(&str, i64, &str)>) -> EventPayload {
        let mut body = serde_json::json!({ "event_type": "item.updated" });
        if let Some((id, version, at)) = item {
            body["item"] = serde_json::json!({
                "id": id, "type": "note", "properties": {}, "state": "active", "tier": "library",
                "version": version, "schema_version": 1, "source": "s",
                "occurred_at": at, "created_at": at, "updated_at": at, "last_activity_at": at,
            });
        }
        serde_json::from_value(body).unwrap()
    }

    fn anchored(cursor: u64, anchor: u64, print: &str) -> Opening {
        Opening {
            cursor,
            fingerprint: None,
            anchor: Some((anchor, print.into())),
            settled: false,
            opened: 0,
            generation: 0,
            whole: Vec::new(),
            proven: false,
            checked: false,
            folder: false,
        }
    }

    fn checked(resume_checked: Option<bool>) -> EventPayload {
        EventPayload {
            resume_checked,
            ..payload(None)
        }
    }

    #[test]
    fn a_stream_opened_at_the_cursor_with_its_fingerprint_needs_the_server_to_say_it_compared() {
        let at = "2026-11-19T10:00:00.000Z";
        let conn = store::testing::conn();
        let print = "0".repeat(31) + "7";
        store::set_cursor(&conn, "7", Some(&print)).unwrap();
        store::restored::set_anchor(&conn, "7", "x").unwrap();
        let mut opening = Opening::read(&conn, "7", true).unwrap();
        assert_eq!(
            (opening.from(), opening.fingerprint()),
            ("7".into(), Some(print.as_str()))
        );
        assert_eq!(
            opening.heard("stream_cursor", None, &checked(None)),
            Heard::Unchecked
        );
        assert_eq!(
            opening.heard("stream_cursor", None, &checked(Some(true))),
            Heard::Take
        );
        assert_eq!(
            opening.heard("item.updated", Some("7"), &payload(Some(("b", 1, at)))),
            Heard::Again
        );
        assert_eq!(
            opening.heard("item.updated", Some("8"), &payload(Some(("b", 1, at)))),
            Heard::Take
        );
        // `resume_checked: false` is the server's word that it no longer holds the cursor's event.
        let mut retired = Opening::read(&conn, "7", true).unwrap();
        assert_eq!(
            retired.heard("stream_cursor", None, &checked(Some(false))),
            Heard::Take
        );
        store::meta_set(&conn, crate::folder::settings_file::META_FOLDER, "f").unwrap();
        let mut followed = Opening::read(&conn, "7", true).unwrap();
        assert!(matches!(
            followed.heard("stream_cursor", None, &checked(Some(false))),
            Heard::Went(reason) if crate::catch_up::divergence(&reason)
                == Some(crate::model::HydrateRestart::HeadAgedOut)
        ));

        store::set_cursor(&conn, "7", None).unwrap();
        let unprinted = Opening::read(&conn, "7", true).unwrap();
        assert_eq!(
            (unprinted.from(), unprinted.fingerprint()),
            ("6".into(), None)
        );
    }

    #[test]
    fn a_copy_with_no_fingerprint_asks_at_the_anchor_and_tells_another_event_apart() {
        let at = "2026-11-19T10:00:00.000Z";
        let taken = payload(Some(("a", 2, at)));
        let print = store::restored::event_print("item.updated", &taken);
        let mut same = anchored(7, 7, &print);
        assert_eq!(same.from(), "6");
        assert_eq!(
            same.heard("stream_cursor", None, &payload(None)),
            Heard::Take
        );
        assert_eq!(same.heard("item.updated", Some("7"), &taken), Heard::Again);
        assert_eq!(
            same.heard("item.updated", Some("8"), &payload(Some(("b", 1, at)))),
            Heard::Take
        );

        let mut other = anchored(7, 7, &print);
        assert!(matches!(
            other.heard("item.updated", Some("7"), &payload(Some(("b", 1, at)))),
            Heard::Went(reason) if crate::catch_up::divergence(&reason)
                == Some(crate::model::HydrateRestart::HeadPastLog)
        ));

        let mut lagging = anchored(9, 7, &print);
        assert_eq!(
            lagging.heard("item.updated", Some("8"), &payload(Some(("b", 1, at)))),
            Heard::Again
        );
        assert_eq!(
            lagging.heard("item.updated", Some("10"), &payload(Some(("b", 2, at)))),
            Heard::Take
        );

        let mut early = anchored(7, 7, &print);
        assert_eq!(
            early.heard("item.updated", Some("6"), &payload(Some(("b", 1, at)))),
            Heard::Again
        );
        assert!(matches!(
            early.heard("item.updated", Some("7"), &payload(Some(("b", 1, at)))),
            Heard::Went(_)
        ));
    }

    #[test]
    fn an_anchor_kept_with_no_fingerprint_is_compared_without_one() {
        let at = "2026-11-19T10:00:00.000Z";
        let taken = payload(Some(("a", 2, at)));
        assert_eq!(
            anchored(7, 7, "item.updated a 2 2026-11-19T10:00:00.000Z").heard(
                "item.updated",
                Some("7"),
                &taken
            ),
            Heard::Again
        );
        // The witness: a print with another fingerprint is another event.
        assert!(matches!(
            anchored(7, 7, "item.updated a 2 2026-11-19T10:00:00.000Z 1:00").heard(
                "item.updated",
                Some("7"),
                &taken
            ),
            Heard::Went(_)
        ));
    }

    #[test]
    fn a_fill_asks_from_its_cursor_though_the_copy_keeps_an_anchor() {
        let conn = store::testing::conn();
        store::restored::set_anchor(&conn, "7", "x").unwrap();
        assert_eq!(Opening::read(&conn, "7", true).unwrap().from(), "6");
        let mut filling = Opening::read(&conn, "7", false).unwrap();
        assert_eq!(filling.from(), "7");
        assert_eq!(
            filling.heard("item.updated", Some("8"), &payload(None)),
            Heard::Take
        );
    }

    #[test]
    fn a_stream_with_no_anchor_takes_nothing_at_or_before_its_cursor_again() {
        let conn = store::testing::conn();
        let mut opening = Opening::read(&conn, "10", true).unwrap();
        assert_eq!(opening.from(), "10");
        assert_eq!(
            opening.heard("item.updated", Some("10"), &payload(None)),
            Heard::Again
        );
        assert_eq!(
            opening.heard("item.updated", Some("9"), &payload(None)),
            Heard::Again
        );
        assert_eq!(
            opening.heard("item.updated", Some("11"), &payload(None)),
            Heard::Take
        );
        assert_eq!(
            opening.heard("stream_cursor", None, &payload(None)),
            Heard::Take
        );
    }

    #[test]
    fn an_anchor_the_log_let_go_of_while_it_holds_the_cursor_asks_again_from_the_cursor() {
        let mut opening = anchored(7, 5, "x");
        let mut marker = payload(None);
        marker.min_retained_id = Some("8".into());
        assert_eq!(
            opening.heard("catchup_too_old", None, &marker),
            Heard::AgedOut
        );
        marker.min_retained_id = Some("9".into());
        let mut opening = anchored(7, 5, "x");
        assert_eq!(opening.heard("catchup_too_old", None, &marker), Heard::Take);
    }

    #[test]
    fn a_kept_create_names_the_source_the_copy_held() {
        let conn = store::testing::conn();
        let catalog = Catalog::new(Default::default(), None);
        let held = Item {
            id: "i".into(),
            r#type: "note".into(),
            properties: Default::default(),
            state: ItemState::Active,
            tier: None,
            version: 2,
            schema_version: 1,
            source: "claimed".into(),
            source_id: Some("k".into()),
            occurred_at: TEN.into(),
            created_at: TEN.into(),
            updated_at: TEN.into(),
            last_activity_at: TEN.into(),
            capture_latitude: None,
            capture_longitude: None,
            trashed_at: None,
            restored_at: None,
            read_only: false,
            read_only_reason: None,
            tags: Vec::new(),
        };
        let create = keep_create(&conn, &catalog, &held, &[], &mut Vec::new()).unwrap();
        let queued = store::queued_write(&conn, &create).unwrap().unwrap();
        assert_eq!(queued.body["source"], "claimed");
        assert_eq!(queued.body["source_id"], "k");
        assert_eq!(queued.body["id"], "i");
    }

    #[test]
    fn an_item_is_binned_last_unless_it_left_the_bin_after_what_the_device_knew_at_the_first_send()
    {
        for kind in [WriteKind::DeleteItem, WriteKind::TrashNamedItem] {
            let conn = store::testing::conn();
            let put = |at: &str, restored_at: Option<&str>| {
                let mut item = store::testing::note("i", "i", "", at);
                item.restored_at = restored_at.map(Into::into);
                store::upsert_item(&conn, &item, None, &Default::default()).unwrap();
            };
            let state_of = |version: i64, restored_at: Option<&str>| {
                put(PAST_TEN, restored_at);
                let mut held = store::items_by_ids(&conn, &["i".into()]).unwrap().remove(0);
                held.version = version;
                own_state_since(&conn, &held).unwrap()
            };
            let state_at = |restored_at| state_of(1, restored_at);
            put(TEN, None);
            let binned = store::enqueue(
                &conn,
                &store::NewWrite {
                    kind,
                    item_id: Some("i"),
                    to_id: None,
                    edge_id: None,
                    namespace: None,
                    tag: None,
                    blob: None,
                    base_version: Some(1),
                    payload: "{}",
                    depends_on: &[],
                },
            )
            .unwrap();
            let answered = || store::restored::keep_receipt(&conn, &binned, None).unwrap();
            store::mark_sent(&conn, &binned.id).unwrap();
            put(PAST_TEN, Some(PAST_TEN));
            store::mark_sent(&conn, &binned.id).unwrap();
            answered();
            // The device's own clock, behind the server's and ahead of it.
            for answered_at in [0, i64::MAX] {
                conn.execute("UPDATE answer_receipts SET answered_at = ?1", [answered_at])
                    .unwrap();
                assert_eq!(state_at(None), ItemState::Trashed);
                assert_eq!(state_at(Some(TEN)), ItemState::Trashed);
                assert_eq!(state_at(Some(PAST_TEN)), ItemState::Active);
                // Another client's edit on a restored server.
                assert_eq!(state_of(2, None), ItemState::Active);
            }
            // As a send under a fresh key is marked.
            store::mark_unsent(&conn, &binned.id).unwrap();
            store::mark_sent(&conn, &binned.id).unwrap();
            answered();
            assert_eq!(state_at(Some(PAST_TEN)), ItemState::Trashed);
            // As a store from before the time was kept has it.
            conn.execute("UPDATE answer_receipts SET known_at_send = NULL", [])
                .unwrap();
            assert_eq!(state_at(None), ItemState::Active);
        }
    }
}
