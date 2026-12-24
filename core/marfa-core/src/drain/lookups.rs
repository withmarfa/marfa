use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

use super::create_edges;
use super::ends::{Failed, failed};
use crate::error::CoreError;
use crate::http::{Http, KeyHeld};
use crate::model::{QueuedWrite, WriteKind};
use crate::store;
use crate::wire::WireEdge;
use crate::{Core, Result};

#[derive(Debug, Clone)]
enum Known {
    // The item, where the lookup asked for its edges.
    Held(Option<KeyHeld>),
    Unheld,
    Unknown,
}

impl Known {
    fn is_item(&self, id: Option<&str>) -> bool {
        matches!(self, Known::Held(Some(held)) if id == Some(held.id.as_str()))
    }
}

type Key = (String, String, String);

pub(super) struct Lookups {
    keys: HashMap<Key, Known>,
    // `None` until learned; `Some(None)` where the server names none.
    pub(super) own: Option<Option<String>>,
    // The source an answer showed, where the server names none.
    stamped: Option<String>,
}

impl Lookups {
    pub(super) fn new() -> Lookups {
        Lookups {
            keys: HashMap::new(),
            own: None,
            stamped: None,
        }
    }

    pub(super) fn source(&self, body: &serde_json::Value) -> Option<String> {
        match body.get("source").and_then(serde_json::Value::as_str) {
            Some(source) => Some(source.into()),
            None => self.own.clone().flatten().or(self.stamped.clone()),
        }
    }

    // `found` is the item the server made of `create`, or the one it landed on.
    pub(super) fn learn_from(
        &mut self,
        core: &Core,
        http: &Http,
        create: &serde_json::Value,
        found: &serde_json::Value,
    ) -> Result<()> {
        if self.source(create).is_some() {
            return Ok(());
        }
        if let Some(source) = source_stamped(create, found) {
            let credential = store::credential_digest(&http.authorization());
            store::learn_stamped(&*core.conn()?, &credential, &source)?;
            self.stamped = Some(source);
        }
        Ok(())
    }

    pub(super) fn forget(&mut self, body: &serde_json::Value) {
        let source_id = body.get("source_id").and_then(serde_json::Value::as_str);
        if let (Some(source), Some(source_id)) = (self.source(body), source_id) {
            self.keys.retain(|(_, held_source, held_id), _| {
                (held_source.as_str(), held_id.as_str()) != (source.as_str(), source_id)
            });
        }
    }

    // What `row`, just sent, can have changed of the answers held.
    pub(super) fn forget_changed_by(&mut self, row: &QueuedWrite) {
        let named = |key: &str| row.body.get(key).and_then(serde_json::Value::as_str);
        match row.kind {
            WriteKind::CreateItem => self.forget(&row.body),
            // An edit can move the item onto another key, and off its own.
            WriteKind::UpdateItem if let Some(source_id) = named("source_id") => {
                self.keys.retain(|(_, _, held_id), known| {
                    held_id != source_id && !known.is_item(row.item_id.as_deref())
                });
            }
            WriteKind::CreateEdge | WriteKind::UpdateEdge | WriteKind::DeleteEdge => {
                self.keys.retain(|_, known| {
                    !known.is_item(row.item_id.as_deref()) && !known.is_item(named("from_id"))
                });
            }
            _ => {}
        }
    }

    fn known(&self, key: &Key, edges: bool) -> Option<&Known> {
        self.keys
            .get(key)
            .filter(|known| !edges || !matches!(known, Known::Held(None)))
    }
}

// A keyed create naming no source and no ID resolves only an item under the credential's own source.
fn source_stamped(create: &serde_json::Value, found: &serde_json::Value) -> Option<String> {
    let named = |key: &str| create.get(key).is_some();
    let item = found.get("item")?;
    let own = named("source_id")
        && !named("source")
        && !named("id")
        && item.get("source_id") == create.get("source_id");
    own.then(|| item.get("source")?.as_str().map(str::to_string))?
}

fn edges_named(body: &serde_json::Value) -> Option<&serde_json::Map<String, serde_json::Value>> {
    body.get("edges")?
        .as_object()
        .filter(|edges| !edges.is_empty())
}

