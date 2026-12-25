use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::neither_lost::{Fault, Properties, Rng, Server, THEIRS, opened};
use super::*;
use crate::model::Edit;
use crate::scripted;
use crate::tier_tests::make_library_copy;

fn properties(value: Value) -> Properties {
    value.as_object().cloned().unwrap()
}

// What an editor shows, and the version it opened the item at, which each of its saves names.
#[derive(Clone, Debug)]
struct Editor {
    version: i64,
    shows: Properties,
}

struct Device {
    core: Core,
    store: tempfile::TempDir,
    url: String,
}

impl Device {
    fn new(server: &Arc<Mutex<Server>>, writer: &'static str) -> (Device, scripted::Scripted) {
        let scripted = scripted::Scripted::start();
        let store = tempfile::tempdir().unwrap();
        let url = scripted.url();
        let core = opened(&store, &url);
        make_library_copy(&core);
        store::mark_read_only_read(&core.conn().unwrap()).unwrap();
        let answering = Arc::clone(server);
        scripted.answer_by(move |seen| {
            let mut server = answering.lock().unwrap();
            server.asked_by = writer;
            server.answer(seen)
        });
        let device = Device { core, store, url };
        device.fill();
        (device, scripted)
    }

    fn fill(&self) {
        self.core
            .hydrate(&["core.note".into()], crate::SliceTier::Library)
            .unwrap();
    }

    fn reopen(&mut self) {
        self.core = Core::open_in_memory(None).unwrap();
        self.core = opened(&self.store, &self.url);
    }

    fn open(&self) -> Editor {
        let item = self.core.get(THEIRS).unwrap().unwrap();
        Editor {
            version: item.version,
            shows: item.properties,
        }
    }

    fn queue(&self) -> Vec<QueuedWrite> {
        store::queued_writes(&self.core.conn().unwrap()).unwrap()
    }
}

// One device, and another writer who writes the item on the server.
struct Pair {
    server: Arc<Mutex<Server>>,
    device: Device,
    _answers: scripted::Scripted,
}

impl Pair {
    fn new() -> Pair {
        let mut rows = Server::default();
        rows.make(
            THEIRS,
            None,
            properties(json!({ "title": "their title", "body": "their body" })),
        );
        let server = Arc::new(Mutex::new(rows));
        let (device, answers) = Device::new(&server, "my");
        Pair {
            server,
            device,
            _answers: answers,
        }
    }

    fn theirs(&self, sets: Value) {
        let mut server = self.server.lock().unwrap();
        let mut next = server.rows[THEIRS].now().clone();
        next.extend(properties(sets));
        server.write(THEIRS, next);
    }

    fn save(&self, editor: &Editor, sets: Value) -> QueuedWrite {
        self.device
            .core
            .update_item_as_read(
                THEIRS,
                &Edit {
                    properties: properties(sets),
                    base_version: Some(editor.version),
                    ..Default::default()
                },
            )
            .unwrap()
    }

    fn sync(&self) {
        self.device.core.drain().unwrap();
        self.device.core.catch_up().unwrap();
    }

    fn item(&self) -> Value {
        self.server.lock().unwrap().rows[THEIRS]
            .now()
            .clone()
            .into()
    }

    fn copies(&self) -> Vec<Value> {
        let server = self.server.lock().unwrap();
        server
            .rows
            .iter()
            .filter(|(id, _)| *id != THEIRS)
            .map(|(_, row)| row.now().clone().into())
            .collect()
    }

    // An editor open on this device's waiting body, laid over a body another writer made since.
    fn over_a_hidden_body(&self) -> Editor {
        self.save(&self.device.open(), json!({ "body": "my body" }));
        self.theirs(json!({ "body": "their other body" }));
        self.device.core.catch_up().unwrap();
        let editor = self.device.open();
        assert_eq!(editor.shows["body"], "my body");
        editor
    }

    fn holds_theirs_and_one_copy(&self, body: &str) {
        assert_eq!(
            self.item(),
            json!({ "title": "their title", "body": "their other body" })
        );
        assert_eq!(
            self.copies(),
            [json!({ "title": "their title", "body": body })]
        );
        assert_eq!(Value::Object(self.device.open().shows), self.item());
    }
}

