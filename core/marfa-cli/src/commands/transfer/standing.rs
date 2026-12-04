use std::io::Write;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use marfa_transfer::stand_in::{Item, Server};
use marfa_transfer::{Answer, Method, Request};
use serde_json::{Value, json};

use crate::door::{Received, read_request};

pub const TABLE: &str = "wines";
pub const TABLE_ITEM: &str = "01900000-0000-7000-8000-00000000c0de";
pub const TABLE_TYPE: &str = "app.cellar";

fn definition(id: &str) -> Option<Value> {
    match id {
        TABLE_TYPE => Some(json!({
            "id": TABLE_TYPE,
            "tables": { TABLE: { "columns": {
                "name": { "type": "string", "label": "Name", "required": true },
                "vintage": { "type": "integer", "label": "Vintage" },
            } } },
        })),
        "person" => Some(json!({
            "id": "person",
            "fields": {
                "title": { "type": "string" },
                "code": { "type": "string" },
            },
        })),
        "book" => Some(json!({
            "id": "book",
            "fields": {
                "title": { "type": "string", "label": "Title", "required": true },
                "year": { "type": "integer", "label": "Year" },
            },
        })),
        _ => None,
    }
}

fn registry(path: &str) -> Option<Value> {
    let edge_type = |id: &str, cardinality: &str| {
        json!({
            "id": id,
            "cardinality": cardinality,
            "from_type_constraints": ["*"],
            "to_type_constraints": ["*"],
            "property_schema": {},
        })
    };
    let data = match path {
        "/types" => json!([{ "id": "book" }, { "id": "person" }]),
        "/edge-types" => json!([
            edge_type("about", "many-to-many"),
            edge_type("in-thread", "many-to-one"),
        ]),
        _ => return None,
    };
    Some(json!({ "data": data, "next_cursor": null }))
}

struct Inner {
    server: Server,
    refuse_writes: Option<u16>,
}

pub struct Stand {
    pub url: String,
    inner: Arc<Mutex<Inner>>,
    asked: Arc<Mutex<Vec<Received>>>,
    answered: Arc<Mutex<Vec<Answered>>>,
}

fn request_of(received: &Received) -> Request {
    let (path, query) = received
        .path()
        .split_once('?')
        .unwrap_or((received.path(), ""));
    Request {
        method: match received.method() {
            "GET" => Method::Get,
            "POST" => Method::Post,
            "PATCH" => Method::Patch,
            "DELETE" => Method::Delete,
            other => panic!("the import sent a {other}"),
        },
        path: path.to_string(),
        query: url::form_urlencoded::parse(query.as_bytes())
            .map(|(name, value)| (name.into_owned(), value.into_owned()))
            .collect(),
        body: (!received.body.is_empty())
            .then(|| serde_json::from_str(&received.body).expect("a JSON body")),
        idempotency_key: received.header("idempotency-key").map(str::to_string),
        delay_secs: 0,
    }
}

pub struct Answered {
    pub request: Received,
    pub status: u16,
    pub body: Value,
}

fn respond(
    stream: &mut std::net::TcpStream,
    kept: &Mutex<Vec<Answered>>,
    request: &Received,
    status: u16,
    body: &Value,
) {
    kept.lock().unwrap().push(Answered {
        request: request.clone(),
        status,
        body: body.clone(),
    });
    let text = body.to_string();
    let _ = write!(
        stream,
        "HTTP/1.1 {status} Answer\r\nContent-Type: application/json\r\n{}: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        marfa_core::http::CONTRACT_HEADER,
        marfa_core::contract::CONTRACT_VERSION,
        text.len(),
    );
}

impl Stand {
    pub fn start() -> Stand {
        let mut server = Server::new();
        server.items.insert(
            TABLE_ITEM.to_string(),
            Item::new(
                TABLE_ITEM,
                TABLE_TYPE,
                None,
                None,
                serde_json::Map::new(),
                Vec::new(),
                1,
            ),
        );
        let inner = Arc::new(Mutex::new(Inner {
            server,
            refuse_writes: None,
        }));
        let asked: Arc<Mutex<Vec<Received>>> = Arc::default();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let answered: Arc<Mutex<Vec<Answered>>> = Arc::default();
        let (served, kept, replies) = (
            Arc::clone(&inner),
            Arc::clone(&asked),
            Arc::clone(&answered),
        );
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let (inner, asked, replies) =
                    (Arc::clone(&served), Arc::clone(&kept), Arc::clone(&replies));
                std::thread::spawn(move || {
                    let received = read_request(&mut stream);
                    asked.lock().unwrap().push(received.clone());
                    let mut request = request_of(&received);
                    let mut inner = inner.lock().unwrap();
                    if let Some(id) = request.path.strip_prefix("/types/") {
                        match definition(id) {
                            Some(found) => respond(&mut stream, &replies, &received, 200, &found),
                            None => respond(&mut stream, &replies, &received, 404, &json!({})),
                        }
                        return;
                    }
                    if let Some(listed) = registry(&request.path) {
                        respond(&mut stream, &replies, &received, 200, &listed);
                        return;
                    }
                    if request.path.starts_with("/views/") && request.path.ends_with("/items") {
                        request.path = "/items".into();
                        request.query.push(("type".into(), "book".into()));
                    }
                    let writes = !request.reads();
                    if let (true, Some(status)) = (writes, inner.refuse_writes) {
                        let body = json!({ "error": { "code": "forbidden", "message": "No." } });
                        respond(&mut stream, &replies, &received, status, &body);
                        return;
                    }
                    match inner.server.handle(&request) {
                        Answer::Reply { status, body, .. } => {
                            respond(&mut stream, &replies, &received, status, &body);
                        }
                        Answer::Lost => {}
                    }
                });
            }
        });
        Stand {
            url,
            inner,
            asked,
            answered,
        }
    }

    pub fn refuse_writes(&self, status: u16) {
        self.inner.lock().unwrap().refuse_writes = Some(status);
    }

    pub fn with_server<R>(&self, act: impl FnOnce(&mut Server) -> R) -> R {
        act(&mut self.inner.lock().unwrap().server)
    }

    pub fn take(&self) -> Vec<Received> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }

    pub fn take_answers(&self) -> Vec<Answered> {
        std::mem::take(&mut *self.answered.lock().unwrap())
    }
}
