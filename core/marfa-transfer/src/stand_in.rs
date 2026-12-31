use std::collections::{BTreeMap, BTreeSet, HashMap};

use marfa_rules::filter::Literal;
use marfa_rules::number::{same_object, same_value};
use marfa_rules::rows::MAX_OPERATIONS;
use serde_json::{Map, Value, json};

use crate::import::same_time;
use crate::json::{report_json, report_of};
use crate::link::LINK_MARK;
use crate::read::values_in;
use crate::run::{Among, Answer, IdSource, Machine, Method, Report, Request, Step, outline};

#[derive(Clone)]
pub struct Row {
    pub id: String,
    pub values: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub id: String,
    pub edge_type: String,
    pub from: String,
    pub to: String,
    pub properties: Map<String, Value>,
    pub version: u64,
}

#[derive(Clone)]
pub struct Item {
    pub id: String,
    pub type_id: String,
    pub source: Option<String>,
    pub source_id: Option<String>,
    pub properties: Map<String, Value>,
    pub tags: Vec<String>,
    pub version: u64,
    pub state: String,
    pub occurred_at: String,
    history: BTreeMap<u64, (Map<String, Value>, String)>,
}

impl Item {
    pub fn new(
        id: &str,
        type_id: &str,
        source: Option<&str>,
        source_id: Option<&str>,
        properties: Map<String, Value>,
        tags: Vec<String>,
        version: u64,
    ) -> Item {
        Item {
            id: id.into(),
            type_id: type_id.into(),
            source: source.map(str::to_string),
            source_id: source_id.map(str::to_string),
            history: BTreeMap::from([(version, (properties.clone(), CREATED.into()))]),
            properties,
            tags,
            version,
            state: "active".into(),
            occurred_at: CREATED.into(),
        }
    }

    pub fn occurring(mut self, at: &str) -> Item {
        self.occurred_at = at.into();
        let version = self.version;
        self.history
            .insert(version, (self.properties.clone(), at.into()));
        self
    }

    pub fn retime(&mut self, at: &str) {
        self.occurred_at = at.into();
        self.version += 1;
        self.history
            .insert(self.version, (self.properties.clone(), at.into()));
    }

    pub fn edit(&mut self, field: &str, value: Value) {
        self.properties.insert(field.into(), value);
        self.version += 1;
        self.history.insert(
            self.version,
            (self.properties.clone(), self.occurred_at.clone()),
        );
    }
}

pub const CREATED: &str = "2026-10-03T09:30:00.000Z";

fn stored_time(entry: &Value) -> Option<String> {
    let at = entry["occurred_at"].as_str()?;
    Some(marfa_rules::time::epoch_ms(at).map_or_else(|| at.to_string(), marfa_rules::time::written))
}

pub enum Fault {
    LoseAfter,
    LoseBefore,
    TooLarge,
    // The answer is lost, and the write is done only after the next request is handled, as a request that was held up on its way lands late.
    LandLate,
    Status(u16, &'static str),
    Wait(u16, u64),
    InFlight(u64),
    Meddle(fn(&mut Server)),
    UnknownWritten,
    UnknownNotWritten,
}

// The most bytes a body may have, and whether a refusal says so.
#[derive(Clone, Copy)]
pub struct Sizes {
    pub bulk: usize,
    pub plain: usize,
    pub said: bool,
}

impl Sizes {
    pub fn of(bulk: usize, plain: usize) -> Sizes {
        Sizes {
            bulk,
            plain,
            said: true,
        }
    }
}

pub fn body_bytes(request: &Request) -> usize {
    let body = request.body.as_ref();
    body.map_or(0, |body| serde_json::to_vec(body).unwrap().len())
}

#[derive(Default)]
pub struct Server {
    pub rows: BTreeMap<String, Vec<Row>>,
    pub items: BTreeMap<String, Item>,
    pub edges: BTreeMap<String, Edge>,
    pub one_from: BTreeSet<String>,
    pub requests: Vec<Request>,
    pub faults: HashMap<usize, Fault>,
    pub page: usize,
    // The most values an answer to a read holds, in place of what its request allows.
    pub most_values: Option<usize>,
    pub always_unknown: bool,
    pub sizes: Option<Sizes>,
    unknown: Option<bool>,
    keyed: HashMap<String, usize>,
    replays: HashMap<String, Value>,
    late: Vec<Request>,
    batches: u64,
}

pub struct Counter(pub u64);

impl IdSource for Counter {
    fn next_id(&mut self) -> String {
        self.0 += 1;
        format!("01900000-0000-7000-8000-{:012x}", self.0)
    }
}

// What a server saves before each write, and what it reads back after a restart.
#[derive(Default)]
pub struct Kept {
    report: Value,
    records: BTreeMap<usize, Value>,
}

impl Kept {
    pub fn save(&mut self, machine: &mut Machine) {
        let progress = machine.progress();
        self.report = progress.report;
        for (index, said) in progress.records {
            match said {
                Some(said) => self.records.insert(index, said),
                None => self.records.remove(&index),
            };
        }
    }

