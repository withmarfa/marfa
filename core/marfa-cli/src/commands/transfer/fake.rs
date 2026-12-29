//! A transfer server that plays a script, for the tests of the commands that drive one.

use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::door::{Received, read_request};

pub const ID: &str = "01a10123-8ec2-756e-a756-a708a7aea702";
const AT: &str = "2026-10-03T09:30:00.000Z";
pub const HASH: &str = "sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

pub struct Script {
    /// Reads of the transfer that answer `reading` before it previews or ends.
    pub reading: usize,
    /// Reads that answer `writing` after the confirm, before it ends.
    pub writing: usize,
    pub preview: Value,
    pub report: Value,
    /// The phase it ends in once written, or once read for an export.
    pub end: &'static str,
    pub error: Option<Value>,
    /// Ends failed with `error` instead of previewing.
    pub fail_reading: bool,
    /// The read of the transfer, counted from 1, whose connection is closed with no answer.
    pub drop_read: Option<usize>,
    pub file: Vec<u8>,
    /// The first this many requests for the file are answered with a promise of more bytes than they send, then the connection is closed.
    pub cut_file: usize,
    /// After the cut requests, the next this many are answered whole by their length but hold half the bytes.
    pub short_file: usize,
    /// Each request for the file is answered `404`.
    pub refuse_file: bool,
    /// The file's answer sends half its bytes, then raises the command's stop and stays silent with the connection open. Only for a test run in a process of its own.
    pub stall_file: bool,
    /// The read of the transfer, counted from 1, answered `503` with a `Retry-After` of an hour.
    pub limit_read: Option<usize>,
    /// The read of the transfer, counted from 1, that raises the command's stop as Ctrl-C does. Only for a test run in a process of its own.
    pub stop_at_read: Option<usize>,
    /// The first this many starts are made, and their answers dropped.
    pub cut_start: usize,
    /// After those, the next this many starts are answered `409 idempotency_key_in_flight` and make nothing.
    pub in_flight: usize,
    /// The starts after the dropped and held ones are answered `500` and make nothing.
    pub break_start: bool,
    /// Each start is answered `429` with a `Retry-After` of an hour and makes nothing.
    pub limit_start: bool,
    /// Reads of the transfer that answer `queued` before it reads.
    pub queued: usize,
    /// The confirm is made and its answer dropped.
    pub cut_confirm: bool,
    /// Each read of the transfer after the confirm is answered `503`.
    pub fail_reads_after_confirm: bool,
    /// Each cancel is answered `500`.
    pub refuse_cancel: bool,
    /// Each cancel is dropped with no answer.
    pub cut_cancel: bool,
    /// Each confirm is refused `400`.
    pub refuse_confirm: bool,
    /// Answers the transfer without its preview and report, as to a holder that may no longer read them.
    pub withheld: bool,
}

impl Default for Script {
    fn default() -> Script {
        Script {
            reading: 1,
            writing: 1,
            preview: preview(json!([])),
            report: report(json!({})),
            end: "completed",
            error: None,
            fail_reading: false,
            drop_read: None,
            file: Vec::new(),
            cut_file: 0,
            short_file: 0,
            refuse_file: false,
            stall_file: false,
            limit_read: None,
            stop_at_read: None,
            cut_start: 0,
            in_flight: 0,
            break_start: false,
            limit_start: false,
            queued: 0,
            cut_confirm: false,
            fail_reads_after_confirm: false,
            refuse_cancel: false,
            cut_cancel: false,
            refuse_confirm: false,
            withheld: false,
        }
    }
}

pub struct Answered {
    pub request: Received,
    pub status: u16,
    pub body: Value,
}

struct State {
    script: Script,
    kind: &'static str,
    phase: &'static str,
    reads: usize,
    since: usize,
    canceled_while: Option<&'static str>,
    started: Option<Value>,
    start_requests: usize,
    keys: Vec<String>,
    queued_left: usize,
    confirmed: bool,
    file_requests: usize,
}

pub struct Fake {
    pub url: String,
    state: Arc<Mutex<State>>,
    asked: Arc<Mutex<Vec<Received>>>,
    answered: Arc<Mutex<Vec<Answered>>>,
}

