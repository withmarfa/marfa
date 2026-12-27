use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use marfa_rules::conflict::{self, ItemFields, MergePolicy, Stale, Strategy, same};
use serde_json::{Map, Value};

use super::*;
use crate::model::{Draft, Edit};
use crate::scripted::{self, Answer as Scripted, Seen, Then};
use crate::tier_tests::make_library_copy;

pub(super) type Properties = Map<String, Value>;

pub(super) const THEIRS: &str = "01a00000-0000-7000-8000-000000000000";
pub(super) const FIELDS: [&str; 2] = ["title", "body"];

pub(super) struct Rng(pub(super) u64);

impl Rng {
    pub(super) fn below(&mut self, most: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % most
    }

    pub(super) fn one_in(&mut self, odds: u64) -> bool {
        self.below(odds) == 0
    }
}

fn print_of(properties: &Properties, key: Option<&str>) -> Option<String> {
    crate::fingerprints::of_item(
        "core.note",
        Some("library"),
        "2026-01-01T00:00:00.000Z",
        key,
        properties,
    )
}

pub(super) struct Row {
    pub(super) key: Option<String>,
    pub(super) versions: Vec<Properties>,
    pub(super) updated: u64,
}

impl Row {
    pub(super) fn now(&self) -> &Properties {
        self.versions.last().unwrap()
    }

    fn version(&self) -> i64 {
        self.versions.len() as i64
    }
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(super) enum Fault {
    #[default]
    None,
    CopiesDropped,
    CopiesRefused,
    WritesDropped,
    ReadsDropped,
}

#[derive(Default)]
pub(super) struct Server {
    pub(super) rows: HashMap<String, Row>,
    pub(super) events: Vec<Value>,
    pub(super) clock: u64,
    pub(super) kept: HashMap<String, (u16, Value)>,
    pub(super) fault: Fault,
    pub(super) lose: bool,
    // What the copy showed where a person typed each value.
    pub(super) over: HashMap<String, Vec<Value>>,
    pub(super) landed: HashSet<String>,
    pub(super) wrong: Vec<String>,
    // Whose request is being answered, as the first word of each value they type.
    pub(super) asked_by: &'static str,
    went_back: bool,
}

impl Server {
    pub(super) fn served(&self, id: &str, version: i64) -> Option<&Properties> {
        let at = usize::try_from(version - 1).ok()?;
        self.rows.get(id)?.versions.get(at)
    }

    fn shown(&self, id: &str) -> Value {
        let row = &self.rows[id];
        json!({
            "id": id, "type": "core.note", "properties": row.now(), "state": "active",
            "tier": "library", "version": row.version(), "schema_version": 1,
            "source": "reader", "source_id": row.key,
            "fingerprint": print_of(row.now(), row.key.as_deref()),
            "occurred_at": "2026-01-01T00:00:00.000Z", "created_at": "2026-01-01T00:00:00.000Z",
            "updated_at": format!("2026-01-02T{:02}:{:02}:{:02}.000Z", row.updated / 3600, row.updated / 60 % 60, row.updated % 60),
            "last_activity_at": "2026-01-02T00:00:00.000Z",
        })
    }

    pub(super) fn write(&mut self, id: &str, properties: Properties) {
        for value in properties.values().filter_map(Value::as_str) {
            self.landed.insert(value.into());
        }
        self.clock += 1;
        let clock = self.clock;
        let row = self.rows.get_mut(id).unwrap();
        row.versions.push(properties);
        row.updated = clock;
        let payload = json!({
            "event_type": "item.updated", "item": self.shown(id),
            "metadata": { "tags": [] }, "listed": true,
        });
        self.events.push(payload);
    }

    // Puts the server back to where it stood `back` writes ago.
    pub(super) fn restore(&mut self, back: usize) {
        for event in self.events.split_off(self.events.len() - back).iter().rev() {
            let id = event["item"]["id"].as_str().unwrap();
            let row = self.rows.get_mut(id).unwrap();
            row.versions.pop();
            if row.versions.is_empty() {
                self.rows.remove(id);
            }
        }
        self.kept.clear();
        self.went_back = true;
    }

    fn typed_over(&self, value: &Value, was: &Value) -> bool {
        let shown = value.as_str().and_then(|value| self.over.get(value));
        shown
            .into_iter()
            .flatten()
            .any(|over| over == was || self.typed_over(over, was))
    }