    pub fn whole(&self) -> Value {
        let records = self.records.values().cloned().map(Some);
        report_of(self.report.clone(), records).unwrap()
    }
}

pub fn drive(machine: &mut Machine, server: &mut Server) -> Report {
    let step = machine.start();
    drive_on(machine, server, step)
}

pub fn drive_on(machine: &mut Machine, server: &mut Server, mut step: Step) -> Report {
    let mut kept = Kept::default();
    for _ in 0..100_000 {
        match step {
            Step::Done(report) => return *report,
            Step::Send(request) => {
                if !request.reads() {
                    kept.save(machine);
                    assert_eq!(
                        kept.whole(),
                        report_json(&machine.report(), true),
                        "what was saved in steps is not the report"
                    );
                }
                step = machine.feed(server.handle(&request));
            }
        }
    }
    panic!("the import never finished");
}

fn failure(status: u16, code: &str, details: Value) -> Answer {
    Answer::reply(
        status,
        json!({ "error": { "code": code, "message": format!("{code}."), "details": details } }),
    )
}

fn item_json(item: &Item) -> Value {
    let mut out = json!({
        "id": item.id,
        "type": item.type_id,
        "properties": item.properties,
        "version": item.version,
        "state": item.state,
        "occurred_at": item.occurred_at,
    });
    if let Some(source) = &item.source {
        out["source"] = json!(source);
    }
    if let Some(source_id) = &item.source_id {
        out["source_id"] = json!(source_id);
    }
    out
}

fn edge_json(edge: &Edge) -> Value {
    json!({
        "id": edge.id,
        "edge_type": edge.edge_type,
        "from_id": edge.from,
        "to_id": edge.to,
        "properties": edge.properties,
        "version": edge.version,
    })
}

pub fn holds(property: &Value, wanted: &Value, datetime: bool) -> bool {
    match (property, wanted) {
        (Value::Array(members), _) => members
            .iter()
            .any(|member| !member.is_array() && holds(member, wanted, datetime)),
        (Value::String(a), Value::String(b)) if datetime => same_time(a, b),
        _ => same_value(property, wanted),
    }
}

fn selects(among: &Among, item: &Item) -> bool {
    let wanted = |value: &Literal| match value {
        Literal::Text(text) => json!(text),
        Literal::Number(value) => json!(value),
        Literal::Bool(flag) => json!(flag),
        Literal::Relative(_) | Literal::Null => panic!("not a name: {value:?}"),
    };
    item.properties.get(&among.field).is_some_and(|held| {
        let mut values = among.values.iter();
        values.any(|value| holds(held, &wanted(value), true))
    })
}

fn metadata_json(item: &Item) -> Value {
    json!({ "item_id": item.id, "tags": item.tags })
}

fn query<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
    request
        .query
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

impl Server {
    pub fn new() -> Server {
        Server {
            page: 3,
            ..Server::default()
        }
    }

    pub fn posts(&self) -> Vec<&Request> {
        self.requests
            .iter()
            .filter(|request| !request.reads())
            .collect()
    }

