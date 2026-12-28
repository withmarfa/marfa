//! Releasing a write a restored server lost: the release order of `device/restored-release-same`, `-exact`, `-merge` and `-copy`, and what each answer leaves.

use std::collections::HashSet;
use std::sync::atomic::AtomicBool;

use rusqlite::Connection;

use crate::catch_up::ask_unless_stopped;
use crate::drain::{Base, decide_edits_behind, let_go_outside_slice, place_edits_behind};
use crate::error::CoreError;
use crate::http::{Answer, Http};
use crate::model::{
    BlockedReason, Draft, EdgeDraft, Edit, Item, ItemState, QueuedWrite, WriteKind,
};
use crate::store::restored::{self, Phase, Receipt, Recovery};
use crate::store::{self};
use crate::wire::{WireItem, WireItemWithMetadata};
use crate::{Core, Result};

/// What the drain sends for a released recovery edit.
pub(crate) enum Decided {
    Send(String),
    /// `device/restored-release-same`: the server holds the content, so nothing is sent.
    Held,
    /// Kept blocked `server_restored`: a write to what the server lacks has nothing to go to.
    Kept,
    /// Rebased on a fresh read, and sent on a later pass from the row as it now stands.
    Again,
}

/// The door a recovery edit goes through once decided.
pub(crate) fn phase(conn: &Connection, row: &QueuedWrite) -> Result<Option<Phase>> {
    let Some(recovery) = store::restored::recovery(conn, &row.id)? else {
        return Ok(None);
    };
    Ok(match row.kind {
        WriteKind::UpdateItem if recovery.copy.is_some() => Some(recovery.phase),
        WriteKind::UpdateEdge if recovery.phase == Phase::Gone => Some(Phase::Gone),
        _ => None,
    })
}

/// Decides a released recovery edit that has not been sent since it was decided; a send whose answer is unknown goes again as it was (`device/restored-release-uncertain`).
pub(crate) fn decide(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    row: &QueuedWrite,
) -> Result<Option<Decided>> {
    let Some(recovery) = store::restored::recovery(&*core.conn()?, &row.id)? else {
        return Ok(None);
    };
    if row.kind == WriteKind::UpdateEdge && recovery.phase == Phase::Gone {
        return edge_again(core, row);
    }
    if recovery.phase == Phase::Unproven {
        if !store::unsent(&*core.conn()?, &row.id)? {
            return Ok(None);
        }
        return unproven(core, http, stop, row, &recovery);
    }
    let Some(copy) = recovery.copy.clone() else {
        return Ok(None);
    };
    let content = matches!(row.kind, WriteKind::UpdateItem | WriteKind::CreateItem);
    if !content || !store::unsent(&*core.conn()?, &row.id)? {
        return Ok(None);
    }
    // A kept create goes first as it was queued (`device/restored-original-absent`).
    if row.kind == WriteKind::CreateItem && recovery.phase == Phase::Create {
        return Ok(None);
    }
    let original = recovery.found_id.as_deref().unwrap_or(&copy.id);
    if recovery.phase == Phase::Copy {
        let body = copy_body(&copy, original, &recovery.copy_id)?;
        return send(core, row, Phase::Copy, body);
    }
    if original != copy.id {
        return decide_found(core, http, stop, row, &copy, &recovery, original);
    }
    let Some((server, read)) = read_whole(http, stop, &copy.id)? else {
        return send(core, row, Phase::Create, create_body(core, &copy)?);
    };
    if server.fingerprint().is_some() && server.fingerprint() == copy.fingerprint() {
        held(core, row, &server, &read, None)?;
        return Ok(Some(Decided::Held));
    }
    if recovery.phase == Phase::Refused || server.state == ItemState::Trashed.as_str() {
        return send(
            core,
            row,
            Phase::Copy,
            copy_body(&copy, &copy.id, &recovery.copy_id)?,
        );
    }
    // A create has no base an edit could name.
    if row.kind == WriteKind::CreateItem {
        return send(
            core,
            row,
            Phase::Copy,
            copy_body(&copy, &copy.id, &recovery.copy_id)?,
        );
    }
    let receipts = store::restored::item_receipts(&*core.conn()?, &copy.id)?;
    let history = history(http, stop, &copy.id, server.version)?;
    let current = server.fingerprint().map(|print| (server.version, print));
    // `device/restored-answer-base`: only an edit laid on the server's own row leaves the other fields out.
    if recovery.phase == Phase::Merge && !store::replaces_properties(&row.body) {
        let print = store::base_fingerprint(&*core.conn()?, &row.id)?;
        let base = row.base_version.zip(print);
        let Some((_, print)) = base
            .as_ref()
            .filter(|base| Some(*base) == current.as_ref() || history.contains(*base))
        else {
            let body = copy_body(&copy, &copy.id, &recovery.copy_id)?;
            return send(core, row, Phase::Copy, body);
        };
        let mut body = row.body.clone();
        body["fingerprint"] = print.as_str().into();
        return send(core, row, Phase::Merge, body.to_string());
    }
    match chain_base(&receipts, current.as_ref(), &history) {
        Some(base) if Some(&base) == current.as_ref() => send(
            core,
            row,
            Phase::Exact,
            edit_body(&copy, &server, base, true)?,
        ),
        Some(base) if history.contains(&base) => send(
            core,
            row,
            Phase::Merge,
            edit_body(&copy, &server, base, false)?,
        ),
        _ => send(
            core,
            row,
            Phase::Copy,
            copy_body(&copy, &copy.id, &recovery.copy_id)?,
        ),
    }
}