// The body decided is saved before the send, so every retry under the write's key sends it again.
// A create whose tier the slice chose gets it only where a lookup answers that no row holds its
// natural key (`items/tier-upsert`).
pub(super) fn payload_to_send(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    row: &QueuedWrite,
    all: &[QueuedWrite],
    lookups: &mut Lookups,
) -> Result<std::result::Result<String, CoreError>> {
    let payload = store::payload_of(&*core.conn()?, &row.id)?;
    if matches!(row.kind, WriteKind::UpdateItem | WriteKind::UpdateEdge) {
        return Ok(Ok(named_fingerprint(core, row, payload)?));
    }
    if row.kind != WriteKind::CreateItem {
        return Ok(Ok(payload));
    }
    let body: serde_json::Value = serde_json::from_str(&payload)?;
    let text = |key: &str| {
        body.get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
    };
    if text("type").is_none() || text("source_id").is_none() {
        return Ok(Ok(payload));
    }
    // Learned for every send: under another credential, the source it was stamped with is where a read finds what it made.
    if text("source").is_none()
        && let Err(error) = own_source(core, http, stop, lookups)?
    {
        return Ok(Err(error));
    }
    let chosen = {
        let conn = core.conn()?;
        if !store::unsent(&conn, &row.id)? {
            return Ok(Ok(payload));
        }
        store::chosen_tier(&conn, &row.id)?
    };
    if chosen.is_none() && edges_named(&body).is_none() {
        return Ok(Ok(payload));
    }
    let (known, served) = match look_up(core, http, stop, &body, all, lookups)? {
        Ok(found) => found,
        Err(error) => return Ok(Err(error)),
    };
    // Read again: the item's time can have been cleared from the body while the server was asked.
    let mut conn = core.conn()?;
    let tx = conn.transaction()?;
    let payload = store::payload_of(&tx, &row.id)?;
    let mut body: serde_json::Value = serde_json::from_str(&payload)?;
    let edges = store::decide_edges(
        &tx,
        &row.id,
        &body,
        lookups.source(&body).as_deref(),
        &served,
    )?;
    let Some(object) = body.as_object_mut() else {
        return Ok(Ok(payload));
    };
    if let Some(tier) = chosen {
        if matches!(known, Known::Unheld) {
            object.insert("tier".into(), tier.as_str().into());
        } else {
            object.shift_remove("tier");
        }
    }
    if let Some(edges) = edges {
        edges.record(&tx, &row.id)?;
        object.insert("edges".into(), edges.edges);
        object.insert("read_edges".into(), edges.read_edges);
    }
    let decided = body.to_string();
    if decided != payload {
        store::set_unsent_payload(&tx, &row.id, &decided)?;
        tx.commit()?;
        crate::row_writes::note_changed_in_place();
    }
    Ok(Ok(decided))
}

