use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use super::address::Shape;
use super::ends::ends_the_pass;
use super::pages;
use super::send::unavailable_by;
use super::settle::{
    CREATED, Seen, land, land_item_answer, move_edits_back, receipt_key, same_attempt,
    settle_success,
};
use crate::catch_up::ask_unless_stopped;
use crate::error::CoreError;
use crate::http::{Answer, Confirmation};
use crate::model::{QueuedWrite, Subject, Verdict, WriteKind};
use crate::telemetry;
use crate::wire::{WireEdge, WireItem, WireWriteAnswer};
use crate::{Core, Result};
use crate::{reach, store};

pub(super) fn reconcile(
    core: &Core,
    stop: &AtomicBool,
    row: &QueuedWrite,
    pass: &mut ReachChange,
) -> Result<Option<Unreadable>> {
    let Some(owed) = store::owed_of(&*core.conn()?, row)? else {
        return Ok(None);
    };
    match read_owed(core, stop, &owed, Bin::Held, pass, false).and_then(|read| {
        let mut conn = core.conn()?;
        let tx = conn.transaction()?;
        check_read_back(&tx, &read)?;
        same_attempt(&tx, row)?;
        restore_settled_overlay(&tx, row, &read)?;
        move_edits_back(&tx, row)?;
        if matches!(read, ReadBack::Unread) {
            // The queue's side is done, so the receipt goes: only the read
            // stays owed, and a pass that came back to the receipt would
            // rebase the writes behind it a second time.
            store::meta_delete(&tx, &receipt_key(&row.id))?;
            tx.commit()?;
            return Ok(());
        }
        apply_read_back_unchecked(&tx, &read)?;
        store::settle_read_back(&tx, owed.subject, &owed.id)?;
        store::meta_delete(&tx, &receipt_key(&row.id))?;
        tx.commit()?;
        Ok(())
    }) {
        Err(error) if ends_the_pass(&error) => Err(error),
        Err(error) => {
            let unread = unreadable(&error);
            if unread.is_some() {
                telemetry::degraded!(&error);
            }
            Ok(unread)
        }
        Ok(()) => Ok(None),
    }
}

pub(super) struct Unreadable {
    pub(super) reason: String,
    pub(super) limited: bool,
    pub(super) retry_after_seconds: Option<u64>,
}

impl Unreadable {
    // For an error already known to be the environment's, which is named whatever its kind.
    pub(super) fn by(error: &CoreError) -> Unreadable {
        Unreadable::because(
            unavailable_by(error).unwrap_or_else(|| error.to_string()),
            error,
        )
    }

    pub(super) fn because(reason: String, error: &CoreError) -> Unreadable {
        Unreadable {
            reason,
            limited: error.is_limit_named(),
            retry_after_seconds: error.retry_after().map(|wait| wait.as_secs()),
        }
    }
}

// `None` for an error that is not one of the environment's.
pub(super) fn unreadable(error: &CoreError) -> Option<Unreadable> {
    Some(Unreadable::because(unavailable_by(error)?, error))
}