// `device/unproven-edit-released` and `device/write-unproven-blocked`: an update goes as queued where a read proves the base it names, else as a copy; any other write is rebased on the read.
fn unproven(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    row: &QueuedWrite,
    recovery: &Recovery,
) -> Result<Option<Decided>> {
    let Some(copy) = recovery.copy.clone() else {
        return rebased_on_read(core, http, stop, row);
    };
    let named = store::base_fingerprint(&*core.conn()?, &row.id)?.or_else(|| {
        row.body
            .get("fingerprint")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
    });
    let Some((server, read)) = read_whole(http, stop, &copy.id)? else {
        return send(core, row, Phase::Create, create_body(core, &copy)?);
    };
    if server.fingerprint().is_some() && server.fingerprint() == copy.fingerprint() {
        held(core, row, &server, &read, None)?;
        return Ok(Some(Decided::Held));
    }
    let proves = match (row.base_version, named) {
        _ if server.state == ItemState::Trashed.as_str() => false,
        (Some(version), Some(print)) if server.version == version => {
            server.fingerprint().as_deref() == Some(print.as_str())
        }
        (Some(version), Some(print)) if server.version > version => {
            history(http, stop, &copy.id, server.version)?.contains(&(version, print))
        }
        _ => false,
    };
    if proves {
        return Ok(None);
    }
    send(
        core,
        row,
        Phase::Copy,
        copy_body(&copy, &copy.id, &recovery.copy_id)?,
    )
}

// The person released it, so it names the version and fingerprint the server holds now.
fn rebased_on_read(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    row: &QueuedWrite,
) -> Result<Option<Decided>> {
    let read = match (row.kind.subject(), row.subject_id()) {
        (Some(crate::model::Subject::Item), Some(id)) => read_item(http, stop, id)?
            .map(|item| (item.version, item.fingerprint(), Some(item.state.clone()))),
        (Some(crate::model::Subject::Edge), Some(id)) => {
            let id = id.to_string();
            ask_unless_stopped(stop, http, move |http| http.edge(&id))?
                .map(|edge| (edge.version, Some(edge.fingerprint()), None))
        }
        _ => None,
    };
    let Some((version, print, state)) = read else {
        return absent(core, row);
    };
    let conn = core.conn()?;
    store::restored::forget_recovery(&conn, &row.id)?;
    let body = rebased_body(row, version, state.as_deref()).to_string();
    store::set_base(&conn, &row.id, version, print.as_deref())?;
    store::set_unsent_payload(&conn, &row.id, &body)?;
    Ok(Some(Decided::Again))
}

