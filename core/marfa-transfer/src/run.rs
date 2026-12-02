//! The import as steps: it says what to send and takes what came back, and does no I/O of its own.

use std::collections::{HashMap, VecDeque};

use marfa_rules::number;
use marfa_rules::rows::MAX_OPERATIONS;
use marfa_rules::schema::{OWN_COLUMNS, OWN_TABLE, OWN_TABLE_TYPE};
use serde_json::{Map, Value, json};

use crate::import::{Change, Class, Existing, Held, Import, Preview, Reason, key_text};
use crate::sheet::Position;
use crate::target::{Role, Target};

/// The most bytes a batch of row operations is sent in, under the 1 MiB the server's body limit allows.
pub const MAX_ROW_BATCH_BYTES: usize = 900 * 1024;
/// The most entries and bytes an item page is sent in.
pub const MAX_ITEM_PAGE: usize = 5000;
pub const MAX_ITEM_PAGE_BYTES: usize = 15 * 1024 * 1024;
const MAX_TRIES: u8 = 4;
const MAX_SETTLES: u8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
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
pub trait IdSource {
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
    pub reasons: Vec<Reason>,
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
    /// Records never sent, because the import stopped or only previewed.
    pub not_attempted: usize,
    /// Why the import stopped before the end.
    pub stopped: Option<String>,
    /// The id of the table made for the file.
    pub table: Option<String>,
    pub preview: Option<Preview>,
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
            && self.not_attempted == 0
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Fate {
    Waiting,
    Created,
    Updated,
    Unchanged,
    Refused(Vec<Reason>),
    Changed,
    Failed(String),
    Unsettled,
}

/// What to send for one record.
#[derive(Debug, Clone)]
struct Dispatch {
    id: String,
    op: Value,
}

#[derive(Debug, Clone)]
struct Batch {
    indices: Vec<usize>,
    key: String,
    settles: u8,
}

enum Source {
    Rows { item: String, table: String },
    List { name: String, type_id: String },
    Get { ids: Vec<String> },
}

struct Reader {
    source: Source,
    cursor: Option<String>,
    at: usize,
    held: Vec<Held>,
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
            tries: 0,
            last: None,
        }
    }

    fn request(&mut self) -> Option<Request> {
        let request = match &self.source {
            Source::Rows { item, table } => {
                let mut query = vec![("limit".to_string(), "1000".to_string())];
                query.extend(
                    self.cursor
                        .clone()
                        .map(|cursor| ("cursor".to_string(), cursor)),
                );
                Request::get(format!("/items/{item}/tables/{table}/rows"), query)
            }
            Source::List { name, type_id } => {
                let mut query = vec![
                    ("source".to_string(), format!("import:{name}")),
                    ("type".to_string(), type_id.clone()),
                    ("include".to_string(), "metadata".to_string()),
                    ("limit".to_string(), "500".to_string()),
                ];
                query.extend(
                    self.cursor
                        .clone()
                        .map(|cursor| ("cursor".to_string(), cursor)),
                );
                Request::get("/items".into(), query)
            }
            Source::Get { ids } => {
                let chunk: Vec<&String> = ids.iter().skip(self.at).take(100).collect();
                if chunk.is_empty() {
                    return None;
                }
                Request::post(
                    "/items/bulk-get".into(),
                    json!({ "ids": chunk, "include": ["metadata"] }),
                    None,
                )
            }
        };
        self.last = Some(Box::new(request.clone()));
        Some(request)
    }

    /// Takes a page. True when there is no page left.
    fn take(&mut self, body: &Value) -> Result<bool, String> {
        let unreadable = || "Marfa's answer to a read was not what the API describes.".to_string();
        match &self.source {
            Source::Rows { .. } => {
                for row in body
                    .get("data")
                    .and_then(Value::as_array)
                    .ok_or_else(unreadable)?
                {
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
                    });
                }
                self.cursor = body
                    .get("next_cursor")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                Ok(self.cursor.is_none())
            }
            Source::List { .. } => {
                for entry in body
                    .get("data")
                    .and_then(Value::as_array)
                    .ok_or_else(unreadable)?
                {
                    let item = entry.get("item").unwrap_or(entry);
                    let metadata = entry.get("metadata");
                    self.held
                        .push(held_item(item, metadata).ok_or_else(unreadable)?);
                }
                self.cursor = body
                    .get("next_cursor")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                Ok(self.cursor.is_none())
            }
            Source::Get { ids } => {
                let data = body
                    .get("data")
                    .and_then(Value::as_array)
                    .ok_or_else(unreadable)?;
                let metadata = body.get("metadata").and_then(Value::as_array);
                for item in data {
                    let tags = metadata.and_then(|all| {
                        all.iter()
                            .find(|entry| entry.get("item_id") == item.get("id"))
                    });
                    self.held
                        .push(held_item(item, tags).ok_or_else(unreadable)?);
                }
                self.at += 100;
                Ok(self.at >= ids.len())
            }
        }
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
    })
}