    pub fn link(&mut self, id: &str, edge_type: &str, from: &str, to: &str, mark: Option<&str>) {
        let mut properties = Map::new();
        if let Some(mark) = mark {
            properties.insert(LINK_MARK.into(), mark.into());
        }
        self.edges.insert(
            id.into(),
            Edge {
                id: id.into(),
                edge_type: edge_type.into(),
                from: from.into(),
                to: to.into(),
                properties,
                version: 1,
            },
        );
    }

    pub fn links(&self) -> Vec<(&str, &str, &str)> {
        let mut links: Vec<(&str, &str, &str)> = self
            .edges
            .values()
            .map(|edge| {
                (
                    edge.from.as_str(),
                    edge.edge_type.as_str(),
                    edge.to.as_str(),
                )
            })
            .collect();
        links.sort();
        links
    }

    pub fn handle(&mut self, request: &Request) -> Answer {
        let landing = std::mem::take(&mut self.late);
        let answer = self.handle_now(request);
        for held in landing {
            self.route(&held);
        }
        answer
    }

    fn handle_now(&mut self, request: &Request) -> Answer {
        self.requests.push(request.clone());
        if let Some(key) = &request.idempotency_key {
            let first = *self
                .keyed
                .entry(key.clone())
                .or_insert(self.requests.len() - 1);
            assert_eq!(
                self.requests[first].body, request.body,
                "a key is never used for another request"
            );
        }
        match self.faults.remove(&self.requests.len()) {
            Some(Fault::LoseBefore) => return Answer::Lost,
            Some(Fault::TooLarge) => return Answer::TooLarge { outline: None },
            Some(Fault::LandLate) => {
                self.late.push(request.clone());
                return Answer::Lost;
            }
            Some(Fault::Status(status, code)) => return failure(status, code, Value::Null),
            Some(Fault::Wait(status, seconds)) => {
                return Answer::Reply {
                    bytes: 0,
                    status,
                    body: json!({ "error": { "code": "rate_limited", "message": "Wait." } }),
                    retry_after: Some(seconds),
                };
            }
            Some(Fault::InFlight(seconds)) => {
                return Answer::Reply {
                    bytes: 0,
                    status: 409,
                    body: json!({ "error": { "code": "idempotency_key_in_flight", "message": "In flight." } }),
                    retry_after: Some(seconds),
                };
            }
            Some(Fault::Meddle(change)) => change(self),
            Some(Fault::UnknownWritten) => self.unknown = Some(true),
            Some(Fault::UnknownNotWritten) => self.unknown = Some(false),
            Some(Fault::LoseAfter) => {
                self.route(request);
                return Answer::Lost;
            }
            None => {}
        }
        let answer = self.route(request);
        if let (Some(most), Answer::Reply { body, .. }) = (self.most_values, &answer)
            && request.reads()
        {
            let bytes = serde_json::to_vec(body).unwrap();
            if values_in(&bytes) > most {
                return Answer::TooLarge {
                    outline: outline(
                        &bytes,
                        request.among.as_ref().map(|among| among.field.as_str()),
                    ),
                };
            }
        }
        answer
    }

    fn oversize(&self, request: &Request) -> Option<Answer> {
        let sizes = self.sizes?;
        let (most, setting) = match request.path.as_str() {
            "/items/bulk" => (sizes.bulk, "max_bulk_request_bytes"),
            _ => (sizes.plain, "max_request_bytes"),
        };
        (body_bytes(request) > most).then(|| {
            let details = match sizes.said {
                true => json!({ "limit_bytes": most, "setting": setting }),
                false => Value::Null,
            };
            failure(413, "request_too_large", details)
        })
    }

