//! A server on a local port that answers an import's requests as the transfer
//! crate's stand-in does, and keeps what it was asked.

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

/// The definition the front serves for a type it holds.
fn definition(id: &str) -> Option<Value> {
    match id {
        TABLE_TYPE => Some(json!({
            "id": TABLE_TYPE,
            "tables": { TABLE: { "columns": {
                "name": { "type": "string", "label": "Name", "required": true },
                "vintage": { "type": "integer", "label": "Vintage" },
            } } },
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

struct Inner {
    server: Server,
    /// Every write is answered with this status, before the stand-in sees it.
    refuse_writes: Option<u16>,
}

pub struct Stand {
    pub url: String,
    inner: Arc<Mutex<Inner>>,
    asked: Arc<Mutex<Vec<Received>>>,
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

fn respond(stream: &mut std::net::TcpStream, status: u16, body: &Value) {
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
    /// A front that answers as a server holding one item, with an empty table.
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
        let (served, kept) = (Arc::clone(&inner), Arc::clone(&asked));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let (inner, asked) = (Arc::clone(&served), Arc::clone(&kept));
                std::thread::spawn(move || {
                    let received = read_request(&mut stream);
                    asked.lock().unwrap().push(received.clone());
                    let mut request = request_of(&received);
                    let mut inner = inner.lock().unwrap();
                    if let Some(id) = request.path.strip_prefix("/types/") {
                        match definition(id) {
                            Some(found) => respond(&mut stream, 200, &found),
                            None => respond(&mut stream, 404, &json!({})),
                        }
                        return;
                    }
                    // Every view lists the books.
                    if request.path.starts_with("/views/") && request.path.ends_with("/items") {
                        request.path = "/items".into();
                        request.query.push(("type".into(), "book".into()));
                    }
                    let path = request.path.clone();
                    let writes = request.method == Method::Post && path != "/items/bulk-get";
                    if let (true, Some(status)) = (writes, inner.refuse_writes) {
                        let body = json!({ "error": { "code": "forbidden", "message": "No." } });
                        respond(&mut stream, status, &body);
                        return;
                    }
                    match inner.server.handle(&request) {
                        Answer::Reply { status, body, .. } => respond(&mut stream, status, &body),
                        Answer::Lost => {}
                    }
                });
            }
        });
        Stand { url, inner, asked }
    }

    /// Every write from now on is refused with `status`.
    pub fn refuse_writes(&self, status: u16) {
        self.inner.lock().unwrap().refuse_writes = Some(status);
    }

    pub fn with_server<R>(&self, act: impl FnOnce(&mut Server) -> R) -> R {
        act(&mut self.inner.lock().unwrap().server)
    }

    pub fn take(&self) -> Vec<Received> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }
}
