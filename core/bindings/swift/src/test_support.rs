use super::*;

/// A request the test server answered: method, path and `Authorization`.
pub(crate) type Sent = (String, String, Option<String>);

pub(crate) struct Quiet {
    pub(crate) url: String,
    pub(crate) streams: Arc<std::sync::atomic::AtomicUsize>,
    pub(crate) expire: Arc<AtomicBool>,
    /// Each bearer in it is refused with a `401`, as an expired one is.
    pub(crate) refused: Arc<std::sync::Mutex<Vec<String>>>,
    /// Each request's method, path and `Authorization` header.
    pub(crate) seen: Arc<std::sync::Mutex<Vec<Sent>>>,
}

impl Quiet {
    pub(crate) fn refuse(&self, bearer: &str) {
        self.refused
            .lock()
            .unwrap()
            .push(format!("Bearer {bearer}"));
    }

    pub(crate) fn sent_since(&self, from: usize) -> Vec<Sent> {
        self.seen.lock().unwrap()[from..].to_vec()
    }

    /// The requests since `from` that carried a credential, as the instance check before a drain carries none.
    pub(crate) fn bearing_since(&self, from: usize) -> Vec<Sent> {
        let mut sent = self.sent_since(from);
        sent.retain(|(_, _, authorization)| authorization.is_some());
        sent
    }