    fn route(&mut self, request: &Request) -> Answer {
        if let Some(refused) = self.oversize(request) {
            return refused;
        }
        let path: Vec<&str> = request.path.split('/').skip(1).collect();
        let body = request.body.clone().unwrap_or(Value::Null);
        if let Some(key) = &request.idempotency_key
            && let Some(saved) = self.replays.get(key)
        {
            return Answer::reply(200, saved.clone());
        }
        let answer = match (request.method, path.as_slice()) {
            (Method::Get, ["items", item, "tables", table, "rows"]) => {
                self.list_rows(&format!("{item}/{table}"), request)
            }
            (Method::Post, ["items", item, "tables", table, "rows"]) => {
                assert!(
                    serde_json::to_vec(&body).unwrap().len() <= 1024 * 1024,
                    "a row batch is over the body limit"
                );
                self.write_rows(&format!("{item}/{table}"), &body)
            }
            (Method::Post, ["items"]) => self.create_item(&body),
            (Method::Post, ["items", "bulk"]) => {
                return self.bulk(&body, request.idempotency_key.as_deref());
            }
            (Method::Post, ["items", "titles"]) => self.titles(&body),
            (Method::Post, ["items", "lookup"]) => self.lookup(&body),
            (Method::Get, ["items", id, "edges"]) => self.item_edges(id, request),
            (Method::Post, ["edges", "bulk"]) => {
                assert!(
                    serde_json::to_vec(&body).unwrap().len() <= 1024 * 1024,
                    "an edge page is over the body limit"
                );
                self.bulk_edges(&body)
            }
            (Method::Patch, ["edges", id]) => self.move_edge(id, &body),
            (Method::Delete, ["edges", id]) => self.delete_edge(id, request),
            (Method::Post, ["items", "bulk-get"]) => self.bulk_get(&body),
            (Method::Get, ["items"]) => self.list_items(request),
            (Method::Get, ["items", id]) => match self.items.get(*id) {
                Some(item) => Answer::reply(
                    200,
                    json!({ "item": item_json(item), "metadata": metadata_json(item) }),
                ),
                None => failure(404, "not_found", Value::Null),
            },
            other => panic!("the import sent a request the API does not have: {other:?}"),
        };
        if let (
            Some(key),
            Answer::Reply {
                status: 200 | 201,
                body,
                ..
            },
        ) = (&request.idempotency_key, &answer)
        {
            self.replays.insert(key.clone(), body.clone());
        }
        answer
    }

    fn list_rows(&self, key: &str, request: &Request) -> Answer {
        let rows = self.rows.get(key).cloned().unwrap_or_default();
        let from: usize = query(request, "cursor").map_or(0, |cursor| cursor.parse().unwrap());
        let size = query(request, "limit")
            .map_or(100, |limit| limit.parse().unwrap())
            .min(self.page);
        let end = (from + size).min(rows.len());
        let data: Vec<Value> = rows[from..end]
            .iter()
            .map(|row| json!({ "id": row.id, "values": row.values, "updated_at": "2026-01-01T00:00:00Z" }))
            .collect();
        Answer::reply(
            200,
            json!({ "data": data, "next_cursor": (end < rows.len()).then(|| end.to_string()) }),
        )
    }

    fn write_rows(&mut self, key: &str, body: &Value) -> Answer {
        let operations = body["operations"].as_array().unwrap();
        assert!(
            operations.len() <= MAX_OPERATIONS,
            "a row batch is over the operation limit"
        );
        let mut staged = self.rows.get(key).cloned().unwrap_or_default();
        let mut results = Vec::new();
        for (at, op) in operations.iter().enumerate() {
            let id = op["id"].as_str().unwrap();
            let values = op["values"].as_object().cloned().unwrap_or_default();
            let found = staged.iter().position(|row| row.id == id);
            let outcome = match (op["op"].as_str().unwrap(), found) {
                ("put", None) => {
                    staged.push(Row {
                        id: id.into(),
                        values,
                    });
                    "created"
                }
                ("put", Some(row)) if same_object(&staged[row].values, &values) => "unchanged",
                ("put", Some(row)) => {
                    staged[row].values = values;
                    "replaced"
                }
                ("patch", None) => {
                    return failure(404, "row_not_found", json!({ "operation": at }));
                }
                ("patch", Some(row)) => {
                    if let Some(expect) = op["expect"].as_object() {
                        for (column, wanted) in expect {
                            if !same_value(
                                staged[row].values.get(column).unwrap_or(&Value::Null),
                                wanted,
                            ) {
                                return failure(409, "row_changed", json!({ "operation": at }));
                            }
                        }
                    }
                    for (column, value) in values {
                        if value.is_null() {
                            staged[row].values.remove(&column);
                        } else {
                            staged[row].values.insert(column, value);
                        }
                    }
                    "patched"
                }
                other => panic!("an operation the API does not have: {other:?}"),
            };
            results.push(json!({ "id": id, "outcome": outcome }));
        }
        self.rows.insert(key.into(), staged);
        self.batches += 1;
        Answer::reply(
            200,
            json!({ "batch": format!("batch-{}", self.batches), "last_activity_at": "2026-01-01T00:00:00Z", "results": results }),
        )
    }

