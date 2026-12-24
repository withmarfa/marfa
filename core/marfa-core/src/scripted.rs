use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::contract::CONTRACT_VERSION;
use crate::http::CONTRACT_HEADER;

#[derive(Debug, Clone)]
pub enum Answer {
    Json {
        status: u16,
        body: String,
        headers: Vec<(String, String)>,
    },
    Stream {
        frames: Vec<String>,
        then: Then,
    },
    Stall,
    Dropped,
    Titled {
        found: Vec<(String, String)>,
    },
    Slow {
        after: Duration,
        answer: Box<Answer>,
    },
    WaitFor {
        ready: Arc<AtomicBool>,
        answer: Box<Answer>,
    },
    ChangedInstance {
        confirmed: String,
        taken: Box<Answer>,
    },
}

#[derive(Debug, Clone)]
pub enum Then {
    End,
    WaitFor {
        entered: Arc<AtomicBool>,
        ready: Arc<AtomicBool>,
        then: Box<Then>,
    },
    Hold {
        keepalive: Option<Duration>,
        lasting: Option<Duration>,
    },
    Break,
    Later {
        keepalive: Duration,
        after: Duration,
        frames: Vec<String>,
    },
}

#[derive(Debug, Clone)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub query: String,
    pub reach: Option<String>,
    pub last_event_id: Option<String>,
    pub cursor_fingerprint: Option<String>,
    pub authorization: Option<String>,
    pub idempotency_key: Option<String>,
    pub instance: Option<String>,
    pub body: Vec<u8>,
}

type Answering = Box<dyn FnMut(&Seen) -> Answer + Send>;

#[derive(Default)]
struct Script {
    answers: HashMap<String, Vec<Answer>>,
    by: Option<Answering>,
    seen: Vec<Seen>,
}

pub struct Scripted {
    port: u16,
    script: Arc<Mutex<Script>>,
    stopping: Arc<AtomicBool>,
    open: Arc<Mutex<HashMap<u64, TcpStream>>>,
}