pub(super) fn read_owed_backs(
    core: &Core,
    stop: &AtomicBool,
    pass: &mut ReachChange,
) -> Result<Option<Unreadable>> {
    let pending = {
        let conn = core.conn()?;
        let mut owed: HashMap<String, String> = {
            store::meta_under(&conn, &receipt_key(""))?
                .into_iter()
                .collect()
        };
        let ids: Vec<String> = owed.keys().cloned().collect();
        store::queued_writes_named(&conn, &ids)?
            .into_iter()
            .filter_map(|row| owed.remove(&row.id).map(|shape| (row, shape)))
            .collect::<Vec<_>>()
    };
    // `land` reads these, and takes no row in the bin
    // (`queue-and-verdicts/landed-target-unreadable`).
    let landing: HashSet<String> = pending
        .iter()
        .filter_map(|(_, shape)| shape.strip_prefix("land:").map(str::to_owned))
        .collect();
    let (paged, pending): (Vec<_>, Vec<_>) = pending
        .into_iter()
        .partition(|(_, shape)| pages::owed_by_a_page(shape));
    if let Some(unread) = pages::settle_owed(core, stop, pass, &paged)? {
        return Ok(Some(unread));
    }
    for (row, shape) in pending {
        crate::catch_up::refuse_if_stopped(stop)?;
        if shape == "refused" {
            if let Some(unread) = reconcile(core, stop, &row, pass)? {
                return Ok(Some(unread));
            }
            continue;
        }
        let answer = Answer {
            status: if shape == CREATED { 201 } else { 200 },
            code: String::new(),
            body: row.answer.clone().unwrap_or_default(),
            retry_after_seconds: None,
            replayed: true,
            contract_named: true,
            request_id: None,
        };
        let settled = if let Some(id) = shape.strip_prefix("land:") {
            land(
                core,
                stop,
                &row,
                &Ok(answer),
                id,
                row.reason.clone().unwrap_or_default(),
                pass,
            )?
        } else {
            let shape = match shape.as_str() {
                "item" | CREATED => Shape::Item,
                "edge" => Shape::Edge,
                _ => Shape::Plain,
            };
            settle_success(core, stop, &row, &answer, shape, pass, Seen::Before)?
        };
        if let Some(reason) = settled.unavailable {
            return Ok(Some(Unreadable {
                reason,
                limited: settled.limited,
                retry_after_seconds: settled.retry_after_seconds,
            }));
        }
    }
    let owed = store::owed_read_backs(&*core.conn()?)?;
    for entry in owed {
        crate::catch_up::refuse_if_stopped(stop)?;
        if entry.subject == Subject::Item && landing.contains(&entry.id) {
            continue;
        }
        match read_owed(core, stop, &entry, Bin::Held, pass, false)
            .and_then(|read| apply_owed(core, &entry, &read))
        {
            Err(error) if ends_the_pass(&error) => return Err(error),
            Err(error) => {
                if let Some(unread) = unreadable(&error) {
                    telemetry::degraded!(&error);
                    return Ok(Some(unread));
                }
            }
            Ok(()) => {}
        }
    }
    Ok(None)
}

pub(super) fn apply_owed(core: &Core, owed: &store::Owed, read: &ReadBack) -> Result<()> {
    if matches!(read, ReadBack::Unread) {
        return Ok(());
    }
    let mut conn = core.conn()?;
    let tx = conn.transaction()?;
    apply_read_back(&tx, read)?;
    store::settle_read_back(&tx, owed.subject, &owed.id)?;
    tx.commit()?;
    Ok(())
}

pub(crate) enum ReadBack {
    Nothing,
    Unread,
    Item {
        context: reach::Context,
        id: String,
        held: Option<Box<crate::wire::WireItemWithMetadata>>,
        /// The copy's stamp before the read, so a row the read did not find
        /// is forgotten only where nothing has written it since.
        before: Option<store::Stamp>,
        /// Every read answered `404`, which a purge and a server restored
        /// to before the row both answer.
        absent: bool,
    },
    Edge {
        context: reach::Context,
        id: String,
        held: Option<Box<WireEdge>>,
        before: Option<store::Stamp>,
        absent: bool,
    },
}