#[test]
fn an_editor_that_showed_waiting_text_saves_to_the_copy_of_it() {
    for drained in [true, false] {
        for reopened in [true, false] {
            let mut pair = Pair::new();
            let editor = pair.over_a_hidden_body();
            pair.sync();
            for save in 0..10 {
                if reopened {
                    pair.device.reopen();
                }
                pair.save(&editor, json!({ "body": format!("my body {save}") }));
                if drained {
                    pair.sync();
                }
            }
            pair.sync();
            pair.holds_theirs_and_one_copy("my body 9");
        }
    }
}

#[test]
fn an_editor_s_saves_in_conflict_make_one_copy() {
    for drained in [true, false] {
        let pair = Pair::new();
        let editor = pair.device.open();
        pair.theirs(json!({ "body": "their other body" }));
        pair.device.core.catch_up().unwrap();
        for save in 0..10 {
            pair.save(&editor, json!({ "body": format!("my body {save}") }));
            if drained {
                pair.sync();
            }
        }
        pair.sync();
        pair.holds_theirs_and_one_copy("my body 9");
    }
}

#[test]
fn an_editor_opened_before_a_lost_answer_was_read_keeps_the_text_it_was_not_shown() {
    for theirs_first in [true, false] {
        let pair = Pair::new();
        let first = pair.device.open();
        if theirs_first {
            pair.theirs(json!({ "body": "their other body" }));
        }
        pair.save(&first, json!({ "body": "my body" }));
        pair.server.lock().unwrap().lose = true;
        pair.device.core.drain().unwrap();
        if !theirs_first {
            pair.theirs(json!({ "body": "their other body" }));
        }
        pair.device.core.catch_up().unwrap();
        let editor = pair.device.open();
        assert_eq!(editor.shows["body"], "my body");
        pair.server.lock().unwrap().lose = false;
        pair.sync();

        pair.save(&editor, json!({ "body": "my body and more" }));
        pair.sync();

        assert_eq!(
            pair.item()["body"],
            "their other body",
            "theirs first {theirs_first}"
        );
        let copies = pair.copies();
        assert!(copies.iter().any(|copy| copy["body"] == "my body and more"));
    }
}

#[test]
fn text_typed_over_an_edit_kept_after_a_restore_waits_with_it() {
    for theirs in [true, false] {
        for released in [true, false] {
            let at = format!("theirs {theirs} released {released}");
            let pair = Pair::new();
            pair.save(&pair.device.open(), json!({ "body": "my body" }));
            pair.sync();
            pair.server.lock().unwrap().restore(1);
            pair.device.core.catch_up().unwrap_err();
            pair.device.fill();
            if theirs {
                pair.theirs(json!({ "body": "their other body" }));
                pair.device.core.catch_up().unwrap();
            }
            let editor = pair.device.open();
            assert_eq!(editor.shows["body"], "my body", "{at}");
            pair.save(&editor, json!({ "body": "my body and more" }));
            pair.save(&editor, json!({ "body": "my body and yet more" }));
            pair.sync();
            let mut queue = pair.device.queue();
            queue.retain(|row| row.verdict == Some(Verdict::Blocked));
            let reasons: Vec<_> = queue.iter().flat_map(|row| &row.reason).collect();
            assert_eq!(
                reasons,
                [
                    "server_restored",
                    "awaiting_dependency",
                    "awaiting_dependency"
                ],
                "{at}"
            );
            let kept = &queue[0].id;
            if released {
                assert!(pair.device.core.release(kept).unwrap(), "{at}");
            } else {
                pair.device.core.withdraw(kept).unwrap();
            }
            pair.sync();
            pair.sync();
            if theirs {
                pair.holds_theirs_and_one_copy("my body and yet more");
            } else {
                assert_eq!(pair.item()["body"], "my body and yet more", "{at}");
                assert_eq!(pair.copies(), Vec::<Value>::new(), "{at}");
            }
        }
    }
}

const WRITERS: [&str; 2] = ["ann", "ben"];

struct Window {
    device: usize,
    id: String,
    editor: Editor,
}

// Two devices, whose editors stay open and go on naming the version they opened an item at.
struct Two {
    server: Arc<Mutex<Server>>,
    devices: Vec<Device>,
    _answers: Vec<scripted::Scripted>,
    rng: Rng,
    windows: Vec<Window>,
    typed: u32,
    withdrawn: HashSet<String>,
    told: Vec<String>,
}