    fn edit(&mut self, id: &str, body: &Value) -> (u16, Value) {
        let current = self.rows[id].now().clone();
        let version = self.rows[id].version();
        let named = body["version"].as_i64().unwrap();
        let whole = store::replaces_properties(body);
        let sent = body["properties"].as_object().cloned().unwrap_or_default();
        let key = self.rows[id].key.clone();
        let refused = |code: &str| {
            let error =
                json!({ "error": { "code": code, "message": code }, "current": self.shown(id) });
            (409, error)
        };
        let ancestor = self.served(id, named);
        let proven = ancestor.filter(|ancestor| {
            body["fingerprint"].is_null()
                || body["fingerprint"].as_str().map(str::to_string)
                    == print_of(ancestor, key.as_deref())
        });
        if body["version_match"] == "exact" && (named != version || proven.is_none()) {
            return refused("version_conflict");
        }
        let Some(ancestor) = proven.cloned() else {
            return refused("ancestor_unavailable");
        };
        let mut resolution = Value::Null;
        let next = if named == version {
            conflict::laid_over(&current, &sent, whole)
        } else {
            let cleared: Vec<String> = ancestor
                .keys()
                .filter(|name| whole && !sent.contains_key(*name))
                .cloned()
                .collect();
            let fields = ItemFields::default();
            let stale = Stale {
                sent: &sent,
                cleared: &cleared,
                fields: &fields,
                current: &current,
                current_fields: &fields,
                ancestor: &ancestor,
                ancestor_fields: &fields,
            };
            let detection = conflict::detect(&stale);
            match detection.merged {
                Some(merged) => merged,
                None => {
                    let policy = MergePolicy {
                        default: Some(Strategy::KeepBothCopies),
                        ..Default::default()
                    };
                    let plan = conflict::plan(&stale, &detection, &policy);
                    let copy = uuid::Uuid::now_v7().to_string();
                    let kept = conflict::copy_properties(&stale, &plan.keep_both);
                    self.make(&copy, None, kept);
                    let strategy: Map<String, Value> = plan
                        .strategies
                        .iter()
                        .map(|(name, strategy)| (name.clone(), strategy.word().into()))
                        .collect();
                    resolution = json!({
                        "fields": detection.conflicting, "strategy": strategy,
                        "conflicted_copy_id": copy, "ancestor_version": named,
                    });
                    plan.merged
                }
            }
        };
        for field in FIELDS {
            let [was, now] = [&current, &next].map(|held| held.get(field).unwrap_or(&Value::Null));
            // A conflicted copy starts from the item, which keeps what the copy took of it.
            let copied = id != THEIRS
                && same(
                    was,
                    self.rows[id].versions[0].get(field).unwrap_or(&Value::Null),
                );
            let anothers = writer(was).is_some_and(|writer| writer != self.asked_by) && !copied;
            if !same(was, now) && anothers && !self.typed_over(now, was) {
                self.wrong
                    .push(format!("{now} replaced {was}, which its person never saw"));
            }
        }
        let stands = resolution.is_null() && same(&next.clone().into(), &current.into());
        if !stands {
            self.write(id, next);
        }
        let mut answer = json!({ "item": self.shown(id), "acknowledged": stands });
        if !resolution.is_null() {
            answer["conflict_resolution"] = resolution;
        }
        (200, answer)
    }

    pub(super) fn make(&mut self, id: &str, key: Option<String>, properties: Properties) {
        self.rows.insert(
            id.into(),
            Row {
                key,
                versions: Vec::new(),
                updated: 0,
            },
        );
        self.write(id, properties);
    }

    fn create(&mut self, body: &Value) -> (u16, Value) {
        let sent = body["properties"].as_object().cloned().unwrap_or_default();
        let id = body["id"].as_str().map(str::to_string);
        if body.get("conflicted_copy_of").is_some() {
            if self.fault == Fault::CopiesRefused {
                let error = json!({ "error": { "code": "link_taken", "message": "taken" } });
                return (409, error);
            }
            let id = id.unwrap();
            if self.rows.contains_key(&id) {
                return (
                    200,
                    json!({ "item": self.shown(&id), "acknowledged": true }),
                );
            }
            self.make(&id, None, sent);
            return (201, json!({ "item": self.shown(&id) }));
        }
        if let Some(id) = id.filter(|_| body.get("source_id").is_none()) {
            if self.rows.contains_key(&id) {
                let error = json!({ "error": { "code": "item_exists", "message": "exists", "details": { "existing_id": id } } });
                return (409, error);
            }
            self.make(&id, None, sent);
            return (201, json!({ "item": self.shown(&id) }));
        }
        let next = conflict::laid_over(self.rows[THEIRS].now(), &sent, false);
        let stands = same(
            &next.clone().into(),
            &self.rows[THEIRS].now().clone().into(),
        );
        if !stands {
            self.write(THEIRS, next);
        }
        (
            200,
            json!({ "item": self.shown(THEIRS), "acknowledged": stands }),
        )
    }

