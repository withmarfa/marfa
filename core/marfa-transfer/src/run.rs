//! The import as steps: it says what to send and takes what came back, and does no I/O of its own.

use std::collections::{HashMap, HashSet, VecDeque};

use marfa_rules::number;
use marfa_rules::rows::MAX_OPERATIONS;
use marfa_rules::schema::{OWN_COLUMNS, OWN_TABLE, OWN_TABLE_TYPE};
use serde_json::{Map, Value, json};

use crate::import::{Change, Class, Existing, Held, Import, Key, Preview, Reason, same_time};
use crate::sheet::Position;
use crate::target::Target;

/// The most bytes a batch of row operations is sent in, under the 1 MiB the server's body limit allows.
pub const MAX_ROW_BATCH_BYTES: usize = 900 * 1024;
/// The most entries and bytes an item page is sent in.
pub const MAX_ITEM_PAGE: usize = 5000;
pub const MAX_ITEM_PAGE_BYTES: usize = 15 * 1024 * 1024;
const MAX_TRIES: u8 = 4;
/// The longest the import waits because Marfa asked it to, in seconds.
const MAX_WAIT_SECS: u64 = 300;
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
    pub reasons: Vec<Reason>,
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
    /// Records written whose answer was lost, for which no batch or version was kept.
    pub unrecorded: usize,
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
    /// Changed after the preview, with what to tell about it.
    Changed(&'static str),
    Failed(String),
    Unsettled(&'static str),
}

const EDITED: &str = "It changed after the preview, so it was left as it is. Run the import again to see the difference.";
const TAKEN: &str = "Another item took its key after the preview, so nothing was written. Run the import again to see the difference.";
const GONE: &str = "It was removed, or its key now belongs to another item, since the preview, so nothing was written. Run the import again to see the difference.";

const NO_ANSWER: &str = "No answer came, and Marfa could not be read to find out whether it was written. Check it before importing again.";
const IN_FLIGHT: &str = "The request that carried it had no answer yet when the import was cut off, so it may or may not have been saved. Check it before importing again.";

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
    /// Whether an earlier send with this key may still be saved, so that a read showing it unwritten does not prove it never will be.
    maybe: bool,
}