// `device/restored-original-absent`: a removal of what the server lacks goes as it is; an edge edit makes the edge again; anything else stays blocked.
fn absent(core: &Core, row: &QueuedWrite) -> Result<Option<Decided>> {
    match row.kind {
        WriteKind::DeleteItem | WriteKind::DeleteEdge => {
            store::restored::forget_recovery(&*core.conn()?, &row.id)?;
            Ok(None)
        }
        WriteKind::UpdateEdge => {
            store::restored::set_phase(&*core.conn()?, &row.id, Phase::Gone)?;
            match edge_again(core, row)? {
                Some(decided) => Ok(Some(decided)),
                None => Ok(Some(Decided::Kept)),
            }
        }
        _ => Ok(Some(Decided::Kept)),
    }
}

// `device/restored-edge-gone`: the edge as the copy holds it, made again under its own ID.
fn edge_again(core: &Core, row: &QueuedWrite) -> Result<Option<Decided>> {
    let conn = core.conn()?;
    if !store::unsent(&conn, &row.id)? {
        return Ok(None);
    }
    let Some(edge) = row
        .edge_id
        .as_deref()
        .map(|id| store::edge_by_id(&conn, id))
        .transpose()?
        .flatten()
    else {
        return Ok(None);
    };
    let body = EdgeDraft {
        from_id: edge.from_id,
        to_id: edge.to_id,
        edge_type: edge.edge_type,
        properties: edge.properties,
        id: Some(edge.id.clone()),
    }
    .payload(&edge.id)?;
    store::set_unsent_payload(&conn, &row.id, &body)?;
    Ok(Some(Decided::Send(body)))
}

// `device/restored-original-found` for an item under another ID: the kept answers are about the copy's own ID, so they prove no base on it.
fn decide_found(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    row: &QueuedWrite,
    copy: &Item,
    recovery: &Recovery,
    found: &str,
) -> Result<Option<Decided>> {
    let Some((server, read)) = read_whole(http, stop, found)? else {
        store::restored::set_occupied(&*core.conn()?, &row.id, None)?;
        return send(core, row, Phase::Create, create_body(core, copy)?);
    };
    if server.fingerprint().is_some() && server.fingerprint() == copy.fingerprint() {
        held(core, row, &server, &read, Some(&copy.id))?;
        return Ok(Some(Decided::Held));
    }
    send(
        core,
        row,
        Phase::Copy,
        copy_body(copy, found, &recovery.copy_id)?,
    )
}

fn send(core: &Core, row: &QueuedWrite, phase: Phase, body: String) -> Result<Option<Decided>> {
    let conn = core.conn()?;
    store::restored::set_phase(&conn, &row.id, phase)?;
    store::set_unsent_payload(&conn, &row.id, &body)?;
    Ok(Some(Decided::Send(body)))
}

// Taken as an answer the server gave, so the copy shows the server's item and the write is done.
fn held(
    core: &Core,
    row: &QueuedWrite,
    server: &WireItem,
    read: &serde_json::Value,
    let_go: Option<&str>,
) -> Result<()> {
    let mut conn = core.conn()?;
    let catalog = crate::catalog::load(&conn)?;
    let tx = conn.transaction()?;
    let answer = read.to_string();
    store::record_verdict(
        &tx,
        &row.id,
        &store::Answered {
            verdict: crate::model::Verdict::Accepted,
            reason: None,
            answer: Some(&answer),
            conflicted_copy_id: None,
        },
    )?;
    // Kept writes of one item are judged each on its own release.
    let base = match store::restored::recovery(&tx, &row.id)? {
        Some(recovery) if recovery.phase == Phase::Unproven => Base::of(&tx, row)?,
        _ => None,
    };
    if let Some(base) = &base {
        place_edits_behind(&tx, row, None, server, base)?;
    }
    store::take_server_item(&tx, server, None, &catalog)?;
    if let Some(base) = &base {
        decide_edits_behind(&tx, row, &server.id, base)?;
    }
    if let Some(id) = let_go {
        store::forget_item(&tx, id)?;
    }
    store::restored::forget_recovery(&tx, &row.id)?;
    tx.commit()?;
    Ok(())
}

