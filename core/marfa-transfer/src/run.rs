//! The import as steps: it says what to send and takes what came back, and does no I/O of its own.

use std::collections::{HashMap, HashSet, VecDeque};

use marfa_rules::number;
use marfa_rules::rows::MAX_OPERATIONS;
use marfa_rules::schema::{OWN_COLUMNS, OWN_TABLE, OWN_TABLE_TYPE};
use serde_json::{Map, Value, json};

use crate::import::{
    Change, Class, Existing, Held, Import, Key, Preview, Reason, Reasons, same_time,
};
use crate::link::{
    self, Ask, Candidate, LINK_MARK, LinkAction, LinkBy, LinkChange, Resolved, held_edge,
};
use crate::sheet::Position;
use crate::target::Target;

/// The most bytes a batch of row operations is sent in, under the 1 MiB the server's body limit allows.
pub const MAX_ROW_BATCH_BYTES: usize = 900 * 1024;
/// The most entries and bytes an item page is sent in.
pub const MAX_ITEM_PAGE: usize = 5000;
pub const MAX_ITEM_PAGE_BYTES: usize = 15 * 1024 * 1024;
const MAX_EDGE_PAGE: usize = 5000;
const MAX_EDGE_PAGE_BYTES: usize = MAX_ROW_BATCH_BYTES;
const MAX_TRIES: u8 = 4;
/// The longest the import waits because Marfa asked it to, in seconds.
const MAX_WAIT_SECS: u64 = 300;
const MAX_SETTLES: u8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Patch,
    Delete,
}

/// A request for the driver to send, to the instance's API.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub method: Method,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub body: Option<Value>,
    /// The `Idempotency-Key` header, where the endpoint honors one.
    pub idempotency_key: Option<String>,
    /// Seconds to wait before sending, after a refusal that asked for time.
    pub delay_secs: u64,
}

impl Request {
    /// Whether the request only asks, though it may send its question in a body.
    pub fn reads(&self) -> bool {
        self.method == Method::Get
            || (self.method == Method::Post
                && matches!(
                    self.path.as_str(),
                    "/items/bulk-get" | "/items/titles" | "/items/lookup"
                ))
    }

    fn get(path: String, query: Vec<(String, String)>) -> Request {
        Request {
            method: Method::Get,
            path,
            query,
            body: None,
            idempotency_key: None,
            delay_secs: 0,
        }
    }

    fn patch(path: String, body: Value, key: String) -> Request {
        Request {
            method: Method::Patch,
            ..Request::post(path, body, Some(key))
        }
    }

    fn delete(path: String, key: String) -> Request {
        Request {
            method: Method::Delete,
            body: None,
            ..Request::post(path, Value::Null, Some(key))
        }
    }

    fn post(path: String, body: Value, key: Option<String>) -> Request {
        Request {
            method: Method::Post,
            path,
            query: Vec::new(),
            body: Some(body),
            idempotency_key: key,
            delay_secs: 0,
        }
    }
}

/// What came of a request.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Reply {
        status: u16,
        body: Value,
        /// Seconds the `Retry-After` header named.
        retry_after: Option<u64>,
    },
    /// The request got no answer: a dropped connection, a timeout. It may or may not have been done.
    Lost,
}

impl Answer {
    pub fn reply(status: u16, body: Value) -> Answer {
        Answer::Reply {
            status,
            body,
            retry_after: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Send(Request),
    Done(Box<Report>),
}

/// Where ids and idempotency keys come from. Each is a lowercase UUIDv7.
pub trait IdSource: Send {
    fn next_id(&mut self) -> String;
}

/// UUIDv7 from the system clock.
pub struct Uuids;

impl IdSource for Uuids {
    fn next_id(&mut self) -> String {
        uuid::Uuid::now_v7().to_string()
    }
}

/// A record the import did not write, with why.
#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    pub position: Position,
    pub key: Option<String>,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rejected {
    pub position: Position,
    pub reasons: Reasons,
}

/// An item an import changed, with its version before and after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemVersions {
    pub id: String,
    /// The version the import read and wrote over.
    pub before: Option<u64>,
    /// The version Marfa held when the import last read it, which is not always its own write's version: the read carries no version for a write, so the version may include a later edit by someone else.
    pub after: Option<u64>,
}

/// What undoing an import needs, kept from the answers Marfa gave.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Undo {
    /// The batch each answered write of rows made, in the order sent.
    pub row_batches: Vec<String>,
    /// The ids of the items the import created.
    pub created_items: Vec<String>,
    /// The items the import changed.
    pub changed_items: Vec<ItemVersions>,
    /// The ids of the edges the import added.
    pub added_links: Vec<String>,
    /// The edges the import moved to another item.
    pub moved_links: Vec<MovedLink>,
    /// The edges the import removed.
    pub removed_links: Vec<RemovedLink>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedLink {
    pub edge: String,
    /// The item it linked to before.
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovedLink {
    pub edge_type: String,
    /// The item the edge started from.
    pub item: String,
    pub to: String,
}

/// What an import did, true at any point it stopped: every record is in exactly one place.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    pub created: usize,
    pub updated: usize,
    /// Records that already held what the file says.
    pub unchanged: usize,
    /// Records the file holds that cannot be written, with the reasons.
    pub refused: Vec<Rejected>,
    /// Records whose row or item changed after the preview, so they were left as they are.
    pub changed_since_preview: Vec<Mark>,
    /// Records Marfa refused when they were sent.
    pub failed: Vec<Mark>,
    /// Records sent whose outcome is not known, because no answer came and Marfa could not be read to find out.
    pub unsettled: Vec<Mark>,
    /// Links not written, or not known to be, of records counted as saved.
    pub links_not_written: Vec<Mark>,
    /// Records never sent, because the import stopped or only previewed.
    pub not_attempted: usize,
    /// Why the import stopped before the end.
    pub stopped: Option<String>,
    /// The id of the table made for the file.
    pub table: Option<String>,
    /// The id of a table the import tried to make, where no answer says whether it was made: it may exist, and nothing is known to be saved in it. Never set with `table`.
    pub table_maybe: Option<String>,
    pub preview: Option<Preview>,
    pub undo: Undo,
}

impl Report {
    pub fn total(&self) -> usize {
        self.created
            + self.updated
            + self.unchanged
            + self.refused.len()
            + self.changed_since_preview.len()
            + self.failed.len()
            + self.unsettled.len()
            + self.not_attempted
    }