/// Changes nothing; `apply_read_back` writes what it read.
pub(crate) fn read_back(core: &Core, row: &QueuedWrite) -> Result<ReadBack> {
    let owed = store::owed_of(&*core.conn()?, row)?;
    match owed {
        Some(owed) => read_owed(
            core,
            &crate::NEVER_STOPPED,
            &owed,
            Bin::Held,
            &mut ReachChange::default(),
            false,
        ),
        None => Ok(ReadBack::Nothing),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Bin {
    Held,
    NotFound,
}

#[derive(Default)]
pub(super) struct ReachChange {
    seen: Option<(
        reach::Context,
        String,
        Option<Box<crate::error::ServerAnswer>>,
    )>,
    pub(super) follow_up: bool,
    pub(super) deferred: usize,
    /// Set once the pass is not the drain's first.
    pub(super) later: bool,
    /// The pass ended with the queue part sent, to send the creates it held.
    pub(super) cut_short: bool,
    /// The pass holds no create back for one after it.
    pub(super) closing: bool,
    /// The writes a pass came to and left with no verdict, which a later one
    /// neither sends again nor lets a write behind them past.
    pub(super) unanswered: HashSet<String>,
    pub(super) confirmation: Option<Arc<Confirmation>>,
}

impl ReachChange {
    pub(super) fn changed(&self) -> bool {
        self.seen.is_some()
    }

    pub(super) fn context(&self, conn: &rusqlite::Connection) -> Result<reach::Context> {
        Ok(reach::Context::capture(conn)?.sharing(self.confirmation.as_ref()))
    }

    pub(super) fn expire(self, core: &Core) -> Result<Option<CoreError>> {
        self.seen
            .map(|(context, reason, server)| {
                context
                    .expire(core, &reason)
                    .map(|expired| expired.told_by(server))
            })
            .transpose()
    }
}

/// A move of an edge's from end (`reach/moves-edge-from-filtered`) or a retype (`reach/moves-retype-filtered`); a write queued with an unchanged type carries no `retype` (`reach/keeps-same-type`). Only one answered in the pass at hand is taken to have changed the reach.
pub(super) fn changes_reach(row: &QueuedWrite) -> bool {
    match row.kind {
        WriteKind::UpdateEdge => row.body.get("from_id").is_some(),
        WriteKind::UpdateItem => row.body.get("retype") == Some(&serde_json::Value::Bool(true)),
        _ => false,
    }
}

/// Where the read meets a changed reach from a move of an edge's source or a retype, the pass notes it and goes on, leaving every read after it unmade (`queue-and-verdicts/edge-from-move-carries-on`); any other change ends the pass with the copy expired.
pub(super) fn read_owed(
    core: &Core,
    stop: &AtomicBool,
    owed: &store::Owed,
    bin: Bin,
    pass: &mut ReachChange,
    reach_write: bool,
) -> Result<ReadBack> {
    if pass.changed() {
        return Ok(ReadBack::Unread);
    }
    let (context, before) = {
        let conn = core.conn()?;
        (
            pass.context(&conn)?,
            store::stamp(&conn, owed.subject, &owed.id)?,
        )
    };
    match read_held(core, stop, owed, bin, &context, before) {
        Err(CoreError::CopyExpired { reason, server })
            if reach_write && reason == "reach_changed" =>
        {
            pass.seen = Some((context, reason, server));
            Ok(ReadBack::Unread)
        }
        Err(error) => Err(context.failed(core, error)?),
        Ok(read) => Ok(read),
    }
}

fn read_held(
    core: &Core,
    stop: &AtomicBool,
    owed: &store::Owed,
    bin: Bin,
    context: &reach::Context,
    before: Option<store::Stamp>,
) -> Result<ReadBack> {
    let http = context.http(core.http()?);
    if owed.subject == Subject::Edge {
        let id = owed.id.clone();
        let (held, absent) = match ask_unless_stopped(stop, &http, move |http| http.edge(&id)) {
            Ok(found) => {
                let absent = found.is_none();
                (found, absent)
            }
            Err(CoreError::Forbidden { .. }) => (None, false),
            Err(error) if names_no_row(&error) => (None, false),
            Err(error) => return Err(error),
        };
        return Ok(ReadBack::Edge {
            context: context.clone(),
            id: owed.id.clone(),
            held: held.map(Box::new),
            before,
            absent,
        });
    }
    let id = owed.id.clone();
    let (held, absent) = match ask_unless_stopped(stop, &http, move |http| http.item(&id)) {
        Ok(Some(found)) => (Some(found), false),
        // A read by id answers a row in the bin `404` as it answers a row
        // that is gone (`items/get-missing`), and the slice may hold such a
        // row. A landing takes no row in the bin
        // (`queue-and-verdicts/landed-target-unreadable`).
        Ok(None) if bin == Bin::Held => match ask_unless_stopped(stop, &http, {
            let id = owed.id.clone();
            move |http| http.trashed_item(&id)
        }) {
            Ok(found) => {
                let absent = found.is_none();
                (found, absent)
            }
            Err(CoreError::Forbidden { .. }) => (None, false),
            Err(error) => return Err(error),
        },
        Ok(None) | Err(CoreError::Forbidden { .. }) => (None, false),
        Err(error) if names_no_row(&error) => (None, false),
        Err(error) => return Err(error),
    };
    Ok(ReadBack::Item {
        context: context.clone(),
        id: owed.id.clone(),
        held: held.map(Box::new),
        before,
        absent,
    })
}

pub(super) fn names_no_row(error: &CoreError) -> bool {
    matches!(error, CoreError::Validation { code, .. } if code == "invalid_id")
}

pub(crate) fn check_read_back(conn: &rusqlite::Connection, read: &ReadBack) -> Result<()> {
    match read {
        ReadBack::Nothing | ReadBack::Unread => Ok(()),
        ReadBack::Item { context, .. } | ReadBack::Edge { context, .. } => context.check(conn),
    }
}

pub(crate) fn withdraw_read_backs(
    conn: &rusqlite::Connection,
    row: &QueuedWrite,
    held: &[QueuedWrite],
    reads: &[ReadBack],
) -> Result<()> {
    for read in reads {
        check_read_back(conn, read)?;
    }
    let Some(item) = made_by(row, reads.first()) else {
        store::withdraw(conn, row, held)?;
        for read in reads {
            apply_read_back_unchecked(conn, read)?;
        }
        return Ok(());
    };
    // An earlier send landed, and the create settles as one a later read
    // answers (`queue-and-verdicts/withdraw-landed-create`).
    store::stop_waiting_on(conn, &row.id)?;
    store::record_verdict(
        conn,
        &row.id,
        &store::Answered {
            verdict: Verdict::Accepted,
            reason: None,
            answer: None,
            conflicted_copy_id: None,
        },
    )?;
    let answer = WireWriteAnswer {
        item: item.clone(),
        conflict_resolution: None,
        acknowledged: false,
    };
    land_item_answer(
        conn,
        row,
        Verdict::Accepted,
        &answer,
        true,
        Some(1),
        &reads[0],
    )?;
    store::withdraw_landed(conn, row)
}

/// A create whose answer the server lost lands on the item as the server holds it now.
pub(crate) fn land_lost_create(
    conn: &rusqlite::Connection,
    create: &QueuedWrite,
    server: &crate::model::Item,
) -> Result<()> {
    let answer = WireWriteAnswer {
        item: server.as_wire(),
        conflict_resolution: None,
        acknowledged: false,
    };
    land_item_answer(
        conn,
        create,
        create.verdict.unwrap_or(Verdict::Accepted),
        &answer,
        false,
        None,
        &ReadBack::Nothing,
    )?;
    // The links it drew are put back by themselves.
    super::create_edges::let_go(conn, &server.id)
}

pub(crate) fn finds_made(row: &QueuedWrite, read: &ReadBack) -> bool {
    made_by(row, Some(read)).is_some()
}

fn made_by<'a>(row: &QueuedWrite, read: Option<&'a ReadBack>) -> Option<&'a WireItem> {
    match read? {
        ReadBack::Item {
            id,
            held: Some(held),
            ..
        } if row.kind == WriteKind::CreateItem && row.item_id.as_deref() == Some(id) => {
            Some(&held.item)
        }
        _ => None,
    }
}