/// The base the server holds that the latest kept write descends from, each write's base the outcome of an earlier kept write (`device/receipt-chain-broken`).
fn chain_base(
    receipts: &[Receipt],
    current: Option<&(i64, String)>,
    history: &HashSet<(i64, String)>,
) -> Option<(i64, String)> {
    let content: Vec<&Receipt> = receipts
        .iter()
        .filter(|receipt| {
            matches!(
                receipt.kind,
                Some(WriteKind::CreateItem | WriteKind::UpdateItem)
            )
        })
        .collect();
    let held = |version: i64, print: &str| {
        let at = (version, print.to_string());
        current == Some(&at) || history.contains(&at)
    };
    let mut at = *content.last()?;
    if at
        .content_answered()
        .is_some_and(|(version, print)| held(version, print))
    {
        return None;
    }
    for _ in 0..content.len() {
        let restored::Base::Proven {
            version,
            fingerprint,
        } = &at.base
        else {
            return None;
        };
        if held(*version, fingerprint) {
            return Some((*version, fingerprint.clone()));
        }
        at = content
            .iter()
            .rev()
            .find(|receipt| receipt.content_answered() == Some((*version, fingerprint.as_str())))?;
    }
    None
}

fn edit_body(copy: &Item, server: &WireItem, base: (i64, String), exact: bool) -> Result<String> {
    let server_tier = crate::model::Tier::parse_wire(server.tier.as_deref())?;
    let edit = Edit {
        properties: copy.properties.clone(),
        base_version: Some(base.0),
        source_id: copy
            .source_id
            .clone()
            .filter(|key| server.source_id.as_ref() != Some(key)),
        r#type: (copy.r#type != server.r#type).then(|| copy.r#type.clone()),
        tier: copy.tier.filter(|tier| server_tier != Some(*tier)),
        occurred_at: (copy.occurred_at != server.occurred_at).then(|| copy.occurred_at.clone()),
        clear_occurred_at: false,
        replace_properties: true,
        clear_properties: Vec::new(),
        exact,
    };
    let mut body: serde_json::Value = serde_json::from_str(&edit.payload(base.0)?)?;
    body["fingerprint"] = base.1.into();
    if exact {
        body["version_match"] = "exact".into();
    }
    Ok(body.to_string())
}

// `device/conflicted-copy-door`.
fn copy_body(copy: &Item, original: &str, copy_id: &str) -> Result<String> {
    let mut body = serde_json::json!({
        "conflicted_copy_of": original,
        "id": copy_id,
        "type": copy.r#type,
        "properties": copy.properties,
        "occurred_at": copy.occurred_at,
        "tags": copy.tags,
    });
    if let Some(tier) = copy.tier {
        body["tier"] = serde_json::to_value(tier)?;
    }
    Ok(body.to_string())
}

// `device/restored-original-absent`.
fn create_body(core: &Core, copy: &Item) -> Result<String> {
    let draft = Draft {
        r#type: copy.r#type.clone(),
        id: Some(copy.id.clone()),
        properties: copy.properties.clone(),
        tags: Vec::new(),
        tier: copy.tier,
        state: (copy.state == ItemState::Archived).then_some(ItemState::Archived),
        source: store::restored::source_named(&*core.conn()?, copy)?,
        source_id: copy.source_id.clone(),
        occurred_at: Some(copy.occurred_at.clone()),
        capture_latitude: copy.capture_latitude,
        capture_longitude: copy.capture_longitude,
        edges: Default::default(),
        base_version: None,
    };
    let mut body: serde_json::Value = serde_json::from_str(&draft.payload(&copy.id)?)?;
    body["mode"] = "create_only".into();
    Ok(body.to_string())
}

fn read_item(http: &Http, stop: &AtomicBool, id: &str) -> Result<Option<WireItem>> {
    Ok(read_whole(http, stop, id)?.map(|(item, _)| item))
}

/// The item and the answer it came in.
fn read_whole(
    http: &Http,
    stop: &AtomicBool,
    id: &str,
) -> Result<Option<(WireItem, serde_json::Value)>> {
    let id = id.to_string();
    let read = ask_unless_stopped(stop, http, move |http| {
        http.read_whole_with(
            &["items", &id],
            &[("include", "metadata"), ("state", "any")],
        )
    })?;
    read.map(|answer| {
        let row: WireItemWithMetadata = serde_json::from_value(answer.clone())?;
        Ok((row.item, answer))
    })
    .transpose()
}