/// A preview with these records, counted by their outcomes.
pub fn preview(records: Value) -> Value {
    let list = records.as_array().cloned().unwrap_or_default();
    let count = |outcome: &str| {
        list.iter()
            .filter(|record| record["outcome"] == outcome)
            .count()
    };
    json!({
        "counts": {
            "new": count("new"),
            "changed": count("changed"),
            "unchanged": count("unchanged"),
            "refused": count("refused"),
        },
        "columns": [{ "header": "Name", "to": "name" }],
        "new_table": null,
        "column_hints": [],
        "samples": [],
        "records": list,
        "records_total": list.len(),
        "records_listed": true,
    })
}

/// An import's report with these fields over an empty one.
pub fn report(fields: Value) -> Value {
    let mut report = json!({
        "saved": true,
        "complete": true,
        "created": 0,
        "updated": 0,
        "unchanged": 0,
        "refused": [],
        "changed_since_preview": [],
        "failed": [],
        "unsettled": [],
        "links_not_written": [],
        "not_attempted": 0,
        "stopped": null,
        "table": null,
        "table_maybe": null,
        "undo": {
            "row_batches": [],
            "created_items": [],
            "changed_items": [],
            "added_links": [],
            "moved_links": [],
            "removed_links": [],
        },
        "totals": {
            "refused": 0,
            "changed_since_preview": 0,
            "failed": 0,
            "unsettled": 0,
            "links_not_written": 0,
        },
    });
    if let (Some(into), Some(fields)) = (report.as_object_mut(), fields.as_object()) {
        into.extend(fields.clone());
    }
    report
}

pub fn export_report(fields: Value) -> Value {
    let mut report = json!({
        "complete": true,
        "stopped": null,
        "format": "csv",
        "records": 0,
        "size_bytes": 0,
        "file_name": "export.csv",
        "type": null,
        "left_out": {},
        "in_bin": 0,
        "formula_cells": 0,
        "guarded_cells": 0,
        "undeclared_records": 0,
        "undeclared_names": [],
        "withheld_records": 0,
    });
    if let (Some(into), Some(fields)) = (report.as_object_mut(), fields.as_object()) {
        into.extend(fields.clone());
    }
    report
}