pub(crate) fn apply_read_back(conn: &rusqlite::Connection, read: &ReadBack) -> Result<()> {
    check_read_back(conn, read)?;
    apply_read_back_unchecked(conn, read)
}

pub(super) fn restore_settled_overlay(
    conn: &rusqlite::Connection,
    row: &QueuedWrite,
    read: &ReadBack,
) -> Result<()> {
    if matches!(row.kind, WriteKind::CreateItem | WriteKind::CreateEdge) {
        return Ok(());
    }
    if let ReadBack::Item {
        held: Some(held), ..
    } = read
    {
        store::restored::removal_read(conn, row, &held.item)?;
    }
    let kept = match read {
        ReadBack::Item { held: Some(_), .. } | ReadBack::Edge { held: Some(_), .. } => true,
        ReadBack::Item {
            id, absent: true, ..
        } => store::restored::server_gave(conn, Subject::Item, id)?,
        ReadBack::Edge {
            id, absent: true, ..
        } => store::restored::server_gave(conn, Subject::Edge, id)?,
        _ => false,
    };
    if kept {
        store::put_back(conn, row)?;
    }
    Ok(())
}

pub(crate) fn let_go_outside_slice(
    conn: &rusqlite::Connection,
    catalog: &marfa_rules::catalog::Catalog,
    item: &WireItem,
) -> Result<bool> {
    let let_go =
        !store::slice_holds(conn, catalog, item)? && !store::waiting_write_names(conn, &item.id)?;
    if let_go {
        store::restored::note_item_read(conn, item)?;
        store::evict_item(conn, &item.id, &store::whole_edge_types(conn)?)?;
    }
    Ok(let_go)
}