    pub(super) fn answer(&mut self, seen: &Seen) -> Scripted {
        let path: Vec<&str> = seen.path.trim_matches('/').split('/').collect();
        let body: Value = serde_json::from_slice(&seen.body).unwrap_or_default();
        let write =
            seen.method != "GET" && !matches!(path.as_slice(), ["items", "lookup" | "bulk-get"]);
        if write && self.fault == Fault::WritesDropped
            || !write && path[0] == "items" && self.fault == Fault::ReadsDropped
            || body.get("conflicted_copy_of").is_some() && self.fault == Fault::CopiesDropped
        {
            return Scripted::Dropped;
        }
        if write {
            let key = seen.idempotency_key.clone().unwrap();
            let replayed = self.kept.contains_key(&key);
            let (status, answer) = match self.kept.get(&key) {
                Some(kept) => kept.clone(),
                None if seen.method == "PATCH" && self.rows.contains_key(path[1]) => {
                    self.edit(path[1], &body)
                }
                None if seen.method == "PATCH" => {
                    let gone = json!({ "error": { "code": "item_not_found", "message": "gone" } });
                    (404, gone)
                }
                None => self.create(&body),
            };
            self.kept.insert(key, (status, answer.clone()));
            if std::mem::take(&mut self.lose) {
                return Scripted::Dropped;
            }
            let mut answer = scripted::json(status, &answer.to_string());
            if let Scripted::Json { headers, .. } = &mut answer
                && replayed
            {
                headers.push(("Idempotency-Replayed".into(), "true".into()));
            }
            return answer;
        }
        match path.as_slice() {
            [""] => scripted::root(scripted::INSTANCE),
            ["events"] => self.stream(seen),
            ["types"] => scripted::certified(scripted::types(&[("core.note", None)])),
            ["edge-types"] => scripted::certified(scripted::edge_types(&[])),
            ["keys", "current"] => scripted::certified(scripted::json(
                200,
                r#"{"source":"reader","type_permissions":{"core.note":"write"}}"#,
            )),
            ["edges"] => {
                scripted::certified(scripted::json(200, r#"{"data":[],"next_cursor":null}"#))
            }
            ["items"] => {
                let data: Vec<Value> = self
                    .rows
                    .keys()
                    .map(|id| {
                        json!({ "item": self.shown(id), "metadata": { "tags": [] }, "listed": true })
                    })
                    .collect();
                let page = json!({ "data": data, "next_cursor": null });
                scripted::certified(scripted::json(200, &page.to_string()))
            }
            ["items", "bulk-get"] => {
                let ids: Vec<&str> = body["ids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .filter(|id| self.rows.contains_key(*id))
                    .collect();
                let found = json!({
                    "data": ids.iter().map(|id| self.shown(id)).collect::<Vec<_>>(),
                    "metadata": ids
                        .iter()
                        .map(|id| json!({ "item_id": id, "tags": [], "extensions": {} }))
                        .collect::<Vec<_>>(),
                    "listed": vec![true; ids.len()],
                });
                scripted::certified(scripted::json(200, &found.to_string()))
            }
            ["items", "lookup"] => {
                let mut item = self.shown(THEIRS);
                item["edges"] = json!({});
                let found = json!({ "data": [item], "tombstones": [] });
                scripted::json(200, &found.to_string())
            }
            ["items", id, "versions"] if self.rows.contains_key(*id) => {
                let row = &self.rows[*id];
                let data: Vec<Value> = (1..)
                    .zip(&row.versions)
                    .map(|(version, properties)| {
                        json!({
                            "version": version, "type": "core.note", "tier": "library",
                            "occurred_at": "2026-01-01T00:00:00.000Z", "source_id": row.key,
                            "properties": properties,
                            "fingerprint": print_of(properties, row.key.as_deref()),
                        })
                    })
                    .collect();
                let page = json!({ "data": data, "next_cursor": null });
                scripted::json(200, &page.to_string())
            }
            ["items", id] if self.rows.contains_key(*id) => {
                let whole =
                    json!({ "item": self.shown(id), "metadata": { "tags": [] }, "listed": true });
                scripted::certified(scripted::json(200, &whole.to_string()))
            }
            _ => scripted::certified(scripted::refusal(404, "item_not_found")),
        }
    }

    fn stream(&self, seen: &Seen) -> Scripted {
        const FIRST: usize = 11;
        let head = self.events.len() + FIRST - 1;
        let Some(from) = seen.last_event_id.as_deref() else {
            let cursor = scripted::copy_marker("stream_cursor", &head.to_string());
            return scripted::stream(vec![cursor], Then::End);
        };
        let from: usize = from.parse().unwrap();
        let head = if self.went_back { head } else { head.max(from) };
        let mut frames = vec![scripted::copy_marker("stream_cursor", &head.to_string())];
        for (at, payload) in self.events.iter().enumerate().skip(from + 1 - FIRST) {
            frames.push(scripted::event(
                &(at + FIRST).to_string(),
                "item.updated",
                &payload.to_string(),
            ));
        }
        frames.push(scripted::copy_marker("stream_live", &head.to_string()));
        scripted::stream(frames, Then::End)
    }
}

// The first word of each value says who typed it.
fn writer(value: &Value) -> Option<&str> {
    value.as_str()?.split(' ').next()
}

// The item as an editor opened it.
struct Read {
    id: String,
    version: i64,
    properties: Properties,
}

struct Run {
    core: Core,
    store: tempfile::TempDir,
    url: String,
    // Whether the store is also reopened and filled again, and saves also say what they were read at. The seeds of a narrow run hold its steps alone.
    wide: bool,
    server: Arc<Mutex<Server>>,
    rng: Rng,
    created: String,
    // What the copy showed under the key as each create was queued.
    under_key: Vec<Properties>,
    made: u32,
    told: Vec<String>,
    _answers: scripted::Scripted,
}

pub(super) fn opened(store: &tempfile::TempDir, url: &str) -> Core {
    let server = crate::Server {
        url: url.into(),
        key: "k".into(),
    };
    let core = Core::open(store.path().join("core.sqlite"), Some(server)).unwrap();
    let conn = core.conn().unwrap();
    conn.execute_batch("PRAGMA synchronous = OFF").unwrap();
    drop(conn);
    core
}

impl Run {
    fn new(seed: u64, wide: bool) -> Run {
        let mut rows = Server {
            asked_by: "my",
            ..Default::default()
        };
        let theirs = json!({ "title": "their title", "body": "their body" });
        rows.make(
            THEIRS,
            Some("article-1".into()),
            theirs.as_object().unwrap().clone(),
        );
        let server = Arc::new(Mutex::new(rows));
        let scripted = scripted::Scripted::start();
        let store = tempfile::tempdir().unwrap();
        let url = scripted.url();
        let core = opened(&store, &url);
        make_library_copy(&core);
        store::mark_read_only_read(&core.conn().unwrap()).unwrap();
        let answering = Arc::clone(&server);
        scripted.answer_by(move |seen| answering.lock().unwrap().answer(seen));
        let mut run = Run {
            core,
            store,
            url,
            wide,
            server,
            rng: Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1),
            created: String::new(),
            under_key: Vec::new(),
            made: 0,
            told: Vec::new(),
            _answers: scripted,
        };
        run.create("their title".into());
        run
    }

    // Saves the item by its natural key, as an app does that does not know whether the server holds it.
    fn create(&mut self, title: Value) {
        self.told.push(format!("create {title}"));
        let held = self.core.held_items().unwrap().rows;
        self.under_key.extend(
            held.into_iter()
                .filter(|item| item.source_id.is_some())
                .map(|item| item.properties),
        );
        let mut properties = Properties::new();
        properties.insert("title".into(), title);
        let created = self
            .core
            .create_item(&Draft {
                r#type: "core.note".into(),
                properties,
                source: Some("reader".into()),
                source_id: Some("article-1".into()),
                occurred_at: Some("2026-01-01T00:00:00.000Z".into()),
                ..Default::default()
            })
            .unwrap();
        self.created = created.id;
    }

    fn queue(&self) -> Vec<QueuedWrite> {
        store::queued_writes(&self.core.conn().unwrap()).unwrap()
    }

    fn read(&self) -> Option<Read> {
        let id = self.item();
        let item = self
            .core
            .get(&id)
            .unwrap_or_else(|error| panic!("{error:?}\n{}", self.told.join("\n")))?;
        Some(Read {
            id,
            version: item.version,
            properties: item.properties,
        })
    }

    fn item(&self) -> String {
        self.queue()
            .iter()
            .find(|row| row.id == self.created)
            .and_then(|row| row.item_id.clone())
            .unwrap()
    }

    fn save(&mut self, read: &Read) {
        let (whole, form) = (self.rng.one_in(4), self.rng.one_in(2));
        let mut properties = if whole || form {
            read.properties.clone()
        } else {
            Properties::new()
        };
        let mut typed = Vec::new();
        let first = self.rng.below(2) as usize;
        for field in &FIELDS[first..=first + usize::from(first == 0 && self.rng.one_in(3))] {
            self.made += 1;
            let value = format!("my {field} {}", self.made);
            let shown = match read.properties.get(*field) {
                Some(shown) => vec![shown.clone()],
                None => self
                    .under_key
                    .iter()
                    .filter_map(|shown| shown.get(*field).cloned())
                    .collect(),
            };
            properties.insert((*field).into(), value.clone().into());
            typed.push((value, shown));
        }
        let edit = Edit {
            properties,
            base_version: Some(read.version),
            replace_properties: whole,
            exact: self.rng.one_in(5),
            ..Default::default()
        };
        // An app follows the item its create landed on.
        let held = [read.id.as_str(), THEIRS]
            .into_iter()
            .find_map(|id| Some((id, self.core.get(id).unwrap()?.version)));
        let Some((id, shown)) = held else {
            return;
        };
        self.server
            .lock()
            .unwrap()
            .over
            .extend(typed.iter().cloned());
        // A save read at an earlier version of the server's is its to merge.
        let as_read = self.wide
            && (read.version <= 0 || read.version == shown)
            && (read.version < 0 || self.rng.one_in(2));
        let saved = if as_read {
            self.core.update_item_as_read(id, &edit)
        } else {
            self.core.update_item(id, &edit)
        };
        if as_read && !edit.exact && read.version < 0 {
            assert!(saved.is_ok(), "{saved:?}\n{}", self.told.join("\n"));
        }
        self.told.push(format!(
            "save {:?} exact {} whole {whole} as read {as_read} on {} {:?}: {:?}",
            edit.properties,
            edit.exact,
            read.version,
            read.properties,
            saved.as_ref().map(|_| ())
        ));
        if saved.is_err() {
            let mut server = self.server.lock().unwrap();
            for (value, _) in &typed {
                server.over.remove(value);
            }
        }
    }

    fn fill(&mut self) {
        self.told.push("fill".into());
        let was = {
            let mut server = self.server.lock().unwrap();
            let was = (server.fault, server.lose);
            (server.fault, server.lose) = (Fault::None, false);
            was
        };
        self.core
            .hydrate(&["core.note".into()], crate::SliceTier::Library)
            .unwrap();
        let mut server = self.server.lock().unwrap();
        (server.fault, server.lose) = was;
    }

    fn turn(&mut self, open: &mut Option<Read>) {
        if self.wide && self.rng.one_in(8) {
            if self.rng.one_in(2) {
                self.told.push("reopen".into());
                self.core = Core::open_in_memory(None).unwrap();
                self.core = opened(&self.store, &self.url);
            } else {
                self.fill();
            }
            return;
        }
        match self.rng.below(14) {
            0..=3 => {
                if let Some(read) = self.read() {
                    self.save(&read);
                }
            }
            4 => *open = self.read(),
            5 | 12 => {
                if let Some(read) = open.take() {
                    self.save(&read);
                    // An editor can keep the version it opened the item at.
                    *open = self.wide.then_some(read);
                }
            }
            6 => {
                self.made += 1;
                let field = FIELDS[self.rng.below(2) as usize];
                let value = format!("their {field} {}", self.made);
                self.told.push(format!("write {value}"));
                let mut server = self.server.lock().unwrap();
                let mut next = server.rows[THEIRS].now().clone();
                next.insert(field.into(), value.into());
                server.write(THEIRS, next);
            }
            7 | 8 => self.drain(),
            9 => {
                let caught_up = self.core.catch_up();
                self.told.push(format!("catch up {:?}", caught_up.err()));
            }
            10 => {
                let fault = [
                    Fault::None,
                    Fault::CopiesDropped,
                    Fault::CopiesRefused,
                    Fault::WritesDropped,
                    Fault::ReadsDropped,
                ][self.rng.below(5) as usize];
                let lose = self.rng.one_in(3);
                self.told.push(format!("{fault:?}, answer lost {lose}"));
                let mut server = self.server.lock().unwrap();
                (server.fault, server.lose) = (fault, lose);
            }
            11 => self.release(),
            _ => {
                if let Some(shown) = self.read() {
                    self.create(shown.properties["title"].clone());
                }
            }
        }
    }

    fn drain(&mut self) {
        let report = self
            .core
            .drain()
            .unwrap_or_else(|error| panic!("{error:?}\n{}", self.told.join("\n")));
        self.told.push(format!("drain {:?}", report.unavailable));
    }

    fn release(&mut self) {
        self.told.push("release".into());
        for row in self.queue() {
            if row.verdict == Some(Verdict::Blocked) {
                self.core.release(&row.id).unwrap();
            }
        }
    }

    fn check(&self, seed: u64) {
        let server = self.server.lock().unwrap();
        let told = || {
            let queue: Vec<String> = self
                .queue()
                .iter()
                .map(|row| {
                    format!(
                        "{:?} {:?} {:?} {}",
                        row.verdict, row.reason, row.base_version, row.body
                    )
                })
                .collect();
            format!(
                "seed {seed}\n{}\nqueue\n{}\nserver {:?}",
                self.told.join("\n"),
                queue.join("\n"),
                server
                    .rows
                    .iter()
                    .map(|(id, row)| (id, &row.versions))
                    .collect::<Vec<_>>()
            )
        };
        assert!(server.wrong.is_empty(), "{:?}\n{}", server.wrong, told());
        let kept: Vec<String> = self
            .queue()
            .iter()
            .filter(|row| {
                !matches!(
                    row.verdict,
                    Some(Verdict::Accepted | Verdict::Merged | Verdict::Conflicted)
                )
            })
            .map(|row| row.body.to_string())
            .collect();
        let typed_over: HashSet<&str> = server
            .over
            .values()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        for value in server.over.keys() {
            assert!(
                typed_over.contains(value.as_str())
                    || server.landed.contains(value)
                    || kept
                        .iter()
                        .any(|body| body.contains(&format!("\"{value}\""))),
                "{value} went with nothing said\n{}",
                told()
            );
        }
    }
}

fn keeps_both_writers_words(seed: u64, wide: bool) {
    let mut run = Run::new(seed, wide);
    let mut open = None;
    for _ in 0..30 {
        run.turn(&mut open);
        run.check(seed);
    }
    {
        let mut server = run.server.lock().unwrap();
        (server.fault, server.lose) = (Fault::None, false);
    }
    for _ in 0..4 {
        run.release();
        run.drain();
        run.core.catch_up().unwrap();
        run.check(seed);
    }
    let waiting: Vec<_> = run
        .queue()
        .into_iter()
        .filter(|row| matches!(row.verdict, None | Some(Verdict::Blocked | Verdict::Dead)))
        .collect();
    assert!(
        waiting.is_empty(),
        "seed {seed}: {waiting:?}\n{}",
        run.told.join("\n")
    );
    let served = run.server.lock().unwrap().rows[THEIRS].now().clone();
    assert_eq!(
        run.read().unwrap().properties,
        served,
        "seed {seed}\n{}",
        run.told.join("\n")
    );
}

#[test]
fn neither_writers_words_go_with_nothing_said_whatever_fails_and_in_whatever_order() {
    let narrow = [1, 13, 22, 215, 219, 445, 1902, 3402, 201353, 206367, 207872];
    let wide = [1005, 1345, 1813, 2245];
    std::thread::scope(|scope| {
        for (seeds, wide) in [(&narrow[..], false), (&wide[..], true)] {
            for &seed in seeds {
                scope.spawn(move || keeps_both_writers_words(seed, wide));
            }
        }
    });
}