    /// Whether every record was written or already held.
    pub fn complete(&self) -> bool {
        self.stopped.is_none()
            && self.refused.is_empty()
            && self.changed_since_preview.is_empty()
            && self.failed.is_empty()
            && self.unsettled.is_empty()
            && self.links_not_written.is_empty()
            && self.not_attempted == 0
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Fate {
    Waiting,
    Created,
    Updated,
    Unchanged,
    Refused(Reasons),
    /// Changed after the preview, with what to tell about it.
    Changed(&'static str),
    Failed(String),
    Unsettled(&'static str),
}

const EDITED: &str = "It changed after the preview, so it was left as it is. Run the import again to see the difference.";
const TAKEN: &str = "Another item took its key after the preview, so nothing was written. Run the import again to see the difference.";
const GONE: &str = "It was removed, or its key now belongs to another item, since the preview, so nothing was written. Run the import again to see the difference.";

const NO_ANSWER: &str = "No answer came that says whether it was written, however often it was sent. Check it before importing again.";
const IN_FLIGHT: &str = "The request that carried it had no answer yet when the import was cut off, so it may or may not have been saved. Check it before importing again.";

#[derive(Debug, Clone)]
struct Dispatch {
    id: String,
    /// The written size of the operation, which is built again whenever a request carries it.
    size: usize,
}

#[derive(Debug, Clone)]
struct Batch {
    indices: Vec<usize>,
    key: String,
    settles: u8,
}

enum Source {
    Rows {
        item: String,
        table: String,
    },
    List {
        source: String,
        type_id: String,
    },
    Get {
        ids: Vec<String>,
    },
    Ask {
        link: usize,
        type_id: String,
        by: LinkBy,
        ask: Ask,
    },
}

struct Reader {
    source: Source,
    cursor: Option<String>,
    at: usize,
    held: Vec<Held>,
    found: Vec<(String, Candidate)>,
    more: Vec<String>,
    edge_types: Vec<String>,
    follow: VecDeque<(String, String, String)>,
    listed: bool,
    tries: u8,
    last: Option<Box<Request>>,
}

impl Reader {
    fn new(source: Source) -> Reader {
        Reader {
            source,
            cursor: None,
            at: 0,
            held: Vec::new(),
            found: Vec::new(),
            more: Vec::new(),
            edge_types: Vec::new(),
            follow: VecDeque::new(),
            listed: false,
            tries: 0,
            last: None,
        }
    }

    fn with_edges(source: Source, edge_types: Vec<String>) -> Reader {
        Reader {
            edge_types,
            ..Reader::new(source)
        }
    }

    fn request(&mut self) -> Option<Request> {
        let paged = |query: &mut Vec<(String, String)>| {
            query.extend(
                self.cursor
                    .clone()
                    .map(|cursor| ("cursor".to_string(), cursor)),
            );
        };
        let pair = |name: &str, value: &str| (name.to_string(), value.to_string());
        let request = if self.listed {
            let (item, edge_type, cursor) = self.follow.front()?;
            Request::get(
                format!("/items/{item}/edges"),
                vec![
                    pair("edge_type", edge_type),
                    pair("limit", "500"),
                    pair("cursor", cursor),
                ],
            )
        } else {
            match &self.source {
                Source::Rows { item, table } => {
                    let mut query = vec![pair("limit", "1000")];
                    paged(&mut query);
                    Request::get(format!("/items/{item}/tables/{table}/rows"), query)
                }
                Source::List { source, type_id } => {
                    let include = if self.edge_types.is_empty() {
                        "metadata"
                    } else {
                        "metadata,edges"
                    };
                    let mut query = vec![
                        pair("source", source),
                        pair("type", type_id),
                        pair("state", "any"),
                        pair("include", include),
                        pair("limit", "500"),
                    ];
                    paged(&mut query);
                    Request::get("/items".into(), query)
                }
                Source::Get { ids } => {
                    let chunk: Vec<&String> = ids.iter().skip(self.at).take(100).collect();
                    if chunk.is_empty() {
                        return None;
                    }
                    let mut include = vec!["metadata"];
                    if !self.edge_types.is_empty() {
                        // Without `hidden`, an `app.*` item is left out and its links go unseen.
                        include.extend(["edges", "hidden"]);
                    }
                    Request::post(
                        "/items/bulk-get".into(),
                        json!({ "ids": chunk, "include": include }),
                        None,
                    )
                }
                Source::Ask {
                    type_id, by, ask, ..
                } => match ask {
                    Ask::Titles(names) => {
                        Request::post("/items/titles".into(), json!({ "names": names }), None)
                    }
                    Ask::Filter { filter, .. } => {
                        let mut query = vec![
                            pair("type", type_id),
                            pair("filter", filter),
                            pair("state", "active,archived"),
                            pair("limit", "500"),
                        ];
                        paged(&mut query);
                        Request::get("/items".into(), query)
                    }
                    Ask::Keys(keys) => {
                        let source = match by {
                            LinkBy::Source { source } => source.as_str(),
                            _ => "",
                        };
                        Request::post(
                            "/items/lookup".into(),
                            json!({ "type": type_id, "source": source, "source_ids": keys }),
                            None,
                        )
                    }
                },
            }
        };
        self.last = Some(Box::new(request.clone()));
        Some(request)
    }

    fn keep(&mut self, item: &Value, metadata: Option<&Value>) -> Option<()> {
        let held = held_item(item, metadata)?;
        for edge_type in &self.edge_types {
            if let Some(cursor) = item
                .get("edges")
                .and_then(|edges| edges.get(edge_type))
                .and_then(|block| block.get("next_cursor"))
                .and_then(Value::as_str)
            {
                self.follow
                    .push_back((held.id.clone(), edge_type.clone(), cursor.into()));
            }
        }
        self.held.push(held);
        Some(())
    }

    fn take(&mut self, body: &Value) -> Result<bool, String> {
        let unreadable = || "Marfa's answer to a read was not what the API describes.".to_string();
        let data = body
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(unreadable)?;
        let next = body
            .get("next_cursor")
            .and_then(Value::as_str)
            .map(str::to_string);
        if self.listed {
            let (item, edge_type, _) = self.follow.pop_front().ok_or_else(unreadable)?;
            let held = self
                .held
                .iter_mut()
                .find(|held| held.id == item)
                .ok_or_else(unreadable)?;
            for edge in data {
                held.edges.push(held_edge(edge).ok_or_else(unreadable)?);
            }
            if let Some(cursor) = next {
                self.follow.push_front((item, edge_type, cursor));
            }
            return Ok(self.follow.is_empty());
        }
        match &self.source {
            Source::Rows { .. } => {
                for row in data {
                    self.held.push(Held {
                        id: row
                            .get("id")
                            .and_then(Value::as_str)
                            .ok_or_else(unreadable)?
                            .into(),
                        values: row
                            .get("values")
                            .and_then(Value::as_object)
                            .cloned()
                            .unwrap_or_default(),
                        tags: Vec::new(),
                        version: None,
                        source_id: None,
                        state: None,
                        occurred_at: None,
                        edges: Vec::new(),
                    });
                }
                self.cursor = next;
                self.listed = self.cursor.is_none();
            }
            Source::List { .. } => {
                for entry in data {
                    let item = entry.get("item").unwrap_or(entry);
                    let metadata = entry.get("metadata");
                    self.keep(item, metadata).ok_or_else(unreadable)?;
                }
                self.cursor = next;
                self.listed = self.cursor.is_none();
            }
            Source::Get { ids } => {
                let all = ids.len();
                let metadata = body.get("metadata").and_then(Value::as_array);
                for item in data {
                    let tags = metadata.and_then(|all| {
                        all.iter()
                            .find(|entry| entry.get("item_id") == item.get("id"))
                    });
                    self.keep(item, tags).ok_or_else(unreadable)?;
                }
                self.at += 100;
                self.listed = self.at >= all;
            }
            Source::Ask { by, ask, .. } => {
                let text = |value: &Value, name: &str| {
                    value
                        .get(name)
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .ok_or_else(unreadable)
                };
                let candidate = |item: &Value, state: String| {
                    Ok::<_, String>(Candidate {
                        id: text(item, "id")?,
                        type_id: text(item, "type")?,
                        state,
                    })
                };
                let mut found = Vec::new();
                let mut more = Vec::new();
                for entry in data {
                    match ask {
                        Ask::Titles(_) => {
                            let name = text(entry, "name")?;
                            for item in entry
                                .get("items")
                                .and_then(Value::as_array)
                                .ok_or_else(unreadable)?
                            {
                                // A title lookup answers only active and archived items.
                                found.push((name.clone(), candidate(item, "active".into())?));
                            }
                            if entry.get("more") == Some(&Value::Bool(true)) {
                                more.push(name);
                            }
                        }
                        Ask::Keys(_) => {
                            let key = text(entry, "source_id")?;
                            found.push((key, candidate(entry, text(entry, "state")?)?));
                        }
                        Ask::Filter { names, .. } => {
                            let LinkBy::Field { name, definition } = by else {
                                return Err(unreadable());
                            };
                            let datetime =
                                definition.get("type").and_then(Value::as_str) == Some("datetime");
                            let Some(property) =
                                entry.get("properties").and_then(|held| held.get(name))
                            else {
                                continue;
                            };
                            let state = text(entry, "state")?;
                            for (asked, value) in names {
                                if link::holds(property, value, datetime) {
                                    found.push((asked.clone(), candidate(entry, state.clone())?));
                                }
                            }
                        }
                    }
                }
                self.found.extend(found);
                self.more.extend(more);
                self.cursor = next;
                self.listed = self.cursor.is_none();
            }
        }
        Ok(self.listed && self.follow.is_empty())
    }
}

fn held_item(item: &Value, metadata: Option<&Value>) -> Option<Held> {
    Some(Held {
        id: item.get("id")?.as_str()?.into(),
        values: item
            .get("properties")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
        tags: metadata
            .and_then(|metadata| metadata.get("tags"))
            .and_then(Value::as_array)
            .map(|tags| {
                tags.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        version: item.get("version").and_then(Value::as_u64),
        source_id: item
            .get("source_id")
            .and_then(Value::as_str)
            .map(str::to_string),
        state: item
            .get("state")
            .and_then(Value::as_str)
            .map(str::to_string),
        occurred_at: item
            .get("occurred_at")
            .and_then(Value::as_str)
            .map(str::to_string),
        edges: match item.get("edges").and_then(Value::as_object) {
            Some(blocks) => blocks
                .values()
                .filter_map(|block| block.get("data").and_then(Value::as_array))
                .flatten()
                .map(held_edge)
                .collect::<Option<_>>()?,
            None => Vec::new(),
        },
    })
}

enum ReadFor {
    Plan,
    /// The items the file's id cells name, read after the items the key finds.
    Named(Existing),
    Asked(Existing),
    /// Which rows of a refused batch changed since they were read.
    Recheck(Batch),
    Removals,
    /// The versions of the items the import changed.
    Versions,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Done {
    Written,
    Already,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Linked {
    Waiting,
    Done(Done),
    Changed(String),
    Failed(String),
    Unsettled(String),
}

#[derive(Debug, Clone)]
struct LinkOp {
    index: usize,
    change: LinkChange,
    id: String,
    key: String,
    state: Linked,
}

enum Pending {
    Idle,
    /// `maybe` is true once an earlier send with this key may still be saved.
    Make {
        id: String,
        key: String,
        tries: u8,
        maybe: bool,
    },
    SettleMake {
        id: String,
        key: String,
        tries: u8,
    },
    Read {
        reader: Box<Reader>,
        then: ReadFor,
    },
    /// `maybe` is true once an earlier send with this key may still be saved.
    Write {
        batch: Batch,
        tries: u8,
        maybe: bool,
    },
    // No key: under `create_only` a second send leaves the edges as they are.
    Add {
        ops: Vec<usize>,
        settles: u8,
        tries: u8,
        maybe: bool,
    },
    Relink {
        op: usize,
        tries: u8,
        maybe: bool,
    },
    Done,
}

enum Sent {
    Ok(Value),
    Again {
        wait: u64,
        maybe: bool,
    },
    // Nothing was written, and nothing more is to be sent.
    Abandon(String),
    // It may or may not have been written, and nothing more is to be sent.
    Unsure(String),
    Refused {
        status: u16,
        code: String,
        message: String,
        details: Value,
    },
}

// Each write carries an `Idempotency-Key`, or does nothing the second time, so it is safe to send again.
fn judge(answer: Answer, tries: u8, maybe: bool) -> Sent {
    let kept_asking = || "Marfa kept asking the import to wait, so it stopped.".to_string();
    match verdict(answer, tries) {
        Verdict::Ok(body) => Sent::Ok(body),
        Verdict::Again(wait) if tries < MAX_TRIES => Sent::Again { wait, maybe },
        Verdict::Again(_) if maybe => Sent::Unsure(kept_asking()),
        Verdict::Again(_) => Sent::Abandon(format!(
            "{} Nothing in the last batch was written.",
            kept_asking()
        )),
        Verdict::InFlight(wait) if tries < MAX_TRIES => Sent::Again { wait, maybe: true },
        Verdict::InFlight(_) => Sent::Unsure(kept_asking()),
        Verdict::InFlightLater(asked) => Sent::Unsure(too_long(asked)),
        Verdict::Later(asked) if maybe => Sent::Unsure(too_long(asked)),
        Verdict::Later(asked) => Sent::Abandon(format!(
            "{} Nothing in the last batch was written.",
            too_long(asked)
        )),
        Verdict::Unknown if tries < MAX_TRIES => Sent::Again {
            wait: if tries == 0 { 0 } else { 1 << (tries - 1) },
            maybe: true,
        },
        Verdict::Unknown => Sent::Unsure("No answer came to the last write.".into()),
        // A refusal that is not the first send's own kept answer says nothing of that send.
        Verdict::Refused {
            status,
            code,
            message,
            ..
        } if maybe && says_nothing_of_the_first(status, &code) => Sent::Unsure(format!(
            "Marfa could not say what became of the last write: {message}"
        )),
        Verdict::Refused {
            status,
            code,
            message,
            details,
        } => Sent::Refused {
            status,
            code,
            message,
            details,
        },
    }
}

// A refusal of who is asking, or of the key, says nothing of what an earlier send did.
fn says_nothing_of_the_first(status: u16, code: &str) -> bool {
    matches!(status, 401 | 403 | 412)
        || (status == 404 && code != "row_not_found" && code != "edge_not_found")
        || code == "instance_changed"
        || code.starts_with("idempotency_")
}

enum Verdict {
    Ok(Value),
    /// Nothing was done; send it again after this many seconds.
    Again(u64),
    /// Nothing was done, and Marfa asked for a wait longer than the import's most.
    Later(u64),
    /// An earlier send with the same key is still running, so it may yet be saved; send it again after this many seconds.
    InFlight(u64),
    /// As `InFlight`, with a wait longer than the import's most.
    InFlightLater(u64),
    /// It may or may not have been done.
    Unknown,
    Refused {
        status: u16,
        code: String,
        message: String,
        details: Value,
    },
}

fn verdict(answer: Answer, tries: u8) -> Verdict {
    let Answer::Reply {
        status,
        body,
        retry_after,
    } = answer
    else {
        return Verdict::Unknown;
    };
    let error = body.get("error");
    let code = error
        .and_then(|e| e.get("code"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let wait = retry_after.unwrap_or(1 << tries.min(5));
    let again = || match retry_after {
        Some(asked) if asked > MAX_WAIT_SECS => Verdict::Later(asked),
        _ => Verdict::Again(wait),
    };
    let in_flight = || match retry_after {
        Some(asked) if asked > MAX_WAIT_SECS => Verdict::InFlightLater(asked),
        _ => Verdict::InFlight(wait),
    };
    match status {
        200 | 201 => Verdict::Ok(body),
        408 | 429 | 503 => again(),
        409 if code == "idempotency_key_in_flight" => in_flight(),
        500..=599 => Verdict::Unknown,
        _ => Verdict::Refused {
            status,
            code: code.to_string(),
            message: error
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .map_or_else(|| format!("Marfa answered {status}."), str::to_string),
            details: error
                .and_then(|e| e.get("details"))
                .cloned()
                .unwrap_or(Value::Null),
        },
    }
}

fn write_unknown(error: Option<&Value>) -> bool {
    error
        .and_then(|error| error.get("details"))
        .and_then(|details| details.get("write_outcome"))
        .and_then(Value::as_str)
        == Some("unknown")
}

fn message_of(error: Option<&Value>, otherwise: &str) -> String {
    error
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .unwrap_or(otherwise)
        .to_string()
}

fn too_long(asked: u64) -> String {
    format!(
        "Marfa asked the import to wait {asked} s before it sends again, which is more than the {} minutes the import waits, so it stopped.",
        MAX_WAIT_SECS / 60
    )
}

pub struct Machine {
    import: Import,
    apply: bool,
    ids: Box<dyn IdSource>,
    /// Whether the table was made for this file, so its rows are all new.
    fresh: bool,
    classes: Vec<Class>,
    fates: Vec<Fate>,
    sends: Vec<Option<Dispatch>>,
    queue: VecDeque<Batch>,
    pending: Pending,
    resolved: Resolved,
    asks: VecDeque<(usize, Ask)>,
    links: Vec<LinkOp>,
    removals_read: bool,
    /// The request the last step handed out, until its answer is fed.
    outstanding: Option<Request>,
    started: bool,
    preview: Option<Preview>,
    table: Option<String>,
    maybe_table: Option<String>,
    stopped: Option<String>,
    row_batches: Vec<String>,
    made: Vec<Option<String>>,
    after: Vec<Option<u64>>,
}

impl Machine {
    /// An import to preview (`apply` false, nothing written) or to run.
    pub fn new(import: Import, apply: bool) -> Machine {
        Machine::with_ids(import, apply, Box::new(Uuids))
    }

    pub fn with_ids(import: Import, apply: bool, ids: Box<dyn IdSource>) -> Machine {
        let count = import.len();
        Machine {
            fresh: matches!(import.target, Target::NewTable { .. }),
            import,
            apply,
            ids,
            classes: Vec::new(),
            fates: vec![Fate::Waiting; count],
            sends: vec![None; count],
            queue: VecDeque::new(),
            pending: Pending::Idle,
            resolved: Vec::new(),
            asks: VecDeque::new(),
            links: Vec::new(),
            removals_read: false,
            outstanding: None,
            started: false,
            preview: None,
            table: None,
            maybe_table: None,
            stopped: None,
            row_batches: Vec::new(),
            made: vec![None; count],
            after: vec![None; count],
        }
    }

    /// The first step. Called again, it returns the step already handed out, or the end, and mints no id and sends nothing new.
    pub fn start(&mut self) -> Step {
        if self.started {
            return match &self.outstanding {
                Some(request) => Step::Send(request.clone()),
                None => self.finish(),
            };
        }
        self.started = true;
        let step = self.begin();
        self.handed(step)
    }

    /// Keeps the request a step hands out, so that a second `start` can return it.
    fn handed(&mut self, step: Step) -> Step {
        self.outstanding = match &step {
            Step::Send(request) => Some(request.clone()),
            Step::Done(_) => None,
        };
        step
    }

    fn begin(&mut self) -> Step {
        if matches!(self.import.target, Target::NewTable { .. }) {
            if !self.apply {
                return self.plan(Existing::new());
            }
            let id = self.ids.next_id();
            let key = self.ids.next_id();
            let request = self.make_request(&id, &key, 0);
            self.pending = Pending::Make {
                id,
                key,
                tries: 0,
                maybe: false,
            };
            return Step::Send(request);
        }
        self.begin_read()
    }

    /// After a preview has finished, saves what it showed, on the state it read: a record that changed since is left as it is and reported. Does nothing when the import already saves or has not previewed.
    pub fn confirm(&mut self) -> Step {
        if self.apply || self.preview.is_none() || self.stopped.is_some() {
            return self.finish();
        }
        self.apply = true;
        let step = if self.fresh {
            self.begin()
        } else {
            self.queue = self.batches().into();
            self.next_batch()
        };
        self.handed(step)
    }

    /// Ends the import when the driver will send nothing more and the request of the last step may have been sent, as when a binding stops waiting for an answer: a write or a table made then stays unsettled, as does anything whose outcome is not known. What was answered stands, and what was never sent is not attempted. A driver that stops between requests, with the next one unsent, calls `interrupt_unsent`.
    pub fn interrupt(&mut self, message: String) -> Report {
        self.end(message, true)
    }

    /// As `interrupt`, for a driver that holds the request of the last step unsent, as when Ctrl-C or a cancel comes between two requests. A write or a table made is unsettled only where an earlier send with its key may still be saved.
    pub fn interrupt_unsent(&mut self, message: String) -> Report {
        self.end(message, false)
    }

    fn end(&mut self, message: String, sent: bool) -> Report {
        self.outstanding = None;
        let mut message = message;
        self.pending = match std::mem::replace(&mut self.pending, Pending::Idle) {
            keep @ Pending::SettleMake { .. } => {
                if let Pending::SettleMake { id, .. } = &keep {
                    message = format!("{message} The table with id {id} may or may not exist.");
                    self.maybe_table = Some(id.clone());
                }
                keep
            }
            Pending::Make {
                id,
                key,
                tries,
                maybe,
            } if sent || maybe => {
                message = format!("{message} The table with id {id} may or may not exist.");
                self.maybe_table = Some(id.clone());
                Pending::Make {
                    id,
                    key,
                    tries,
                    maybe,
                }
            }
            Pending::Write {
                batch,
                tries,
                maybe,
            } if sent || maybe => Pending::Write {
                batch,
                tries,
                maybe,
            },
            Pending::Add {
                ops,
                settles,
                tries,
                maybe,
            } if sent || maybe => Pending::Add {
                ops,
                settles,
                tries,
                maybe,
            },
            Pending::Relink { op, tries, maybe } if sent || maybe => {
                Pending::Relink { op, tries, maybe }
            }
            _ => Pending::Idle,
        };
        // What was sent and has no answer stays unsettled in every report after this one.
        for index in self.in_flight() {
            if self.fates[index] == Fate::Waiting {
                self.fates[index] = Fate::Unsettled(IN_FLIGHT);
            }
        }
        for op in self.links_in_flight() {
            self.links[op].state = Linked::Unsettled(IN_FLIGHT.into());
        }
        self.halt(message);
        let report = self.report();
        self.pending = Pending::Done;
        report
    }

    fn in_flight(&self) -> Vec<usize> {
        match &self.pending {
            Pending::Write { batch, .. } => batch.indices.clone(),
            _ => Vec::new(),
        }
    }

    fn links_in_flight(&self) -> Vec<usize> {
        match &self.pending {
            Pending::Add { ops, .. } => ops.clone(),
            Pending::Relink { op, .. } => vec![*op],
            _ => Vec::new(),
        }
    }

    fn linking_types(&self) -> Vec<String> {
        self.import
            .links
            .iter()
            .map(|link| link.edge_type.clone())
            .collect()
    }

    fn begin_read(&mut self) -> Step {
        let ids: Vec<String> = self
            .import
            .records
            .iter()
            .filter(|record| record.reasons.is_empty())
            .filter_map(|record| record.key.clone())
            .collect();
        let source = match (&self.import.target, self.import.key) {
            (Target::Rows { item, table, .. }, _) => Source::Rows {
                item: item.clone(),
                table: table.clone(),
            },
            (Target::Items { .. }, Some(Key::Id { .. })) => Source::Get { ids },
            (Target::Items { .. }, _) => Source::List {
                source: self.import.source(),
                type_id: self.import.type_id().to_string(),
            },
            (Target::NewTable { .. }, _) => return self.plan(Existing::new()),
        };
        self.read_next(
            Reader::with_edges(source, self.linking_types()),
            ReadFor::Plan,
        )
    }

    fn read_next(&mut self, mut reader: Reader, then: ReadFor) -> Step {
        match reader.request() {
            Some(request) => {
                self.pending = Pending::Read {
                    reader: Box::new(reader),
                    then,
                };
                Step::Send(request)
            }
            None => self.read_done(reader, then),
        }
    }

    fn resolve(&mut self, existing: Existing) -> Step {
        self.resolved = vec![HashMap::new(); self.import.links.len()];
        for (at, link) in self.import.links.iter().enumerate() {
            let names = self.import.names(at);
            self.asks
                .extend(link::asks(link, names).into_iter().map(|ask| (at, ask)));
        }
        self.ask_next(existing)
    }

    fn ask_next(&mut self, existing: Existing) -> Step {
        let Some((at, ask)) = self.asks.pop_front() else {
            return self.plan(existing);
        };
        let link = &self.import.links[at];
        let source = Source::Ask {
            link: at,
            type_id: link.type_id.clone(),
            by: link.by.clone(),
            ask,
        };
        self.read_next(Reader::new(source), ReadFor::Asked(existing))
    }

    pub fn feed(&mut self, answer: Answer) -> Step {
        let step = match std::mem::replace(&mut self.pending, Pending::Idle) {
            Pending::Make {
                id,
                key,
                tries,
                maybe,
            } => self.made(answer, id, key, tries, maybe),
            Pending::SettleMake { id, key, tries } => self.made_settled(answer, id, key, tries),
            Pending::Read { reader, then } => self.read(answer, *reader, then),
            Pending::Write {
                batch,
                tries,
                maybe,
            } => self.written(answer, batch, tries, maybe),
            Pending::Add {
                ops,
                settles,
                tries,
                maybe,
            } => self.added(answer, ops, settles, tries, maybe),
            Pending::Relink { op, tries, maybe } => self.relinked(answer, op, tries, maybe),
            Pending::Idle | Pending::Done => self.finish(),
        };
        self.handed(step)
    }

    fn made(&mut self, answer: Answer, id: String, key: String, tries: u8, maybe: bool) -> Step {
        match verdict(answer, tries) {
            Verdict::Ok(_) => self.table_ready(id),
            Verdict::Refused { message, .. } if maybe => self.stop_unsure(
                id,
                format!("Marfa refused the table when it was sent again: {message}"),
            ),
            Verdict::Refused { message, .. } => {
                self.stop(format!("The table could not be made: {message}"))
            }
            Verdict::Later(asked) if maybe => self.stop_unsure(id, too_long(asked)),
            Verdict::Later(asked) => {
                self.stop(format!("{} The table was not made.", too_long(asked)))
            }
            Verdict::InFlightLater(asked) => self.stop_unsure(id, too_long(asked)),
            Verdict::Again(wait) if tries < MAX_TRIES => {
                self.pending = Pending::Make {
                    id: id.clone(),
                    key: key.clone(),
                    tries: tries + 1,
                    maybe,
                };
                Step::Send(self.make_request(&id, &key, wait))
            }
            Verdict::InFlight(wait) if tries < MAX_TRIES => {
                self.pending = Pending::Make {
                    id: id.clone(),
                    key: key.clone(),
                    tries: tries + 1,
                    maybe: true,
                };
                Step::Send(self.make_request(&id, &key, wait))
            }
            Verdict::Unknown if tries < MAX_TRIES => {
                self.pending = Pending::SettleMake {
                    id: id.clone(),
                    key,
                    tries: tries + 1,
                };
                Step::Send(Request::get(format!("/items/{id}"), Vec::new()))
            }
            Verdict::Again(_) if !maybe => self.stop(
                "Marfa kept asking the import to wait, so it stopped. The table was not made."
                    .into(),
            ),
            _ => self.stop_unsure(id, "No answer came when the table was made.".into()),
        }
    }

    /// Ends the import with a table that may or may not have been made, and says so in the report.
    fn stop_unsure(&mut self, id: String, message: String) -> Step {
        self.maybe_table = Some(id.clone());
        self.stop(format!(
            "{message} The table with id {id} may or may not exist."
        ))
    }

    fn make_request(&self, id: &str, key: &str, delay_secs: u64) -> Request {
        let title = match &self.import.target {
            Target::NewTable { title } => title.clone(),
            _ => String::new(),
        };
        let columns = self.import.new_columns.clone().unwrap_or_default();
        let mut request = Request::post(
            "/items".into(),
            json!({ "id": id, "type": OWN_TABLE_TYPE, "properties": { "title": title, OWN_COLUMNS: columns } }),
            Some(key.to_string()),
        );
        request.delay_secs = delay_secs;
        request
    }

    fn made_settled(&mut self, answer: Answer, id: String, key: String, tries: u8) -> Step {
        match verdict(answer, tries) {
            Verdict::Ok(_) => self.table_ready(id),
            // The table is not there yet, but the request that was lost may still land: it is sent again under its own key.
            Verdict::Refused { status: 404, .. } if tries <= MAX_TRIES => {
                self.pending = Pending::Make {
                    id: id.clone(),
                    key: key.clone(),
                    tries,
                    maybe: true,
                };
                Step::Send(self.make_request(&id, &key, 0))
            }
            Verdict::Later(asked) => self.stop_unsure(id, too_long(asked)),
            Verdict::Again(wait) if tries < MAX_TRIES => {
                self.pending = Pending::SettleMake {
                    id: id.clone(),
                    key,
                    tries: tries + 1,
                };
                let mut request = Request::get(format!("/items/{id}"), Vec::new());
                request.delay_secs = wait;
                Step::Send(request)
            }
            Verdict::Unknown if tries < MAX_TRIES => {
                self.pending = Pending::SettleMake {
                    id: id.clone(),
                    key,
                    tries: tries + 1,
                };
                Step::Send(Request::get(format!("/items/{id}"), Vec::new()))
            }
            _ => self.stop_unsure(
                id,
                "Marfa could not be asked whether the table was made.".into(),
            ),
        }
    }

    fn table_ready(&mut self, id: String) -> Step {
        self.table = Some(id.clone());
        let columns = self.import.new_columns.clone().unwrap_or_default();
        self.import.target = Target::Rows {
            item: id,
            table: OWN_TABLE.into(),
            columns,
        };
        self.plan(Existing::new())
    }

    fn read(&mut self, answer: Answer, mut reader: Reader, then: ReadFor) -> Step {
        match verdict(answer, reader.tries) {
            Verdict::Ok(body) => match reader.take(&body) {
                Ok(true) => self.read_done(reader, then),
                Ok(false) => {
                    reader.tries = 0;
                    self.read_next(reader, then)
                }
                Err(message) => self.stop_reading(message, then),
            },
            Verdict::Refused { message, .. } => self.stop_reading(message, then),
            Verdict::Later(asked) => self.stop_reading(too_long(asked), then),
            Verdict::Again(wait) if reader.tries < MAX_TRIES => self.read_again(reader, then, wait),
            Verdict::Unknown if reader.tries < MAX_TRIES => self.read_again(reader, then, 1),
            _ => self.stop_reading(
                "Marfa could not be read, so nothing is known about what it holds.".into(),
                then,
            ),
        }
    }

    fn read_again(&mut self, mut reader: Reader, then: ReadFor, wait: u64) -> Step {
        reader.tries += 1;
        let mut request = reader
            .last
            .as_deref()
            .cloned()
            .unwrap_or_else(|| Request::get(String::new(), Vec::new()));
        request.delay_secs = wait;
        self.pending = Pending::Read {
            reader: Box::new(reader),
            then,
        };
        Step::Send(request)
    }

    fn stop_reading(&mut self, message: String, then: ReadFor) -> Step {
        if matches!(then, ReadFor::Versions) {
            return self.finish();
        }
        self.halt(message);
        self.finish()
    }

    fn read_done(&mut self, mut reader: Reader, then: ReadFor) -> Step {
        let held = std::mem::take(&mut reader.held);
        match then {
            ReadFor::Plan => {
                if self.import.key.is_none()
                    && matches!(self.import.target, Target::Rows { .. })
                    && !held.is_empty()
                {
                    return self.stop("The table already holds rows, and the file has no column to find them by, so every record would be added again. Name a column to match on, or import into an empty table.".into());
                }
                let mut existing = Existing::new();
                for one in held {
                    existing.ids.insert(one.id.clone());
                    if let Some(key) = self.import.held_key(&one) {
                        existing.by_key.entry(key).or_default().push(one);
                    }
                }
                let unseen = self.unseen_ids(&existing);
                if unseen.is_empty() {
                    return self.resolve(existing);
                }
                self.read_next(
                    Reader::new(Source::Get { ids: unseen }),
                    ReadFor::Named(existing),
                )
            }
            ReadFor::Named(mut existing) => {
                existing.ids.extend(held.into_iter().map(|one| one.id));
                self.resolve(existing)
            }
            ReadFor::Asked(existing) => {
                if let Source::Ask { link, .. } = reader.source {
                    let found = &mut self.resolved[link];
                    for (name, candidate) in reader.found {
                        found.entry(name).or_default().add(candidate);
                    }
                    for name in reader.more {
                        found.entry(name).or_default().more = true;
                    }
                }
                self.ask_next(existing)
            }
            ReadFor::Recheck(batch) => self.recheck(batch, held),
            ReadFor::Removals => self.check_removals(&held),
            ReadFor::Versions => {
                let versions: HashMap<&str, u64> = held
                    .iter()
                    .filter_map(|one| Some((one.id.as_str(), one.version?)))
                    .collect();
                for index in 0..self.fates.len() {
                    if let (Fate::Updated, Some(Class::Changed(before, _))) =
                        (&self.fates[index], self.classes.get(index))
                    {
                        self.after[index] = versions.get(before.id.as_str()).copied();
                    }
                }
                self.finish()
            }
        }
    }

    /// The ids the file names that the read did not show, for items matched on a key: an item outside the import's source is only found by its id.
    fn unseen_ids(&self, existing: &Existing) -> Vec<String> {
        if !matches!(self.import.target, Target::Items { .. })
            || matches!(self.import.key, Some(Key::Id { .. }) | None)
        {
            return Vec::new();
        }
        let mut seen = HashSet::new();
        self.import
            .records
            .iter()
            .filter(|record| record.reasons.is_empty())
            .filter_map(|record| record.file_id.clone())
            .filter(|id| !existing.ids.contains(id) && seen.insert(id.clone()))
            .collect()
    }

    fn plan(&mut self, existing: Existing) -> Step {
        let (classes, links): (Vec<Class>, Vec<Vec<LinkChange>>) = self
            .import
            .classify(&existing, &self.resolved, self.fresh)
            .into_iter()
            .unzip();
        self.classes = classes;
        self.preview = Some(self.import.preview(&self.classes, &links));
        for index in 0..self.classes.len() {
            self.fates[index] = match &self.classes[index] {
                Class::New | Class::Changed(..) => Fate::Waiting,
                Class::Unchanged => Fate::Unchanged,
                Class::Refused(reasons) => Fate::Refused(reasons.clone()),
            };
            // A record whose links alone change has nothing to send as an item.
            let writes = match &self.classes[index] {
                Class::New => true,
                Class::Changed(_, changes) => !changes.is_empty(),
                _ => false,
            };
            if writes {
                let id = self.id_for(index);
                let size =
                    number::to_vec(&self.operation(index, &id)).map_or(0, |bytes| bytes.len());
                if size > self.byte_limit() {
                    self.fates[index] = Fate::Refused(
                        vec![Reason {
                            header: None,
                            column: None,
                            message: "The record is too large to send.".into(),
                        }]
                        .into(),
                    );
                } else {
                    self.sends[index] = Some(Dispatch { id, size });
                }
            }
        }
        for (index, changes) in links.into_iter().enumerate() {
            if !matches!(self.fates[index], Fate::Waiting) {
                continue;
            }
            for change in changes {
                let op = LinkOp {
                    index,
                    change,
                    id: self.ids.next_id(),
                    key: self.ids.next_id(),
                    state: Linked::Waiting,
                };
                self.links.push(op);
            }
        }
        if !self.apply {
            return self.finish();
        }
        self.queue = self.batches().into();
        self.next_batch()
    }

    fn byte_limit(&self) -> usize {
        match self.import.target {
            Target::Items { .. } => MAX_ITEM_PAGE_BYTES - 1024,
            _ => MAX_ROW_BATCH_BYTES - 1024,
        }
    }

    fn id_for(&mut self, index: usize) -> String {
        let record = &self.import.records[index];
        match (&self.classes[index], self.import.key) {
            (Class::Changed(held, _), _) => held.id.clone(),
            (_, Some(Key::Id { .. })) if record.key.is_some() => {
                record.key.clone().unwrap_or_default()
            }
            _ => self.ids.next_id(),
        }
    }

    fn operation(&self, index: usize, id: &str) -> Value {
        let id = id.to_string();
        let record = &self.import.records[index];
        let held = match &self.classes[index] {
            Class::Changed(held, _) => Some(held),
            _ => None,
        };
        let present: Map<String, Value> = record
            .values
            .iter()
            .filter(|(_, value)| !value.is_null())
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        match (&self.import.target, &self.classes[index]) {
            (Target::Items { type_id, .. }, class) => {
                let mut entry = Map::new();
                entry.insert("id".into(), id.clone().into());
                entry.insert("type".into(), type_id.clone().into());
                let source_id_key = matches!(self.import.key, Some(Key::Source { .. }));
                if held.is_none() || source_id_key {
                    entry.insert("source".into(), self.import.source().into());
                }
                if source_id_key && let Some(key) = &record.key {
                    entry.insert("source_id".into(), key.clone().into());
                }
                match (class, &held) {
                    (Class::Changed(_, changes), Some(held)) => {
                        let cleared = changes
                            .iter()
                            .any(|change| change.file.is_null() && change.field != "tags");
                        let own_time = changes
                            .iter()
                            .find(|change| self.import.is_own_time(&change.field));
                        if cleared {
                            let mut whole = held.values.clone();
                            for (name, value) in &record.values {
                                if value.is_null() {
                                    whole.remove(name);
                                } else {
                                    whole.insert(name.clone(), value.clone());
                                }
                            }
                            entry.insert("properties".into(), Value::Object(whole));
                            entry.insert("properties_mode".into(), "replace".into());
                        } else {
                            let changed: Map<String, Value> = changes
                                .iter()
                                .filter(|change| {
                                    change.field != "tags"
                                        && !self.import.is_own_time(&change.field)
                                })
                                .map(|change| (change.field.clone(), change.file.clone()))
                                .collect();
                            entry.insert("properties".into(), Value::Object(changed));
                        }
                        if let Some(change) = own_time {
                            entry.insert("occurred_at".into(), change.file.clone());
                        }
                        if let Some(tags) = &record.tags
                            && changes.iter().any(|change| change.field == "tags")
                        {
                            entry.insert("tags".into(), tags.clone().into());
                            entry.insert("read_tags".into(), held.tags.clone().into());
                        }
                        if let Some(version) = held.version {
                            entry.insert("version".into(), version.into());
                        }
                    }
                    _ => {
                        entry.insert("version".into(), 0.into());
                        entry.insert("properties".into(), Value::Object(present));
                        if let Some(tags) = &record.tags {
                            entry.insert("tags".into(), tags.clone().into());
                        }
                        if let Some(time) = &record.occurred_at {
                            entry.insert("occurred_at".into(), time.clone().into());
                        }
                    }
                }
                Value::Object(entry)
            }
            (_, Class::Changed(held, changes)) => {
                let values: Map<String, Value> = changes
                    .iter()
                    .map(|change| (change.field.clone(), change.file.clone()))
                    .collect();
                let expect: Map<String, Value> = changes
                    .iter()
                    .map(|change| {
                        (
                            change.field.clone(),
                            held.values
                                .get(&change.field)
                                .cloned()
                                .unwrap_or(Value::Null),
                        )
                    })
                    .collect();
                json!({ "op": "patch", "id": id, "values": values, "expect": expect })
            }
            _ => json!({ "op": "put", "id": id, "values": present }),
        }
    }

    fn batches(&mut self) -> Vec<Batch> {
        let (most, bytes_most, overhead) = match self.import.target {
            Target::Items { .. } => (MAX_ITEM_PAGE, MAX_ITEM_PAGE_BYTES, 64),
            _ => (MAX_OPERATIONS, MAX_ROW_BATCH_BYTES, 32),
        };
        let mut batches = Vec::new();
        let mut indices: Vec<usize> = Vec::new();
        let mut bytes = overhead;
        for index in 0..self.sends.len() {
            let Some(send) = &self.sends[index] else {
                continue;
            };
            let size = send.size + 1;
            if !indices.is_empty() && (indices.len() == most || bytes + size > bytes_most) {
                batches.push(Batch {
                    indices: std::mem::take(&mut indices),
                    key: self.ids.next_id(),
                    settles: 0,
                });
                bytes = overhead;
            }
            indices.push(index);
            bytes += size;
        }
        if !indices.is_empty() {
            batches.push(Batch {
                indices,
                key: self.ids.next_id(),
                settles: 0,
            });
        }
        batches
    }

    fn batch_request(&self, batch: &Batch) -> Request {
        let ops: Vec<Value> = batch
            .indices
            .iter()
            .filter_map(|index| {
                let send = self.sends[*index].as_ref()?;
                Some(self.operation(*index, &send.id))
            })
            .collect();
        match &self.import.target {
            Target::Rows { item, table, .. } => Request::post(
                format!("/items/{item}/tables/{table}/rows"),
                json!({ "operations": ops }),
                Some(batch.key.clone()),
            ),
            _ => Request::post(
                "/items/bulk".into(),
                json!({ "mode": "upsert", "atomic": false, "items": ops }),
                Some(batch.key.clone()),
            ),
        }
    }

    fn next_batch(&mut self) -> Step {
        let Some(batch) = self.queue.pop_front() else {
            return self.next_link();
        };
        let request = self.batch_request(&batch);
        self.pending = Pending::Write {
            batch,
            tries: 0,
            maybe: false,
        };
        Step::Send(request)
    }

    fn links_only(&self, index: usize) -> bool {
        self.sends[index].is_none()
            && matches!(self.classes.get(index), Some(Class::Changed(_, changes)) if changes.is_empty())
    }

    fn ready(&self, index: usize) -> bool {
        match self.fates[index] {
            Fate::Created | Fate::Updated | Fate::Unchanged => true,
            Fate::Waiting => self.links_only(index),
            _ => false,
        }
    }

    fn item_of(&self, index: usize) -> String {
        match self.classes.get(index) {
            Some(Class::Changed(held, _)) => held.id.clone(),
            _ => self.made[index]
                .clone()
                .or_else(|| self.sends[index].as_ref().map(|send| send.id.clone()))
                .unwrap_or_default(),
        }
    }

    fn waiting_links(&self, wanted: fn(&LinkAction) -> bool) -> Vec<usize> {
        (0..self.links.len())
            .filter(|at| {
                let op = &self.links[*at];
                op.state == Linked::Waiting && wanted(&op.change.action) && self.ready(op.index)
            })
            .collect()
    }

    // Additions go before removals, so a link is never dropped before its replacement is there.
    fn next_link(&mut self) -> Step {
        let adds = self.waiting_links(|action| matches!(action, LinkAction::Add { .. }));
        if !adds.is_empty() {
            let adds = self.edge_page(adds);
            let request = self.add_request(&adds, 0);
            self.pending = Pending::Add {
                ops: adds,
                settles: 0,
                tries: 0,
                maybe: false,
            };
            return Step::Send(request);
        }
        self.keep_unreplaced();
        let removals = self.waiting_links(|action| matches!(action, LinkAction::Remove { .. }));
        if !removals.is_empty() && !self.removals_read {
            self.removals_read = true;
            let mut seen = HashSet::new();
            let ids: Vec<String> = removals
                .iter()
                .map(|at| self.item_of(self.links[*at].index))
                .filter(|id| seen.insert(id.clone()))
                .collect();
            return self.read_next(Reader::new(Source::Get { ids }), ReadFor::Removals);
        }
        let next = self.waiting_links(|action| !matches!(action, LinkAction::Add { .. }));
        if let Some(&op) = next.first() {
            let request = self.relink_request(op, 0);
            self.pending = Pending::Relink {
                op,
                tries: 0,
                maybe: false,
            };
            return Step::Send(request);
        }
        self.drained()
    }

    // An old link stays where the one that was to replace it did not land.
    fn keep_unreplaced(&mut self) {
        let failed: HashSet<(usize, String)> = self
            .links
            .iter()
            .filter(|op| {
                matches!(op.change.action, LinkAction::Add { .. })
                    && matches!(
                        op.state,
                        Linked::Changed(_) | Linked::Failed(_) | Linked::Unsettled(_)
                    )
            })
            .map(|op| (op.index, op.change.edge_type.clone()))
            .collect();
        for op in &mut self.links {
            if op.state == Linked::Waiting
                && matches!(op.change.action, LinkAction::Remove { .. })
                && failed.contains(&(op.index, op.change.edge_type.clone()))
            {
                op.state = Linked::Failed(
                    "The old link was kept, because the new one was not written.".into(),
                );
            }
        }
    }

    // A delete still takes an edge of an item in the bin, and only this read shows the item is gone.
    fn check_removals(&mut self, held: &[Held]) -> Step {
        let read: HashSet<&str> = held.iter().map(|item| item.id.as_str()).collect();
        let gone: Vec<usize> = self
            .waiting_links(|action| matches!(action, LinkAction::Remove { .. }))
            .into_iter()
            .filter(|at| !read.contains(self.item_of(self.links[*at].index).as_str()))
            .collect();
        self.set_links(
            &gone,
            &Linked::Changed(
                "Its item was removed after the preview, so the link was left as it is.".into(),
            ),
        );
        self.next_link()
    }

    fn edge_page(&self, mut ops: Vec<usize>) -> Vec<usize> {
        let mut bytes = 64;
        let fits = ops
            .iter()
            .take(MAX_EDGE_PAGE)
            .take_while(|at| {
                bytes += self
                    .edge_of(**at)
                    .and_then(|edge| number::to_vec(&edge).ok())
                    .map_or(0, |written| written.len() + 1);
                bytes <= MAX_EDGE_PAGE_BYTES
            })
            .count();
        ops.truncate(fits.max(1));
        ops
    }

    fn edge_of(&self, at: usize) -> Option<Value> {
        let op = &self.links[at];
        let LinkAction::Add { to } = &op.change.action else {
            return None;
        };
        Some(json!({
            "id": op.id,
            "from_id": self.item_of(op.index),
            "to_id": to,
            "edge_type": op.change.edge_type,
            "properties": { LINK_MARK: self.import.source() },
        }))
    }

    fn add_request(&self, ops: &[usize], delay_secs: u64) -> Request {
        let edges: Vec<Value> = ops.iter().filter_map(|at| self.edge_of(*at)).collect();
        let mut request = Request::post(
            "/edges/bulk".into(),
            json!({ "mode": "create_only", "atomic": false, "edges": edges }),
            None,
        );
        request.delay_secs = delay_secs;
        request
    }

    fn relink_request(&self, at: usize, delay_secs: u64) -> Request {
        let op = &self.links[at];
        let mut request = match &op.change.action {
            LinkAction::Move {
                edge, version, to, ..
            } => Request::patch(
                format!("/edges/{edge}"),
                json!({ "version": version, "to_id": to }),
                op.key.clone(),
            ),
            LinkAction::Remove { edge, version, .. } => {
                let mut removal = Request::delete(format!("/edges/{edge}"), op.key.clone());
                removal.query = vec![("version".into(), version.to_string())];
                removal
            }
            LinkAction::Add { .. } => return self.add_request(&[at], delay_secs),
        };
        request.delay_secs = delay_secs;
        request
    }

    fn set_links(&mut self, ops: &[usize], state: &Linked) {
        for at in ops {
            self.links[*at].state = state.clone();
        }
    }

    fn added(
        &mut self,
        answer: Answer,
        ops: Vec<usize>,
        settles: u8,
        tries: u8,
        maybe: bool,
    ) -> Step {
        match judge(answer, tries, maybe) {
            Sent::Ok(body) => self.added_landed(&body, ops, settles),
            Sent::Again { wait, maybe } => {
                let request = self.add_request(&ops, wait);
                self.pending = Pending::Add {
                    ops,
                    settles,
                    tries: tries + 1,
                    maybe,
                };
                Step::Send(request)
            }
            Sent::Abandon(message) => self.stop(message),
            Sent::Unsure(message) => {
                self.set_links(&ops, &Linked::Unsettled(NO_ANSWER.into()));
                self.stop(message)
            }
            Sent::Refused { message, .. } => {
                self.set_links(&ops, &Linked::Failed(message.clone()));
                self.stop(format!("Marfa refused the import: {message}"))
            }
        }
    }

    fn added_landed(&mut self, body: &Value, ops: Vec<usize>, settles: u8) -> Step {
        let results = body.get("results").and_then(Value::as_array);
        let Some(results) = results.filter(|results| results.len() == ops.len()) else {
            self.set_links(&ops, &Linked::Unsettled(NO_ANSWER.into()));
            return self.stop("Marfa's answer did not match what was sent, so the last links are not known to have been written.".into());
        };
        let mut unknown = Vec::new();
        for (at, result) in ops.iter().zip(results) {
            let outcome = result.get("outcome").and_then(Value::as_str);
            let ours = result.get("id").and_then(Value::as_str) == Some(&self.links[*at].id);
            self.links[*at].state = match outcome {
                Some("created") => Linked::Done(Done::Written),
                // An edge under the id this import minted is its own, from an earlier send.
                Some("skipped") if ours => Linked::Done(Done::Written),
                Some("skipped") => Linked::Done(Done::Already),
                _ => {
                    let error = result.get("error");
                    if write_unknown(error) {
                        unknown.push(*at);
                        Linked::Waiting
                    } else {
                        Linked::Failed(message_of(error, "Marfa refused the link."))
                    }
                }
            };
        }
        if unknown.is_empty() {
            return self.next_link();
        }
        if settles >= MAX_SETTLES {
            self.set_links(&unknown, &Linked::Unsettled(NO_ANSWER.into()));
            return self.stop("Marfa could not confirm the writes, so the import stopped.".into());
        }
        let request = self.add_request(&ops, 0);
        self.pending = Pending::Add {
            ops,
            settles: settles + 1,
            tries: 0,
            maybe: true,
        };
        Step::Send(request)
    }

    fn relinked(&mut self, answer: Answer, at: usize, tries: u8, maybe: bool) -> Step {
        let removal = matches!(self.links[at].change.action, LinkAction::Remove { .. });
        match judge(answer, tries, maybe) {
            Sent::Ok(_) => self.links[at].state = Linked::Done(Done::Written),
            Sent::Again { wait, maybe } => {
                let request = self.relink_request(at, wait);
                self.pending = Pending::Relink {
                    op: at,
                    tries: tries + 1,
                    maybe,
                };
                return Step::Send(request);
            }
            Sent::Abandon(message) => return self.stop(message),
            Sent::Unsure(message) => {
                self.links[at].state = Linked::Unsettled(NO_ANSWER.into());
                return self.stop(message);
            }
            Sent::Refused { code, .. } if code == "edge_not_found" && removal => {
                self.links[at].state = Linked::Done(Done::Already);
            }
            Sent::Refused { code, .. }
                if code == "edge_not_found" || code == "version_conflict" =>
            {
                self.links[at].state = Linked::Changed(
                    "The link changed after the preview, so it was left as it is.".into(),
                );
            }
            Sent::Refused {
                status, message, ..
            } => {
                self.links[at].state = Linked::Failed(message.clone());
                if matches!(status, 401 | 403) {
                    return self.stop(format!("Marfa refused the import: {message}"));
                }
            }
        }
        self.next_link()
    }

    /// Nothing more is sent: the items changed are read once more for the versions they now hold.
    fn drained(&mut self) -> Step {
        if matches!(self.import.target, Target::Items { .. }) {
            let ids: Vec<String> = self
                .fates
                .iter()
                .zip(&self.classes)
                .filter_map(|(fate, class)| match (fate, class) {
                    (Fate::Updated, Class::Changed(held, _)) => Some(held.id.clone()),
                    _ => None,
                })
                .collect();
            if !ids.is_empty() {
                return self.read_next(Reader::new(Source::Get { ids }), ReadFor::Versions);
            }
        }
        self.finish()
    }

    fn written(&mut self, answer: Answer, batch: Batch, tries: u8, maybe: bool) -> Step {
        match judge(answer, tries, maybe) {
            Sent::Ok(body) => self.landed(batch, &body),
            Sent::Again { wait, maybe } => {
                let mut request = self.batch_request(&batch);
                request.delay_secs = wait;
                self.pending = Pending::Write {
                    batch,
                    tries: tries + 1,
                    maybe,
                };
                Step::Send(request)
            }
            Sent::Abandon(message) => self.stop(message),
            Sent::Unsure(message) => {
                for index in batch.indices {
                    self.fates[index] = Fate::Unsettled(NO_ANSWER);
                }
                self.stop(message)
            }
            Sent::Refused {
                status,
                code,
                message,
                details,
            } => self.refused(batch, status, &code, message, &details),
        }
    }

    fn refused(
        &mut self,
        batch: Batch,
        status: u16,
        code: &str,
        message: String,
        details: &Value,
    ) -> Step {
        let at = details
            .get("operation")
            .and_then(Value::as_u64)
            .and_then(|at| batch.indices.get(at as usize).copied());
        let rows = matches!(self.import.target, Target::Rows { .. });
        if rows && code == "row_changed" {
            return self.begin_recheck(batch);
        }
        match at {
            Some(index) if rows && (status == 400 || status == 404 || status == 409) => {
                self.fates[index] = Fate::Failed(message);
                let rest: Vec<usize> = batch
                    .indices
                    .into_iter()
                    .filter(|held| *held != index)
                    .collect();
                if !rest.is_empty() {
                    let again = Batch {
                        indices: rest,
                        key: self.ids.next_id(),
                        settles: batch.settles,
                    };
                    self.queue.push_front(again);
                }
                self.next_batch()
            }
            _ => {
                for index in batch.indices {
                    self.fates[index] = Fate::Failed(message.clone());
                }
                self.stop(format!("Marfa refused the import: {message}"))
            }
        }
    }

    /// A batch was refused because a row changed: the table is read once, every row it would patch is checked, and the rest go again in one batch.
    fn begin_recheck(&mut self, batch: Batch) -> Step {
        if batch.settles >= MAX_SETTLES {
            for index in &batch.indices {
                self.fates[*index] = Fate::Failed(
                    "Rows kept changing while the import ran, so this one was not written.".into(),
                );
            }
            return self.stop("Rows kept changing while the import ran, so it stopped.".into());
        }
        let Target::Rows { item, table, .. } = &self.import.target else {
            return self.stop("Marfa refused the import.".into());
        };
        let source = Source::Rows {
            item: item.clone(),
            table: table.clone(),
        };
        self.read_next(Reader::new(source), ReadFor::Recheck(batch))
    }

    fn recheck(&mut self, batch: Batch, held: Vec<Held>) -> Step {
        let by_id: HashMap<&str, &Held> = held.iter().map(|one| (one.id.as_str(), one)).collect();
        let mut rest = Vec::new();
        for &index in &batch.indices {
            let Some(send) = &self.sends[index] else {
                continue;
            };
            match (&self.classes[index], by_id.get(send.id.as_str())) {
                (Class::Changed(_, changes), Some(now)) if self.still_as_read(changes, now) => {
                    rest.push(index);
                }
                (Class::Changed(..), _) => self.fates[index] = Fate::Changed(EDITED),
                _ => rest.push(index),
            }
        }
        if !rest.is_empty() {
            self.queue.push_front(Batch {
                indices: rest,
                key: self.ids.next_id(),
                settles: batch.settles + 1,
            });
        }
        self.next_batch()
    }

    fn landed(&mut self, batch: Batch, body: &Value) -> Step {
        let rows = matches!(self.import.target, Target::Rows { .. });
        let results = body.get("results").and_then(Value::as_array);
        let Some(results) = results.filter(|results| results.len() == batch.indices.len()) else {
            for index in &batch.indices {
                self.fates[*index] = Fate::Unsettled(NO_ANSWER);
            }
            return self.stop("Marfa's answer did not match what was sent, so the last batch is not known to have been written.".into());
        };
        if rows && let Some(made) = body.get("batch").and_then(Value::as_str) {
            self.row_batches.push(made.to_string());
        }
        let mut unknown = Vec::new();
        for (index, result) in batch.indices.iter().zip(results) {
            let outcome = result
                .get("outcome")
                .and_then(Value::as_str)
                .unwrap_or_default();
            self.fates[*index] = if rows {
                match outcome {
                    "created" => Fate::Created,
                    "replaced" | "patched" => Fate::Updated,
                    "unchanged" => Fate::Unchanged,
                    other => Fate::Failed(format!("Marfa answered \"{other}\".")),
                }
            } else {
                match outcome {
                    "created" => Fate::Created,
                    "updated" => Fate::Updated,
                    "skipped" => match result.get("reason").and_then(Value::as_str) {
                        Some("unchanged") => Fate::Unchanged,
                        Some("trashed") => Fate::Failed("The item is in the trash.".into()),
                        other => Fate::Failed(format!(
                            "Skipped: {}.",
                            other.unwrap_or("no reason given")
                        )),
                    },
                    _ => {
                        let error = result.get("error");
                        let code = error.and_then(|e| e.get("code")).and_then(Value::as_str);
                        if write_unknown(error) {
                            unknown.push(*index);
                            Fate::Waiting
                        } else if let Some(note) = self.changed_since(*index, code, error) {
                            Fate::Changed(note)
                        } else {
                            Fate::Failed(message_of(error, "Marfa refused the item."))
                        }
                    }
                }
            };
            if !rows && self.fates[*index] == Fate::Created {
                self.made[*index] = result
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| self.sends[*index].as_ref().map(|send| send.id.clone()));
            }
        }
        if unknown.is_empty() {
            return self.next_batch();
        }
        if batch.settles >= MAX_SETTLES {
            for index in unknown {
                self.fates[index] = Fate::Unsettled(NO_ANSWER);
            }
            return self.stop("Marfa could not confirm the writes, so the import stopped.".into());
        }
        // The whole page again under its key: Marfa answers what it kept, or writes it where it kept nothing.
        let batch = Batch {
            settles: batch.settles + 1,
            ..batch
        };
        let request = self.batch_request(&batch);
        self.pending = Pending::Write {
            batch,
            tries: 0,
            maybe: true,
        };
        Step::Send(request)
    }

    fn changed_since(
        &self,
        index: usize,
        code: Option<&str>,
        error: Option<&Value>,
    ) -> Option<&'static str> {
        let field = error
            .and_then(|e| e.get("details"))
            .and_then(|d| d.get("field"))
            .and_then(Value::as_str);
        match (code, &self.classes[index]) {
            (Some("version_conflict"), _) => Some(EDITED),
            (Some("ancestor_unavailable"), Class::New) => Some(TAKEN),
            (Some("ancestor_unavailable"), _) => Some(EDITED),
            (Some("item_not_found"), _) => Some(GONE),
            (Some("validation_error"), Class::Changed(..)) if field == Some("id") => Some(GONE),
            _ => None,
        }
    }

    fn still_as_read(&self, changes: &[Change], now: &Held) -> bool {
        changes.iter().all(|change| {
            if change.field == "tags" {
                let mut a = now.tags.clone();
                let mut b: Vec<String> = change
                    .current
                    .as_array()
                    .map(|tags| {
                        tags.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                a.sort();
                b.sort();
                return a == b;
            }
            if self.import.is_own_time(&change.field) {
                return match (now.occurred_at.as_deref(), change.current.as_str()) {
                    (Some(a), Some(b)) => same_time(a, b),
                    (a, b) => a.is_none() && b.is_none(),
                };
            }
            let current = now.values.get(&change.field).unwrap_or(&Value::Null);
            self.import.same(&change.field, current, &change.current)
        })
    }

    fn finish(&mut self) -> Step {
        self.pending = Pending::Done;
        Step::Done(Box::new(self.report()))
    }

    /// Ends the import early. The items it changed are still read for the versions they hold.
    fn stop(&mut self, message: String) -> Step {
        self.halt(message);
        self.drained()
    }

    fn halt(&mut self, message: String) {
        self.stopped = Some(message);
        self.queue.clear();
    }

    /// What has happened so far, true at any moment: a request still waiting for its answer leaves its records unsettled.
    pub fn report(&self) -> Report {
        self.report_with(self.preview.clone())
    }

    /// As `report`, without the preview, for a driver that saves it at every step and holds the preview elsewhere.
    pub fn progress(&self) -> Report {
        self.report_with(None)
    }

    fn report_with(&self, preview: Option<Preview>) -> Report {
        let mut report = Report {
            stopped: self.stopped.clone(),
            table: self.table.clone(),
            table_maybe: self.maybe_table.clone(),
            preview,
            ..Report::default()
        };
        if let Pending::Make { id, .. } | Pending::SettleMake { id, .. } = &self.pending {
            report.table_maybe = Some(id.clone());
            report.stopped.get_or_insert_with(|| {
                format!("The import was cut off while the table with id {id} was being made, so it may or may not exist.")
            });
        }
        let in_flight: HashSet<usize> = self.in_flight().into_iter().collect();
        let links_in_flight: HashSet<usize> = self.links_in_flight().into_iter().collect();
        let mut links: Vec<Vec<(Linked, &LinkOp)>> = vec![Vec::new(); self.import.len()];
        for (at, op) in self.links.iter().enumerate() {
            let state = match &op.state {
                Linked::Waiting if links_in_flight.contains(&at) => {
                    Linked::Unsettled(IN_FLIGHT.into())
                }
                state => state.clone(),
            };
            links[op.index].push((state, op));
        }
        for (index, (record, fate)) in self.import.records.iter().zip(&self.fates).enumerate() {
            let mark = |note: String| Mark {
                position: record.position,
                key: record.key.clone(),
                note,
            };
            let note =
                |op: &LinkOp, what: &str| mark(format!("link {}: {what}", op.change.edge_type));
            let mut written = false;
            for (state, op) in &links[index] {
                if *state != Linked::Done(Done::Written) {
                    continue;
                }
                written = true;
                match &op.change.action {
                    LinkAction::Add { .. } => report.undo.added_links.push(op.id.clone()),
                    LinkAction::Move { edge, from, to, .. } => {
                        report.undo.moved_links.push(MovedLink {
                            edge: edge.clone(),
                            from: from.clone(),
                            to: to.clone(),
                        });
                    }
                    LinkAction::Remove { from, .. } => {
                        report.undo.removed_links.push(RemovedLink {
                            edge_type: op.change.edge_type.clone(),
                            item: self.item_of(index),
                            to: from.clone(),
                        });
                    }
                }
            }
            let problems: Vec<Mark> = links[index]
                .iter()
                .filter_map(|(state, op)| match state {
                    Linked::Done(_) => None,
                    Linked::Waiting => Some(note(op, "never sent")),
                    Linked::Changed(why) | Linked::Failed(why) | Linked::Unsettled(why) => {
                        Some(note(op, why))
                    }
                })
                .collect();
            // A record whose links alone change is where its links put it.
            if *fate == Fate::Waiting && self.links_only(index) && !links[index].is_empty() {
                if written {
                    report.updated += 1;
                    report.links_not_written.extend(problems);
                    continue;
                }
                let states = || links[index].iter().map(|(state, _)| state);
                let joined = problems
                    .iter()
                    .map(|problem| problem.note.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                if states().any(|state| matches!(state, Linked::Unsettled(_))) {
                    report.unsettled.push(mark(joined));
                } else if states().any(|state| matches!(state, Linked::Failed(_))) {
                    report.failed.push(mark(joined));
                } else if states().any(|state| matches!(state, Linked::Changed(_))) {
                    report.changed_since_preview.push(mark(joined));
                } else if states().all(|state| matches!(state, Linked::Done(_))) {
                    report.unchanged += 1;
                } else {
                    report.not_attempted += 1;
                }
                continue;
            }
            if matches!(fate, Fate::Created | Fate::Updated | Fate::Unchanged) {
                report.links_not_written.extend(problems);
            }
            match fate {
                Fate::Waiting if in_flight.contains(&index) => {
                    report.unsettled.push(mark(IN_FLIGHT.into()));
                }
                Fate::Waiting => report.not_attempted += 1,
                Fate::Created => {
                    report.created += 1;
                    report.undo.created_items.extend(self.made[index].clone());
                }
                Fate::Updated => {
                    report.updated += 1;
                    if let Some(Class::Changed(before, changes)) = self.classes.get(index)
                        && matches!(self.import.target, Target::Items { .. })
                        && !changes.is_empty()
                    {
                        report.undo.changed_items.push(ItemVersions {
                            id: before.id.clone(),
                            before: before.version,
                            after: self.after[index],
                        });
                    }
                }
                Fate::Unchanged => report.unchanged += 1,
                Fate::Refused(reasons) => report.refused.push(Rejected {
                    position: record.position,
                    reasons: reasons.clone(),
                }),
                Fate::Changed(note) => report.changed_since_preview.push(mark((*note).into())),
                Fate::Failed(note) => report.failed.push(mark(note.clone())),
                Fate::Unsettled(note) => report.unsettled.push(mark((*note).into())),
            }
        }
        report.undo.row_batches.clone_from(&self.row_batches);
        report
    }
}