// What the server holds under the key of the create `body`, and the item's edges of the types it names.
fn look_up(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    body: &serde_json::Value,
    all: &[QueuedWrite],
    lookups: &mut Lookups,
) -> Result<std::result::Result<(Known, Vec<WireEdge>), CoreError>> {
    let text = |key: &str| {
        body.get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
    };
    let named = edges_named(body);
    let known = match (text("type"), lookups.source(body), text("source_id")) {
        // The lookup's schema refuses an empty value.
        (Some(r#type), Some(source), Some(source_id))
            if !source.is_empty() && !source_id.is_empty() =>
        {
            let key = (r#type, source, source_id);
            if lookups.known(&key, named.is_some()).is_none() {
                let asked = keys_to_ask(core, all, &key, named.is_some(), lookups)?;
                let asking = Asking {
                    r#type: &key.0,
                    source: &key.1,
                    edges: named.is_some(),
                };
                if let Err(error) = ask(http, stop, &asking, &asked, &mut lookups.keys)? {
                    return Ok(Err(error));
                }
            }
            lookups.keys.get(&key).cloned().unwrap_or(Known::Unknown)
        }
        _ => Known::Unknown,
    };
    let served = match (&known, named) {
        // A create lands on no item in the bin, and one it makes in its place takes none of its edges.
        (Known::Held(Some(held)), Some(named)) if held.state != "trashed" => {
            match whole_edges(http, stop, held, named)? {
                Ok(served) => served,
                Err(error) => return Ok(Err(error)),
            }
        }
        _ => Vec::new(),
    };
    Ok(Ok((known, served)))
}

pub(super) struct EdgesNow {
    // They are what the create leaves.
    pub(super) landed: bool,
    // The create would name others than it did.
    pub(super) moved: bool,
}

// For a create the server refused for its `read_edges`.
pub(super) fn edges_now(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    row: &QueuedWrite,
    body: &serde_json::Value,
    all: &[QueuedWrite],
    lookups: &mut Lookups,
) -> Result<std::result::Result<EdgesNow, CoreError>> {
    lookups.forget(body);
    let (known, served) = match look_up(core, http, stop, body, all, lookups)? {
        Ok(found) => found,
        Err(error) => return Ok(Err(error)),
    };
    let source = lookups.source(body);
    let decided = store::decide_edges(&*core.conn()?, &row.id, body, source.as_deref(), &served)?;
    Ok(Ok(EdgesNow {
        landed: matches!(known, Known::Held(Some(_))) && leaves(body, &served),
        moved: decided.is_some_and(|decided| !decided.sent_in(body)),
    }))
}

fn leaves(body: &serde_json::Value, served: &[WireEdge]) -> bool {
    let listed =
        |key: &str, edge_type: &str| body[key][edge_type].as_array().cloned().unwrap_or_default();
    edges_named(body).is_some_and(|named| {
        named.keys().all(|edge_type| {
            let targets = listed("edges", edge_type);
            let read = listed("read_edges", edge_type);
            let stands: Vec<&WireEdge> = served
                .iter()
                .filter(|edge| edge.edge_type == *edge_type)
                .collect();
            targets
                .iter()
                .all(|to| stands.iter().any(|edge| *to == *edge.to_id))
                && !stands.iter().any(|edge| {
                    read.iter().any(|read| read["id"] == *edge.id)
                        && !targets.iter().any(|to| *to == *edge.to_id)
                })
        })
    })
}

// A refused listing leaves edges out, and the server then refuses the create, which names fewer than it holds.
fn whole_edges(
    http: &Http,
    stop: &AtomicBool,
    held: &KeyHeld,
    named: &serde_json::Map<String, serde_json::Value>,
) -> Result<std::result::Result<Vec<WireEdge>, CoreError>> {
    let mut served = Vec::new();
    for (edge_type, block) in &held.edges {
        if !named.contains_key(edge_type) {
            continue;
        }
        served.extend(block.data.iter().cloned());
        if block.next_cursor.is_none() {
            continue;
        }
        match create_edges::listing(http, stop, &held.id, edge_type, block.next_cursor.clone()) {
            Ok(rest) => served.extend(rest),
            Err(error) => match failed(error) {
                Failed::Fatal(error) => return Err(error),
                Failed::Unanswered(error) => return Ok(Err(error)),
                Failed::Refused(_) => {}
            },
        }
    }
    Ok(Ok(served))
}

// `device/write-names-fingerprint`: the fingerprint goes beside the version the body names, and is
// kept in the body so a send again under the key sends the same request.
fn named_fingerprint(core: &Core, row: &QueuedWrite, payload: String) -> Result<String> {
    let conn = core.conn()?;
    let Some(fingerprint) = store::base_fingerprint(&conn, &row.id)? else {
        return Ok(payload);
    };
    let mut body: serde_json::Value = serde_json::from_str(&payload)?;
    let Some(object) = body.as_object_mut() else {
        return Ok(payload);
    };
    let named = object.get("version").and_then(serde_json::Value::as_i64);
    if named.is_none() || named != row.base_version || object.contains_key("fingerprint") {
        return Ok(payload);
    }
    if !store::unsent(&conn, &row.id)? {
        return Ok(payload);
    }
    object.insert("fingerprint".into(), fingerprint.into());
    let decided = body.to_string();
    store::set_unsent_payload(&conn, &row.id, &decided)?;
    Ok(decided)
}

// The source the server stamps a write naming none with (`items/source-own`), as `GET /keys/current` answers it.
fn own_source(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    lookups: &mut Lookups,
) -> Result<std::result::Result<(), CoreError>> {
    if lookups.own.is_some() {
        return Ok(Ok(()));
    }
    let credential = store::credential_digest(&http.authorization());
    lookups.stamped = store::stamped_source(&*core.conn()?, &credential)?;
    if let Some(learned) = store::learned_source(&*core.conn()?, &credential)? {
        lookups.own = Some(learned);
        return Ok(Ok(()));
    }
    let learned = match crate::catch_up::ask_unless_stopped(stop, http, Http::current_key) {
        Ok(key) => {
            let learned = key.and_then(|key| {
                key.get("source")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string)
            });
            store::learn_source(&*core.conn()?, &credential, learned.as_deref())?;
            learned
        }
        Err(error) => match failed(error) {
            Failed::Fatal(error) => return Err(error),
            Failed::Unanswered(error) => return Ok(Err(error)),
            Failed::Refused(_) => None,
        },
    };
    lookups.own = Some(learned);
    Ok(Ok(()))
}

struct Asking<'a> {
    r#type: &'a str,
    source: &'a str,
    edges: bool,
}

fn ask(
    http: &Http,
    stop: &AtomicBool,
    asking: &Asking<'_>,
    asked: &[String],
    keys: &mut HashMap<Key, Known>,
) -> Result<std::result::Result<(), CoreError>> {
    let (r#type, source) = (asking.r#type, asking.source);
    let most = if asking.edges {
        crate::http::LOOKUP_EDGES_LIMIT
    } else {
        crate::http::LOOKUP_LIMIT
    };
    let mut start = 0;
    while start < asked.len() {
        let mut end = start;
        let mut bytes = serde_json::json!({ "type": r#type, "source": source, "source_ids": [] })
            .to_string()
            .len();
        while end < asked.len() && end - start < most {
            let more = serde_json::Value::from(asked[end].as_str())
                .to_string()
                .len()
                + 1;
            if end > start && bytes + more > crate::http::LOOKUP_BODY_BYTES {
                break;
            }
            bytes += more;
            end += 1;
        }
        if let Err(error) = ask_batch(http, stop, asking, &asked[start..end], keys)? {
            return Ok(Err(error));
        }
        start = end;
    }
    Ok(Ok(()))
}

fn ask_batch(
    http: &Http,
    stop: &AtomicBool,
    asking: &Asking<'_>,
    batch: &[String],
    keys: &mut HashMap<Key, Known>,
) -> Result<std::result::Result<(), CoreError>> {
    let (r#type, source, edges) = (asking.r#type, asking.source, asking.edges);
    let asked = (r#type.to_string(), source.to_string(), batch.to_vec());
    let mut known = match crate::catch_up::ask_unless_stopped(stop, http, move |http| {
        http.keys_held(&asked.0, &asked.1, &asked.2, edges)
    }) {
        Ok(held) => Some(held),
        Err(error) => match failed(error) {
            Failed::Fatal(error) => return Err(error),
            Failed::Unanswered(error) => return Ok(Err(error)),
            Failed::Refused(true) if batch.len() > 1 => {
                let (first, second) = batch.split_at(batch.len() / 2);
                if let Err(error) = ask_batch(http, stop, asking, first, keys)? {
                    return Ok(Err(error));
                }
                return ask_batch(http, stop, asking, second, keys);
            }
            Failed::Refused(_) => None,
        },
    };
    for source_id in batch {
        let answer = match &mut known {
            Some(held) => match held.remove(source_id) {
                Some(item) => Known::Held(edges.then_some(item)),
                None => Known::Unheld,
            },
            None => Known::Unknown,
        };
        keys.insert((r#type.into(), source.into(), source_id.clone()), answer);
    }
    Ok(Ok(()))
}

fn keys_to_ask(
    core: &Core,
    all: &[QueuedWrite],
    key: &Key,
    edges: bool,
    lookups: &Lookups,
) -> Result<Vec<String>> {
    let (r#type, source, source_id) = key;
    let mut asked = vec![source_id.clone()];
    let conn = core.conn()?;
    for other in all {
        if other.kind != WriteKind::CreateItem
            || other.body.get("type").and_then(serde_json::Value::as_str) != Some(r#type)
            || lookups.source(&other.body).as_ref() != Some(source)
        {
            continue;
        }
        let Some(named) = other
            .body
            .get("source_id")
            .and_then(serde_json::Value::as_str)
            .filter(|named| !named.is_empty())
        else {
            continue;
        };
        if asked.iter().any(|asked| asked == named)
            || edges_named(&other.body).is_some() != edges
            || lookups
                .known(&(r#type.clone(), source.clone(), named.to_string()), edges)
                .is_some()
            || (!edges && store::chosen_tier(&conn, &other.id)?.is_none())
            || !store::unsent(&conn, &other.id)?
        {
            continue;
        }
        asked.push(named.to_string());
    }
    Ok(asked)
}