fn send(stream: &mut TcpStream, status: u16, content_type: &str, body: &[u8], length: usize) {
    let _ = write!(
        stream,
        "HTTP/1.1 {status} Answer\r\nContent-Type: {content_type}\r\n{}: {}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n",
        marfa_core::http::CONTRACT_HEADER,
        marfa_core::contract::CONTRACT_VERSION,
    );
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

impl State {
    fn transfer(&self) -> Value {
        let ended = super::poll::ENDED.contains(&self.phase);
        let mut transfer = json!({
            "id": ID,
            "kind": self.kind,
            "phase": self.phase,
            "created_at": AT,
            "updated_at": AT,
            "progress": {
                "records": 2, "sent": 0, "created": 0, "updated": 0,
                "unchanged": 0, "refused": 0, "failed": 0,
            },
        });
        let started = self.started.clone().unwrap_or_default();
        if self.kind == "import" {
            transfer["confirm"] = json!(false);
            let mut target = json!({ "kind": "rows" });
            for field in ["item", "table", "type", "name"] {
                if let Some(value) = started.get(field) {
                    target[field] = value.clone();
                }
            }
            if let Some(title) = started.get("new_table") {
                target = json!({ "kind": "new_table", "title": title });
            } else if started.get("type").is_some() {
                target["kind"] = json!("items");
            }
            transfer["target"] = target;
            if matches!(self.phase, "previewed" | "writing") || (ended && !self.script.fail_reading)
            {
                transfer["preview"] = self.script.preview.clone();
            }
        } else {
            let mut export = json!({});
            for field in [
                "format",
                "type",
                "filter",
                "time_zone",
                "view",
                "item",
                "table",
                "guard_formulas",
            ] {
                if let Some(value) = started.get(field) {
                    export[field] = value.clone();
                }
            }
            transfer["export"] = export;
        }
        if ended {
            transfer["finished_at"] = json!(AT);
            match self.canceled_while {
                Some(before) if self.kind == "import" => {
                    transfer["report"] = if before == "writing" {
                        let mut stopped = self.script.report.clone();
                        stopped["complete"] = json!(false);
                        stopped["stopped"] = json!(
                            "Canceled. What was saved before then stands, and the rest was not sent."
                        );
                        stopped
                    } else {
                        report(json!({
                            "saved": false,
                            "complete": false,
                            "stopped": "Canceled before it was confirmed. Nothing was saved.",
                        }))
                    };
                }
                Some(_) => {}
                None if self.phase == "failed" => {
                    if let Some(error) = &self.script.error {
                        transfer["error"] = error.clone();
                    }
                    if !self.script.fail_reading {
                        transfer["report"] = self.script.report.clone();
                    }
                }
                None => transfer["report"] = self.script.report.clone(),
            }
        }
        if self.script.withheld
            && let Some(fields) = transfer.as_object_mut()
        {
            fields.remove("preview");
            fields.remove("report");
            fields.insert("withheld".into(), json!(true));
        }
        transfer
    }

    fn read(&mut self) {
        self.since += 1;
        match self.phase {
            "queued" if self.queued_left > 0 => self.queued_left -= 1,
            "queued" | "reading" if self.since > self.script.reading => {
                self.since = 0;
                self.phase = if self.script.fail_reading {
                    "failed"
                } else if self.kind == "import" {
                    "previewed"
                } else {
                    self.script.end
                };
            }
            "queued" => self.phase = "reading",
            "writing" if self.since > self.script.writing => self.phase = self.script.end,
            _ => {}
        }
    }
}

impl Fake {
    pub fn start(script: Script) -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let queued_left = script.queued;
        let state = Arc::new(Mutex::new(State {
            script,
            kind: "import",
            phase: "queued",
            reads: 0,
            since: 0,
            canceled_while: None,
            started: None,
            start_requests: 0,
            keys: Vec::new(),
            queued_left,
            confirmed: false,
            file_requests: 0,
        }));
        let asked: Arc<Mutex<Vec<Received>>> = Arc::default();
        let answered: Arc<Mutex<Vec<Answered>>> = Arc::default();
        let (held, kept, replies) = (state.clone(), asked.clone(), answered.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let request = read_request(&mut stream);
                kept.lock().unwrap().push(request.clone());
                let mut state = held.lock().unwrap();
                let answer = state.answer(&request, &mut stream);
                if let Some((status, body)) = answer {
                    let text = body.to_string();
                    // The command can return and take the replies as soon as it receives the last byte.
                    replies.lock().unwrap().push(Answered {
                        request,
                        status,
                        body,
                    });
                    send(
                        &mut stream,
                        status,
                        "application/json",
                        text.as_bytes(),
                        text.len(),
                    );
                }
            }
        });
        Fake {
            url,
            state,
            asked,
            answered,
        }
    }

    pub fn asked(&self) -> Vec<Received> {
        self.asked.lock().unwrap().clone()
    }

    pub fn answered(&self) -> Vec<Answered> {
        std::mem::take(&mut *self.answered.lock().unwrap())
    }

    /// A fake whose transfer is an export that has already completed, as `transfers file` finds one.
    pub fn finished_export(script: Script) -> Fake {
        let fake = Fake::start(script);
        {
            let mut state = fake.state.lock().unwrap();
            state.kind = "export";
            state.phase = "completed";
            state.started = Some(json!({ "format": "csv" }));
        }
        fake
    }

    pub fn phase(&self) -> &'static str {
        self.state.lock().unwrap().phase
    }

    /// How many transfers the starts made: one for each `Idempotency-Key` that was answered or dropped.
    pub fn made(&self) -> usize {
        self.state.lock().unwrap().keys.len()
    }

    pub fn said(&self, method: &str, ending: &str) -> usize {
        self.asked()
            .iter()
            .filter(|request| request.method() == method && request.path().ends_with(ending))
            .count()
    }
}