    pub(crate) fn asked(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
}

pub(crate) fn quiet() -> Quiet {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let streams = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = Arc::clone(&streams);
    let expire = Arc::new(AtomicBool::new(false));
    let changed = Arc::clone(&expire);
    let replayed = Arc::new(AtomicBool::new(false));
    let refused = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (refusing, seeing) = (Arc::clone(&refused), Arc::clone(&seen));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let counted = Arc::clone(&counted);
            let changed = Arc::clone(&changed);
            let replayed = Arc::clone(&replayed);
            let (refusing, seeing) = (Arc::clone(&refusing), Arc::clone(&seeing));
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut head, mut line) = (String::new(), String::new());
                while reader.read_line(&mut line).unwrap_or(0) > 2 {
                    head.push_str(&line);
                    line.clear();
                }
                let header = |name: &str| {
                    head.lines().find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case(name)
                            .then(|| value.trim().to_string())
                    })
                };
                // Read whole, so closing the connection cannot reset it
                // before the client reads the answer.
                let length = header("content-length")
                    .and_then(|length| length.parse::<usize>().ok())
                    .unwrap_or(0);
                let _ = reader.read_exact(&mut vec![0; length]);
                let method = head.split_whitespace().next().unwrap_or("GET").to_string();
                let path = head.split_whitespace().nth(1).unwrap_or("/");
                let path = path.split('?').next().unwrap_or("/").to_string();
                let authorization = header("authorization");
                seeing
                    .lock()
                    .unwrap()
                    .push((method, path.clone(), authorization.clone()));
                let resumed = head.to_ascii_lowercase().contains("last-event-id");
                let mut stream = stream;
                let contract = marfa_core::contract::CONTRACT_VERSION;
                if authorization.is_some_and(|sent| refusing.lock().unwrap().contains(&sent)) {
                    let body = r#"{"error":{"code":"unauthorized","message":"the token expired"}}"#;
                    let _ = stream.write_all(format!(
                        "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nX-Marfa-Contract: {contract}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    ).as_bytes());
                    return;
                }
                let fence = "a".repeat(64);
                let instance = "00000000-0000-7000-8000-000000000000";
                let proof = if head.to_ascii_lowercase().contains("x-marfa-reach:") {
                    format!("X-Marfa-Reach: {fence}\r\nCache-Control: no-store\r\n")
                } else {
                    String::new()
                };
                let marker = |kind: &str| {
                    format!(
                        "event: {kind}\ndata: {{\"event_type\":\"{kind}\",\"cursor\":\"10\",\"cursor_fingerprint\":null,\"instance_id\":\"{instance}\",\"reach\":\"{fence}\"}}\n\n"
                    )
                };
                let json = |body: &str| {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nX-Marfa-Contract: {contract}\r\n{proof}Connection: close\r\n\r\n{body}",
                        body.len()
                    )
                };
                let events = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nX-Marfa-Contract: {contract}\r\nConnection: close\r\n\r\n: connected\n\n"
                );
                let _ = match (path.as_str(), resumed) {
                    ("/", _) => stream.write_all(json(r#"{"instance_id":"00000000-0000-7000-8000-000000000000"}"#).as_bytes()),
                    ("/types", _) => stream.write_all(json(r#"{"data":[{"id":"core.note","display_hints":{"title_field":"title"}}],"next_cursor":null}"#).as_bytes()),
                    ("/edge-types", _) => stream.write_all(json(r#"{"data":[],"next_cursor":null}"#).as_bytes()),
                    ("/keys/current", _) => stream.write_all(json(r#"{"type_permissions":{"*":"write"}}"#).as_bytes()),
                    ("/items", _) => stream.write_all(json(r#"{"data":[],"next_cursor":null}"#).as_bytes()),
                    ("/events", false) => stream.write_all(format!("{events}{}", marker("stream_cursor")).as_bytes()),
                    ("/events", true) => {
                        let live = format!("{events}{}{}", marker("stream_cursor"), marker("stream_live"));
                        let _ = stream.write_all(live.as_bytes());
                        if replayed.swap(true, Ordering::SeqCst) {
                            counted.fetch_add(1, Ordering::SeqCst);
                            while stream.write_all(b": keepalive\n\n").is_ok() {
                                if changed.load(Ordering::SeqCst) {
                                    let _ = stream.write_all(b"event: reach_changed\ndata: {\"event_type\":\"reach_changed\"}\n\n");
                                    break;
                                }
                                std::thread::sleep(std::time::Duration::from_millis(50));
                            }
                        }
                        Ok(())
                    }
                    _ => stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                };
            });
        }
    });
    Quiet {
        url,
        streams,
        expire,
        refused,
        seen,
    }
}

/// A JSON object from its text, as the tests write theirs.
pub(crate) fn object(json: serde_json::Value) -> JsonObject {
    match json {
        serde_json::Value::Object(map) => map.into(),
        other => panic!("{other} is not an object"),
    }
}

pub(crate) fn parsed(json: &str) -> JsonObject {
    object(serde_json::from_str(json).unwrap())
}

/// An object as compact JSON text, keys in order.
pub(crate) fn text(object: &JsonObject) -> String {
    serde_json::Value::Object(object.clone().into_map().unwrap()).to_string()
}

pub(crate) fn draft(r#type: &str, properties_json: &str) -> Draft {
    Draft {
        state: None,
        capture_latitude: None,
        capture_longitude: None,
        edges: HashMap::new(),
        r#type: r#type.into(),
        id: None,
        properties: parsed(properties_json),
        tags: Vec::new(),
        tier: None,
        source: None,
        source_id: None,
        occurred_at: None,
        base_version: None,
    }
}

/// A copy with an app type that declares one field, so a property it does not declare is one the app has never seen.
pub(crate) fn entries() -> ListFilters {
    ListFilters {
        types: Some(vec!["app.test.entry".into()]),
        ..ListFilters::default()
    }
}

pub(crate) fn entry_search() -> SearchFilters {
    SearchFilters {
        types: Some(vec!["app.test.entry".into()]),
        ..SearchFilters::default()
    }
}

pub(crate) fn copy_with_entries() -> (tempfile::TempDir, std::path::PathBuf, Arc<Core>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let core = Core::open(path.display().to_string(), None, None, None).unwrap();
    core.declare_types(vec![parsed(
        r#"{"id":"app.test.entry","fields":{"title":{"type":"string"}}}"#,
    )])
    .unwrap();
    (dir, path, core)
}