pub(super) fn apply_read_back_unchecked(
    conn: &rusqlite::Connection,
    read: &ReadBack,
) -> Result<()> {
    match read {
        // Only its event brings in an item the copy does not hold: the event reads its edges, and one already taken may have let the item go.
        ReadBack::Item {
            id, held: Some(_), ..
        } if !store::item_held(conn, id)? => Ok(()),
        _ => take_whole(conn, read),
    }
}

/// As `apply_read_back_unchecked`, bringing in the item a create was answered with unless it can have been let go since the read was asked.
pub(super) fn take_read_back(conn: &rusqlite::Connection, read: &ReadBack) -> Result<()> {
    if let ReadBack::Item {
        context,
        id,
        held: Some(_),
        ..
    } = read
        && !store::item_held(conn, id)?
        && context.let_go_since(conn)?
    {
        // The answer to the create has brought its edges.
        store::evict_item(conn, id, &store::whole_edge_types(conn)?)?;
        return Ok(());
    }
    take_whole(conn, read)
}

fn take_whole(conn: &rusqlite::Connection, read: &ReadBack) -> Result<()> {
    match read {
        ReadBack::Nothing | ReadBack::Unread => {}
        ReadBack::Edge {
            id,
            held: Some(edge),
            ..
        } => {
            if store::take_late_edge(conn, edge)? {
                store::let_go_of_untaken_edge(conn, id)?;
            }
        }
        ReadBack::Edge {
            id,
            held: None,
            before,
            absent,
            ..
        } => {
            // Only the stream tells a purge from a server restored to before
            // the row (`device/read-back-missing-kept`).
            if *absent && store::restored::keep_missing(conn, Subject::Edge, id)? {
                return Ok(());
            }
            let now = store::stamp(conn, Subject::Edge, id)?;
            if now.is_none() || now == *before {
                store::forget_edge(conn, id)?;
            }
        }
        ReadBack::Item {
            held: Some(held), ..
        } => {
            let item = &held.item;
            let listed = held.listed.ok_or_else(reach::invalid)?;
            reach::set_listed(conn, &item.id, listed)?;
            if store::holds_later(
                conn,
                Subject::Item,
                &item.id,
                item.version,
                &item.updated_at,
            )? {
                store::settle_read_back(conn, Subject::Item, &item.id)?;
                return Ok(());
            }
            let catalog = crate::catalog::load(conn)?;
            if let_go_outside_slice(conn, &catalog, item)? {
                return Ok(());
            }
            if store::take_server_item(conn, item, Some(&held.metadata.tags), &catalog)? {
                store::let_go_unless_kept(conn, &catalog, &item.id)?;
            }
        }
        ReadBack::Item {
            id,
            held: None,
            before,
            absent,
            ..
        } => {
            if *absent && store::restored::keep_missing(conn, Subject::Item, id)? {
                return Ok(());
            }
            let now = store::stamp(conn, Subject::Item, id)?;
            if now.is_none() || now == *before {
                store::forget_item(conn, id)?;
            }
        }
    }
    Ok(())
}
