use super::Lane;
use super::Standing;
use crate::Core;
use crate::Result;
use crate::drain::classify::put_verdict;
use crate::drain::ends::ends_the_pass;
use crate::drain::read_back::Bin;
use crate::drain::read_back::ReachChange;
use crate::drain::read_back::ReadBack;
use crate::drain::read_back::Unreadable;
use crate::drain::read_back::apply_read_back;
use crate::drain::read_back::read_owed;
use crate::drain::send::Pass;
use crate::drain::settle::AnsweredAt;
use crate::drain::settle::Seen;
use crate::drain::settle::Settled;
use crate::drain::settle::committed;
use crate::drain::settle::move_edits_behind;
use crate::drain::settle::receipt_key;
use crate::drain::settle::same_attempt;
use crate::drain::settle::settle_success;
use crate::drain::settle::verdict_of;
use crate::error::CoreError;
use crate::http::Answer;
use crate::http::BULK_GET_LIMIT;
use crate::http::Http;
use crate::model::QueuedWrite;
use crate::model::Verdict;
use crate::reach;
use crate::store;
use crate::telemetry;
use crate::wire::WireEdge;
use crate::wire::WireItemWithMetadata;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::atomic::AtomicBool;

/// Each item the reads found, as parsed and as the server wrote it.
pub(super) type Held = HashMap<String, (WireItemWithMetadata, serde_json::Value)>;

/// The copy the reads are made against, and each row's stamp before them.
pub(super) fn capture(
    core: &Core,
    pass: &ReachChange,
    lane: Lane,
    rows: &[&QueuedWrite],
) -> Result<(reach::Context, HashMap<String, Option<store::Stamp>>)> {
    let conn = core.conn()?;
    let context = pass.context(&conn)?;
    let mut before = HashMap::new();
    for row in rows {
        if let Some(id) = lane.minted(row) {
            before.insert(id.to_string(), store::stamp(&conn, lane.subject(), id)?);
        }
    }
    Ok((context, before))
}

/// Reads the items `rows` are found in, a hundred to a request.
pub(super) fn read(
    core: &Core,
    stop: &AtomicBool,
    context: &reach::Context,
    lane: Lane,
    rows: &[&QueuedWrite],
) -> Result<Held> {
    let mut seen = HashSet::new();
    let sources: Vec<String> = rows
        .iter()
        .filter_map(|row| lane.source(row))
        .filter(|id| seen.insert(id.clone()))
        .collect();
    let reader = context.http(core.http()?);
    let mut held = Held::new();
    for ids in sources.chunks(BULK_GET_LIMIT) {
        crate::catch_up::refuse_if_stopped(stop)?;
        let asked = ids.to_vec();
        let found = crate::catch_up::ask_unless_stopped(stop, &reader, move |http| {
            http.items_by_id_whole(&asked)
        })?;
        for (row, whole) in found {
            held.insert(row.item.id.clone(), (row, whole));
        }
    }
    if lane == Lane::Edges {
        read_rest(&reader, stop, rows, &mut held)?;
    }
    Ok(held)
}

/// The most pages of one source's edges of a type a read follows.
pub(super) const LISTING_PAGES: usize = 20;

/// Looks for an edge past the first page of its source's edges (`edges/hydrate-cap`) in the rest of the listing.
fn read_rest(http: &Http, stop: &AtomicBool, rows: &[&QueuedWrite], held: &mut Held) -> Result<()> {
    let mut wanted: BTreeMap<(String, String), HashSet<String>> = BTreeMap::new();
    for row in rows {
        let (Some(source), Some(id), Some(edge_type)) = (
            Lane::Edges.source(row),
            row.edge_id.as_deref(),
            row.body
                .get("edge_type")
                .and_then(serde_json::Value::as_str),
        ) else {
            continue;
        };
        if held
            .get(&source)
            .is_some_and(|(_, whole)| edge_in(whole, row, id).is_none())
        {
            wanted
                .entry((source, edge_type.to_string()))
                .or_default()
                .insert(id.to_string());
        }
    }
    for ((source, edge_type), mut ids) in wanted {
        let Some((_, whole)) = held.get_mut(&source) else {
            continue;
        };
        let Some(block) = whole
            .get_mut("edges")
            .and_then(|edges| edges.get_mut(&edge_type))
        else {
            continue;
        };
        let mut cursor = block
            .get("next_cursor")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
        let Some(data) = block
            .get_mut("data")
            .and_then(serde_json::Value::as_array_mut)
        else {
            continue;
        };
        let mut seen = HashSet::new();
        for _ in 0..LISTING_PAGES {
            let Some(at) = cursor.take() else {
                break;
            };
            if ids.is_empty() || !seen.insert(at.clone()) {
                break;
            }
            crate::catch_up::refuse_if_stopped(stop)?;
            let page = match crate::catch_up::ask_unless_stopped(stop, http, {
                let (source, edge_type, at) = (source.clone(), edge_type.clone(), at.clone());
                move |http| http.item_edges_page(&source, &edge_type, Some(&at))
            }) {
                Ok(page) => page,
                Err(error) if error.is_environmental() || ends_the_pass(&error) => {
                    return Err(error);
                }
                // The walk sends what the listing did not bring.
                Err(_) => break,
            };
            for edge in page.data {
                if ids.remove(&edge.id) {
                    data.push(serde_json::to_value(&edge)?);
                }
            }
            cursor = page.next_cursor;
        }
    }
    Ok(())
}