impl Two {
    fn new(seed: u64) -> Two {
        let mut rows = Server::default();
        rows.make(
            THEIRS,
            None,
            properties(json!({ "title": "the title", "body": "the body" })),
        );
        let server = Arc::new(Mutex::new(rows));
        let (devices, answers) = WRITERS
            .iter()
            .map(|writer| Device::new(&server, writer))
            .unzip();
        Two {
            server,
            devices,
            _answers: answers,
            rng: Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1),
            windows: Vec::new(),
            typed: 0,
            withdrawn: HashSet::new(),
            told: Vec::new(),
        }
    }

    fn open(&mut self, device: usize) {
        let held = self.devices[device].core.held_items().unwrap().rows;
        let at = if self.rng.one_in(4) {
            self.rng.below(held.len() as u64) as usize
        } else {
            held.iter().position(|item| item.id == THEIRS).unwrap()
        };
        let Some(item) = self.devices[device].core.get(&held[at].id).unwrap() else {
            return;
        };
        self.told.push(format!(
            "{} opens {} at {} {:?}",
            WRITERS[device],
            &item.id[..8],
            item.version,
            item.properties
        ));
        self.windows.push(Window {
            device,
            id: item.id,
            editor: Editor {
                version: item.version,
                shows: item.properties,
            },
        });
        if self.windows.len() > 4 {
            let at = self.rng.below(4) as usize;
            self.windows.remove(at);
        }
    }

    fn save(&mut self) {
        if self.windows.is_empty() {
            return;
        }
        let at = self.rng.below(self.windows.len() as u64) as usize;
        let Window {
            device,
            ref id,
            ref editor,
        } = self.windows[at];
        let (id, mut shows, version) = (id.clone(), editor.shows.clone(), editor.version);
        let mut sent = if self.rng.one_in(4) {
            shows.clone()
        } else {
            Properties::new()
        };
        let fields: &[&str] =
            [&["body"][..], &["body"], &["title"], &["title", "body"]][self.rng.below(4) as usize];
        let mut typed = Vec::new();
        for field in fields {
            self.typed += 1;
            let value = Value::from(format!("{} {field} {}", WRITERS[device], self.typed));
            typed.push((
                value.as_str().unwrap().to_string(),
                vec![shows.get(*field).cloned().unwrap_or_default()],
            ));
            sent.insert((*field).into(), value.clone());
            shows.insert((*field).into(), value);
        }
        let edit = Edit {
            properties: sent,
            base_version: Some(version),
            ..Default::default()
        };
        self.server.lock().unwrap().over.extend(typed.clone());
        if self.devices[device].core.get(&id).unwrap().is_none() {
            self.windows.remove(at);
            return;
        }
        let saved = self.devices[device].core.update_item_as_read(&id, &edit);
        self.told.push(format!(
            "{} saves {:?} of {} as read at {version}: {:?}",
            WRITERS[device],
            edit.properties,
            &id[..8],
            saved.as_ref().map(|row| (
                row.item_id.as_ref().map(|id| id[..8].to_string()),
                row.base_version
            ))
        ));
        if saved.is_ok() {
            self.windows[at].editor.shows = shows;
        } else {
            for (value, _) in &typed {
                self.server.lock().unwrap().over.remove(value);
            }
            self.windows.remove(at);
        }
    }

    fn turn(&mut self) {
        let device = self.rng.below(2) as usize;
        match self.rng.below(16) {
            0..=2 => self.open(device),
            3..=7 => self.save(),
            8 | 9 => self.drain(device),
            10 | 11 => {
                let caught_up = self.devices[device].core.catch_up();
                self.told.push(format!(
                    "{} catches up {:?}",
                    WRITERS[device],
                    caught_up.err()
                ));
            }
            12 => {
                self.told.push(format!("{} reopens", WRITERS[device]));
                self.devices[device].reopen();
            }
            13 => {
                let was = self.faults(Fault::None, false);
                self.told.push(format!("{} fills", WRITERS[device]));
                self.devices[device].fill();
                self.faults(was.0, was.1);
            }
            14 => {
                let fault = [
                    Fault::None,
                    Fault::None,
                    Fault::CopiesDropped,
                    Fault::WritesDropped,
                    Fault::ReadsDropped,
                ][self.rng.below(5) as usize];
                let lose = self.rng.one_in(3);
                self.told.push(format!("{fault:?}, answer lost {lose}"));
                self.faults(fault, lose);
            }
            _ => self.withdraw(device),
        }
    }

    fn faults(&self, fault: Fault, lose: bool) -> (Fault, bool) {
        let mut server = self.server.lock().unwrap();
        let was = (server.fault, server.lose);
        (server.fault, server.lose) = (fault, lose);
        was
    }

    fn drain(&mut self, device: usize) {
        let report = self.devices[device].core.drain();
        self.told.push(format!(
            "{} drains {:?}",
            WRITERS[device],
            report.map(|report| (
                report.unavailable,
                report
                    .verdicts
                    .iter()
                    .map(|told| (told.verdict, told.reason.clone()))
                    .collect::<Vec<_>>()
            ))
        ));
    }

    fn withdraw(&mut self, device: usize) {
        let was = self.faults(Fault::None, false);
        let waiting: Vec<QueuedWrite> = self.devices[device]
            .queue()
            .into_iter()
            .filter(|row| row.withdrawable())
            .collect();
        if !waiting.is_empty() {
            let row = &waiting[self.rng.below(waiting.len() as u64) as usize];
            let words = row.body["properties"]
                .as_object()
                .into_iter()
                .flat_map(|sent| sent.values())
                .filter_map(Value::as_str)
                .map(str::to_string);
            self.withdrawn.extend(words);
            let taken = self.devices[device].core.withdraw(&row.id);
            self.told.push(format!(
                "{} withdraws {}: {taken:?}",
                WRITERS[device], row.body
            ));
        }
        self.faults(was.0, was.1);
    }

    fn release(&mut self) {
        for device in &self.devices {
            for row in device.queue() {
                if row.verdict == Some(Verdict::Blocked) {
                    device.core.release(&row.id).unwrap();
                }
            }
        }
    }

    fn told(&self) -> String {
        let queues: Vec<String> = self
            .devices
            .iter()
            .flat_map(Device::queue)
            .map(|row| {
                format!(
                    "{:?} {:?} on {:?} {:?} {}",
                    row.verdict, row.reason, row.item_id, row.base_version, row.body
                )
            })
            .collect();
        let server = self.server.lock().unwrap();
        let rows: Vec<String> = server
            .rows
            .iter()
            .map(|(id, row)| format!("{id} {:?}", row.versions))
            .collect();
        format!(
            "{}\nqueues\n{}\nserver\n{}",
            self.told.join("\n"),
            queues.join("\n"),
            rows.join("\n")
        )
    }

    fn check(&self) {
        let wrong = self.server.lock().unwrap().wrong.clone();
        assert!(wrong.is_empty(), "{wrong:?}\n{}", self.told());
        let kept: String = self
            .devices
            .iter()
            .flat_map(Device::queue)
            .filter(|row| {
                !matches!(
                    row.verdict,
                    Some(Verdict::Accepted | Verdict::Merged | Verdict::Conflicted)
                )
            })
            .map(|row| row.body.to_string())
            .collect();
        let gone: Vec<String> = {
            let server = self.server.lock().unwrap();
            server
                .over
                .keys()
                .filter(|value| {
                    !server.landed.contains(*value)
                        && !self.withdrawn.contains(*value)
                        && !kept.contains(&format!("\"{value}\""))
                })
                .cloned()
                .collect()
        };
        assert!(gone.is_empty(), "{gone:?} went\n{}", self.told());
    }
}