/// Every version before `before` the server's history holds, with its fingerprint.
fn history(
    http: &Http,
    stop: &AtomicBool,
    id: &str,
    before: i64,
) -> Result<HashSet<(i64, String)>> {
    let mut held = HashSet::new();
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
            if snapshot.version >= before {
                return Ok(held);
            }
            if let Some(print) = snapshot.fingerprint() {
                held.insert((snapshot.version, print));
            }
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => return Ok(held),
        }
    }
}

/// The server's whole history of the item, oldest first; `None` where it holds none the key may read.
pub(crate) fn snapshots(http: &Http, id: &str) -> Result<Option<Vec<crate::wire::WireSnapshot>>> {
    let mut held = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let (id, after) = (id.to_string(), cursor.clone());
        let page = ask_unless_stopped(&crate::NEVER_STOPPED, http, move |http| {
            http.version_page(&id, after.as_deref())
        })?;
        let Some(page) = page else {
            return Ok((!held.is_empty()).then_some(held));
        };
        held.extend(page.data);
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => return Ok(Some(held)),
        }
    }
}

/// What a recovery write's answer leaves, where it differs from an ordinary write's.
pub(crate) enum Answered {
    /// Judged as the drain judges any write.
    Ordinary,
    /// Kept blocked `server_restored`.
    Blocked,
    /// Decided again and sent on a later pass under a fresh key.
    Again,
    /// The copy the server wrote, settled here.
    Copied,
    /// Taken out of the queue: what it would do already holds.
    Met,
}

pub(crate) fn answered(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    row: &QueuedWrite,
    answer: &std::result::Result<Answer, CoreError>,
) -> Result<Answered> {
    let Ok(answer) = answer else {
        return Ok(Answered::Ordinary);
    };
    let Some(recovery) = store::restored::recovery(&*core.conn()?, &row.id)? else {
        return Ok(Answered::Ordinary);
    };
    if answer.is_environmental() || answer.status == 401 || answer.status == 429 {
        return Ok(Answered::Ordinary);
    }
    let code = answer.code.as_str();
    if row.kind == WriteKind::UpdateEdge {
        let conn = core.conn()?;
        match (recovery.phase, answer.status, code) {
            // `device/restored-edge-gone`.
            (Phase::Kept, 404, "edge_not_found") => {
                store::restored::set_phase(&conn, &row.id, Phase::Gone)?;
                return Ok(Answered::Blocked);
            }
            // `device/restored-edge-gone-occupied`.
            (Phase::Gone, 409, "id_reused") | (Phase::Gone, 400, "edge_constraint_violation") => {
                return Ok(Answered::Blocked);
            }
            _ => {}
        }
    }
    if recovery.copy.is_none() {
        return lifecycle_or_edge(core, http, stop, row, answer, code);
    }
    let conn = core.conn()?;
    if row.kind == WriteKind::CreateItem && recovery.phase == Phase::Create && undeclared(answer) {
        return Ok(Answered::Blocked);
    }
    // Otherwise a kept create is judged as any create but where an item holds its ID or key.
    if row.kind == WriteKind::CreateItem
        && recovery.phase == Phase::Create
        && !matches!(
            (answer.status, code),
            (409, "item_exists" | "id_reused") | (403, "type_not_permitted")
        )
    {
        if answer.is_success() {
            store::restored::forget_recovery(&conn, &row.id)?;
        }
        return Ok(Answered::Ordinary);
    }
    let set = |phase| store::restored::set_phase(&conn, &row.id, phase);
    match (recovery.phase, answer.is_success(), answer.status, code) {
        (Phase::Unproven, false, 404, _) => Ok(Answered::Blocked),
        (Phase::Unproven, _, _, "idempotency_key_in_flight") => Ok(Answered::Ordinary),
        (Phase::Unproven, ..) => {
            store::restored::forget_recovery(&conn, &row.id)?;
            Ok(Answered::Ordinary)
        }
        (Phase::Exact | Phase::Merge | Phase::Create, true, ..) => {
            store::restored::forget_recovery(&conn, &row.id)?;
            rebase_states_behind(&conn, row, &answer.body)?;
            Ok(Answered::Ordinary)
        }
        (Phase::Copy, true, ..) => {
            drop(conn);
            copied(core, http, stop, row, &recovery, answer)?;
            Ok(Answered::Copied)
        }
        // `device/restored-release-collision`.
        (Phase::Exact | Phase::Merge, false, 409, "version_conflict" | "ancestor_unavailable") => {
            set(Phase::Copy)?;
            again(&conn, row)
        }
        (Phase::Exact | Phase::Merge, false, 404, _) => {
            set(Phase::Gone)?;
            Ok(Answered::Blocked)
        }
        (Phase::Create, false, 409, "item_exists" | "id_reused")
        | (Phase::Create, false, 403, "type_not_permitted") => {
            let found = (code == "item_exists")
                .then(|| existing_id(&answer.body))
                .flatten();
            store::restored::set_occupied(&conn, &row.id, found.as_deref())?;
            Ok(Answered::Blocked)
        }
        (Phase::Copy, false, 409, "id_reused") => {
            store::restored::fresh_copy_id(&conn, &row.id)?;
            again(&conn, row)
        }
        (Phase::Copy, false, 409, "idempotency_key_in_flight") => Ok(Answered::Ordinary),
        (Phase::Copy, false, 400..=499, _) => Ok(Answered::Blocked),
        (Phase::Exact | Phase::Merge | Phase::Create, false, 400..=499, _) => {
            if !matches!(code, "idempotency_key_in_flight") {
                set(Phase::Refused)?;
                return Ok(Answered::Blocked);
            }
            Ok(Answered::Ordinary)
        }
        _ => Ok(Answered::Ordinary),
    }
}

