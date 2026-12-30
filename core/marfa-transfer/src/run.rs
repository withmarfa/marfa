use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Deref;
use std::sync::Arc;

use marfa_rules::filter::Literal;
use marfa_rules::rows::MAX_OPERATIONS;
use marfa_rules::schema::{OWN_COLUMNS, OWN_TABLE, OWN_TABLE_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};

use crate::cap::{Cap, TOO_LARGE, body_bytes};
use crate::error::Refusal;
use crate::import::{
    Class, Existing, Field, Held, Import, Key, LISTED, LISTED_BYTES, Preview, Reason, Reasons,
};
use crate::json::{account_json, report_json};
use crate::link::{
    self, Ask, Candidate, Found, HeldEdge, LINK_MARK, LinkAction, LinkBy, LinkChange, Name,
    Resolved, held_edge,
};
use crate::read::MAX_RECORD_VALUES;
use crate::room;
use crate::sheet::{NOTE, Position, SHOWN, cut};
use crate::target::Target;

// The most bytes a batch of row operations is sent in, under the 1 MiB the server's body limit allows.
pub(crate) const MAX_ROW_BATCH_BYTES: usize = 900 * 1024;
pub(crate) const MAX_ITEM_PAGE: usize = 5000;
pub(crate) const MAX_ITEM_PAGE_BYTES: usize = 15 * 1024 * 1024;
const MAX_EDGE_PAGE: usize = 5000;
const MAX_TRIES: u8 = 4;
const MAX_WAIT_SECS: u64 = 300;
const MAX_SETTLES: u8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Patch,
    Delete,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub method: Method,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub body: Option<Value>,
    pub idempotency_key: Option<String>,
    // Seconds to wait before sending, after a refusal that asked for time.
    pub delay_secs: u64,
    // The most values its answer may hold in JSON, where the answer can be asked for in smaller parts.
    pub most_values: Option<usize>,
    // The one property an item keeps in the outline of an answer over that.
    pub outline_keeps: Option<String>,
    // Only the items whose property is one of these are listed.
    pub among: Option<Among>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Among {
    pub field: String,
    pub values: Arc<[Literal]>,
}

impl Request {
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
            most_values: None,
            outline_keeps: None,
            among: None,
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
            most_values: None,
            outline_keeps: None,
            among: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Reply {
        status: u16,
        body: Value,
        retry_after: Option<u64>,
        // The bytes of the body as it was sent.
        bytes: usize,
    },
    // The answer to a read is over what its request or the server allows, and comes as its outline where it could be read.
    TooLarge {
        outline: Option<Value>,
    },
    Lost,
}

// Which items an answer to a read holds and where the next one starts, with none of what the items hold but the property named.
pub fn outline(answer: &[u8], keeps: Option<&str>) -> Option<Value> {
    #[derive(Deserialize, Serialize)]
    struct Outline<'a> {
        #[serde(borrow)]
        data: Vec<Entry<'a>>,
        next_cursor: Option<String>,
    }
    // An item, or what holds it beside its metadata.
    #[derive(Deserialize, Serialize)]
    struct Entry<'a> {
        #[serde(borrow, skip_serializing_if = "Option::is_none")]
        item: Option<Box<Entry<'a>>>,
        #[serde(borrow, skip_serializing_if = "Option::is_none")]
        properties: Option<HashMap<String, &'a RawValue>>,
        id: Option<String>,
        r#type: Option<String>,
        state: Option<String>,
        version: Option<u64>,
        source_id: Option<String>,
    }
    let mut outline = serde_json::from_slice::<Outline>(answer).ok()?;
    for entry in &mut outline.data {
        let item = match &mut entry.item {
            Some(item) => item,
            None => entry,
        };
        if let Some(properties) = &mut item.properties {
            properties.retain(|name, _| Some(name.as_str()) == keeps);
        }
    }
    serde_json::to_value(outline).ok()
}