/// The write's row as the reads found it, as a write's answer and as its
/// read-back. `None` where the reads did not find it.
pub(super) fn found(
    lane: Lane,
    row: &QueuedWrite,
    held: &Held,
    context: &reach::Context,
    before: &HashMap<String, Option<store::Stamp>>,
) -> Option<(serde_json::Value, ReadBack)> {
    let id = lane.minted(row)?;
    let before = before.get(id).cloned().flatten();
    match lane {
        Lane::Items => held.get(id).map(|(row, whole)| {
            let mut row = row.clone();
            row.item.edges = None;
            let mut whole = whole.clone();
            if let Some(object) = whole.as_object_mut() {
                object.remove("edges");
            }
            (
                serde_json::json!({ "item": whole }),
                ReadBack::Item {
                    context: context.clone(),
                    id: id.to_string(),
                    held: Some(Box::new(row)),
                    before,
                    absent: false,
                },
            )
        }),
        Lane::Edges => {
            let (_, whole) = held.get(&lane.source(row)?)?;
            let (edge, whole) = edge_in(whole, row, id)?;
            Some((
                serde_json::json!({ "edge": whole }),
                ReadBack::Edge {
                    context: context.clone(),
                    id: id.to_string(),
                    held: Some(Box::new(edge)),
                    before,
                    absent: false,
                },
            ))
        }
    }
}

/// Reads what the page created, a hundred rows to a request, and settles
/// each write on the row as the server holds it, as a repeat of the write
/// would be answered (`queue-and-verdicts/not-retained-accepted`). A write
/// the read does not find is left to the walk.
pub(super) fn settle(
    pass: &mut Pass<'_>,
    standing: &mut Standing<'_, '_>,
    lane: Lane,
    created: &[(&QueuedWrite, String)],
) -> Result<()> {
    if pass.reach.changed() {
        return owe(pass, standing, lane, created);
    }
    let (core, stop) = (pass.core, pass.stop);
    let rows: Vec<&QueuedWrite> = created.iter().map(|(row, _)| *row).collect();
    let (context, before) = capture(core, pass.reach, lane, &rows)?;
    let held = match read(core, stop, &context, lane, &rows) {
        Ok(held) => held,
        Err(error) if error.is_environmental() => {
            telemetry::degraded!(&error);
            owe(pass, standing, lane, created)?;
            pass.report.unavailable_for(Unreadable::by(&error));
            return Ok(());
        }
        // The server took the page, so each create is owed its read, not sent
        // again.
        Err(CoreError::Canceled) => {
            owe(pass, standing, lane, created)?;
            return Err(CoreError::Canceled);
        }
        Err(error) => return Err(context.failed(core, error)?),
    };
    for row in rows {
        let Some(found) = found(lane, row, &held, &context, &before) else {
            continue;
        };
        // An earlier write's settling can have changed the copy the read was
        // made against; this one then goes on its own door.
        if context.check(&*core.conn()?).is_err() {
            continue;
        }
        settle_one(pass, standing, lane, row, found)?;
    }
    Ok(())
}