    fn create_item(&mut self, body: &Value) -> Answer {
        let id = body["id"].as_str().unwrap().to_string();
        self.items.insert(
            id.clone(),
            Item::new(
                &id,
                body["type"].as_str().unwrap(),
                None,
                None,
                body["properties"].as_object().cloned().unwrap_or_default(),
                Vec::new(),
                1,
            ),
        );
        let made = &self.items[&id];
        Answer::reply(
            201,
            json!({ "item": item_json(made), "metadata": metadata_json(made) }),
        )
    }

    fn by_key(&self, entry: &Value) -> Option<String> {
        let (source, source_id) = (entry["source"].as_str()?, entry["source_id"].as_str()?);
        self.items
            .values()
            .find(|item| {
                item.source.as_deref() == Some(source)
                    && item.source_id.as_deref() == Some(source_id)
            })
            .map(|item| item.id.clone())
    }

    fn by_id(&self, entry: &Value) -> Option<String> {
        let id = entry["id"].as_str()?;
        self.items.contains_key(id).then(|| id.to_string())
    }

    fn read_json(&self, item: &Item, edges: bool) -> Value {
        let mut out = item_json(item);
        if edges {
            out["edges"] = self.blocks(&item.id);
        }
        out
    }

    fn blocks(&self, item: &str) -> Value {
        let mut blocks: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
        for edge in self.edges.values().filter(|edge| edge.from == item) {
            blocks
                .entry(&edge.edge_type)
                .or_default()
                .push(edge_json(edge));
        }
        Value::Object(
            blocks
                .into_iter()
                .map(|(edge_type, data)| {
                    let next = (data.len() > self.page).then(|| self.page.to_string());
                    let data: Vec<Value> = data.into_iter().take(self.page).collect();
                    (
                        edge_type.to_string(),
                        json!({ "data": data, "next_cursor": next }),
                    )
                })
                .collect(),
        )
    }

    fn item_edges(&self, item: &str, request: &Request) -> Answer {
        let wanted = query(request, "edge_type");
        let all: Vec<Value> = self
            .edges
            .values()
            .filter(|edge| edge.from == item && wanted == Some(edge.edge_type.as_str()))
            .map(edge_json)
            .collect();
        let from: usize = query(request, "cursor").map_or(0, |cursor| cursor.parse().unwrap());
        let end = (from + self.page).min(all.len());
        Answer::reply(
            200,
            json!({ "data": all[from..end], "next_cursor": (end < all.len()).then(|| end.to_string()) }),
        )
    }

    fn titles(&self, body: &Value) -> Answer {
        let data: Vec<Value> = body["names"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| {
                let wanted = name.as_str().unwrap().trim().to_lowercase();
                let items: Vec<Value> = self
                    .items
                    .values()
                    .filter(|item| item.state != "trashed")
                    .filter(|item| {
                        let title = item
                            .properties
                            .get("title")
                            .or_else(|| item.properties.get("name"));
                        title
                            .and_then(Value::as_str)
                            .is_some_and(|title| title.trim().to_lowercase() == wanted)
                    })
                    .map(|item| json!({ "id": item.id, "type": item.type_id }))
                    .collect();
                json!({ "name": name, "items": items, "more": false })
            })
            .collect();
        Answer::reply(200, json!({ "data": data }))
    }

    fn lookup(&self, body: &Value) -> Answer {
        let source = body["source"].as_str().unwrap();
        let data: Vec<Value> = body["source_ids"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|key| {
                self.items.values().find(|item| {
                    item.source.as_deref() == Some(source)
                        && item.source_id.as_deref() == key.as_str()
                })
            })
            .map(item_json)
            .collect();
        Answer::reply(200, json!({ "data": data, "tombstones": [] }))
    }