enum ReadFor {
    Plan,
    Settle(Batch),
}

enum Pending {
    Idle,
    Make { id: String, key: String, tries: u8 },
    SettleMake { id: String, key: String, tries: u8 },
    Read { reader: Reader, then: ReadFor },
    Write { batch: Batch, tries: u8 },
    Done,
}

/// What an answer means for a request.
enum Verdict {
    Ok(Value),
    /// Nothing was done; send it again after this many seconds.
    Again(u64),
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
    match status {
        200 | 201 => Verdict::Ok(body),
        408 | 429 | 503 => Verdict::Again(wait),
        409 if code == "idempotency_key_in_flight" => Verdict::Again(wait),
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

pub struct Machine {
    import: Import,
    apply: bool,
    ids: Box<dyn IdSource>,
    classes: Vec<Class>,
    fates: Vec<Fate>,
    sends: Vec<Option<Dispatch>>,
    queue: VecDeque<Batch>,
    pending: Pending,
    preview: Option<Preview>,
    table: Option<String>,
    stopped: Option<String>,
}

impl Machine {
    /// An import to preview (`apply` false, nothing written) or to run.
    pub fn new(import: Import, apply: bool) -> Machine {
        Machine::with_ids(import, apply, Box::new(Uuids))
    }

    pub fn with_ids(import: Import, apply: bool, ids: Box<dyn IdSource>) -> Machine {
        let count = import.len();
        Machine {
            import,
            apply,
            ids,
            classes: Vec::new(),
            fates: vec![Fate::Waiting; count],
            sends: vec![None; count],
            queue: VecDeque::new(),
            pending: Pending::Idle,
            preview: None,
            table: None,
            stopped: None,
        }
    }

    pub fn start(&mut self) -> Step {
        if matches!(self.import.target, Target::NewTable { .. }) {
            if !self.apply {
                return self.plan(Existing::new());
            }
            let Target::NewTable { title } = &self.import.target else {
                return self.stop("The target changed while the import started.".into());
            };
            let columns = self.import.new_columns.clone().unwrap_or_default();
            let id = self.ids.next_id();
            let key = self.ids.next_id();
            let body = json!({
                "id": id,
                "type": OWN_TABLE_TYPE,
                "properties": { "title": title, OWN_COLUMNS: columns },
            });
            self.pending = Pending::Make {
                id,
                key: key.clone(),
                tries: 0,
            };
            return Step::Send(Request::post("/items".into(), body, Some(key)));
        }
        self.begin_read()
    }

    fn begin_read(&mut self) -> Step {
        let ids: Vec<String> = self
            .import
            .records
            .iter()
            .filter(|record| record.reasons.is_empty())
            .filter_map(|record| record.key.clone())
            .collect();
        let source = match (&self.import.target, self.import.key_role()) {
            (_, None) => return self.plan(Existing::new()),
            (Target::Rows { item, table, .. }, Some(_)) => Source::Rows {
                item: item.clone(),
                table: table.clone(),
            },
            (Target::Items { .. }, Some(Role::Id)) => Source::Get { ids },
            (Target::Items { type_id, .. }, Some(_)) => Source::List {
                name: self.import.name.clone(),
                type_id: type_id.clone(),
            },
            (Target::NewTable { .. }, _) => return self.plan(Existing::new()),
        };
        self.read_next(Reader::new(source), ReadFor::Plan)
    }

    fn read_next(&mut self, mut reader: Reader, then: ReadFor) -> Step {
        match reader.request() {
            Some(request) => {
                self.pending = Pending::Read { reader, then };
                Step::Send(request)
            }
            None => self.read_done(reader.held, then),
        }
    }

    pub fn feed(&mut self, answer: Answer) -> Step {
        match std::mem::replace(&mut self.pending, Pending::Idle) {
            Pending::Make { id, key, tries } => self.made(answer, id, key, tries),
            Pending::SettleMake { id, key, tries } => self.made_settled(answer, id, key, tries),
            Pending::Read { reader, then } => self.read(answer, reader, then),
            Pending::Write { batch, tries } => self.written(answer, batch, tries),
            Pending::Idle | Pending::Done => self.finish(),
        }
    }

    fn made(&mut self, answer: Answer, id: String, key: String, tries: u8) -> Step {
        match verdict(answer, tries) {
            Verdict::Ok(_) => self.table_ready(id),
            Verdict::Refused { message, .. } => {
                self.stop(format!("The table could not be made: {message}"))
            }
            Verdict::Again(wait) if tries < MAX_TRIES => {
                self.pending = Pending::Make { id: id.clone(), key: key.clone(), tries: tries + 1 };
                Step::Send(self.make_request(&id, &key, wait))
            }
            Verdict::Unknown if tries < MAX_TRIES => {
                self.pending = Pending::SettleMake { id: id.clone(), key, tries: tries + 1 };
                Step::Send(Request::get(format!("/items/{id}"), Vec::new()))
            }
            _ => self.stop(format!(
                "No answer came when the table was made, so the table with id {id} may or may not exist."
            )),
        }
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
            Verdict::Refused { status: 404, .. } if tries <= MAX_TRIES => {
                self.pending = Pending::Make { id: id.clone(), key: key.clone(), tries };
                Step::Send(self.make_request(&id, &key, 0))
            }
            Verdict::Again(wait) if tries < MAX_TRIES => {
                self.pending = Pending::SettleMake { id: id.clone(), key, tries: tries + 1 };
                let mut request = Request::get(format!("/items/{id}"), Vec::new());
                request.delay_secs = wait;
                Step::Send(request)
            }
            Verdict::Unknown if tries < MAX_TRIES => {
                self.pending = Pending::SettleMake { id: id.clone(), key, tries: tries + 1 };
                Step::Send(Request::get(format!("/items/{id}"), Vec::new()))
            }
            _ => self.stop(format!(
                "Marfa could not be asked whether the table was made, so the table with id {id} may or may not exist."
            )),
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
                Ok(true) => {
                    let held = std::mem::take(&mut reader.held);
                    self.read_done(held, then)
                }
                Ok(false) => {
                    reader.tries = 0;
                    self.read_next(reader, then)
                }
                Err(message) => self.stop_reading(message, then),
            },
            Verdict::Refused { message, .. } => self.stop_reading(message, then),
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
        self.pending = Pending::Read { reader, then };
        Step::Send(request)
    }

    fn stop_reading(&mut self, message: String, then: ReadFor) -> Step {
        if let ReadFor::Settle(batch) = then {
            for index in batch.indices {
                self.fates[index] = Fate::Unsettled;
            }
        }
        self.stop(message)
    }

    fn read_done(&mut self, held: Vec<Held>, then: ReadFor) -> Step {
        match then {
            ReadFor::Plan => {
                let mut existing = Existing::new();
                let key_name = self.import.key.map(|at| self.import.slots[at].name.clone());
                let is_items = matches!(self.import.target, Target::Items { .. });
                for one in held {
                    let key = match (self.import.key_role(), &key_name) {
                        (Some(Role::Id), _) => Some(one.id.clone()),
                        (Some(_), Some(_)) if is_items => one.source_id.clone(),
                        (Some(_), Some(name)) => {
                            one.values.get(name).filter(|v| !v.is_null()).map(key_text)
                        }
                        _ => None,
                    };
                    if let Some(key) = key {
                        existing.entry(key).or_default().push(one);
                    }
                }
                self.plan(existing)
            }
            ReadFor::Settle(batch) => self.settle(batch, held),
        }
    }

    fn plan(&mut self, existing: Existing) -> Step {
        self.classes = self.import.classify(&existing);
        self.preview = Some(self.import.preview(&self.classes));
        for index in 0..self.classes.len() {
            self.fates[index] = match &self.classes[index] {
                Class::New | Class::Changed(..) => Fate::Waiting,
                Class::Unchanged => Fate::Unchanged,
                Class::Refused(reasons) => Fate::Refused(reasons.clone()),
            };
            if matches!(self.classes[index], Class::New | Class::Changed(..)) {
                let send = self.send_for(index);
                if number::to_vec(&send.op).is_ok_and(|bytes| bytes.len() > self.byte_limit()) {
                    self.fates[index] = Fate::Refused(vec![Reason {
                        header: None,
                        column: None,
                        message: "The record is too large to send.".into(),
                    }]);
                } else {
                    self.sends[index] = Some(send);
                }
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

    fn send_for(&mut self, index: usize) -> Dispatch {
        let record = &self.import.records[index];
        let (id, held) = match &self.classes[index] {
            Class::Changed(held, _) => (held.id.clone(), Some(held.clone())),
            _ => (
                record.id.clone().unwrap_or_else(|| self.ids.next_id()),
                None,
            ),
        };
        let record = &self.import.records[index];
        let present: Map<String, Value> = record
            .values
            .iter()
            .filter(|(_, value)| !value.is_null())
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        let op = match (&self.import.target, &self.classes[index]) {
            (Target::Items { type_id, .. }, class) => {
                let mut entry = Map::new();
                entry.insert("id".into(), id.clone().into());
                entry.insert("type".into(), type_id.clone().into());
                let source_id_key = self.import.key_role() == Some(Role::Value);
                if held.is_none() || source_id_key {
                    entry.insert(
                        "source".into(),
                        format!("import:{}", self.import.name).into(),
                    );
                }
                if source_id_key && let Some(key) = &record.key {
                    entry.insert("source_id".into(), key.clone().into());
                }
                match (class, &held) {
                    (Class::Changed(_, changes), Some(held)) => {
                        let cleared = changes
                            .iter()
                            .any(|change| change.file.is_null() && change.field != "tags");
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
                                .filter(|change| change.field != "tags")
                                .map(|change| (change.field.clone(), change.file.clone()))
                                .collect();
                            entry.insert("properties".into(), Value::Object(changed));
                        }
                        let tags = record.tags.clone().unwrap_or_else(|| held.tags.clone());
                        entry.insert("tags".into(), tags.into());
                        if let Some(version) = held.version {
                            entry.insert("version".into(), version.into());
                        }
                    }
                    _ => {
                        entry.insert("properties".into(), Value::Object(present));
                        if let Some(tags) = &record.tags {
                            entry.insert("tags".into(), tags.clone().into());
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
        };
        Dispatch { id, op }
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
            let size = number::to_vec(&send.op).map_or(0, |written| written.len()) + 1;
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
        let ops: Vec<&Value> = batch
            .indices
            .iter()
            .filter_map(|index| self.sends[*index].as_ref().map(|send| &send.op))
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
                None,
            ),
        }
    }

    fn next_batch(&mut self) -> Step {
        let Some(batch) = self.queue.pop_front() else {
            return self.finish();
        };
        let request = self.batch_request(&batch);
        self.pending = Pending::Write { batch, tries: 0 };
        Step::Send(request)
    }

    fn written(&mut self, answer: Answer, batch: Batch, tries: u8) -> Step {
        match verdict(answer, tries) {
            Verdict::Ok(body) => self.landed(batch, &body),
            Verdict::Again(wait) if tries < MAX_TRIES => {
                let mut request = self.batch_request(&batch);
                request.delay_secs = wait;
                self.pending = Pending::Write { batch, tries: tries + 1 };
                Step::Send(request)
            }
            Verdict::Again(_) => {
                self.stop("Marfa kept asking the import to wait, so it stopped. Nothing in the last batch was written.".into())
            }
            Verdict::Unknown => self.begin_settle(batch),
            Verdict::Refused { status, code, message, details } => {
                self.refused(batch, status, &code, message, &details)
            }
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
        match at {
            Some(index)
                if rows
                    && (code == "row_changed"
                        || status == 400
                        || status == 404
                        || status == 409) =>
            {
                self.fates[index] = if code == "row_changed" {
                    Fate::Changed
                } else {
                    Fate::Failed(message)
                };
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

    fn landed(&mut self, batch: Batch, body: &Value) -> Step {
        let rows = matches!(self.import.target, Target::Rows { .. });
        let results = body.get("results").and_then(Value::as_array);
        let Some(results) = results.filter(|results| results.len() == batch.indices.len()) else {
            for index in &batch.indices {
                self.fates[*index] = Fate::Unsettled;
            }
            return self.stop("Marfa's answer did not match what was sent, so the last batch is not known to have been written.".into());
        };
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
                        if code == Some("version_conflict") {
                            Fate::Changed
                        } else {
                            Fate::Failed(
                                error
                                    .and_then(|e| e.get("message"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("Marfa refused the item.")
                                    .to_string(),
                            )
                        }
                    }
                }
            };
        }
        self.next_batch()
    }

    fn begin_settle(&mut self, batch: Batch) -> Step {
        let source = match &self.import.target {
            Target::Rows { item, table, .. } => Source::Rows {
                item: item.clone(),
                table: table.clone(),
            },
            _ => Source::Get {
                ids: batch
                    .indices
                    .iter()
                    .filter_map(|index| self.sends[*index].as_ref().map(|send| send.id.clone()))
                    .collect(),
            },
        };
        self.read_next(Reader::new(source), ReadFor::Settle(batch))
    }

    fn matches_file(&self, index: usize, now: &Held) -> bool {
        let record = &self.import.records[index];
        let values_match = record.values.iter().all(|(field, file)| {
            let current = now.values.get(field).unwrap_or(&Value::Null);
            self.import.same(field, current, file)
        });
        let tags_match = record.tags.as_ref().is_none_or(|tags| {
            let (mut a, mut b) = (now.tags.clone(), tags.clone());
            a.sort();
            b.sort();
            a == b
        });
        values_match && tags_match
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
            let current = now.values.get(&change.field).unwrap_or(&Value::Null);
            self.import.same(&change.field, current, &change.current)
        })
    }

    /// Reads settled what a batch with no answer did: each record is saved, not saved, or changed by someone else.
    fn settle(&mut self, batch: Batch, held: Vec<Held>) -> Step {
        let by_id: HashMap<&str, &Held> = held.iter().map(|one| (one.id.as_str(), one)).collect();
        let mut again = Vec::new();
        for &index in &batch.indices {
            let Some(send) = &self.sends[index] else {
                continue;
            };
            let now = by_id.get(send.id.as_str()).copied();
            let fate = match (&self.classes[index], now) {
                (Class::New, Some(now)) if self.matches_file(index, now) => Some(Fate::Created),
                (Class::New, Some(_)) => Some(Fate::Changed),
                (Class::Changed(..), Some(now)) if self.matches_file(index, now) => {
                    Some(Fate::Updated)
                }
                (Class::Changed(_, changes), Some(now)) if self.still_as_read(changes, now) => None,
                (Class::Changed(..), _) => Some(Fate::Changed),
                _ => None,
            };
            match fate {
                Some(fate) => self.fates[index] = fate,
                None => again.push(index),
            }
        }
        if again.is_empty() {
            return self.next_batch();
        }
        if batch.settles + 1 > MAX_SETTLES {
            for index in &again {
                self.fates[*index] = Fate::Failed(
                    "Marfa did not answer, and a read showed this record was not written.".into(),
                );
            }
            return self.stop("Marfa stopped answering, so the import stopped. A read showed the records left were not written.".into());
        }
        self.queue.push_front(Batch {
            indices: again,
            key: self.ids.next_id(),
            settles: batch.settles + 1,
        });
        self.next_batch()
    }

    fn finish(&mut self) -> Step {
        self.pending = Pending::Done;
        Step::Done(Box::new(self.report()))
    }

    fn stop(&mut self, message: String) -> Step {
        self.stopped = Some(message);
        self.queue.clear();
        self.finish()
    }

    /// What has happened so far, true at any moment, including when the driver gives up on the import.
    pub fn report(&self) -> Report {
        let mut report = Report {
            stopped: self.stopped.clone(),
            table: self.table.clone(),
            preview: self.preview.clone(),
            ..Report::default()
        };
        for (record, fate) in self.import.records.iter().zip(&self.fates) {
            let mark = |note: String| Mark {
                position: record.position,
                key: record.key.clone(),
                note,
            };
            match fate {
                Fate::Waiting => report.not_attempted += 1,
                Fate::Created => report.created += 1,
                Fate::Updated => report.updated += 1,
                Fate::Unchanged => report.unchanged += 1,
                Fate::Refused(reasons) => report.refused.push(Rejected {
                    position: record.position,
                    reasons: reasons.clone(),
                }),
                Fate::Changed => report.changed_since_preview.push(mark(
                    "It changed after the preview, so it was left as it is. Run the import again to see the difference.".into(),
                )),
                Fate::Failed(note) => report.failed.push(mark(note.clone())),
                Fate::Unsettled => report.unsettled.push(mark(
                    "No answer came, and Marfa could not be read to find out whether it was written. Check it before importing again.".into(),
                )),
            }
        }
        report
    }
}