impl Scripted {
    pub fn start() -> Scripted {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let script = Arc::new(Mutex::new(Script::default()));
        {
            let answers = &mut script.lock().unwrap().answers;
            answers.insert("/edge-types".into(), vec![edge_types(&[])]);
            answers.insert("/".into(), vec![root(INSTANCE)]);
        }
        let stopping = Arc::new(AtomicBool::new(false));
        let open = Arc::new(Mutex::new(HashMap::new()));
        {
            let (script, stopping, open) = (
                Arc::clone(&script),
                Arc::clone(&stopping),
                Arc::clone(&open),
            );
            thread::spawn(move || {
                for (n, stream) in (0u64..).zip(listener.incoming()) {
                    if stopping.load(Ordering::Relaxed) {
                        break;
                    }
                    let Ok(stream) = stream else { continue };
                    if let Ok(clone) = stream.try_clone() {
                        open.lock().unwrap().insert(n, clone);
                    }
                    let (script, stopping, open) = (
                        Arc::clone(&script),
                        Arc::clone(&stopping),
                        Arc::clone(&open),
                    );
                    thread::spawn(move || {
                        serve(stream, &script, &stopping);
                        open.lock().unwrap().remove(&n);
                    });
                }
            });
        }
        Scripted {
            port,
            script,
            stopping,
            open,
        }
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn on(&self, path: &str, answers: Vec<Answer>) {
        self.script
            .lock()
            .unwrap()
            .answers
            .insert(path.to_string(), answers);
    }

    /// Every request goes to `by` from now on, one at a time.
    pub fn answer_by(&self, by: impl FnMut(&Seen) -> Answer + Send + 'static) {
        self.script.lock().unwrap().by = Some(Box::new(by));
    }

    pub fn on_query(&self, path: &str, fragment: &str, answers: Vec<Answer>) {
        self.on(&format!("{path}?{fragment}"), answers);
    }

    pub fn seen(&self, path: &str) -> Vec<Seen> {
        self.script
            .lock()
            .unwrap()
            .seen
            .iter()
            .filter(|seen| seen.path == path)
            .cloned()
            .collect()
    }

    pub fn paths(&self) -> Vec<String> {
        self.script
            .lock()
            .unwrap()
            .seen
            .iter()
            .map(|seen| seen.path.clone())
            .collect()
    }

    pub fn requests(&self) -> Vec<Seen> {
        self.script.lock().unwrap().seen.clone()
    }

    pub fn asked(&self) -> usize {
        self.script.lock().unwrap().seen.len()
    }

    pub fn wait_for(&self, path: &str, count: usize, within: Duration) {
        let until = Instant::now() + within;
        while self.seen(path).len() < count {
            assert!(
                Instant::now() < until,
                "{path} was asked for {} time(s) of {count} within {within:?}",
                self.seen(path).len()
            );
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Scripted {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Relaxed);
        for (_, stream) in self.open.lock().unwrap().drain() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn serve(stream: TcpStream, script: &Mutex<Script>, stopping: &AtomicBool) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }
    let method = request_line
        .split_whitespace()
        .next()
        .unwrap_or("GET")
        .to_string();
    let target = request_line.split_whitespace().nth(1).unwrap_or("/");
    let path = target.split('?').next().unwrap_or("/").to_string();
    let mut last_event_id = None;
    let mut cursor_fingerprint = None;
    let mut reach = None;
    let mut authorization = None;
    let mut idempotency_key = None;
    let mut instance = None;
    let mut length = None;
    let mut chunked = false;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("x-marfa-reach") {
                reach = Some(value.trim().to_string());
            } else if name.eq_ignore_ascii_case("last-event-id") {
                last_event_id = Some(value.trim().to_string());
            } else if name.eq_ignore_ascii_case("x-marfa-cursor-fingerprint") {
                cursor_fingerprint = Some(value.trim().to_string());
            } else if name.eq_ignore_ascii_case("authorization") {
                authorization = Some(value.trim().to_string());
            } else if name.eq_ignore_ascii_case("idempotency-key") {
                idempotency_key = Some(value.trim().to_string());
            } else if name.eq_ignore_ascii_case("x-marfa-instance-id") {
                instance = Some(value.trim().to_string());
            } else if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse::<usize>().ok();
            } else if name.eq_ignore_ascii_case("transfer-encoding") {
                chunked = value.trim().eq_ignore_ascii_case("chunked");
            }
        }
    }
    let body = if chunked {
        read_chunked(&mut reader)
    } else {
        let mut body = vec![0; length.unwrap_or(0)];
        let _ = reader.read_exact(&mut body);
        body
    };
    let sent = body.clone();
    let named = instance.clone();
    let answer = {
        let mut script = script.lock().unwrap();
        let query = target.split_once('?').map_or("", |(_, query)| query);
        let key = script
            .answers
            .keys()
            .find(|key| {
                key.split_once('?')
                    .is_some_and(|(at, fragment)| at == path && query.contains(fragment))
            })
            .cloned()
            .unwrap_or_else(|| path.clone());
        let asked = Seen {
            method,
            path: path.clone(),
            query: query.into(),
            reach,
            last_event_id,
            cursor_fingerprint,
            authorization,
            idempotency_key,
            instance,
            body,
        };
        let by = script.by.as_mut().map(|by| by(&asked));
        script.seen.push(asked);
        match script.answers.get_mut(&key) {
            _ if by.is_some() => by,
            Some(answers) if answers.len() > 1 => Some(answers.remove(0)),
            Some(answers) => answers.first().cloned(),
            None if path == "/" => Some(root(INSTANCE)),
            None => None,
        }
    };
    let mut stream = stream;
    let mut answer = answer.unwrap_or_else(|| Answer::Json {
        status: 404,
        body: format!(r#"{{"error":{{"code":"not_found","message":"no answer for {path}"}}}}"#),
        headers: Vec::new(),
    });
    if let Answer::Titled { found } = &answer {
        let names = serde_json::from_slice::<serde_json::Value>(&sent)
            .ok()
            .and_then(|body| body["names"].as_array().cloned())
            .unwrap_or_default();
        let results: Vec<String> = names
            .iter()
            .map(|name| {
                let name = name.as_str().unwrap_or_default();
                let items: Vec<&str> = found
                    .iter()
                    .filter(|(key, _)| key == name)
                    .map(|(_, item)| item.as_str())
                    .collect();
                format!(
                    r#"{{"name":{},"items":[{}],"more":false}}"#,
                    serde_json::Value::from(name),
                    items.join(",")
                )
            })
            .collect();
        answer = json(200, &format!(r#"{{"data":[{}]}}"#, results.join(",")));
    }
    loop {
        answer = match answer {
            Answer::Slow { after, answer } => {
                thread::sleep(after);
                *answer
            }
            Answer::WaitFor { ready, answer } => {
                while !ready.load(Ordering::Relaxed) {
                    if stopping.load(Ordering::Relaxed) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                *answer
            }
            Answer::ChangedInstance { confirmed, taken } => {
                if named.as_deref() == Some(confirmed.as_str()) {
                    refusal(409, crate::http::INSTANCE_CHANGED)
                } else {
                    *taken
                }
            }
            _ => break,
        };
    }
    match answer {
        Answer::Json {
            status,
            body,
            headers,
        } => {
            let mut head = format!(
                "HTTP/1.1 {status} Scripted\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
                body.len()
            );
            if !headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(CONTRACT_HEADER))
            {
                head.push_str(&format!("{CONTRACT_HEADER}: {CONTRACT_VERSION}\r\n"));
            }
            // An empty value names a header to leave out: the contract,
            // where an answer stands for something in front of the server.
            for (name, value) in headers.iter().filter(|(_, value)| !value.is_empty()) {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
            let _ = write!(stream, "{head}\r\n{body}");
        }
        Answer::Stream { frames, then } => {
            let mut ending = &then;
            while let Then::WaitFor { then, .. } = ending {
                ending = then;
            }
            let chunked = matches!(ending, Then::Break);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n{CONTRACT_HEADER}: {CONTRACT_VERSION}\r\n{}\r\n",
                if chunked {
                    "Transfer-Encoding: chunked\r\n"
                } else {
                    ""
                }
            );
            let body: String = frames.concat();
            if chunked {
                if !body.is_empty() {
                    let _ = write!(stream, "{:x}\r\n{body}\r\n", body.len());
                }
            } else {
                let _ = stream.write_all(body.as_bytes());
            }
            let _ = stream.flush();
            let mut then = then;
            while let Then::WaitFor {
                entered,
                ready,
                then: next,
            } = then
            {
                entered.store(true, Ordering::Relaxed);
                while !ready.load(Ordering::Relaxed) {
                    if stopping.load(Ordering::Relaxed) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                then = *next;
            }
            if chunked {
                let _ = write!(stream, "100\r\npartial");
            }
            if let Then::Later {
                keepalive,
                after,
                frames,
            } = &then
            {
                let started = Instant::now();
                let mut said = Instant::now();
                while !stopping.load(Ordering::Relaxed) && started.elapsed() < *after {
                    thread::sleep(Duration::from_millis(5));
                    if said.elapsed() >= *keepalive {
                        if stream.write_all(b": keepalive\n\n").is_err() {
                            return;
                        }
                        said = Instant::now();
                    }
                }
                if stream.write_all(frames.concat().as_bytes()).is_err() {
                    return;
                }
                while !stopping.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(5));
                }
            }
            if let Then::Hold { keepalive, lasting } = then {
                let started = Instant::now();
                let mut said = Instant::now();
                while !stopping.load(Ordering::Relaxed)
                    && lasting.is_none_or(|lasting| started.elapsed() < lasting)
                {
                    thread::sleep(Duration::from_millis(5));
                    if let Some(every) = keepalive
                        && said.elapsed() >= every
                    {
                        if stream.write_all(b": keepalive\n\n").is_err() {
                            return;
                        }
                        said = Instant::now();
                    }
                }
            }
        }
        Answer::Dropped => {}
        Answer::Stall => {
            while !stopping.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(5));
            }
        }
        Answer::Slow { .. }
        | Answer::WaitFor { .. }
        | Answer::Titled { .. }
        | Answer::ChangedInstance { .. } => {
            unreachable!("taken apart above")
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
}

fn read_chunked(reader: &mut impl BufRead) -> Vec<u8> {
    let mut body = Vec::new();
    loop {
        let mut size = String::new();
        if reader.read_line(&mut size).unwrap_or(0) == 0 {
            return body;
        }
        let size = size.trim().split(';').next().unwrap_or("");
        let Ok(size) = usize::from_str_radix(size, 16) else {
            return body;
        };
        if size == 0 {
            let mut trailer = String::new();
            let _ = reader.read_line(&mut trailer);
            return body;
        }
        let mut chunk = vec![0; size + 2];
        if reader.read_exact(&mut chunk).is_err() {
            return body;
        }
        body.extend_from_slice(&chunk[..size]);
    }
}

/// A request's head, read to its blank line however many segments it arrives in.
/// A hand-rolled server that answers and closes after one `read` leaves the
/// rest of a split head unread, and the close then resets the connection.
pub(crate) fn read_head(stream: &mut impl Read) -> Vec<u8> {
    let mut seen = Vec::new();
    let mut chunk = [0u8; 4096];
    while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(read) => seen.extend_from_slice(&chunk[..read]),
        }
    }
    seen
}