enum Source {
    Rows { item: String, table: String },
    List { source: String, type_id: String },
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
            Source::List { source, type_id } => {
                let mut query = vec![
                    ("source".to_string(), source.clone()),
                    ("type".to_string(), type_id.clone()),
                    ("state".to_string(), "any".to_string()),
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
                        state: None,
                        occurred_at: None,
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
        state: item
            .get("state")
            .and_then(Value::as_str)
            .map(str::to_string),
        occurred_at: item
            .get("occurred_at")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

enum ReadFor {
    Plan,
    /// The items the file's id cells name, read after the items the key finds.
    Named(Existing),
    /// What a batch with no answer did.
    Settle(Batch),
    /// Which rows of a refused batch changed since they were read.
    Recheck(Batch),
    /// The versions of the items the import changed.
    Versions,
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
        reader: Reader,
        then: ReadFor,
    },
    /// `maybe` is true once an earlier send with this key may still be saved.
    Write {
        batch: Batch,
        tries: u8,
        maybe: bool,
    },
    Done,
}

/// What an answer means for a request.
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
    unrecorded: usize,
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
            outstanding: None,
            started: false,
            preview: None,
            table: None,
            maybe_table: None,
            stopped: None,
            row_batches: Vec::new(),
            made: vec![None; count],
            after: vec![None; count],
            unrecorded: 0,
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
            keep @ Pending::Read {
                then: ReadFor::Settle(_),
                ..
            } => keep,
            _ => Pending::Idle,
        };
        // What was sent and has no answer stays unsettled in every report after this one.
        for index in self.in_flight() {
            if self.fates[index] == Fate::Waiting {
                self.fates[index] = Fate::Unsettled(IN_FLIGHT);
            }
        }
        self.halt(message);
        let report = self.report();
        self.pending = Pending::Done;
        report
    }

    /// The records of the request still waiting for its answer.
    fn in_flight(&self) -> Vec<usize> {
        match &self.pending {
            Pending::Write { batch, .. }
            | Pending::Read {
                then: ReadFor::Settle(batch),
                ..
            } => batch.indices.clone(),
            _ => Vec::new(),
        }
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
        let step = match std::mem::replace(&mut self.pending, Pending::Idle) {
            Pending::Make {
                id,
                key,
                tries,
                maybe,
            } => self.made(answer, id, key, tries, maybe),
            Pending::SettleMake { id, key, tries } => self.made_settled(answer, id, key, tries),
            Pending::Read { reader, then } => self.read(answer, reader, then),
            Pending::Write {
                batch,
                tries,
                maybe,
            } => self.written(answer, batch, tries, maybe),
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
        self.pending = Pending::Read { reader, then };
        Step::Send(request)
    }

    fn stop_reading(&mut self, message: String, then: ReadFor) -> Step {
        match then {
            ReadFor::Settle(batch) => {
                for index in batch.indices {
                    self.fates[index] = Fate::Unsettled(NO_ANSWER);
                }
            }
            ReadFor::Versions => return self.finish(),
            ReadFor::Plan | ReadFor::Named(_) | ReadFor::Recheck(_) => {}
        }
        self.halt(message);
        self.finish()
    }

    fn read_done(&mut self, held: Vec<Held>, then: ReadFor) -> Step {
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
                    return self.plan(existing);
                }
                self.read_next(
                    Reader::new(Source::Get { ids: unseen }),
                    ReadFor::Named(existing),
                )
            }
            ReadFor::Named(mut existing) => {
                existing.ids.extend(held.into_iter().map(|one| one.id));
                self.plan(existing)
            }
            ReadFor::Settle(batch) => self.settle(batch, held),
            ReadFor::Recheck(batch) => self.recheck(batch, held),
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
        self.classes = self.import.classify(&existing, self.fresh);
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
        let (id, held) = match (&self.classes[index], self.import.key) {
            (Class::Changed(held, _), _) => (held.id.clone(), Some(held.clone())),
            (_, Some(Key::Id { .. })) if record.key.is_some() => {
                (record.key.clone().unwrap_or_default(), None)
            }
            _ => (self.ids.next_id(), None),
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
                    maybe: false,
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
                maybe: false,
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
            return self.drained();
        };
        let request = self.batch_request(&batch);
        let maybe = batch.maybe;
        self.pending = Pending::Write {
            batch,
            tries: 0,
            maybe,
        };
        Step::Send(request)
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
        match verdict(answer, tries) {
            Verdict::Ok(body) => self.landed(batch, &body),
            Verdict::Again(wait) if tries < MAX_TRIES => {
                let mut request = self.batch_request(&batch);
                request.delay_secs = wait;
                self.pending = Pending::Write { batch, tries: tries + 1, maybe };
                Step::Send(request)
            }
            // An earlier send with this key may still be saved, so a wait that never ends is settled by reading.
            Verdict::Again(_) if maybe => self.begin_settle(batch),
            Verdict::Again(_) => {
                self.stop("Marfa kept asking the import to wait, so it stopped. Nothing in the last batch was written.".into())
            }
            Verdict::InFlight(wait) if tries < MAX_TRIES => {
                let mut request = self.batch_request(&batch);
                request.delay_secs = wait;
                self.pending = Pending::Write { batch, tries: tries + 1, maybe: true };
                Step::Send(request)
            }
            // An earlier send with the key may still be saved, so what the table holds says what was.
            Verdict::InFlight(_) | Verdict::InFlightLater(_) => self.begin_settle(batch),
            Verdict::Later(_) if maybe => self.begin_settle(batch),
            Verdict::Later(asked) => self.stop(format!(
                "{} Nothing in the last batch was written.",
                too_long(asked)
            )),
            Verdict::Unknown => self.begin_settle(batch),
            // A refusal of the retry says nothing of the send before it, which may have been saved: the table says what was.
            Verdict::Refused { .. } if maybe => self.begin_settle(batch),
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
                        maybe: false,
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
                maybe: false,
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
                        let lost = error
                            .and_then(|e| e.get("details"))
                            .and_then(|d| d.get("write_outcome"))
                            .and_then(Value::as_str)
                            == Some("unknown");
                        if lost {
                            unknown.push(*index);
                            Fate::Waiting
                        } else if let Some(note) = self.changed_since(*index, code, error) {
                            Fate::Changed(note)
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
            if !rows && self.fates[*index] == Fate::Created {
                self.made[*index] = result
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| self.sends[*index].as_ref().map(|send| send.id.clone()));
            }
        }
        if !unknown.is_empty() {
            let key = self.ids.next_id();
            return self.begin_settle(Batch {
                indices: unknown,
                key,
                settles: batch.settles + 1,
                maybe: false,
            });
        }
        self.next_batch()
    }

    /// What an item entry's refusal says about the world since the preview, where it says it changed.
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
        let time_matches = record.occurred_at.as_ref().is_none_or(|file| {
            now.occurred_at
                .as_deref()
                .is_some_and(|current| same_time(current, file))
        });
        values_match && tags_match && time_matches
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

    /// Reads settled what a batch with no answer did: each record is saved, not saved, or changed by someone else.
    fn settle(&mut self, batch: Batch, held: Vec<Held>) -> Step {
        let by_id: HashMap<&str, &Held> = held.iter().map(|one| (one.id.as_str(), one)).collect();
        let rows = matches!(self.import.target, Target::Rows { .. });
        let mut again = Vec::new();
        for &index in &batch.indices {
            let Some(send) = &self.sends[index] else {
                continue;
            };
            let now = by_id.get(send.id.as_str()).copied();
            let fate = match (&self.classes[index], now) {
                (Class::New, Some(now)) if self.matches_file(index, now) => Some(Fate::Created),
                (Class::New, Some(_)) => Some(Fate::Changed(TAKEN)),
                (Class::Changed(..), Some(now)) if self.matches_file(index, now) => {
                    Some(Fate::Updated)
                }
                (Class::Changed(_, changes), Some(now)) if self.still_as_read(changes, now) => None,
                (Class::Changed(..), Some(_)) => Some(Fate::Changed(EDITED)),
                (Class::Changed(..), None) => Some(Fate::Changed(GONE)),
                _ => None,
            };
            match fate {
                Some(fate) => {
                    if matches!(fate, Fate::Created | Fate::Updated) {
                        self.unrecorded += usize::from(rows);
                    }
                    if !rows && fate == Fate::Created {
                        self.made[index] = Some(send.id.clone());
                    }
                    self.fates[index] = fate;
                }
                None => again.push(index),
            }
        }
        if again.is_empty() {
            return self.next_batch();
        }
        if batch.settles + 1 > MAX_SETTLES {
            for index in &again {
                self.fates[*index] = Fate::Unsettled(NO_ANSWER);
            }
            return self.stop("Marfa could not confirm the writes, so the import stopped. The reads showed the records left were not written yet, and a write sent earlier may still be saved.".into());
        }
        // The same records go again in the same body under the same key, so a send that lands late and this one are one write. A smaller set is a different body, which the key would refuse.
        let key = if again == batch.indices {
            batch.key
        } else {
            self.ids.next_id()
        };
        self.queue.push_front(Batch {
            indices: again,
            key,
            settles: batch.settles + 1,
            maybe: true,
        });
        self.next_batch()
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
        let mut report = Report {
            stopped: self.stopped.clone(),
            table: self.table.clone(),
            table_maybe: self.maybe_table.clone(),
            preview: self.preview.clone(),
            ..Report::default()
        };
        if let Pending::Make { id, .. } | Pending::SettleMake { id, .. } = &self.pending {
            report.table_maybe = Some(id.clone());
            report.stopped.get_or_insert_with(|| {
                format!("The import was cut off while the table with id {id} was being made, so it may or may not exist.")
            });
        }
        let in_flight: HashSet<usize> = self.in_flight().into_iter().collect();
        for (index, (record, fate)) in self.import.records.iter().zip(&self.fates).enumerate() {
            let mark = |note: String| Mark {
                position: record.position,
                key: record.key.clone(),
                note,
            };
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
                    if let Some(Class::Changed(before, _)) = self.classes.get(index)
                        && matches!(self.import.target, Target::Items { .. })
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
        report.undo.unrecorded = self.unrecorded;
        report
    }
}