    fn bulk_edges(&mut self, body: &Value) -> Answer {
        assert_eq!(body["mode"], json!("create_only"));
        assert_eq!(body["atomic"], json!(false));
        let results: Vec<Value> = body["edges"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let field = |name: &str| entry[name].as_str().unwrap().to_string();
                let (id, edge_type) = (field("id"), field("edge_type"));
                let (from, to) = (field("from_id"), field("to_id"));
                if let Some(held) = self.edges.values().find(|edge| {
                    edge.from == from && edge.to == to && edge.edge_type == edge_type
                }) {
                    return json!({ "index": index, "outcome": "skipped", "id": held.id, "reason": "duplicate_edge" });
                }
                let full = self.one_from.contains(&edge_type)
                    && self
                        .edges
                        .values()
                        .any(|edge| edge.from == from && edge.edge_type == edge_type);
                if full || !self.items.contains_key(&to) {
                    let code = if full { "edge_constraint_violation" } else { "item_not_found" };
                    return json!({ "index": index, "outcome": "errored", "error": { "code": code, "message": format!("{code}.") } });
                }
                self.edges.insert(
                    id.clone(),
                    Edge {
                        id: id.clone(),
                        edge_type,
                        from,
                        to,
                        properties: entry["properties"].as_object().cloned().unwrap_or_default(),
                        version: 1,
                    },
                );
                json!({ "index": index, "outcome": "created", "id": id })
            })
            .collect();
        Answer::reply(200, json!({ "results": results }))
    }

    fn delete_edge(&mut self, id: &str, request: &Request) -> Answer {
        let Some(edge) = self.edges.get(id) else {
            return failure(404, "edge_not_found", Value::Null);
        };
        if query(request, "version").is_some_and(|version| version != edge.version.to_string()) {
            return failure(409, "version_conflict", Value::Null);
        }
        self.edges.remove(id);
        Answer::reply(200, json!({ "ok": true }))
    }

    fn move_edge(&mut self, id: &str, body: &Value) -> Answer {
        let Some(edge) = self.edges.get_mut(id) else {
            return failure(404, "edge_not_found", Value::Null);
        };
        if body["version"].as_u64() != Some(edge.version) {
            return failure(409, "version_conflict", Value::Null);
        }
        edge.to = body["to_id"].as_str().unwrap().into();
        edge.version += 1;
        Answer::reply(200, json!({ "edge": edge_json(edge) }))
    }

    // With an `Idempotency-Key`, a page is kept as written; one whose commit failed keeps nothing.
    fn bulk(&mut self, body: &Value, key: Option<&str>) -> Answer {
        assert_eq!(
            body["atomic"],
            json!(false),
            "a page of items is not all or nothing"
        );
        let unknown = self.unknown.take().or(self.always_unknown.then_some(false));
        let mut results = Vec::new();
        let mut kept = Vec::new();
        for (index, entry) in body["items"].as_array().unwrap().iter().enumerate() {
            let mut result = self.bulk_entry(index, entry, unknown != Some(false));
            kept.push(result.clone());
            let wrote = matches!(result["outcome"].as_str(), Some("created" | "updated"));
            if unknown.is_some() && wrote {
                result = json!({
                    "index": index, "outcome": "errored",
                    "error": {
                        "code": "internal_error", "message": "The write could not be confirmed.",
                        "details": { "write_outcome": "unknown" },
                    },
                });
            }
            results.push(result);
        }
        if let Some(key) = key
            && unknown != Some(false)
        {
            self.replays
                .insert(key.to_string(), json!({ "results": kept }));
        }
        Answer::reply(200, json!({ "results": results }))
    }

