//! A small stand-in for the parts of Marfa's API an import calls, with faults on chosen requests.

use std::collections::{BTreeMap, HashMap};

use marfa_rules::rows::MAX_OPERATIONS;
use serde_json::{Map, Value, json};

use crate::{Answer, IdSource, Machine, Method, Report, Request, Step};

#[derive(Clone)]
pub struct Row {
    pub id: String,
    pub values: Map<String, Value>,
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
}

pub enum Fault {
    /// The write is done and the answer is lost.
    LoseAfter,
    /// The answer is lost and nothing was done.
    LoseBefore,
    Status(u16, &'static str),
    /// Someone else changes the server just before this request is handled.
    Meddle(fn(&mut Server)),
}

#[derive(Default)]
pub struct Server {
    pub rows: BTreeMap<String, Vec<Row>>,
    pub items: BTreeMap<String, Item>,
    pub requests: Vec<Request>,
    pub faults: HashMap<usize, Fault>,
    /// The most a page of a list holds.
    pub page: usize,
    replays: HashMap<String, Value>,
}

pub struct Counter(pub u64);

impl IdSource for Counter {
    fn next_id(&mut self) -> String {
        self.0 += 1;
        format!("01900000-0000-7000-8000-{:012x}", self.0)
    }
}

pub fn drive(machine: &mut Machine, server: &mut Server) -> Report {
    let mut step = machine.start();
    for _ in 0..100_000 {
        match step {
            Step::Done(report) => return *report,
            Step::Send(request) => step = machine.feed(server.handle(&request)),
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
    });
    if let Some(source) = &item.source {
        out["source"] = json!(source);
    }
    if let Some(source_id) = &item.source_id {
        out["source_id"] = json!(source_id);
    }
    out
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
            .filter(|request| request.method == Method::Post && !request.path.ends_with("bulk-get"))
            .collect()
    }

    pub fn handle(&mut self, request: &Request) -> Answer {
        self.requests.push(request.clone());
        match self.faults.remove(&self.requests.len()) {
            Some(Fault::LoseBefore) => return Answer::Lost,
            Some(Fault::Status(status, code)) => return failure(status, code, Value::Null),
            Some(Fault::Meddle(change)) => change(self),
            Some(Fault::LoseAfter) => {
                self.route(request);
                return Answer::Lost;
            }
            None => {}
        }
        self.route(request)
    }

    fn route(&mut self, request: &Request) -> Answer {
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
            (Method::Post, ["items", "bulk"]) => self.bulk(&body),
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
                ("put", Some(row)) if staged[row].values == values => "unchanged",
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
                            if staged[row].values.get(column).unwrap_or(&Value::Null) != wanted {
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
        Answer::reply(
            200,
            json!({ "batch": "b", "last_activity_at": "2026-01-01T00:00:00Z", "results": results }),
        )
    }

    fn create_item(&mut self, body: &Value) -> Answer {
        let id = body["id"].as_str().unwrap().to_string();
        self.items.insert(
            id.clone(),
            Item {
                id: id.clone(),
                type_id: body["type"].as_str().unwrap().into(),
                source: None,
                source_id: None,
                properties: body["properties"].as_object().cloned().unwrap_or_default(),
                tags: Vec::new(),
                version: 1,
            },
        );
        Answer::reply(201, json!({ "item": item_json(&self.items[&id]) }))
    }

    fn bulk(&mut self, body: &Value) -> Answer {
        assert_eq!(
            body["atomic"],
            json!(false),
            "a page of items is not all or nothing"
        );
        let mut results = Vec::new();
        for (index, entry) in body["items"].as_array().unwrap().iter().enumerate() {
            let id = entry["id"].as_str().unwrap().to_string();
            let properties = entry["properties"].as_object().cloned().unwrap_or_default();
            let tags: Option<Vec<String>> = entry["tags"].as_array().map(|tags| {
                tags.iter()
                    .map(|tag| tag.as_str().unwrap().into())
                    .collect()
            });
            let result = match self.items.get_mut(&id) {
                None if entry.get("version").is_some() => json!({
                    "index": index, "outcome": "errored",
                    "error": { "code": "version_conflict", "message": "No such item." },
                }),
                None => {
                    let item = Item {
                        id: id.clone(),
                        type_id: entry["type"].as_str().unwrap().into(),
                        source: entry["source"].as_str().map(str::to_string),
                        source_id: entry["source_id"].as_str().map(str::to_string),
                        properties,
                        tags: tags.unwrap_or_default(),
                        version: 1,
                    };
                    self.items.insert(id.clone(), item);
                    json!({ "index": index, "outcome": "created", "id": id })
                }
                Some(item) if entry["version"].as_u64().is_some_and(|v| v != item.version) => {
                    json!({
                        "index": index, "outcome": "errored", "id": id,
                        "error": { "code": "version_conflict", "message": "The item changed." },
                    })
                }
                Some(item) => {
                    let mut next = if entry["properties_mode"] == json!("replace") {
                        Map::new()
                    } else {
                        item.properties.clone()
                    };
                    next.extend(properties);
                    let next_tags = tags.unwrap_or_else(|| item.tags.clone());
                    if next == item.properties && next_tags == item.tags {
                        json!({ "index": index, "outcome": "skipped", "id": id, "reason": "unchanged" })
                    } else {
                        item.properties = next;
                        item.tags = next_tags;
                        item.version += 1;
                        json!({ "index": index, "outcome": "updated", "id": id })
                    }
                }
            };
            results.push(result);
        }
        Answer::reply(200, json!({ "results": results }))
    }

    fn bulk_get(&self, body: &Value) -> Answer {
        let found: Vec<&Item> = body["ids"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|id| self.items.get(id.as_str().unwrap()))
            .collect();
        Answer::reply(
            200,
            json!({
                "data": found.iter().map(|item| item_json(item)).collect::<Vec<_>>(),
                "metadata": found.iter().map(|item| metadata_json(item)).collect::<Vec<_>>(),
            }),
        )
    }

    fn list_items(&self, request: &Request) -> Answer {
        let source = query(request, "source");
        let kind = query(request, "type");
        let all: Vec<&Item> = self
            .items
            .values()
            .filter(|item| source.is_none_or(|wanted| item.source.as_deref() == Some(wanted)))
            .filter(|item| kind.is_none_or(|wanted| item.type_id == wanted))
            .collect();
        let from: usize = query(request, "cursor").map_or(0, |cursor| cursor.parse().unwrap());
        let end = (from + self.page).min(all.len());
        let data: Vec<Value> = all[from..end]
            .iter()
            .map(|item| json!({ "item": item_json(item), "metadata": metadata_json(item) }))
            .collect();
        Answer::reply(
            200,
            json!({ "data": data, "next_cursor": (end < all.len()).then(|| end.to_string()) }),
        )
    }
}
