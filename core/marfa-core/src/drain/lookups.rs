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

type Key = (String, String, String);

pub(super) struct Lookups {
    keys: HashMap<Key, Known>,
    // `None` until learned; `Some(None)` where the server names none.
    pub(super) own: Option<Option<String>>,
}

impl Lookups {
    pub(super) fn new() -> Lookups {
        Lookups {
            keys: HashMap::new(),
            own: None,
        }
    }

    fn source(&self, body: &serde_json::Value) -> Option<String> {
        match body.get("source").and_then(serde_json::Value::as_str) {
            Some(source) => Some(source.into()),
            None => self.own.clone().flatten(),
        }
    }

    pub(super) fn forget(&mut self, body: &serde_json::Value) {
        let source_id = body.get("source_id").and_then(serde_json::Value::as_str);
        if let (Some(source), Some(source_id)) = (self.source(body), source_id) {
            self.keys.retain(|(_, held_source, held_id), _| {
                (held_source.as_str(), held_id.as_str()) != (source.as_str(), source_id)
            });
        }
    }

    pub(super) fn forget_edges_of(&mut self, edge: &QueuedWrite) {
        let from = [
            edge.item_id.as_deref(),
            edge.body.get("from_id").and_then(serde_json::Value::as_str),
        ];
        self.keys.retain(|_, known| {
            !matches!(known, Known::Held(Some(held)) if from.contains(&Some(held.id.as_str())))
        });
    }

    fn known(&self, key: &Key, edges: bool) -> Option<&Known> {
        self.keys
            .get(key)
            .filter(|known| !edges || !matches!(known, Known::Held(None)))
    }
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
    let (Some(r#type), Some(source_id)) = (text("type"), text("source_id")) else {
        return Ok(Ok(payload));
    };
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
    let named = edges_named(&body);
    if chosen.is_none() && named.is_none() {
        return Ok(Ok(payload));
    }
    let known = match lookups.source(&body) {
        // The lookup's schema refuses an empty value.
        Some(source) if !source.is_empty() && !source_id.is_empty() => {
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
        (Known::Held(Some(held)), Some(named)) => match whole_edges(http, stop, held, named)? {
            Ok(served) => served,
            Err(error) => return Ok(Err(error)),
        },
        _ => Vec::new(),
    };
    // Read again: the item's time can have been cleared from the body while the server was asked.
    let mut conn = core.conn()?;
    let tx = conn.transaction()?;
    let payload = store::payload_of(&tx, &row.id)?;
    let mut body: serde_json::Value = serde_json::from_str(&payload)?;
    let read = edges_named(&body)
        .map(|named| store::edges_read(&tx, &row.id, named, &served))
        .transpose()?;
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
    if let Some(read) = read {
        object.insert("read_edges".into(), read);
    }
    let decided = body.to_string();
    if decided != payload {
        store::set_unsent_payload(&tx, &row.id, &decided)?;
        tx.commit()?;
        crate::row_writes::note_changed_in_place();
    }
    Ok(Ok(decided))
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