fn two_devices_keep_each_other_s_words(seed: u64) {
    let mut two = Two::new(seed);
    for _ in 0..40 {
        two.turn();
        two.check();
    }
    two.faults(Fault::None, false);
    for _ in 0..4 {
        two.release();
        for device in 0..2 {
            two.drain(device);
            two.devices[device].core.catch_up().unwrap();
        }
        two.check();
    }
    let waiting: Vec<QueuedWrite> = two
        .devices
        .iter()
        .flat_map(Device::queue)
        .filter(|row| matches!(row.verdict, None | Some(Verdict::Blocked | Verdict::Dead)))
        .collect();
    assert!(waiting.is_empty(), "{waiting:?}\n{}", two.told());
    let served = two.server.lock().unwrap().rows[THEIRS].now().clone();
    for device in &two.devices {
        assert_eq!(device.open().shows, served, "{}", two.told());
    }
}

#[test]
fn an_editor_that_stays_open_never_replaces_text_its_person_was_not_shown() {
    let seeds = [
        43, 84, 181, 213, 254, 297, 343, 361, 364, 395, 512, 528, 2758,
    ];
    std::thread::scope(|scope| {
        for seed in seeds {
            scope.spawn(move || two_devices_keep_each_other_s_words(seed));
        }
    });
}