impl State {
    /// The status and body to answer with, or `None` when the answer was written or dropped here.
    fn answer(&mut self, request: &Received, stream: &mut TcpStream) -> Option<(u16, Value)> {
        let transfer = format!("/transfers/{ID}");
        let path = request.path().to_string();
        match (request.method(), path.as_str()) {
            ("POST", "/blobs") => Some((
                201,
                json!({ "hash": HASH, "mime_type": "text/csv", "size_bytes": request.body.len() }),
            )),
            ("POST", "/transfers") => {
                self.start_requests += 1;
                let asked = self.start_requests;
                let cut = self.script.cut_start;
                if asked > cut && asked <= cut + self.script.in_flight {
                    return Some((
                        409,
                        refusal("idempotency_key_in_flight", "The key is held."),
                    ));
                }
                if self.script.limit_start {
                    let text = refusal("rate_limited", "Slow down.").to_string();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 429 Slow\r\nContent-Type: application/json\r\nRetry-After: 3600\r\n{}: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                        marfa_core::http::CONTRACT_HEADER,
                        marfa_core::contract::CONTRACT_VERSION,
                        text.len(),
                    );
                    return None;
                }
                if self.script.break_start && asked > cut + self.script.in_flight {
                    return Some((500, refusal("internal", "Broken.")));
                }
                let key = request.header("idempotency-key").unwrap_or_default();
                if !self.keys.iter().any(|made| made.as_str() == key) {
                    self.keys.push(key.to_string());
                    let body: Value = serde_json::from_str(&request.body).unwrap_or_default();
                    if let Some(import) = body.get("import") {
                        self.started = Some(import.clone());
                    } else {
                        self.kind = "export";
                        self.started = body.get("export").cloned();
                    }
                }
                if asked <= cut {
                    return None;
                }
                Some((202, self.transfer()))
            }
            ("GET", held)
                if held == transfer && self.confirmed && self.script.fail_reads_after_confirm =>
            {
                Some((503, refusal("unavailable", "Busy.")))
            }
            ("GET", held) if held == transfer => {
                self.reads += 1;
                if self.script.drop_read == Some(self.reads) {
                    return None;
                }
                if self.script.limit_read == Some(self.reads) {
                    let text = refusal("unavailable", "Busy.").to_string();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 503 Busy\r\nContent-Type: application/json\r\nRetry-After: 3600\r\n{}: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                        marfa_core::http::CONTRACT_HEADER,
                        marfa_core::contract::CONTRACT_VERSION,
                        text.len(),
                    );
                    return None;
                }
                if self.script.stop_at_read == Some(self.reads) {
                    crate::interrupt::raise_for_test();
                }
                self.read();
                Some((200, self.transfer()))
            }
            ("POST", held)
                if held == format!("{transfer}/confirm") && self.script.refuse_confirm =>
            {
                Some((400, refusal("invalid", "Refused.")))
            }
            ("POST", held) if held == format!("{transfer}/confirm") => {
                if self.phase != "previewed" {
                    return Some((409, refusal("transfer_not_previewed", "Not previewed.")));
                }
                self.phase = "writing";
                self.since = 0;
                self.confirmed = true;
                if self.script.cut_confirm {
                    return None;
                }
                Some((202, self.transfer()))
            }
            ("POST", held) if held == format!("{transfer}/cancel") && self.script.cut_cancel => {
                None
            }
            ("POST", held) if held == format!("{transfer}/cancel") && self.script.refuse_cancel => {
                Some((500, refusal("internal", "Broken.")))
            }
            ("POST", held) if held == format!("{transfer}/cancel") => {
                if !super::poll::ENDED.contains(&self.phase) {
                    self.canceled_while = Some(self.phase);
                    self.phase = "canceled";
                }
                Some((200, self.transfer()))
            }
            ("GET", held) if held == format!("{transfer}/file") => {
                self.file_requests += 1;
                if self.script.refuse_file {
                    return Some((404, refusal("not_found", "The file is no longer kept.")));
                }
                let file = &self.script.file;
                let cut = self.script.cut_file;
                if self.file_requests <= cut {
                    send(stream, 200, "text/csv", &file[..file.len() / 2], file.len());
                } else if self.file_requests <= cut + self.script.short_file {
                    let half = &file[..file.len() / 2];
                    send(stream, 200, "text/csv", half, half.len());
                } else if self.script.stall_file {
                    let mut held = stream.try_clone().unwrap();
                    let half = file[..file.len() / 2].to_vec();
                    let length = file.len();
                    std::thread::spawn(move || {
                        send(&mut held, 200, "text/csv", &half, length);
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        crate::interrupt::stop().store(true, std::sync::atomic::Ordering::Release);
                        std::thread::sleep(std::time::Duration::from_secs(30));
                    });
                } else {
                    send(stream, 200, "text/csv", file, file.len());
                }
                None
            }
            _ => Some((404, refusal("not_found", "No such route."))),
        }
    }
}

fn refusal(code: &str, message: &str) -> Value {
    json!({ "error": { "code": code, "message": message } })
}