/// Settles each created write on the page's answer for it, as a write whose
/// own answer came and whose read failed is settled: its verdict is kept,
/// and its read is owed under the lane's receipt, which the next pass makes
/// before it sends anything (`queue-and-verdicts/page-read-back-failed`).
///
/// Once the reach has changed, the pass goes on to the edits behind each edge
/// with no read made (`queue-and-verdicts/edge-from-move-reads-owed`), so they
/// move onto the version the page made here, and the answer kept names that
/// version for a restore to be found by (`device/receipt-unshown-kept`).
fn owe(
    pass: &mut Pass<'_>,
    standing: &mut Standing<'_, '_>,
    lane: Lane,
    created: &[(&QueuedWrite, String)],
) -> Result<()> {
    let core = pass.core;
    let mut owing = Vec::with_capacity(created.len());
    {
        let mut conn = core.conn()?;
        let tx = conn.transaction()?;
        for (row, entry) in created {
            // Changed since it was sent, so the walk reads it again.
            if same_attempt(&tx, row).is_err() {
                continue;
            }
            let Some(owed) = store::owed_of(&tx, row)? else {
                continue;
            };
            let made = pass.reach.changed().then(|| AnsweredAt {
                version: 1,
                item: None,
                made: Some(1),
                print: fingerprint(row),
                landed: None,
            });
            let answer = match &made {
                Some(made) => {
                    let mut answer: serde_json::Value = serde_json::from_str(entry)?;
                    answer["edge"] = serde_json::json!({
                        "id": owed.id,
                        "version": made.version,
                        "fingerprint": made.print,
                    });
                    answer.to_string()
                }
                None => entry.clone(),
            };
            store::record_verdict(
                &tx,
                &row.id,
                &store::Answered {
                    verdict: Verdict::Accepted,
                    reason: None,
                    answer: Some(&answer),
                    conflicted_copy_id: None,
                },
            )?;
            store::owe_read_back(&tx, &owed)?;
            match made {
                Some(made) => {
                    move_edits_behind(&tx, row, Verdict::Accepted, false, &owed.id, &made)?;
                }
                None => store::meta_set(&tx, &receipt_key(&row.id), lane.receipt())?,
            }
            owing.push(*row);
        }
        tx.commit()?;
    }
    for row in owing {
        pass.report.answered += 1;
        standing
            .answers
            .insert(row.id.clone(), Some(Verdict::Accepted));
        let answered = store::queued_write(&*core.conn()?, &row.id)?;
        let answered = answered.as_ref().unwrap_or(row);
        put_verdict(
            pass.report,
            None,
            verdict_of(
                answered,
                &Settled::plain(Some(Verdict::Accepted), None, answered.refusals),
                answered.answer.as_deref(),
            ),
        );
    }
    Ok(())
}

/// The fingerprint of the edge the create makes.
fn fingerprint(create: &QueuedWrite) -> Option<String> {
    let text = |key: &str| create.body.get(key).and_then(serde_json::Value::as_str);
    let none = serde_json::Map::new();
    let properties = create
        .body
        .get("properties")
        .and_then(|held| held.as_object());
    Some(crate::fingerprints::of_edge(
        text("edge_type")?,
        text("from_id")?,
        text("to_id")?,
        properties.unwrap_or(&none),
    ))
}

/// Whether a write's receipt is one `owe` left.
pub(in crate::drain) fn owed_by_a_page(receipt: &str) -> bool {
    Lane::of_receipt(receipt).is_some()
}

/// Makes the reads `owe` left, a hundred rows to a request, and settles
/// each write on what they find, as a page's read settles it. An edge the
/// read of its source does not hold is read by its id.
///
/// Any other write the reads do not find keeps its verdict, and its read
/// stays owed as any other. A read the server refuses stays owed, as one on
/// its own door does, and the pass goes on.
pub(in crate::drain) fn settle_owed(
    core: &Core,
    stop: &AtomicBool,
    pass: &mut ReachChange,
    waiting: &[(QueuedWrite, String)],
) -> Result<Option<Unreadable>> {
    for lane in [Lane::Items, Lane::Edges] {
        let mut left: Vec<&QueuedWrite> = waiting
            .iter()
            .filter(|(_, receipt)| Lane::of_receipt(receipt) == Some(lane))
            .map(|(row, _)| row)
            .collect();
        while !left.is_empty() {
            let (context, before) = capture(core, pass, lane, &left)?;
            let held = match read(core, stop, &context, lane, &left) {
                Ok(held) => held,
                Err(error) if error.is_environmental() => {
                    telemetry::degraded!(&error);
                    return Ok(Some(Unreadable::by(&error)));
                }
                Err(error) if ends_the_pass(&error) => {
                    return Err(context.failed(core, error)?);
                }
                Err(_) => break,
            };
            let mut again = Vec::new();
            for row in &left {
                crate::catch_up::refuse_if_stopped(stop)?;
                // An earlier write's settling can have changed the copy the
                // read was made against; this one is read again.
                if context.check(&*core.conn()?).is_err() {
                    again.push(*row);
                    continue;
                }
                let read = match found(lane, row, &held, &context, &before) {
                    Some(found) => Some(found),
                    None => match alone(core, stop, pass, lane, row) {
                        Ok(read) => read,
                        Err(error) if error.is_environmental() => {
                            telemetry::degraded!(&error);
                            return Ok(Some(Unreadable::by(&error)));
                        }
                        Err(error) if ends_the_pass(&error) => {
                            return Err(error);
                        }
                        Err(_) => continue,
                    },
                };
                let Some((body, read)) = read else {
                    continue;
                };
                let answer = Answer {
                    status: 200,
                    code: String::new(),
                    body: body.to_string(),
                    retry_after_seconds: None,
                    replayed: true,
                    contract_named: true,
                    request_id: None,
                };
                let seen = Seen::Read(Box::new(read));
                settle_success(core, stop, row, &answer, lane.shape(), pass, seen)?;
            }
            // Each round settles at least one write, or the copy changed
            // under every read and the pass ends.
            if again.len() == left.len() {
                return Ok(Some(Unreadable {
                    reason: "the copy changed while the writes a page created were read back"
                        .into(),
                    limited: false,
                    retry_after_seconds: None,
                }));
            }
            left = again;
        }
    }
    Ok(None)
}