#[cfg(test)]
impl Answer {
    pub(crate) fn reply(status: u16, body: Value) -> Answer {
        Answer::Reply {
            status,
            bytes: 0,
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

pub(crate) trait IdSource: Send {
    fn next_id(&mut self) -> String;
}

pub(crate) struct Uuids;

impl IdSource for Uuids {
    fn next_id(&mut self) -> String {
        uuid::Uuid::now_v7().to_string()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    pub(crate) position: Position,
    pub(crate) key: Option<Arc<str>>,
    pub(crate) note: Arc<str>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rejected {
    pub(crate) position: Position,
    pub(crate) reasons: Reasons,
}

// The first records of a list, and how many it has in all.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Listed<T> {
    first: Vec<T>,
    count: usize,
}

impl<T> Default for Listed<T> {
    fn default() -> Listed<T> {
        Listed {
            first: Vec::new(),
            count: 0,
        }
    }
}

impl<T> Listed<T> {
    fn push(&mut self, make: impl FnOnce() -> T) {
        self.count += 1;
        if self.first.len() < LISTED {
            self.first.push(make());
        }
    }

    fn counted(count: usize) -> Listed<T> {
        Listed {
            first: Vec::new(),
            count,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.count
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.count == 0
    }
}

impl<T> Deref for Listed<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        &self.first
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ItemVersions {
    pub(crate) id: Arc<str>,
    pub(crate) before: Option<u64>,
    // The version Marfa held when the import last read it, which is not always its own write's version: the read carries no version for a write, so the version may include a later edit by someone else.
    pub(crate) after: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Undo {
    pub(crate) row_batches: Vec<String>,
    pub(crate) created_items: Vec<Arc<str>>,
    pub(crate) changed_items: Vec<ItemVersions>,
    pub(crate) added_links: Vec<Arc<str>>,
    pub(crate) moved_links: Vec<MovedLink>,
    pub(crate) removed_links: Vec<RemovedLink>,
}

impl Undo {
    fn append(&mut self, mut later: Undo) {
        self.row_batches.append(&mut later.row_batches);
        self.created_items.append(&mut later.created_items);
        self.changed_items.append(&mut later.changed_items);
        self.added_links.append(&mut later.added_links);
        self.moved_links.append(&mut later.moved_links);
        self.removed_links.append(&mut later.removed_links);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MovedLink {
    pub(crate) edge: Arc<str>,
    pub(crate) from: Arc<str>,
    pub(crate) to: Arc<str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemovedLink {
    pub(crate) edge_type: String,
    pub(crate) item: Arc<str>,
    pub(crate) to: Arc<str>,
}

// What an import did, true at any point it stopped: every record is in exactly one place.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    pub(crate) created: usize,
    pub(crate) updated: usize,
    pub(crate) unchanged: usize,
    pub(crate) refused: Listed<Rejected>,
    pub(crate) changed_since_preview: Listed<Mark>,
    pub(crate) failed: Listed<Mark>,
    pub(crate) unsettled: Listed<Mark>,
    pub(crate) links_not_written: Listed<Mark>,
    pub(crate) not_attempted: usize,
    pub stopped: Option<String>,
    // The code of what stopped it, where the file did.
    pub code: Option<&'static str>,
    pub(crate) table: Option<String>,
    // The id of a table the import tried to make, where no answer says whether it was made: it may exist, and nothing is known to be saved in it. Never set with `table`.
    pub(crate) table_maybe: Option<String>,
    // Given once, when the import is planned.
    pub preview: Option<Preview>,
    pub(crate) undo: Undo,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Place {
    Created,
    Updated,
    Unchanged,
    NotAttempted,
    Refused(Reasons),
    Changed(Arc<str>),
    Failed(Arc<str>),
    Unsettled(Arc<str>),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Account {
    pub(crate) place: Place,
    pub(crate) links_not_written: Vec<Arc<str>>,
    pub(crate) undo: Undo,
}

#[derive(Debug, Clone, Copy, Default)]
struct Tally {
    places: [usize; 8],
    links_not_written: usize,
}

const REFUSED: usize = 4;

#[derive(Debug, Clone, Copy)]
struct Counted {
    place: usize,
    links_not_written: usize,
}

impl Counted {
    fn of(account: &Account) -> Counted {
        Counted {
            place: match account.place {
                Place::Created => 0,
                Place::Updated => 1,
                Place::Unchanged => 2,
                Place::NotAttempted => 3,
                Place::Refused(_) => REFUSED,
                Place::Changed(_) => 5,
                Place::Failed(_) => 6,
                Place::Unsettled(_) => 7,
            },
            links_not_written: account.links_not_written.len(),
        }
    }
}

impl Tally {
    fn add(&mut self, counted: Counted) {
        self.places[counted.place] += 1;
        self.links_not_written += counted.links_not_written;
    }

    fn take(&mut self, counted: Counted) {
        self.places[counted.place] -= 1;
        self.links_not_written -= counted.links_not_written;
    }

    // The counts alone: its lists and what undoes it are empty.
    fn report(&self) -> Report {
        let [
            created,
            updated,
            unchanged,
            not_attempted,
            refused,
            changed,
            failed,
            unsettled,
        ] = self.places;
        Report {
            created,
            updated,
            unchanged,
            not_attempted,
            refused: Listed::counted(refused),
            changed_since_preview: Listed::counted(changed),
            failed: Listed::counted(failed),
            unsettled: Listed::counted(unsettled),
            links_not_written: Listed::counted(self.links_not_written),
            ..Report::default()
        }
    }
}

// What is saved before a write: the report with nothing in its lists, and all it says of each record that changed since the save before, or none where it only counts the record.
#[derive(Debug, Clone)]
pub struct Progress {
    pub report: Value,
    pub records: Vec<(usize, Option<Value>)>,
}

impl Report {
    fn add(&mut self, position: Position, key: &Option<Arc<str>>, account: Account) {
        let mark = |note: Arc<str>| Mark {
            position,
            key: key.clone(),
            note,
        };
        for note in account.links_not_written {
            self.links_not_written.push(|| mark(note));
        }
        match account.place {
            Place::Created => self.created += 1,
            Place::Updated => self.updated += 1,
            Place::Unchanged => self.unchanged += 1,
            Place::NotAttempted => self.not_attempted += 1,
            Place::Refused(reasons) => self.refused.push(|| Rejected { position, reasons }),
            Place::Changed(note) => self.changed_since_preview.push(|| mark(note)),
            Place::Failed(note) => self.failed.push(|| mark(note)),
            Place::Unsettled(note) => self.unsettled.push(|| mark(note)),
        }
        self.undo.append(account.undo);
    }

    pub fn unsent(stopped: &str, not_attempted: usize) -> Report {
        Report {
            stopped: Some(stopped.into()),
            not_attempted,
            ..Report::default()
        }
    }

    pub(crate) fn complete(&self) -> bool {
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
    Changed(&'static str),
    Failed(Arc<str>),
    Unsettled(&'static str),
}

const EDITED: &str = "It changed after the preview, so it was left as it is. Run the import again to see the difference.";
const TAKEN: &str = "Another item took its key after the preview, so nothing was written. Run the import again to see the difference.";
const GONE: &str = "It was removed, or its key now belongs to another item, since the preview, so nothing was written. Run the import again to see the difference.";

const NO_ANSWER: &str = "No answer came that says whether it was written, however often it was sent. Check it before importing again.";
const IN_FLIGHT: &str = "The request that carried it had no answer yet when the import was cut off, so it may or may not have been saved. Check it before importing again.";

#[derive(Debug, Clone)]
struct Dispatch {
    id: Arc<str>,
    // The written size of the operation, which is built again whenever a request carries it.
    size: usize,
    values: usize,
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
        ids: Vec<Arc<str>>,
    },
    Ask {
        link: usize,
        type_id: String,
        by: LinkBy,
        ask: Ask,
    },
}

// A read begins with this many items or rows in an answer. It asks for more while they are small and for fewer once they are large.
const FIRST_PAGE: usize = 100;
const PAGE_BYTES: usize = 8 * 1024 * 1024;
// The most bytes the body of a read takes beside the ids it asks for.
const READ_ENVELOPE: usize = 64;
const PAGE_VALUES: usize = 2 * MAX_RECORD_VALUES;

// A page that is written holds no more values than this, but for a record that has more and goes alone.
const WRITTEN_VALUES: usize = 250_000;

impl Source {
    // The most one answer takes, and none where it cannot be asked for in parts.
    fn most(&self) -> Option<usize> {
        match self {
            Source::Rows { .. } => Some(1000),
            Source::List { .. }
            | Source::Ask {
                ask: Ask::Field(_), ..
            } => Some(500),
            Source::Get { .. } => Some(100),
            Source::Ask {
                ask: Ask::Keys(keys),
                ..
            } => Some(keys.len()),
            Source::Ask {
                ask: Ask::Titles(_),
                ..
            } => None,
        }
    }
}

// The edges of an item that did not fit in the answer that held it.
struct Rest {
    edge_type: Arc<str>,
    cursor: String,
}

struct Follow {
    // The key the item is kept under.
    key: Arc<str>,
    item: Arc<str>,
    rest: Rest,
}

struct Reader {
    source: Source,
    cursor: Option<String>,
    at: usize,
    page: usize,
    // How many ids or keys the last request asked for.
    asked: usize,
    // What the last answer held, which is taken before the next is asked for.
    held: Vec<(Held, Vec<Rest>)>,
    edges: Option<(Arc<str>, Vec<HeldEdge>)>,
    found: Vec<(Arc<str>, Candidate)>,
    more: Vec<Arc<str>>,
    edge_types: Vec<Arc<str>>,
    follow: VecDeque<Follow>,
    listed: bool,
    tries: u8,
    last: Option<Box<Request>>,
}

impl Reader {
    fn new(source: Source) -> Reader {
        let page = match &source {
            Source::Ask {
                ask: Ask::Keys(keys),
                ..
            } => keys.len(),
            _ => FIRST_PAGE,
        };
        Reader {
            source,
            cursor: None,
            at: 0,
            page,
            asked: 0,
            held: Vec::new(),
            edges: None,
            found: Vec::new(),
            more: Vec::new(),
            edge_types: Vec::new(),
            follow: VecDeque::new(),
            listed: false,
            tries: 0,
            last: None,
        }
    }

    fn with_edges(source: Source, edge_types: Vec<Arc<str>>) -> Reader {
        Reader {
            edge_types,
            ..Reader::new(source)
        }
    }

    fn is_done(&self) -> bool {
        self.listed && self.follow.is_empty()
    }

    fn resize(&mut self, bytes: usize) {
        let most = self.source.most().unwrap_or(self.page);
        if bytes > PAGE_BYTES {
            self.page = (self.page * PAGE_BYTES / bytes).max(1);
        } else if bytes < PAGE_BYTES / 8 {
            self.page = (2 * self.page).min(most);
        }
    }

    // Asks for less at once, where it can.
    fn shrink(&mut self) -> bool {
        let shrinks = !self.listed && self.source.most().is_some() && self.page > 1;
        if shrinks {
            self.page /= 4;
            self.page = self.page.max(1);
        }
        shrinks
    }

    // The ids or keys the next request asks for.
    fn next_of<'a>(&self, all: &'a [Arc<str>], most_bytes: usize) -> &'a [Arc<str>] {
        let left = &all[self.at..];
        let left = &left[..self.page.min(left.len())];
        &left[..link::fitting(left.iter(), READ_ENVELOPE, most_bytes).min(left.len())]
    }

    // The body of a read is kept to `most_bytes`, unless the one thing it asks for is longer.
    fn request(&mut self, most_bytes: usize) -> Option<Request> {
        let paged = |query: &mut Vec<(String, String)>| {
            query.push(("limit".into(), self.page.to_string()));
            query.extend(
                self.cursor
                    .clone()
                    .map(|cursor| ("cursor".to_string(), cursor)),
            );
        };
        let pair = |name: &str, value: &str| (name.to_string(), value.to_string());
        let mut request = if self.listed {
            let Follow { item, rest, .. } = self.follow.front()?;
            Request::get(
                format!("/items/{item}/edges"),
                vec![
                    pair("edge_type", &rest.edge_type),
                    pair("limit", "500"),
                    pair("cursor", &rest.cursor),
                ],
            )
        } else {
            match &self.source {
                Source::Rows { item, table } => {
                    let mut query = Vec::new();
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
                    ];
                    paged(&mut query);
                    Request::get("/items".into(), query)
                }
                Source::Get { ids } => {
                    let chunk = self.next_of(ids, most_bytes);
                    if chunk.is_empty() {
                        return None;
                    }
                    self.asked = chunk.len();
                    let chunk: Vec<&str> = chunk.iter().map(|id| &**id).collect();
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
                        let names: Vec<&str> = names.iter().map(|name| &**name).collect();
                        Request::post("/items/titles".into(), json!({ "names": names }), None)
                    }
                    Ask::Field(_) => {
                        let mut query =
                            vec![pair("type", type_id), pair("state", "active,archived")];
                        paged(&mut query);
                        Request::get("/items".into(), query)
                    }
                    Ask::Keys(keys) => {
                        let source = match by {
                            LinkBy::Source { source } => source.as_str(),
                            _ => "",
                        };
                        let keys = &keys[self.at..(self.at + self.page).min(keys.len())];
                        self.asked = keys.len();
                        let keys: Vec<&str> = keys.iter().map(|key| &**key).collect();
                        Request::post(
                            "/items/lookup".into(),
                            json!({ "type": type_id, "source": source, "source_ids": keys }),
                            None,
                        )
                    }
                },
            }
        };
        request.most_values = Some(PAGE_VALUES);
        if let Source::Ask {
            by: LinkBy::Field { name, .. },
            ask: Ask::Field(names),
            ..
        } = &self.source
        {
            request.outline_keeps = Some(name.clone());
            request.among = Some(Among {
                field: name.clone(),
                values: names.values.clone(),
            });
        }
        self.last = Some(Box::new(request.clone()));
        Some(request)
    }

    fn keep(&mut self, mut item: Value, metadata: Option<&Value>, too_large: bool) -> Option<()> {
        let held = Held {
            too_large,
            ..held_item(&mut item, metadata, &self.edge_types)?
        };
        let rest = self
            .edge_types
            .iter()
            .filter_map(|edge_type| {
                let block = item.get("edges")?.get(&**edge_type)?;
                Some(Rest {
                    edge_type: edge_type.clone(),
                    cursor: block.get("next_cursor")?.as_str()?.into(),
                })
            })
            .collect();
        self.held.push((held, rest));
        Some(())
    }

    // An outline of an answer says which items it holds, and not what they hold.
    fn take(&mut self, mut body: Value, bytes: usize, outlined: bool) -> Result<(), String> {
        let unreadable = || "Marfa's answer to a read was not what the API describes.".to_string();
        let Some(Value::Array(data)) = body.get_mut("data").map(Value::take) else {
            return Err(unreadable());
        };
        let next = body
            .get("next_cursor")
            .and_then(Value::as_str)
            .map(str::to_string);
        if self.listed {
            let mut follow = self.follow.pop_front().ok_or_else(unreadable)?;
            let edges = data
                .iter()
                .map(|edge| held_edge(edge, &self.edge_types))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(unreadable)?;
            self.edges = Some((follow.key.clone(), edges.into_iter().flatten().collect()));
            if let Some(cursor) = next {
                follow.rest.cursor = cursor;
                self.follow.push_front(follow);
            }
            return Ok(());
        }
        self.resize(bytes);
        match &self.source {
            Source::Rows { .. } => {
                for mut row in data {
                    let held = Held {
                        id: row
                            .get("id")
                            .and_then(Value::as_str)
                            .ok_or_else(unreadable)?
                            .into(),
                        values: taken_object(&mut row, "values"),
                        tags: Vec::new(),
                        version: None,
                        source_id: None,
                        state: None,
                        occurred_at: None,
                        edges: Vec::new(),
                        too_large: false,
                    };
                    self.held.push((held, Vec::new()));
                }
                self.cursor = next;
                self.listed = self.cursor.is_none();
            }
            Source::List { .. } => {
                for mut entry in data {
                    let item = entry.get_mut("item").map(Value::take);
                    let metadata = entry.get("metadata").cloned();
                    self.keep(item.unwrap_or(entry), metadata.as_ref(), outlined)
                        .ok_or_else(unreadable)?;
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
                    self.keep(item, tags, outlined).ok_or_else(unreadable)?;
                }
                self.at += self.asked;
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
                        id: text(item, "id")?.into(),
                        type_id: text(item, "type")?,
                        state,
                    })
                };
                // The name as it was asked for, so that the answer holds no text of its own.
                let named = |asked: &[Arc<str>], name: String| {
                    asked
                        .iter()
                        .find(|held| ***held == *name)
                        .cloned()
                        .unwrap_or_else(|| name.into())
                };
                for entry in &data {
                    match ask {
                        Ask::Titles(names) => {
                            let name = named(names, text(entry, "name")?);
                            for item in entry
                                .get("items")
                                .and_then(Value::as_array)
                                .ok_or_else(unreadable)?
                            {
                                // A title lookup answers only active and archived items.
                                self.found
                                    .push((name.clone(), candidate(item, "active".into())?));
                            }
                            if entry.get("more") == Some(&Value::Bool(true)) {
                                self.more.push(name);
                            }
                        }
                        Ask::Keys(keys) => {
                            let key = named(keys, text(entry, "source_id")?);
                            self.found
                                .push((key, candidate(entry, text(entry, "state")?)?));
                        }
                        Ask::Field(names) => {
                            let LinkBy::Field { name, .. } = by else {
                                return Err(unreadable());
                            };
                            let Some(property) =
                                entry.get("properties").and_then(|held| held.get(name))
                            else {
                                continue;
                            };
                            let state = text(entry, "state")?;
                            for asked in names.held_by(property) {
                                self.found
                                    .push((asked.clone(), candidate(entry, state.clone())?));
                            }
                        }
                    }
                }
                self.cursor = next;
                self.at += self.asked;
                self.listed = match ask {
                    Ask::Keys(keys) => self.at >= keys.len(),
                    _ => self.cursor.is_none(),
                };
            }
        }
        Ok(())
    }
}

fn taken_object(from: &mut Value, field: &str) -> Map<String, Value> {
    match from.get_mut(field).map(Value::take) {
        Some(Value::Object(held)) => held,
        _ => Map::new(),
    }
}

fn held_item(item: &mut Value, metadata: Option<&Value>, edge_types: &[Arc<str>]) -> Option<Held> {
    Some(Held {
        id: item.get("id")?.as_str()?.into(),
        values: taken_object(item, "properties"),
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
                .map(|edge| held_edge(edge, edge_types))
                .collect::<Option<Vec<_>>>()?
                .into_iter()
                .flatten()
                .collect(),
            None => Vec::new(),
        },
        too_large: false,
    })
}

enum ReadFor {
    Plan(Existing),
    Named(Existing),
    Asked(Existing),
    Recheck(Recheck),
    // The items that are still there.
    Removals(HashSet<Arc<str>>),
    // The record that wrote each item.
    Versions(HashMap<Arc<str>, usize>),
}

struct Recheck {
    batch: Batch,
    // The records that change a row, by its id.
    changing: HashMap<Arc<str>, usize>,
    unchanged: HashSet<usize>,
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
    Changed(&'static str),
    Failed(Arc<str>),
    Unsettled(&'static str),
}

#[derive(Debug, Clone)]
struct LinkOp {
    index: usize,
    change: LinkChange,
    // The id of the edge it adds, or the key its write goes out under.
    id: Arc<str>,
    state: Linked,
}

enum Pending {
    Idle,
    // `maybe` is true once an earlier send with this key may still be saved.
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
    // `maybe` is true once an earlier send with this key may still be saved.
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

// A refusal of who is asking, of the key or of the request's size says nothing of what an earlier send did.
fn says_nothing_of_the_first(status: u16, code: &str) -> bool {
    matches!(status, 401 | 403 | 412 | 413)
        || (status == 404 && code != "row_not_found" && code != "edge_not_found")
        || code == "instance_changed"
        || code.starts_with("idempotency_")
}

enum Verdict {
    Ok(Value),
    Again(u64),
    Later(u64),
    InFlight(u64),
    InFlightLater(u64),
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
        ..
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

pub(crate) fn too_large_to_send(most: usize) -> String {
    format!("The record is larger than the {most} bytes an import sends at once.")
}

fn noted(message: &str) -> Arc<str> {
    cut(message, NOTE).into()
}

// Why records and links were not written, each reason held once.
#[derive(Default)]
pub(crate) struct Failures {
    held: HashSet<Arc<str>>,
    bytes: usize,
}

impl Failures {
    // Which failures a report lists is known only at its end, so none goes without its reason. Past what the lists have room for, a long one is cut shorter.
    pub(crate) fn note(&mut self, message: &str) -> Arc<str> {
        let most = if self.bytes > LISTED_BYTES {
            SHOWN
        } else {
            NOTE
        };
        let text = cut(message, most);
        if let Some(held) = self.held.get(text.as_str()) {
            return held.clone();
        }
        self.bytes += text.len();
        let made: Arc<str> = text.into();
        self.held.insert(made.clone());
        made
    }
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
    fresh: bool,
    classes: Vec<Class>,
    fates: Vec<Fate>,
    sends: Vec<Option<Dispatch>>,
    queue: VecDeque<Batch>,
    pending: Pending,
    resolved: Resolved,
    // The names that the link being looked up has still to ask for.
    asking: VecDeque<Name>,
    // In the order of their records.
    links: Vec<LinkOp>,
    // The links still to send: the additions, then the rest.
    adding: VecDeque<usize>,
    relinking: VecDeque<usize>,
    additions_done: bool,
    planned: bool,
    // What a request to write items takes, and what every other request takes.
    bulk: Cap,
    plain: Cap,
    preview: Option<Preview>,
    table: Option<String>,
    maybe_table: Option<String>,
    stopped: Option<String>,
    code: Option<&'static str>,
    failures: Failures,
    // The batch of rows that each was written in, under its first record.
    row_batches: HashMap<usize, String>,
    made: Vec<Option<Arc<str>>>,
    after: Vec<Option<u64>>,
    saved: Saved,
}

// What the last save said, and which records changed since.
#[derive(Default)]
struct Saved {
    tally: Tally,
    counted: Vec<Counted>,
    in_flight: Vec<usize>,
    changed: Vec<usize>,
}

#[derive(Default)]
struct InFlight {
    records: HashSet<usize>,
    links: HashSet<usize>,
}

impl Machine {
    pub fn new(import: Import, apply: bool) -> Machine {
        Machine::with_ids(import, apply, Box::new(Uuids))
    }

    pub(crate) fn with_ids(import: Import, apply: bool, ids: Box<dyn IdSource>) -> Machine {
        let count = import.len();
        let bulk = Cap::new(MAX_ITEM_PAGE_BYTES, &import);
        let plain = Cap::new(MAX_ROW_BATCH_BYTES, &import);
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
            asking: VecDeque::new(),
            links: Vec::new(),
            adding: VecDeque::new(),
            relinking: VecDeque::new(),
            additions_done: false,
            planned: false,
            bulk,
            plain,
            preview: None,
            table: None,
            maybe_table: None,
            stopped: None,
            code: None,
            failures: Failures::default(),
            row_batches: HashMap::new(),
            made: vec![None; count],
            after: vec![None; count],
            saved: Saved::default(),
        }
    }

    // What it holds of `MAX_KEPT_BYTES`.
    pub fn held(&self) -> u64 {
        self.import.room.spent
    }

    pub fn start(&mut self) -> Step {
        if matches!(self.import.target, Target::NewTable { .. }) {
            if !self.apply {
                return self.plan(Existing::default());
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

    pub fn confirm(&mut self) -> Step {
        if self.apply || !self.planned || self.stopped.is_some() {
            return self.finish();
        }
        self.apply = true;
        // The settings may have been raised since the preview.
        self.bulk = Cap::new(MAX_ITEM_PAGE_BYTES, &self.import);
        self.plain = Cap::new(MAX_ROW_BATCH_BYTES, &self.import);
        if self.fresh {
            self.start()
        } else {
            self.next_batches()
        }
    }

    pub fn interrupt(&mut self, mut message: String) -> Report {
        let held = match &self.pending {
            Pending::SettleMake { id, .. }
            | Pending::Make {
                id, maybe: true, ..
            } => {
                message = format!("{message} The table with id {id} may or may not exist.");
                self.maybe_table = Some(id.clone());
                true
            }
            Pending::Write { maybe: true, .. }
            | Pending::Add { maybe: true, .. }
            | Pending::Relink { maybe: true, .. } => true,
            _ => false,
        };
        if !held {
            self.pending = Pending::Idle;
        }
        // What was sent and has no answer stays unsettled in every report after this one.
        let in_flight = self.in_flight();
        for index in in_flight.records {
            if self.fates[index] == Fate::Waiting {
                self.put(index, Fate::Unsettled(IN_FLIGHT));
            }
        }
        for op in in_flight.links {
            self.settle(op, Linked::Unsettled(IN_FLIGHT));
        }
        self.halt(message);
        let report = self.report();
        self.pending = Pending::Done;
        report
    }

    fn in_flight(&self) -> InFlight {
        let mut found = InFlight::default();
        match &self.pending {
            Pending::Write { batch, .. } => found.records.extend(&batch.indices),
            Pending::Add { ops, .. } => found.links.extend(ops),
            Pending::Relink { op, .. } => found.links.extend([op]),
            _ => {}
        }
        found
    }

    fn linking_types(&self) -> Vec<Arc<str>> {
        self.import
            .links
            .iter()
            .map(|link| link.edge_type.as_str().into())
            .collect()
    }

    fn begin_read(&mut self) -> Step {
        let existing = Existing::of(&self.import);
        let source = match (&self.import.target, self.import.key) {
            (Target::Rows { item, table, .. }, _) => Source::Rows {
                item: item.clone(),
                table: table.clone(),
            },
            (Target::Items { .. }, Some(Key::Id { .. })) => Source::Get {
                ids: self
                    .import
                    .to_write()
                    .filter_map(|record| record.key.clone())
                    .collect(),
            },
            (Target::Items { .. }, _) => Source::List {
                source: self.import.source(),
                type_id: self.import.type_id().to_string(),
            },
            (Target::NewTable { .. }, _) => return self.plan(existing),
        };
        self.read_next(
            Reader::with_edges(source, self.linking_types()),
            ReadFor::Plan(existing),
        )
    }

    fn read_next(&mut self, mut reader: Reader, then: ReadFor) -> Step {
        match reader.request(self.plain.most) {
            Some(request) => {
                self.pending = Pending::Read {
                    reader: Box::new(reader),
                    then,
                };
                Step::Send(request)
            }
            None => self.read_done(then),
        }
    }

    fn ask_next(&mut self, existing: Existing) -> Step {
        while self.asking.is_empty() {
            let at = self.resolved.len();
            if at == self.import.links.len() {
                return self.plan(existing);
            }
            self.asking = self.import.names(at);
            self.resolved.push(HashMap::new());
        }
        let at = self.resolved.len() - 1;
        let link = &self.import.links[at];
        let Some(ask) = link::next_ask(link, &mut self.asking, self.plain.most) else {
            return self.ask_next(existing);
        };
        let source = Source::Ask {
            link: at,
            type_id: link.type_id.clone(),
            by: link.by.clone(),
            ask,
        };
        self.read_next(Reader::new(source), ReadFor::Asked(existing))
    }

    pub fn feed(&mut self, answer: Answer) -> Step {
        match std::mem::replace(&mut self.pending, Pending::Idle) {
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
        }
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
        self.plan(Existing::default())
    }

    fn read(&mut self, answer: Answer, mut reader: Reader, then: ReadFor) -> Step {
        let bytes = match answer {
            Answer::Reply { bytes, .. } => bytes,
            Answer::TooLarge { outline } => return self.read_less(outline, reader, then),
            Answer::Lost => 0,
        };
        match verdict(answer, reader.tries) {
            Verdict::Ok(body) => match reader.take(body, bytes, false) {
                Ok(()) => self.read_on(reader, then),
                Err(message) => self.stop_reading(message, then),
            },
            Verdict::Refused {
                code,
                message,
                details,
                ..
            } if code == TOO_LARGE => self.ask_less(message, &details, reader, then),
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

    // Takes what an answer held, and asks for the next.
    fn read_on(&mut self, mut reader: Reader, mut then: ReadFor) -> Step {
        if let Err(refusal) = self.absorb(&mut reader, &mut then) {
            if matches!(refusal, Refusal::TooMuchKept { .. }) {
                self.code = Some(refusal.code());
            }
            return self.stop_reading(refusal.to_string(), then);
        }
        if reader.is_done() {
            return self.read_done(then);
        }
        reader.tries = 0;
        self.read_next(reader, then)
    }

    // A read's own body was too large, so it asks for fewer things at once.
    fn ask_less(
        &mut self,
        message: String,
        details: &Value,
        mut reader: Reader,
        then: ReadFor,
    ) -> Step {
        let last = reader.last.as_deref();
        let sent = last.map_or(0, |request| body_bytes(&request.body));
        self.plain.lower(sent, details);
        match &reader.source {
            Source::Ask {
                link,
                ask: Ask::Titles(names) | Ask::Keys(names),
                ..
            } => {
                match &names[reader.at..] {
                    [name] => {
                        let why = match self.plain.refuses(sent) {
                            Some(larger) => format!("makes a lookup {larger}"),
                            None => "is too long to look an item up by.".into(),
                        };
                        let found = self.resolved[*link].entry(name.clone()).or_default();
                        found.unasked = Some(why);
                    }
                    left => {
                        for text in left.iter().rev().cloned() {
                            self.asking.push_front(Name { text, value: None });
                        }
                    }
                }
                reader.listed = true;
                self.read_on(reader, then)
            }
            Source::Get { .. } if reader.asked > 1 => self.read_next(reader, then),
            _ => self.stop_reading(message, then),
        }
    }

    // An answer was too large. Fewer items are asked for at once, and one that is too large alone is known by its outline.
    fn read_less(&mut self, outline: Option<Value>, mut reader: Reader, mut then: ReadFor) -> Step {
        if reader.shrink() {
            return self.read_next(reader, then);
        }
        if reader.listed {
            if let (ReadFor::Plan(existing), Some(Follow { key, .. })) =
                (&mut then, reader.follow.pop_front())
            {
                existing.pass_over(&key);
                reader.follow.retain(|follow| follow.key != key);
            }
            return self.read_on(reader, then);
        }
        // A row has no key that an outline could give.
        let outline = outline.filter(|_| !matches!(reader.source, Source::Rows { .. }));
        let taken = match outline {
            Some(body) => reader.take(body, PAGE_BYTES, true),
            None => Err("Marfa holds an item or a row this import would match that is too large to read, so nothing was compared.".into()),
        };
        match taken {
            Ok(()) => self.read_on(reader, then),
            Err(message) => self.stop_reading(message, then),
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
        if matches!(then, ReadFor::Versions(_)) {
            return self.finish();
        }
        self.halt(message);
        self.finish()
    }

    // Keeps what an answer to a read is for, so that no more than one answer is held whole.
    fn absorb(&mut self, reader: &mut Reader, then: &mut ReadFor) -> Result<(), Refusal> {
        let held = std::mem::take(&mut reader.held);
        match then {
            ReadFor::Plan(existing) => {
                if self.import.key.is_none()
                    && matches!(self.import.target, Target::Rows { .. })
                    && !held.is_empty()
                {
                    return Err(Refusal::Choice("The table already holds rows, and the file has no column to find them by, so every record would be added again. Name a column to match on, or import into an empty table.".into()));
                }
                for (one, rest) in held {
                    let item = one.id.clone();
                    let Some(key) = existing.add(&mut self.import, one)? else {
                        continue;
                    };
                    reader.follow.extend(rest.into_iter().map(|rest| Follow {
                        key: key.clone(),
                        item: item.clone(),
                        rest,
                    }));
                }
                if let Some((key, edges)) = reader.edges.take() {
                    existing.add_edges(&mut self.import, &key, edges)?;
                }
            }
            ReadFor::Named(existing) => {
                for (one, _) in held {
                    existing.see(&one.id);
                }
            }
            ReadFor::Asked(_) => {
                if let Source::Ask { link, .. } = reader.source {
                    let found: &mut HashMap<Arc<str>, Found> = &mut self.resolved[link];
                    for (name, candidate) in reader.found.drain(..) {
                        let found = found.entry(name).or_default();
                        if self.import.links[link].find(found, candidate) {
                            self.import.room.spend(room::CANDIDATE)?;
                        }
                    }
                    for name in reader.more.drain(..) {
                        found.entry(name).or_default().more = true;
                    }
                }
            }
            ReadFor::Recheck(recheck) => {
                for (now, _) in held {
                    if let Some(&index) = recheck.changing.get(&now.id)
                        && let Class::Changed(before, changes) = &self.classes[index]
                        && self
                            .import
                            .still(&self.import.records[index], changes, before, &now)
                    {
                        recheck.unchanged.insert(index);
                    }
                }
            }
            ReadFor::Removals(there) => there.extend(held.into_iter().map(|(one, _)| one.id)),
            ReadFor::Versions(written) => {
                for (one, _) in held {
                    if let Some(&index) = written.get(&one.id) {
                        self.after[index] = one.version;
                    }
                }
            }
        }
        Ok(())
    }

    fn read_done(&mut self, then: ReadFor) -> Step {
        match then {
            ReadFor::Plan(existing) => {
                let unseen = if matches!(self.import.key, Some(Key::Source { .. })) {
                    existing.unseen()
                } else {
                    Vec::new()
                };
                if unseen.is_empty() {
                    return self.ask_next(existing);
                }
                self.read_next(
                    Reader::new(Source::Get { ids: unseen }),
                    ReadFor::Named(existing),
                )
            }
            ReadFor::Named(existing) | ReadFor::Asked(existing) => self.ask_next(existing),
            ReadFor::Recheck(recheck) => self.recheck(recheck),
            ReadFor::Removals(there) => self.check_removals(&there),
            ReadFor::Versions(_) => self.finish(),
        }
    }

    fn plan(&mut self, existing: Existing) -> Step {
        let classed = self.import.classify(&existing, &self.resolved, self.fresh);
        drop(existing);
        self.resolved = Resolved::new();
        self.preview = Some(self.import.preview(&classed));
        self.planned = true;
        let (classes, links): (Vec<Class>, Vec<Vec<LinkChange>>) = classed.into_iter().unzip();
        self.classes = classes;
        for index in 0..self.classes.len() {
            let fate = match &self.classes[index] {
                Class::New | Class::Changed(..) => Fate::Waiting,
                Class::Unchanged => Fate::Unchanged,
                Class::Refused(reasons) => Fate::Refused(reasons.clone()),
            };
            self.put(index, fate);
            // A record whose links alone change has nothing to send as an item.
            let writes = match &self.classes[index] {
                Class::New => true,
                Class::Changed(_, changes) => !changes.is_empty(),
                _ => false,
            };
            if writes {
                let id = self.id_for(index);
                let operation = self.operation(index, &id);
                let size = body_bytes(&operation);
                let most = self.byte_limit();
                if size > most {
                    let reason = Reason::new(None, None, &too_large_to_send(most));
                    self.put(index, Fate::Refused(Arc::new([reason])));
                } else {
                    let values = room::count(&operation);
                    self.sends[index] = Some(Dispatch { id, size, values });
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
                    id: self.ids.next_id().into(),
                    state: Linked::Waiting,
                };
                self.links.push(op);
            }
        }
        if !self.apply {
            return self.finish();
        }
        self.next_batches()
    }

    fn byte_limit(&self) -> usize {
        match self.import.target {
            Target::Items { .. } => MAX_ITEM_PAGE_BYTES - 1024,
            _ => MAX_ROW_BATCH_BYTES - 1024,
        }
    }

    fn record_cap(&self) -> &Cap {
        match self.import.target {
            Target::Items { .. } => &self.bulk,
            _ => &self.plain,
        }
    }

    fn id_for(&mut self, index: usize) -> Arc<str> {
        let record = &self.import.records[index];
        match (&self.classes[index], self.import.key) {
            (Class::Changed(held, _), _) => held.id.clone(),
            (_, Some(Key::Id { .. })) if record.key.is_some() => {
                record.key.clone().unwrap_or_default()
            }
            _ => self.ids.next_id().into(),
        }
    }

    fn operation(&self, index: usize, id: &str) -> Value {
        let record = &self.import.records[index];
        let held = match &self.classes[index] {
            Class::Changed(held, _) => Some(held),
            _ => None,
        };
        let changed = |changes: &[Field]| -> Map<String, Value> {
            changes
                .iter()
                .filter_map(|change| match change {
                    Field::Value(at) => Some(record.values.at(*at)),
                    Field::OccurredAt | Field::Tags => None,
                })
                .map(|(field, file)| (field.to_string(), file.clone()))
                .collect()
        };
        match (&self.import.target, &self.classes[index]) {
            (Target::Items { type_id, .. }, class) => {
                let mut entry = Map::new();
                entry.insert("id".into(), id.into());
                entry.insert("type".into(), type_id.clone().into());
                let source_id_key = matches!(self.import.key, Some(Key::Source { .. }));
                if held.is_none() || source_id_key {
                    entry.insert("source".into(), self.import.source().into());
                }
                if source_id_key && let Some(key) = &record.key {
                    entry.insert("source_id".into(), (**key).into());
                }
                match (class, &held) {
                    (Class::Changed(_, changes), Some(held)) => {
                        let cleared = changes.iter().any(|change| {
                            matches!(change, Field::Value(at) if record.values.at(*at).1.is_null())
                        });
                        if cleared {
                            let mut whole = held.values.clone();
                            for (name, value) in record.values.iter() {
                                if value.is_null() {
                                    whole.remove(name);
                                } else {
                                    whole.insert(name.to_string(), value.clone());
                                }
                            }
                            entry.insert("properties".into(), Value::Object(whole));
                            entry.insert("properties_mode".into(), "replace".into());
                        } else {
                            entry.insert("properties".into(), Value::Object(changed(changes)));
                        }
                        if changes.contains(&Field::OccurredAt) {
                            entry.insert("occurred_at".into(), record.occurred_at.clone().into());
                        }
                        if let Some(tags) = &record.tags
                            && changes.contains(&Field::Tags)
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
                        entry.insert("properties".into(), Value::Object(record.values.present()));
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
                let values = changed(changes);
                let expect: Map<String, Value> = values
                    .keys()
                    .map(|field| (field.clone(), held.value(field).clone()))
                    .collect();
                json!({ "op": "patch", "id": id, "values": values, "expect": expect })
            }
            _ => json!({ "op": "put", "id": id, "values": record.values.present() }),
        }
    }

    fn next_batches(&mut self) -> Step {
        let all = (0..self.sends.len()).filter(|index| self.sends[*index].is_some());
        self.queue = self.batches(all.collect(), 0).into();
        self.next_batch()
    }

    // The records in requests that fit. One known to fit in none is refused here.
    fn batches(&mut self, records: Vec<usize>, settles: u8) -> Vec<Batch> {
        let most = match self.import.target {
            Target::Items { .. } => MAX_ITEM_PAGE,
            _ => MAX_OPERATIONS,
        };
        let envelope = body_bytes(&self.body_of(Vec::new()));
        let bytes_most = self.record_cap().most;
        let mut batches = Vec::new();
        let mut indices: Vec<usize> = Vec::new();
        let mut bytes = envelope;
        let mut values = 0;
        for index in records {
            let Some(send) = &self.sends[index] else {
                continue;
            };
            let (size, held) = (send.size, send.values);
            if let Some(larger) = self.record_cap().refuses(envelope + size) {
                let note = self.failures.note(&format!("The record is {larger}"));
                self.put(index, Fate::Failed(note));
                continue;
            }
            // Each record but the first follows a comma.
            let full = indices.len() == most
                || bytes + 1 + size > bytes_most
                || values + held > WRITTEN_VALUES;
            if !indices.is_empty() && full {
                batches.push(Batch {
                    indices: std::mem::take(&mut indices),
                    key: self.ids.next_id(),
                    settles,
                });
                bytes = envelope;
                values = 0;
            }
            bytes += size + usize::from(!indices.is_empty());
            values += held;
            indices.push(index);
        }
        if !indices.is_empty() {
            batches.push(Batch {
                indices,
                key: self.ids.next_id(),
                settles,
            });
        }
        batches
    }

    fn body_of(&self, operations: Vec<Value>) -> Value {
        match &self.import.target {
            Target::Rows { .. } => json!({ "operations": operations }),
            _ => json!({ "mode": "upsert", "atomic": false, "items": operations }),
        }
    }

    fn batch_request(&self, batch: &Batch) -> Request {
        let operations = batch
            .indices
            .iter()
            .filter_map(|index| {
                let send = self.sends[*index].as_ref()?;
                Some(self.operation(*index, &send.id))
            })
            .collect();
        let path = match &self.import.target {
            Target::Rows { item, table, .. } => format!("/items/{item}/tables/{table}/rows"),
            _ => "/items/bulk".into(),
        };
        Request::post(path, self.body_of(operations), Some(batch.key.clone()))
    }

    // The page was refused for its size, so nothing in it was written.
    fn cut_down(&mut self, batch: Batch, message: &str, details: &Value) -> Step {
        let sent = body_bytes(&self.batch_request(&batch).body);
        match self.import.target {
            Target::Items { .. } => self.bulk.lower(sent, details),
            _ => self.plain.lower(sent, details),
        }
        match batch.indices[..] {
            [index] if self.record_cap().refuses(sent).is_none() => {
                let why = format!("The record is too large to send: {message}");
                let note = self.failures.note(&why);
                self.put(index, Fate::Failed(note));
            }
            _ => self.queue.push_front(batch),
        }
        for batch in std::mem::take(&mut self.queue) {
            let cut = self.batches(batch.indices, batch.settles);
            self.queue.extend(cut);
        }
        self.next_batch()
    }

    fn next_batch(&mut self) -> Step {
        let Some(batch) = self.queue.pop_front() else {
            return self.begin_links();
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

    fn item_of(&self, index: usize) -> Arc<str> {
        match self.classes.get(index) {
            Some(Class::Changed(held, _)) => held.id.clone(),
            _ => self.made[index]
                .clone()
                .or_else(|| self.sends[index].as_ref().map(|send| send.id.clone()))
                .unwrap_or_default(),
        }
    }

    // No record is written after this, so which links can go is settled.
    fn begin_links(&mut self) -> Step {
        for (at, op) in self.links.iter().enumerate() {
            if op.state != Linked::Waiting || !self.ready(op.index) {
                continue;
            }
            match op.change.action {
                LinkAction::Add { .. } => self.adding.push_back(at),
                _ => self.relinking.push_back(at),
            }
        }
        self.next_link()
    }

    // Additions go before removals, so a link is never dropped before its replacement is there.
    fn next_link(&mut self) -> Step {
        let adds = self.edge_page();
        if !adds.is_empty() {
            let request = self.add_request(&adds, 0);
            self.pending = Pending::Add {
                ops: adds,
                settles: 0,
                tries: 0,
                maybe: false,
            };
            return Step::Send(request);
        }
        if !self.additions_done {
            self.additions_done = true;
            self.keep_unreplaced();
            let removals = self.removals_waiting();
            if !removals.is_empty() {
                let mut seen = HashSet::new();
                let ids: Vec<Arc<str>> = removals
                    .iter()
                    .map(|at| self.item_of(self.links[*at].index))
                    .filter(|id| seen.insert(id.clone()))
                    .collect();
                return self.read_next(
                    Reader::new(Source::Get { ids }),
                    ReadFor::Removals(HashSet::new()),
                );
            }
        }
        while let Some(op) = self.relinking.pop_front() {
            if self.links[op].state != Linked::Waiting {
                continue;
            }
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

    fn removals_waiting(&self) -> Vec<usize> {
        self.relinking
            .iter()
            .copied()
            .filter(|at| {
                let op = &self.links[*at];
                op.state == Linked::Waiting && matches!(op.change.action, LinkAction::Remove { .. })
            })
            .collect()
    }

    // An old link stays where the one that was to replace it did not land.
    fn keep_unreplaced(&mut self) {
        let failed: HashSet<(usize, usize)> = self
            .links
            .iter()
            .filter(|op| {
                matches!(op.change.action, LinkAction::Add { .. })
                    && matches!(
                        op.state,
                        Linked::Changed(_) | Linked::Failed(_) | Linked::Unsettled(_)
                    )
            })
            .map(|op| (op.index, op.change.link))
            .collect();
        let unreplaced: Vec<usize> = self
            .removals_waiting()
            .into_iter()
            .filter(|at| {
                let op = &self.links[*at];
                failed.contains(&(op.index, op.change.link))
            })
            .collect();
        let why = "The old link was kept, because the new one was not written.";
        self.set_links(&unreplaced, &Linked::Failed(why.into()));
    }

    // A delete still takes an edge of an item in the bin, and only this read shows the item is gone.
    fn check_removals(&mut self, there: &HashSet<Arc<str>>) -> Step {
        let gone: Vec<usize> = self
            .removals_waiting()
            .into_iter()
            .filter(|at| !there.contains(&self.item_of(self.links[*at].index)))
            .collect();
        self.set_links(
            &gone,
            &Linked::Changed(
                "Its item was removed after the preview, so the link was left as it is.",
            ),
        );
        self.next_link()
    }

    // The next links to add that fit in one request. One known to fit in none is refused here.
    fn edge_page(&mut self) -> Vec<usize> {
        let envelope = body_bytes(&Machine::edges_body(Vec::new()));
        let mut bytes = envelope;
        let mut page = Vec::new();
        while let Some(&at) = self.adding.front() {
            let size = self.edge_of(at).map_or(0, |edge| body_bytes(&edge));
            if let Some(larger) = self.plain.refuses(envelope + size) {
                let note = self.failures.note(&format!("The link is {larger}"));
                self.settle(at, Linked::Failed(note));
                self.adding.pop_front();
                continue;
            }
            let full = page.len() == MAX_EDGE_PAGE || bytes + 1 + size > self.plain.most;
            if !page.is_empty() && full {
                break;
            }
            bytes += size + usize::from(!page.is_empty());
            page.push(at);
            self.adding.pop_front();
        }
        page
    }

    fn edges_body(edges: Vec<Value>) -> Value {
        json!({ "mode": "create_only", "atomic": false, "edges": edges })
    }

    fn edge_of(&self, at: usize) -> Option<Value> {
        let op = &self.links[at];
        let LinkAction::Add { to } = &op.change.action else {
            return None;
        };
        Some(json!({
            "id": &*op.id,
            "from_id": &*self.item_of(op.index),
            "to_id": &**to,
            "edge_type": self.edge_type(op),
            "properties": { LINK_MARK: self.import.source() },
        }))
    }

    fn edge_type(&self, op: &LinkOp) -> &str {
        &self.import.links[op.change.link].edge_type
    }

    fn add_request(&self, ops: &[usize], delay_secs: u64) -> Request {
        let edges = ops.iter().filter_map(|at| self.edge_of(*at)).collect();
        let mut request = Request::post("/edges/bulk".into(), Machine::edges_body(edges), None);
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
                json!({ "version": version, "to_id": &**to }),
                op.id.to_string(),
            ),
            LinkAction::Remove { edge, version, .. } => {
                let mut removal = Request::delete(format!("/edges/{edge}"), op.id.to_string());
                removal.query = vec![("version".into(), version.to_string())];
                removal
            }
            LinkAction::Add { .. } => return self.add_request(&[at], delay_secs),
        };
        request.delay_secs = delay_secs;
        request
    }

    // Every change to a record goes through this or `settle`, so that the next save has it.
    fn put(&mut self, index: usize, fate: Fate) {
        self.fates[index] = fate;
        self.saved.changed.push(index);
    }

    fn settle(&mut self, at: usize, state: Linked) {
        self.links[at].state = state;
        self.saved.changed.push(self.links[at].index);
    }

    fn set_links(&mut self, ops: &[usize], state: &Linked) {
        for at in ops {
            self.settle(*at, state.clone());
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
                self.set_links(&ops, &Linked::Unsettled(NO_ANSWER));
                self.stop(message)
            }
            Sent::Refused {
                code,
                message,
                details,
                ..
            } if code == TOO_LARGE => {
                let sent = body_bytes(&self.add_request(&ops, 0).body);
                self.plain.lower(sent, &details);
                if let [at] = ops[..]
                    && self.plain.refuses(sent).is_none()
                {
                    let why = format!("The link is too large to send: {message}");
                    let note = self.failures.note(&why);
                    self.settle(at, Linked::Failed(note));
                } else {
                    for at in ops.into_iter().rev() {
                        self.adding.push_front(at);
                    }
                }
                self.next_link()
            }
            Sent::Refused { message, .. } => {
                self.set_links(&ops, &Linked::Failed(noted(&message)));
                self.stop(format!("Marfa refused the import: {message}"))
            }
        }
    }

    fn added_landed(&mut self, body: &Value, ops: Vec<usize>, settles: u8) -> Step {
        let results = body.get("results").and_then(Value::as_array);
        let Some(results) = results.filter(|results| results.len() == ops.len()) else {
            self.set_links(&ops, &Linked::Unsettled(NO_ANSWER));
            return self.stop("Marfa's answer did not match what was sent, so the last links are not known to have been written.".into());
        };
        let mut unknown = Vec::new();
        for (at, result) in ops.iter().zip(results) {
            let outcome = result.get("outcome").and_then(Value::as_str);
            let ours = result.get("id").and_then(Value::as_str) == Some(&*self.links[*at].id);
            let state = match outcome {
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
                        Linked::Failed(
                            self.failures
                                .note(&message_of(error, "Marfa refused the link.")),
                        )
                    }
                }
            };
            self.settle(*at, state);
        }
        if unknown.is_empty() {
            return self.next_link();
        }
        if settles >= MAX_SETTLES {
            self.set_links(&unknown, &Linked::Unsettled(NO_ANSWER));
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
            Sent::Ok(_) => self.settle(at, Linked::Done(Done::Written)),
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
                self.settle(at, Linked::Unsettled(NO_ANSWER));
                return self.stop(message);
            }
            Sent::Refused { code, .. } if code == "edge_not_found" && removal => {
                self.settle(at, Linked::Done(Done::Already));
            }
            Sent::Refused { code, .. }
                if code == "edge_not_found" || code == "version_conflict" =>
            {
                let why = "The link changed after the preview, so it was left as it is.";
                self.settle(at, Linked::Changed(why));
            }
            Sent::Refused {
                status, message, ..
            } => {
                let note = self.failures.note(&message);
                self.settle(at, Linked::Failed(note));
                if matches!(status, 401 | 403) {
                    return self.stop(format!("Marfa refused the import: {message}"));
                }
            }
        }
        self.next_link()
    }

    fn drained(&mut self) -> Step {
        if matches!(self.import.target, Target::Items { .. }) {
            let written: HashMap<Arc<str>, usize> = self
                .fates
                .iter()
                .zip(&self.classes)
                .enumerate()
                .filter_map(|(index, (fate, class))| match (fate, class) {
                    (Fate::Updated, Class::Changed(held, _)) => Some((held.id.clone(), index)),
                    _ => None,
                })
                .collect();
            if !written.is_empty() {
                let ids = written.keys().cloned().collect();
                return self
                    .read_next(Reader::new(Source::Get { ids }), ReadFor::Versions(written));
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
                    self.put(index, Fate::Unsettled(NO_ANSWER));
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
        if code == TOO_LARGE {
            return self.cut_down(batch, &message, details);
        }
        match at {
            Some(index) if rows && (status == 400 || status == 404 || status == 409) => {
                let note = self.failures.note(&message);
                self.put(index, Fate::Failed(note));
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
                let note = noted(&message);
                for index in batch.indices {
                    self.put(index, Fate::Failed(note.clone()));
                }
                self.stop(format!("Marfa refused the import: {message}"))
            }
        }
    }

    fn begin_recheck(&mut self, batch: Batch) -> Step {
        if batch.settles >= MAX_SETTLES {
            let note =
                noted("Rows kept changing while the import ran, so this one was not written.");
            for index in &batch.indices {
                self.put(*index, Fate::Failed(note.clone()));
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
        let changing = batch
            .indices
            .iter()
            .filter(|index| matches!(self.classes[**index], Class::Changed(..)))
            .filter_map(|index| Some((self.sends[*index].as_ref()?.id.clone(), *index)))
            .collect();
        let recheck = Recheck {
            batch,
            changing,
            unchanged: HashSet::new(),
        };
        self.read_next(Reader::new(source), ReadFor::Recheck(recheck))
    }

    fn recheck(&mut self, recheck: Recheck) -> Step {
        let Recheck {
            batch, unchanged, ..
        } = recheck;
        let (rest, edited): (Vec<usize>, Vec<usize>) =
            batch.indices.into_iter().partition(|index| {
                unchanged.contains(index) || !matches!(self.classes[*index], Class::Changed(..))
            });
        for index in edited {
            self.put(index, Fate::Changed(EDITED));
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
                self.put(*index, Fate::Unsettled(NO_ANSWER));
            }
            return self.stop("Marfa's answer did not match what was sent, so the last batch is not known to have been written.".into());
        };
        if rows
            && let Some(made) = body.get("batch").and_then(Value::as_str)
            && let Some(first) = batch.indices.first()
        {
            self.row_batches.insert(*first, made.to_string());
        }
        let mut unknown = Vec::new();
        for (index, result) in batch.indices.iter().zip(results) {
            let outcome = result
                .get("outcome")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let fate = if rows {
                match outcome {
                    "created" => Fate::Created,
                    "replaced" | "patched" => Fate::Updated,
                    "unchanged" => Fate::Unchanged,
                    other => {
                        Fate::Failed(self.failures.note(&format!("Marfa answered \"{other}\".")))
                    }
                }
            } else {
                match outcome {
                    "created" => Fate::Created,
                    "updated" => Fate::Updated,
                    "skipped" => match result.get("reason").and_then(Value::as_str) {
                        Some("unchanged") => Fate::Unchanged,
                        Some("trashed") => {
                            Fate::Failed(self.failures.note("The item is in the trash."))
                        }
                        other => Fate::Failed(
                            self.failures
                                .note(&format!("Skipped: {}.", other.unwrap_or("no reason given"))),
                        ),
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
                            Fate::Failed(
                                self.failures
                                    .note(&message_of(error, "Marfa refused the item.")),
                            )
                        }
                    }
                }
            };
            if !rows && fate == Fate::Created {
                self.made[*index] = result
                    .get("id")
                    .and_then(Value::as_str)
                    .map(Arc::from)
                    .or_else(|| self.sends[*index].as_ref().map(|send| send.id.clone()));
            }
            self.put(*index, fate);
        }
        if unknown.is_empty() {
            return self.next_batch();
        }
        if batch.settles >= MAX_SETTLES {
            for index in unknown {
                self.put(index, Fate::Unsettled(NO_ANSWER));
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

    fn finish(&mut self) -> Step {
        self.pending = Pending::Done;
        let mut report = self.report();
        report.preview = self.preview.take();
        Step::Done(Box::new(report))
    }

    fn stop(&mut self, message: String) -> Step {
        self.halt(message);
        self.drained()
    }

    fn halt(&mut self, message: String) {
        self.stopped = Some(cut(&message, NOTE));
        self.queue.clear();
    }

    // What it has done so far.
    pub fn report(&self) -> Report {
        let mut report = self.outcome(Report::default());
        let in_flight = self.in_flight();
        for (index, record) in self.import.records.iter().enumerate() {
            report.add(
                record.position,
                &record.key,
                self.account(index, &in_flight),
            );
        }
        report
    }

    fn outcome(&self, counts: Report) -> Report {
        let mut report = Report {
            stopped: self.stopped.clone(),
            code: self.code,
            table: self.table.clone(),
            table_maybe: self.maybe_table.clone(),
            ..counts
        };
        if let Pending::Make { id, .. } | Pending::SettleMake { id, .. } = &self.pending {
            report.table_maybe = Some(id.clone());
            report.stopped.get_or_insert_with(|| {
                format!("The import was cut off while the table with id {id} was being made, so it may or may not exist.")
            });
        }
        report
    }

    // What to save before the request that is to go out, which it counts as in flight.
    pub fn progress(&mut self) -> Progress {
        let in_flight = self.in_flight();
        let mut now: Vec<usize> = in_flight
            .links
            .iter()
            .map(|at| self.links[*at].index)
            .chain(in_flight.records.iter().copied())
            .collect();
        now.sort_unstable();
        now.dedup();
        let mut saved = std::mem::take(&mut self.saved);
        let mut changed = std::mem::take(&mut saved.changed);
        let first = saved.counted.is_empty();
        if first {
            changed = (0..self.fates.len()).collect();
        } else {
            if saved.in_flight != now {
                changed.extend(&saved.in_flight);
                changed.extend(&now);
            }
            changed.sort_unstable();
            changed.dedup();
        }
        saved.in_flight = now;
        let mut records = Vec::new();
        for index in changed {
            let account = self.account(index, &in_flight);
            let counted = Counted::of(&account);
            match saved.counted.get_mut(index) {
                Some(before) => saved.tally.take(std::mem::replace(before, counted)),
                None => saved.counted.push(counted),
            }
            saved.tally.add(counted);
            // The plan settles which records are refused, and a report lists no more of them than this.
            if first && counted.place == REFUSED && saved.tally.places[REFUSED] > LISTED {
                continue;
            }
            let record = &self.import.records[index];
            let said = account_json(record.position, record.key.as_deref(), &account);
            if !first || said.is_some() {
                records.push((index, said));
            }
        }
        let report = report_json(&self.outcome(saved.tally.report()), true);
        self.saved = saved;
        Progress { report, records }
    }

    fn account(&self, index: usize, in_flight: &InFlight) -> Account {
        let fate = &self.fates[index];
        let from = self.links.partition_point(|op| op.index < index);
        let links: Vec<(Linked, &LinkOp)> = self.links[from..]
            .iter()
            .enumerate()
            .take_while(|(_, op)| op.index == index)
            .map(|(at, op)| match &op.state {
                Linked::Waiting if in_flight.links.contains(&(from + at)) => {
                    (Linked::Unsettled(IN_FLIGHT), op)
                }
                state => (state.clone(), op),
            })
            .collect();
        let mut undo = Undo::default();
        for (_, op) in links
            .iter()
            .filter(|(state, _)| *state == Linked::Done(Done::Written))
        {
            match &op.change.action {
                LinkAction::Add { .. } => undo.added_links.push(op.id.clone()),
                LinkAction::Move { edge, from, to, .. } => undo.moved_links.push(MovedLink {
                    edge: edge.clone(),
                    from: from.clone(),
                    to: to.clone(),
                }),
                LinkAction::Remove { from, .. } => undo.removed_links.push(RemovedLink {
                    edge_type: self.edge_type(op).to_string(),
                    item: self.item_of(index),
                    to: from.clone(),
                }),
            }
        }
        undo.row_batches
            .extend(self.row_batches.get(&index).cloned());
        let problems: Vec<String> = links
            .iter()
            .filter_map(|(state, op)| {
                let what = match state {
                    Linked::Done(_) => return None,
                    Linked::Waiting => "never sent",
                    Linked::Changed(why) | Linked::Unsettled(why) => why,
                    Linked::Failed(why) => &**why,
                };
                Some(format!("link {}: {what}", self.edge_type(op)))
            })
            .collect();
        // A record whose links alone change is where its links put it.
        if *fate == Fate::Waiting && self.links_only(index) && !links.is_empty() {
            let any = |wanted: fn(&Linked) -> bool| links.iter().any(|(state, _)| wanted(state));
            let joined = || noted(&problems.join(" "));
            let place = if any(|state| *state == Linked::Done(Done::Written)) {
                Place::Updated
            } else if any(|state| matches!(state, Linked::Unsettled(_))) {
                Place::Unsettled(joined())
            } else if any(|state| matches!(state, Linked::Failed(_))) {
                Place::Failed(joined())
            } else if any(|state| matches!(state, Linked::Changed(_))) {
                Place::Changed(joined())
            } else if !any(|state| !matches!(state, Linked::Done(_))) {
                Place::Unchanged
            } else {
                Place::NotAttempted
            };
            let links_not_written = match place {
                Place::Updated => problems.into_iter().map(Arc::from).collect(),
                _ => Vec::new(),
            };
            return Account {
                place,
                links_not_written,
                undo,
            };
        }
        let place = match fate {
            Fate::Waiting if in_flight.records.contains(&index) => {
                Place::Unsettled(IN_FLIGHT.into())
            }
            Fate::Waiting => Place::NotAttempted,
            Fate::Created => {
                undo.created_items.extend(self.made[index].clone());
                Place::Created
            }
            Fate::Updated => {
                if let Some(Class::Changed(before, changes)) = self.classes.get(index)
                    && matches!(self.import.target, Target::Items { .. })
                    && !changes.is_empty()
                {
                    undo.changed_items.push(ItemVersions {
                        id: before.id.clone(),
                        before: before.version,
                        after: self.after[index],
                    });
                }
                Place::Updated
            }
            Fate::Unchanged => Place::Unchanged,
            Fate::Refused(reasons) => Place::Refused(reasons.clone()),
            Fate::Changed(note) => Place::Changed((*note).into()),
            Fate::Failed(note) => Place::Failed(note.clone()),
            Fate::Unsettled(note) => Place::Unsettled((*note).into()),
        };
        let links_not_written = match place {
            Place::Created | Place::Updated | Place::Unchanged => {
                problems.into_iter().map(Arc::from).collect()
            }
            _ => Vec::new(),
        };
        Account {
            place,
            links_not_written,
            undo,
        }
    }
}