    fn bulk_entry(&mut self, index: usize, entry: &Value, write: bool) -> Value {
        let properties = entry["properties"].as_object().cloned().unwrap_or_default();
        let tags: Option<Vec<String>> = entry["tags"].as_array().map(|tags| {
            tags.iter()
                .map(|tag| tag.as_str().unwrap().into())
                .collect()
        });
        let refuse = |id: Option<&str>, code: &str, details: Value| {
            let mut out = json!({
                "index": index, "outcome": "errored",
                "error": { "code": code, "message": format!("{code}."), "details": details },
            });
            if let Some(id) = id {
                out["id"] = json!(id);
            }
            out
        };
        // `items/source-import-name` and `items/source-import-type`: an import source is
        // `import:<type>/<name>`, and only an entry of that type may name it.
        if let Some(source) = entry["source"].as_str()
            && source.to_ascii_lowercase().starts_with("import:")
        {
            let kind = entry["type"].as_str().unwrap_or_default();
            let named = source
                .strip_prefix("import:")
                .and_then(|rest| rest.split_once('/'));
            let well_formed = named.is_some_and(|(_, name)| {
                (1..=64).contains(&name.len())
                    && name.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"._-".contains(&byte)
                    })
            });
            if !well_formed || named.is_some_and(|(of, _)| of != kind) {
                return refuse(None, "validation_error", json!({ "field": "source" }));
            }
        }
        let version = entry["version"].as_u64();
        let (key, named) = (self.by_key(entry), self.by_id(entry));
        // `items/bulk-version-other-item`: a version is the version of the item the id names.
        if version.is_some_and(|version| version != 0)
            && let (Some(by_key), Some(by_id)) = (&key, &named)
            && by_key != by_id
        {
            return refuse(
                None,
                "validation_error",
                json!({ "field": "id", "requested_id": by_id, "existing_id": by_key }),
            );
        }
        let read_tags: Option<Vec<String>> = entry["read_tags"].as_array().map(|tags| {
            tags.iter()
                .map(|tag| tag.as_str().unwrap().into())
                .collect()
        });
        let same_tags = |held: &[String]| {
            read_tags.as_ref().is_none_or(|read| {
                let mut read = read.clone();
                let mut held = held.to_vec();
                read.sort();
                read.dedup();
                held.sort();
                held.dedup();
                read == held
            })
        };
        let Some(id) = key.or(named) else {
            // `items/bulk-version-missing`: a version other than 0 names an item that is not there.
            if version.is_some_and(|version| version != 0) {
                return refuse(None, "item_not_found", Value::Null);
            }
            // `items/bulk-read-tags-stale`: an item that is made holds no tags to have read.
            if !same_tags(&[]) {
                return refuse(None, "version_conflict", Value::Null);
            }
            let id = entry["id"].as_str().unwrap().to_string();
            if write {
                self.items.insert(
                    id.clone(),
                    Item::new(
                        &id,
                        entry["type"].as_str().unwrap(),
                        entry["source"].as_str(),
                        entry["source_id"].as_str(),
                        properties,
                        tags.unwrap_or_default(),
                        1,
                    )
                    .occurring(&stored_time(entry).unwrap_or_else(|| CREATED.into())),
                );
            }
            return json!({ "index": index, "outcome": "created", "id": id });
        };
        let item = self.items.get_mut(&id).unwrap();
        if item.state == "trashed" {
            return json!({ "index": index, "outcome": "skipped", "id": id, "reason": "trashed" });
        }
        let replace = entry["properties_mode"] == json!("replace");
        let same = |a: Option<&Value>, b: Option<&Value>| match (a, b) {
            (Some(a), Some(b)) => same_value(a, b),
            (a, b) => a == b,
        };
        let wanted_time = stored_time(entry);
        // `versions/bulk-merge`: a stale write is judged against the version it read. A field
        // collides when it is sent at another value than that and the item moved off it since
        // (`versions/collision-same-value`); one sent back as read changes nothing
        // (`versions/collision-echo`, `versions/collision-echo-kept`).
        let (next, next_time) = if let Some(read) = version {
            // `versions/bulk-ancestor-none`: version 0 and a version no snapshot covers have no ancestor.
            let Some((base, base_time)) = item.history.get(&read) else {
                return refuse(Some(&id), "ancestor_unavailable", Value::Null);
            };
            let changes = |name: &String| !same(properties.get(name), base.get(name));
            let moved = |name: &String| !same(item.properties.get(name), base.get(name));
            let sent = properties.keys().filter(|name| changes(name));
            // `versions/merge-replace-keeps-added`: a replace clears only what the writer read.
            let cleared = base
                .keys()
                .filter(|name| replace && !properties.contains_key(*name))
                .filter(|name| item.properties.contains_key(*name));
            if sent.clone().chain(cleared.clone()).any(moved) {
                return refuse(Some(&id), "version_conflict", Value::Null);
            }
            // `versions/bulk-merge`: the own time is judged as a property is.
            let time_sent = wanted_time.as_ref().filter(|wanted| *wanted != base_time);
            if time_sent.is_some() && item.occurred_at != *base_time {
                return refuse(Some(&id), "version_conflict", Value::Null);
            }
            let mut next = item.properties.clone();
            for name in sent {
                next.insert(name.clone(), properties[name].clone());
            }
            for name in cleared {
                next.remove(name);
            }
            let next_time = time_sent.unwrap_or(&item.occurred_at).clone();
            (next, next_time)
        } else {
            let mut next = if replace {
                Map::new()
            } else {
                item.properties.clone()
            };
            next.extend(properties);
            (
                next,
                wanted_time.unwrap_or_else(|| item.occurred_at.clone()),
            )
        };
        if !same_tags(&item.tags) {
            return refuse(Some(&id), "version_conflict", Value::Null);
        }
        let next_tags = tags.unwrap_or_else(|| item.tags.clone());
        if same_object(&next, &item.properties)
            && next_tags == item.tags
            && next_time == item.occurred_at
        {
            return json!({ "index": index, "outcome": "skipped", "id": id, "reason": "unchanged" });
        }
        if write {
            item.properties = next;
            item.tags = next_tags;
            item.occurred_at = next_time;
            item.version += 1;
            item.history.insert(
                item.version,
                (item.properties.clone(), item.occurred_at.clone()),
            );
        }
        json!({ "index": index, "outcome": "updated", "id": id })
    }

    fn bulk_get(&self, body: &Value) -> Answer {
        let found: Vec<&Item> = body["ids"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|id| self.items.get(id.as_str().unwrap()))
            .filter(|item| item.state != "trashed")
            .collect();
        let edges = body["include"]
            .as_array()
            .is_some_and(|include| include.contains(&json!("edges")));
        Answer::reply(
            200,
            json!({
                "data": found.iter().map(|item| self.read_json(item, edges)).collect::<Vec<_>>(),
                "metadata": found.iter().map(|item| metadata_json(item)).collect::<Vec<_>>(),
            }),
        )
    }

    fn list_items(&self, request: &Request) -> Answer {
        let source = query(request, "source");
        let kind = query(request, "type");
        let state = query(request, "state").unwrap_or("active");
        let all: Vec<&Item> = self
            .items
            .values()
            .filter(|item| state == "any" || state.split(',').any(|wanted| wanted == item.state))
            .filter(|item| source.is_none_or(|wanted| item.source.as_deref() == Some(wanted)))
            .filter(|item| kind.is_none_or(|wanted| item.type_id == wanted))
            .filter(|item| {
                let among = request.among.as_ref();
                among.is_none_or(|among| selects(among, item))
            })
            .collect();
        let from: usize = query(request, "cursor").map_or(0, |cursor| cursor.parse().unwrap());
        let size = query(request, "limit")
            .map_or(self.page, |limit| limit.parse().unwrap())
            .min(self.page);
        let end = (from + size).min(all.len());
        let include = |wanted: &str| {
            query(request, "include").is_some_and(|include| include.contains(wanted))
        };
        let (with_metadata, edges) = (include("metadata"), include("edges"));
        let data: Vec<Value> = all[from..end]
            .iter()
            .map(|item| {
                if with_metadata {
                    json!({ "item": self.read_json(item, edges), "metadata": metadata_json(item) })
                } else {
                    self.read_json(item, edges)
                }
            })
            .collect();
        Answer::reply(
            200,
            json!({ "data": data, "next_cursor": (end < all.len()).then(|| end.to_string()) }),
        )
    }
}