pub(crate) fn read_request(stream: &mut impl Read) -> String {
    let mut seen = read_head(stream);
    let head_end = seen
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map_or(seen.len(), |at| at + 4);
    let head = String::from_utf8_lossy(&seen[..head_end]).to_lowercase();
    let header = |name: &str| {
        head.lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
            .map(|value| value.trim().to_string())
    };
    let chunked = header("transfer-encoding").is_some_and(|value| value.contains("chunked"));
    let length = header("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut chunk = [0u8; 4096];
    while if chunked {
        !seen[head_end..].ends_with(b"0\r\n\r\n")
    } else {
        seen.len() < head_end + length
    } {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(read) => seen.extend_from_slice(&chunk[..read]),
        }
    }
    String::from_utf8_lossy(&seen).into_owned()
}

pub fn event(id: &str, name: &str, payload: &str) -> String {
    format!("id: {id}\nevent: {name}\ndata: {payload}\n\n")
}

pub fn stream_live(cursor: Option<&str>) -> String {
    let cursor = cursor.map_or("null".to_string(), |cursor| format!("\"{cursor}\""));
    format!("event: stream_live\ndata: {{\"event_type\":\"stream_live\",\"cursor\":{cursor}}}\n\n")
}

pub fn item_payload(event: &str, id: &str, r#type: &str, version: i64) -> String {
    format!(
        r#"{{"event_type":"{event}","item":{{"id":"{id}","type":"{type}","properties":{{"title":"{id}"}},"state":"active","tier":"library","version":{version},"schema_version":1,"source":"test","occurred_at":"2026-01-01T00:00:00Z","created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z","last_activity_at":"2026-01-01T00:00:00Z"}},"metadata":{{"tags":[]}}}}"#
    )
}