/// `device/restored-undeclared-kept`
pub(crate) fn undeclared(answer: &Answer) -> bool {
    !answer.is_environmental()
        && matches!(
            (answer.status, answer.code.as_str()),
            (400, _) | (404, "edge_type_not_found" | "table_not_found")
        )
}

/// The answer to a create that asks for a conflicted copy: `device/conflicted-copy-id-reused` and `device/conflicted-copy-refused`.
pub(crate) fn copy_answered(
    core: &Core,
    row: &QueuedWrite,
    answer: &std::result::Result<Answer, CoreError>,
) -> Result<Answered> {
    let Ok(answer) = answer else {
        return Ok(Answered::Ordinary);
    };
    let Some(local) = row.item_id.as_deref() else {
        return Ok(Answered::Ordinary);
    };
    if row.kind != WriteKind::CreateItem
        || row.body.get("conflicted_copy_of").is_none()
        || answer.is_success()
        || answer.is_environmental()
        || matches!(answer.status, 401 | 429)
    {
        return Ok(Answered::Ordinary);
    }
    match (answer.status, answer.code.as_str()) {
        (409, "idempotency_key_in_flight") => Ok(Answered::Ordinary),
        (409, "id_reused") => {
            let fresh = uuid::Uuid::now_v7().to_string();
            let mut conn = core.conn()?;
            let tx = conn.transaction()?;
            // Unsent first: the rename and the body reach only an unsent row.
            store::restored::send_afresh(&tx, &row.id)?;
            store::adopt_answered_id(&tx, local, &fresh)?;
            let mut body = row.body.clone();
            body["id"] = fresh.as_str().into();
            store::set_unsent_payload(&tx, &row.id, &body.to_string())?;
            tx.commit()?;
            Ok(Answered::Again)
        }
        (400..=499, _) => Ok(Answered::Blocked),
        _ => Ok(Answered::Ordinary),
    }
}

fn existing_id(body: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()?
        .get("error")?
        .get("details")?
        .get("existing_id")?
        .as_str()
        .map(str::to_string)
}

fn again(conn: &Connection, row: &QueuedWrite) -> Result<Answered> {
    store::restored::send_afresh(conn, &row.id)?;
    Ok(Answered::Again)
}