/// A write the reads of a page's rows did not find, read on its own. An edge
/// found by its id comes back as its answer and its read; anything else is
/// applied as a read owed is, and its receipt goes.
fn alone(
    core: &Core,
    stop: &AtomicBool,
    pass: &mut ReachChange,
    lane: Lane,
    row: &QueuedWrite,
) -> Result<Option<(serde_json::Value, ReadBack)>> {
    let Some(owed) = store::owed_of(&*core.conn()?, row)? else {
        store::meta_delete(&*core.conn()?, &receipt_key(&row.id))?;
        return Ok(None);
    };
    let read = read_owed(core, stop, &owed, Bin::Held, pass, false)?;
    if lane == Lane::Edges
        && let ReadBack::Edge {
            held: Some(edge), ..
        } = &read
    {
        return Ok(Some((
            serde_json::json!({ "edge": serde_json::to_value(edge.as_ref())? }),
            read,
        )));
    }
    if matches!(read, ReadBack::Unread) {
        return Ok(None);
    }
    let mut conn = core.conn()?;
    let tx = conn.transaction()?;
    apply_read_back(&tx, &read)?;
    store::settle_read_back(&tx, owed.subject, &owed.id)?;
    store::meta_delete(&tx, &receipt_key(&row.id))?;
    tx.commit()?;
    Ok(None)
}

/// The edge as its from item's first page of its edges of the type holds
/// it, which the read asked for.
fn edge_in(
    item: &serde_json::Value,
    row: &QueuedWrite,
    id: &str,
) -> Option<(WireEdge, serde_json::Value)> {
    let edge_type = row.body.get("edge_type")?.as_str()?;
    let whole = item
        .get("edges")?
        .get(edge_type)?
        .get("data")?
        .as_array()?
        .iter()
        .find(|edge| edge.get("id").and_then(serde_json::Value::as_str) == Some(id))?
        .clone();
    let edge = serde_json::from_value::<WireEdge>(whole.clone()).ok()?;
    Some((edge, whole))
}

fn settle_one(
    pass: &mut Pass<'_>,
    standing: &mut Standing<'_, '_>,
    lane: Lane,
    row: &QueuedWrite,
    (body, read): (serde_json::Value, ReadBack),
) -> Result<()> {
    let core = pass.core;
    let shape = lane.shape();
    let answer = Answer {
        status: 201,
        code: String::new(),
        body: body.to_string(),
        retry_after_seconds: None,
        replayed: false,
        contract_named: true,
        request_id: None,
    };
    let seen = Seen::Read(Box::new(read));
    let settled = match settle_success(core, pass.stop, row, &answer, shape, pass.reach, seen) {
        Ok(settled) => settled,
        Err(error) => {
            // As on the walk: a verdict committed before the error is told
            // with it, and a write the error left unanswered goes on.
            if let Some(current) = store::queued_write(&*core.conn()?, &row.id)?
                && current.verdict.is_some()
            {
                pass.report.answered += 1;
                put_verdict(
                    pass.report,
                    None,
                    verdict_of(
                        &current,
                        &committed(&current, Some(&answer), shape, false),
                        current.answer.as_deref(),
                    ),
                );
            }
            return Err(error);
        }
    };
    pass.report.answered += 1;
    standing.answers.insert(row.id.clone(), settled.verdict);
    let answered = store::queued_write(&*core.conn()?, &row.id)?;
    let answered = answered.as_ref().unwrap_or(row);
    put_verdict(
        pass.report,
        None,
        verdict_of(answered, &settled, answered.answer.as_deref()),
    );
    Ok(())
}