pub fn types(entries: &[(&str, Option<&str>)]) -> Answer {
    let data: Vec<String> = entries
        .iter()
        .map(|(id, parent)| match parent {
            Some(parent) => format!(
                r#"{{"id":"{id}","parent":"{parent}","display_hints":{{"title_field":"title"}}}}"#
            ),
            None => format!(r#"{{"id":"{id}","display_hints":{{"title_field":"title"}}}}"#),
        })
        .collect();
    json(
        200,
        &format!(r#"{{"data":[{}],"next_cursor":null}}"#, data.join(",")),
    )
}

pub fn edge_types(entries: &[(&str, Option<&str>)]) -> Answer {
    let data: Vec<String> = entries
        .iter()
        .map(|(id, reverse)| {
            let reverse = reverse.map_or(String::new(), |name| {
                format!(r#","reverse_name":"{name}","written_from":"to""#)
            });
            let written = if reverse.is_empty() {
                r#","written_from":"from""#
            } else {
                ""
            };
            format!(
                r#"{{"id":"{id}","label":"{id}","reverse_label":"{id}","cardinality":"many-to-many","from_type_constraints":["*"],"to_type_constraints":["*"],"cascade_on_delete":"orphan","property_schema":{{}},"shipped":false{reverse}{written}}}"#
            )
        })
        .collect();
    json(
        200,
        &format!(r#"{{"data":[{}],"next_cursor":null}}"#, data.join(",")),
    )
}

pub const INSTANCE: &str = "00000000-0000-7000-8000-000000000000";

pub fn root(instance: &str) -> Answer {
    json(
        200,
        &format!(
            r#"{{"name":"marfa","version":"dev","instance_id":"{instance}","contract":{CONTRACT_VERSION},"features":[]}}"#
        ),
    )
}

pub const FENCE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

pub fn certified(answer: Answer) -> Answer {
    certified_under(answer, FENCE)
}

pub fn certified_under(mut answer: Answer, fence: &str) -> Answer {
    match &mut answer {
        Answer::Json { headers, .. } => {
            headers.push(("X-Marfa-Reach".into(), fence.into()));
            headers.push(("Cache-Control".into(), "no-store".into()));
        }
        _ => panic!("only a JSON read can carry an HTTP proof"),
    }
    answer
}

pub fn with_request_id(mut answer: Answer, id: &str) -> Answer {
    match &mut answer {
        Answer::Json { headers, .. } => headers.push(("X-Request-ID".into(), id.into())),
        _ => panic!("only a JSON answer can carry a request ID"),
    }
    answer
}

pub fn copy_marker(kind: &str, cursor: &str) -> String {
    copy_marker_under(kind, cursor, FENCE)
}

pub fn copy_marker_under(kind: &str, cursor: &str, fence: &str) -> String {
    format!(
        "event: {kind}\ndata: {{\"event_type\":\"{kind}\",\"cursor\":\"{cursor}\",\"cursor_fingerprint\":null,\"instance_id\":\"{INSTANCE}\",\"reach\":\"{fence}\"}}\n\n"
    )
}

pub fn json(status: u16, body: &str) -> Answer {
    Answer::Json {
        status,
        body: body.into(),
        headers: Vec::new(),
    }
}

pub fn unnamed(status: u16, code: &str) -> Answer {
    Answer::Json {
        status,
        body: format!(r#"{{"error":{{"code":"{code}","message":"scripted"}}}}"#),
        headers: vec![(CONTRACT_HEADER.to_string(), String::new())],
    }
}

pub fn changed_instance(confirmed: &str, taken: Answer) -> Answer {
    Answer::ChangedInstance {
        confirmed: confirmed.into(),
        taken: Box::new(taken),
    }
}

pub fn refusal(status: u16, code: &str) -> Answer {
    json(
        status,
        &format!(r#"{{"error":{{"code":"{code}","message":"scripted"}}}}"#),
    )
}

pub fn stream(frames: Vec<String>, then: Then) -> Answer {
    Answer::Stream { frames, then }
}