// The copy is a new item; the original is taken as the server holds it (`device/restored-release-copy`).
fn copied(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    row: &QueuedWrite,
    recovery: &Recovery,
    answer: &Answer,
) -> Result<()> {
    let elsewhere = recovery
        .found_id
        .as_deref()
        .filter(|found| recovery.copy.as_ref().is_some_and(|copy| copy.id != *found));
    let original = match (elsewhere, &recovery.copy) {
        (Some(found), _) => read_whole(http, stop, found)?,
        (None, Some(copy)) => read_whole(http, stop, &copy.id)?,
        (None, None) => None,
    };
    let written: Option<WireItem> = serde_json::from_str::<serde_json::Value>(&answer.body)
        .ok()
        .and_then(|body| serde_json::from_value(body.get("item")?.clone()).ok());
    let mut conn = core.conn()?;
    let catalog = crate::catalog::load(&conn)?;
    let tx = conn.transaction()?;
    store::record_verdict(
        &tx,
        &row.id,
        &store::Answered {
            verdict: crate::model::Verdict::Conflicted,
            reason: None,
            answer: Some(&answer.body),
            conflicted_copy_id: Some(&recovery.copy_id),
        },
    )?;
    if let Some(written) = &written {
        let tags = recovery
            .copy
            .as_ref()
            .map(|copy| {
                let mut tags = copy.tags.clone();
                tags.push("conflicted-copy".into());
                tags
            })
            .unwrap_or_default();
        store::upsert_served_item(
            &tx,
            written,
            Some(&tags),
            &catalog.indexing(&written.r#type),
        )?;
    }
    if let Some((original, read)) = &original {
        let base = Base::of(&tx, row)?;
        if let (Some(base), Some(copy)) = (&base, &recovery.copy) {
            let kept = Some((copy, recovery.copy_id.as_str()));
            place_edits_behind(&tx, row, kept, original, base)?;
        }
        store::take_server_item(&tx, original, None, &catalog)?;
        if let Some(base) = &base {
            decide_edits_behind(&tx, row, &original.id, base)?;
        }
        store::note_copy_kept(&tx, &original.id)?;
        if let Some(listed) = read.get("listed").and_then(serde_json::Value::as_bool) {
            crate::reach::set_listed(&tx, &original.id, listed)?;
        }
        // Held for the write alone, neither would be caught up again.
        if let_go_outside_slice(&tx, &catalog, original)?
            && let Some(written) = &written
        {
            let_go_outside_slice(&tx, &catalog, written)?;
        }
    }
    if let (Some(_), Some(copy)) = (elsewhere, &recovery.copy) {
        store::forget_item(&tx, &copy.id)?;
    }
    store::restored::forget_recovery(&tx, &row.id)?;
    tx.commit()?;
    Ok(())
}

// `device/restored-lifecycle-changed`, `-changed-base`, `device/restored-edge-changed` and `-changed-base`.
fn lifecycle_or_edge(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    row: &QueuedWrite,
    answer: &Answer,
    code: &str,
) -> Result<Answered> {
    let lifecycle = matches!(
        row.kind,
        WriteKind::TransitionItem | WriteKind::RestoreItem | WriteKind::TrashNamedItem
    );
    let changed = match row.kind {
        _ if lifecycle => {
            matches!(
                (answer.status, code),
                (409, "version_conflict" | "state_conflict")
            ) || (row.kind == WriteKind::RestoreItem
                && (answer.status, code) == (400, "invalid_transition"))
        }
        WriteKind::UpdateEdge | WriteKind::DeleteEdge => {
            (answer.status, code) == (409, "version_conflict")
        }
        _ => false,
    };
    if matches!(row.kind, WriteKind::CreateEdge | WriteKind::UpdateEdge) && undeclared(answer) {
        return Ok(Answered::Blocked);
    }
    if !changed {
        if answer.is_success() {
            store::restored::forget_recovery(&*core.conn()?, &row.id)?;
        }
        return Ok(Answered::Ordinary);
    }
    let current = serde_json::from_str::<serde_json::Value>(&answer.body)
        .ok()
        .and_then(|body| body.get("current").cloned());
    if lifecycle {
        let item =
            match current.and_then(|current| serde_json::from_value::<WireItem>(current).ok()) {
                Some(item) => Some(item),
                None if row.kind == WriteKind::RestoreItem && code == "invalid_transition" => {
                    let read = crate::drain::read_back(core, row)?;
                    let found = match &read {
                        crate::drain::ReadBack::Item {
                            held: Some(held), ..
                        } => Some(held.item.clone()),
                        _ => None,
                    };
                    match found.as_ref().map(|item| item.state.as_str()) {
                        Some(state) if state == ItemState::Trashed.as_str() => found,
                        // `device/restored-restore-met`.
                        Some(state)
                            if state == ItemState::Active.as_str()
                                || store::restored::archive_behind(&*core.conn()?, &row.id)? =>
                        {
                            take_out_met(core, row, read)?;
                            return Ok(Answered::Met);
                        }
                        // `device/restored-restore-moved-on`.
                        Some(state) => {
                            if let Some(item) = &found {
                                store::restored::set_next_base(
                                    &*core.conn()?,
                                    &row.id,
                                    item.version,
                                    item.fingerprint().as_deref(),
                                    &serde_json::json!({
                                        "state": ItemState::Active.as_str(),
                                        "from": state,
                                    }),
                                    Some(WriteKind::TransitionItem),
                                )?;
                            }
                            return Ok(Answered::Blocked);
                        }
                        None => None,
                    }
                }
                None => match row.item_id.as_deref() {
                    Some(id) => read_item(http, stop, id)?,
                    None => None,
                },
            };
        if let Some(item) = item {
            let body = rebased_body(row, item.version, Some(&item.state));
            store::restored::set_next_base(
                &*core.conn()?,
                &row.id,
                item.version,
                item.fingerprint().as_deref(),
                &body,
                None,
            )?;
        }
        return Ok(Answered::Blocked);
    }
    if let Some(edge) =
        current.and_then(|current| serde_json::from_value::<crate::wire::WireEdge>(current).ok())
    {
        let body = rebased_body(row, edge.version, None);
        store::restored::set_next_base(
            &*core.conn()?,
            &row.id,
            edge.version,
            Some(&edge.fingerprint()),
            &body,
            None,
        )?;
    }
    Ok(Answered::Blocked)
}

// As `Core::withdraw_alone`: the writes waiting on it go on as if it was never queued.
fn take_out_met(core: &Core, row: &QueuedWrite, read: crate::drain::ReadBack) -> Result<()> {
    let mut conn = core.conn()?;
    let tx = conn.transaction()?;
    store::restored::forget_recovery(&tx, &row.id)?;
    store::stop_waiting_on(&tx, &row.id)?;
    crate::drain::withdraw_read_backs(&tx, row, &[], &[read])?;
    if let Some(item) = row.item_id.as_deref() {
        store::refollow(&tx, item, &row.id)?;
    }
    crate::row_writes::flush(&tx)?;
    tx.commit()?;
    Ok(())
}

// `device/restored-state-own-edit`: only the edit came between, so the state is still the person's to change.
fn rebase_states_behind(conn: &Connection, edit: &QueuedWrite, answer: &str) -> Result<()> {
    let Some(item) = serde_json::from_str::<serde_json::Value>(answer)
        .ok()
        .and_then(|body| serde_json::from_value::<WireItem>(body.get("item")?.clone()).ok())
    else {
        return Ok(());
    };
    if store::restored::state_changed_since(conn, &item.id, edit.seq)? {
        return Ok(());
    }
    for row in store::waiting_writes_for_item(conn, &item.id)? {
        if row.seq > edit.seq
            && row.base_version == Some(item.version - 1)
            && matches!(
                row.kind,
                WriteKind::TransitionItem | WriteKind::TrashNamedItem
            )
            && store::restored::recovery(conn, &row.id)?.is_some()
        {
            let body = rebased_body(&row, item.version, None);
            store::set_unsent_payload(conn, &row.id, &body.to_string())?;
            store::set_base(conn, &row.id, item.version, item.fingerprint().as_deref())?;
        }
    }
    Ok(())
}

fn rebased_body(row: &QueuedWrite, version: i64, state: Option<&str>) -> serde_json::Value {
    let mut body = row.body.clone();
    if let Some(object) = body.as_object_mut() {
        object.remove("fingerprint");
        if let Some(state) = state
            && object.contains_key("from")
        {
            object.insert("from".into(), state.into());
        }
        if object.contains_key("version") {
            object.insert("version".into(), version.into());
        }
    }
    body
}

/// Runs in the step that blocks a recovery write, whether at its answer or before it is sent.
pub(crate) fn blocked(tx: &Connection, row: &QueuedWrite) -> Result<()> {
    store::restored::take_next_base(tx, &row.id)
}

/// The reason a blocked recovery write carries.
pub(crate) const BLOCKED: BlockedReason = BlockedReason::ServerRestored;
