use rusqlite::Connection;
use serde_json::{Map, Value, json};

use super::*;
use crate::wire::{WireEdge, WireItem};
use marfa_rules::catalog::Indexing;
use marfa_rules::wire::{WireDisplayHints, WireType};

pub fn conn() -> Connection {
    let conn = open_in_memory().unwrap();
    Removals::serve(&std::sync::Arc::default(), &conn).unwrap();
    conn
}

/// As `put_server_item`, for a row whose event the copy has taken.
pub(crate) fn put_event_item(
    conn: &Connection,
    item: &WireItem,
    tags: Option<&[String]>,
    catalog: &marfa_rules::catalog::Catalog,
) -> crate::Result<bool> {
    let put = put_server_item(conn, item, tags, catalog)?;
    restored::read_ahead_passed(conn, i64::MAX)?;
    crate::reach::set_listed(conn, &item.id, true)?;
    Ok(put)
}

pub fn queue_admitting(conn: &Connection, kind: &str) {
    let made: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'queue'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let other = made
        .replacen("'replace_tags',", &format!("'replace_tags', '{kind}',"), 1)
        .replacen("CREATE TABLE queue", "CREATE TABLE queue_other", 1);
    assert!(other.contains(kind));
    let view: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'view' AND name = 'waiting_activity'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    conn.execute_batch(&format!(
        "PRAGMA foreign_keys = OFF;
             DROP VIEW waiting_activity;
             {other};
             INSERT INTO queue_other SELECT * FROM queue;
             DROP TABLE queue;
             ALTER TABLE queue_other RENAME TO queue;
             {view};
             PRAGMA foreign_keys = ON;"
    ))
    .unwrap();
}

// The folder store's step from schema 21, run on bindings that carry the tag records `owns` names by path.
pub fn folder_shown_from_21(conn: &Connection, owns: &[(&str, &str)]) {
    conn.execute_batch(
        "DROP TABLE folder_shown;
         ALTER TABLE folder_files ADD COLUMN own TEXT;",
    )
    .unwrap();
    for (path, own) in owns {
        conn.execute(
            "UPDATE folder_files SET own = ?2 WHERE path = ?1",
            [path, own],
        )
        .unwrap();
    }
    conn.execute_batch(super::open::FOLDER_SHOWN).unwrap();
    crate::folder::shown::upgrade(conn).unwrap();
}

pub fn as_schema_33(path: &std::path::Path) {
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "ALTER TABLE queue DROP COLUMN known_at_send;
             ALTER TABLE answer_receipts DROP COLUMN known_at_send;
             ALTER TABLE held_states DROP COLUMN restored_at;
             PRAGMA user_version = 33;",
        )
        .unwrap();
}

pub fn as_schema_32(path: &std::path::Path) {
    as_schema_33(path);
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "ALTER TABLE row_receipts DROP COLUMN whole;
             ALTER TABLE row_receipts DROP COLUMN passed;
             CREATE TABLE row_receipts_past (
               item_id TEXT NOT NULL,
               name TEXT NOT NULL,
               id TEXT NOT NULL,
               batch TEXT NOT NULL,
               removal INTEGER NOT NULL,
               answered_at INTEGER NOT NULL,
               fingerprint TEXT,
               ord INTEGER NOT NULL,
               undoes TEXT,
               PRIMARY KEY (item_id, name, id, ord)
             ) WITHOUT ROWID;
             CREATE INDEX row_receipts_past_answered ON row_receipts_past (answered_at);
             CREATE TABLE held_outcomes (
               item_id TEXT NOT NULL,
               name TEXT NOT NULL,
               id TEXT NOT NULL,
               op TEXT NOT NULL CHECK (op IN ('put', 'patch', 'delete')),
               patch TEXT,
               fingerprint TEXT,
               at TEXT NOT NULL,
               PRIMARY KEY (item_id, name, id)
             ) WITHOUT ROWID;
             DROP INDEX queue_item;
             CREATE INDEX queue_item ON queue (item_id);
             PRAGMA user_version = 32;",
        )
        .unwrap();
}

pub fn as_schema_30(path: &std::path::Path) {
    as_schema_32(path);
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "DROP INDEX answer_receipts_copies;
             ALTER TABLE folder_files DROP COLUMN volume;
             ALTER TABLE folder_carried DROP COLUMN volume;
             ALTER TABLE folder_journal DROP COLUMN away;
             PRAGMA user_version = 30;",
        )
        .unwrap();
}

pub fn as_schema_29(path: &std::path::Path) {
    as_schema_30(path);
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "DROP TABLE aside_rows;
             DROP TABLE aside_tables;
             ALTER TABLE row_receipts DROP COLUMN undoes;
             DROP TABLE row_receipts_past;
             PRAGMA user_version = 29;",
        )
        .unwrap();
}

pub fn as_schema_28(path: &std::path::Path) {
    as_schema_29(path);
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "DROP TABLE fill_aside;
             ALTER TABLE answer_receipts DROP COLUMN conflicted_copy_id;
             PRAGMA user_version = 28;",
        )
        .unwrap();
}

pub fn as_schema_27(path: &std::path::Path) {
    as_schema_28(path);
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "DROP INDEX folder_journal_unsure;
             ALTER TABLE folder_journal RENAME TO folder_journal_made;
             CREATE TABLE folder_journal (
               path TEXT NOT NULL,
               item_id TEXT NOT NULL,
               missing_since TEXT NOT NULL,
               kept TEXT CHECK (kept IN ('arriving', 'unsure')),
               reason TEXT,
               identity TEXT,
               content_hash TEXT,
               waits_on TEXT,
               PRIMARY KEY (path, item_id)
             ) WITHOUT ROWID;
             INSERT INTO folder_journal
               SELECT path, item_id, missing_since, kept, reason, identity, content_hash, waits_on
               FROM folder_journal_made;
             DROP TABLE folder_journal_made;
             CREATE INDEX folder_journal_unsure ON folder_journal (item_id) WHERE kept = 'unsure';
             PRAGMA user_version = 27;",
        )
        .unwrap();
}

// Each carried item back to its binding and the journal row that named its carrying file.
pub fn as_schema_26(path: &std::path::Path) {
    as_schema_27(path);
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "DROP TRIGGER folder_files_not_carried;
             DROP TRIGGER folder_files_not_carried_update;
             INSERT INTO folder_files (path, item_id, identity, content_hash, presentation, blob,
                 written_hash, links, edge_lines, edit_line, writes, seen_at, embeds, bases, hold, hold_detail)
               SELECT home, item_id, identity, content_hash, presentation, blob, written_hash, links,
                 edge_lines, edit_line, writes, since, embeds, bases, hold, hold_detail
               FROM folder_carried;
             DROP INDEX folder_journal_unsure;
             ALTER TABLE folder_journal RENAME TO folder_journal_made;
             CREATE TABLE folder_journal (
               path TEXT NOT NULL,
               item_id TEXT NOT NULL,
               missing_since TEXT NOT NULL,
               kept TEXT CHECK (kept IN ('arriving', 'unsure', 'carried')),
               reason TEXT,
               identity TEXT,
               content_hash TEXT,
               waits_on TEXT,
               PRIMARY KEY (path, item_id)
             ) WITHOUT ROWID;
             INSERT INTO folder_journal SELECT * FROM folder_journal_made;
             INSERT INTO folder_journal (path, item_id, missing_since, kept, reason, identity, content_hash)
               SELECT home, item_id, since, 'carried', carrier, identity, content_hash FROM folder_carried;
             DROP TABLE folder_journal_made;
             DROP TABLE folder_carried;
             PRAGMA user_version = 26;",
        )
        .unwrap();
}

pub fn as_schema_25(path: &std::path::Path) {
    as_schema_26(path);
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "ALTER TABLE body_names DROP COLUMN refused_instance;
             ALTER TABLE body_names DROP COLUMN refused_head;
             PRAGMA user_version = 25;",
        )
        .unwrap();
}

// Each binding's hold back to the words schema 24 kept for it.
pub fn as_schema_24(path: &std::path::Path) {
    as_schema_25(path);
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(
        "DROP INDEX folder_files_item;
         ALTER TABLE folder_files RENAME TO folder_files_made;
         CREATE TABLE folder_files (
           path TEXT PRIMARY KEY,
           item_id TEXT NOT NULL,
           identity TEXT,
           content_hash TEXT NOT NULL,
           presentation TEXT,
           blob TEXT,
           written_hash TEXT,
           links TEXT NOT NULL,
           edge_lines TEXT NOT NULL,
           edit_line INTEGER,
           held TEXT,
           writes TEXT NOT NULL DEFAULT '{}',
           seen_at TEXT NOT NULL,
           embeds TEXT,
           bases TEXT
         ) WITHOUT ROWID;
         INSERT INTO folder_files (path, item_id, identity, content_hash, presentation, blob,
           written_hash, links, edge_lines, edit_line, writes, seen_at, embeds, bases)
           SELECT path, item_id, identity, content_hash, presentation, blob, written_hash,
             links, edge_lines, edit_line, writes, seen_at, embeds, bases
           FROM folder_files_made;
         CREATE INDEX folder_files_item ON folder_files (item_id);",
    )
    .unwrap();
    let holds: Vec<(String, String, Option<String>)> = conn
        .prepare("SELECT path, hold, hold_detail FROM folder_files_made WHERE hold IS NOT NULL")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    for (path, kind, detail) in holds {
        let hold = crate::folder::Hold::stored(&kind, detail).unwrap();
        conn.execute(
            "UPDATE folder_files SET held = ?2 WHERE path = ?1",
            [path, hold.to_string()],
        )
        .unwrap();
    }
    conn.execute_batch(
        "DROP TABLE folder_files_made;
         PRAGMA user_version = 24;",
    )
    .unwrap();
}

pub fn as_schema_23(path: &std::path::Path) {
    as_schema_24(path);
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "DROP TABLE events_taken;
             PRAGMA user_version = 23;",
        )
        .unwrap();
}

pub fn as_schema_22(path: &std::path::Path) {
    as_schema_23(path);
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "DROP INDEX items_marked;
             ALTER TABLE items DROP COLUMN read_only_marked;
             ALTER TABLE items DROP COLUMN read_only_reason;
             PRAGMA user_version = 22;",
        )
        .unwrap();
}

pub fn as_schema_21(path: &std::path::Path) {
    as_schema_22(path);
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "DROP TABLE folder_shown;
             DROP INDEX folder_files_item;
             ALTER TABLE folder_files RENAME TO folder_files_made;
             CREATE TABLE folder_files (
               path TEXT PRIMARY KEY,
               item_id TEXT NOT NULL,
               identity TEXT,
               content_hash TEXT NOT NULL,
               presentation TEXT,
               blob TEXT,
               written_hash TEXT,
               links TEXT NOT NULL,
               edge_lines TEXT NOT NULL,
               edit_line INTEGER,
               held TEXT,
               own TEXT,
               writes TEXT NOT NULL DEFAULT '{}',
               seen_at TEXT NOT NULL,
               embeds TEXT,
               bases TEXT
             ) WITHOUT ROWID;
             INSERT INTO folder_files (path, item_id, identity, content_hash, presentation, blob,
               written_hash, links, edge_lines, edit_line, held, writes, seen_at, embeds, bases)
               SELECT path, item_id, identity, content_hash, presentation, blob, written_hash,
                 links, edge_lines, edit_line, held, writes, seen_at, embeds, bases
               FROM folder_files_made;
             DROP TABLE folder_files_made;
             CREATE INDEX folder_files_item ON folder_files (item_id);
             PRAGMA user_version = 21;",
        )
        .unwrap();
}

pub fn as_schema_20(path: &std::path::Path) {
    as_schema_21(path);
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "DROP TRIGGER queue_activity_insert;
             DROP TRIGGER queue_activity_update;
             DROP TRIGGER queue_activity_delete;
             DROP VIEW waiting_activity;
             DROP INDEX items_updated;
             DROP INDEX items_state_updated;
             DROP INDEX items_occurred;
             DROP INDEX items_state_occurred;
             DROP INDEX items_last_activity;
             DROP INDEX items_state_last_activity;
             ALTER TABLE items DROP COLUMN last_activity_at;
             ALTER TABLE items DROP COLUMN server_last_activity_at;
             PRAGMA user_version = 20;",
        )
        .unwrap();
}

pub fn as_schema_19(path: &std::path::Path) {
    as_schema_20(path);
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "ALTER TABLE folder_files DROP COLUMN bases;
             PRAGMA user_version = 19;",
        )
        .unwrap();
}

pub fn as_schema_18(path: &std::path::Path) {
    as_schema_19(path);
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "ALTER TABLE answer_receipts DROP COLUMN fingerprint;
             ALTER TABLE answer_receipts DROP COLUMN kind;
             ALTER TABLE answer_receipts DROP COLUMN body;
             ALTER TABLE answer_receipts DROP COLUMN base;
             ALTER TABLE answer_receipts DROP COLUMN base_version;
             ALTER TABLE answer_receipts DROP COLUMN base_fingerprint;
             ALTER TABLE queue DROP COLUMN base_fingerprint;
             DROP TABLE recoveries;
             DROP TABLE held_outcomes;
             DROP TABLE row_bases;
             DROP TABLE held_states;
             DROP TABLE held_reaches;
             DROP TRIGGER queue_rows_gone;
             CREATE TRIGGER queue_rows_gone AFTER DELETE ON queue
               WHEN OLD.kind = 'write_rows'
             BEGIN
               INSERT OR IGNORE INTO rows_dirty (item_id, name, id)
                 SELECT item_id, name, id FROM rows_laid WHERE write_id = OLD.id AND batch IS NULL;
               DELETE FROM rows_laid WHERE write_id = OLD.id AND batch IS NULL;
             END;
             ALTER TABLE row_receipts RENAME TO row_receipts_after;
             CREATE TABLE row_receipts (
               write_id TEXT NOT NULL,
               item_id TEXT NOT NULL,
               name TEXT NOT NULL,
               id TEXT NOT NULL,
               batch TEXT NOT NULL,
               at TEXT NOT NULL,
               removal INTEGER NOT NULL CHECK (removal IN (0, 1)),
               answered_at INTEGER NOT NULL,
               seen INTEGER NOT NULL DEFAULT 0 CHECK (seen IN (0, 1)),
               PRIMARY KEY (write_id, id)
             ) WITHOUT ROWID;
             INSERT INTO row_receipts
               SELECT write_id, item_id, name, id, batch, at, removal, answered_at, seen
               FROM row_receipts_after;
             DROP TABLE row_receipts_after;
             CREATE INDEX row_receipts_batch ON row_receipts (batch);
             CREATE INDEX row_receipts_row ON row_receipts (item_id, name, id);
             CREATE INDEX row_receipts_unseen ON row_receipts (seen, answered_at);
             CREATE INDEX row_receipts_answered ON row_receipts (answered_at);
             PRAGMA user_version = 18;",
        )
        .unwrap();
}

pub fn as_schema_17(path: &std::path::Path) {
    as_schema_18(path);
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "ALTER TABLE items DROP COLUMN restored_at;
             PRAGMA user_version = 17;",
        )
        .unwrap();
}

pub fn as_schema_16(path: &std::path::Path) {
    as_schema_17(path);
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "ALTER TABLE table_rows DROP COLUMN version;
             ALTER TABLE rows_beneath DROP COLUMN version;
             ALTER TABLE rows_laid DROP COLUMN version;
             ALTER TABLE rows_laid DROP COLUMN previous;
             PRAGMA user_version = 16;",
        )
        .unwrap();
}

pub fn as_schema_15(path: &std::path::Path) {
    as_schema_16(path);
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "PRAGMA writable_schema = ON;
             UPDATE sqlite_schema
               SET sql = replace(sql, char(10) || '      ''trash_named_item'',', '')
               WHERE type = 'table' AND name = 'queue';
             PRAGMA writable_schema = RESET;
             PRAGMA user_version = 15;",
        )
        .unwrap();
}

pub fn as_schema_14(path: &std::path::Path) {
    as_schema_15(path);
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "ALTER TABLE queue DROP COLUMN unanswered_sent_at;
             ALTER TABLE queue DROP COLUMN claim_anchor;
             PRAGMA user_version = 14;",
        )
        .unwrap();
}

pub fn as_schema_13(path: &std::path::Path) {
    as_schema_14(path);
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "ALTER TABLE queue DROP COLUMN made_for;
             ALTER TABLE queue DROP COLUMN made_for_origin;
             ALTER TABLE queue DROP COLUMN answered_after_seq;
             DROP TRIGGER queue_seq_given;
             DROP TRIGGER queue_revise_update;
             CREATE TRIGGER queue_revise_update AFTER UPDATE ON queue BEGIN
               INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
                 ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
             END;
             DROP TRIGGER queue_change_update;
             CREATE TRIGGER queue_change_update AFTER UPDATE ON queue BEGIN
               INSERT INTO copy_changes (item_id, seq)
                 SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
                 FROM (SELECT OLD.item_id AS id UNION SELECT OLD.to_id UNION SELECT NEW.item_id UNION SELECT NEW.to_id) WHERE id IS NOT NULL
                 ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
             END;
             DROP INDEX queue_queued_seq;
             ALTER TABLE queue DROP COLUMN queued_seq;
             DELETE FROM meta WHERE key = 'queue_seq';
             PRAGMA user_version = 13;",
        )
        .unwrap();
}

pub fn as_schema_11(path: &std::path::Path) {
    as_schema_13(path);
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "CREATE TEMP TABLE journal_kept AS
               SELECT path, item_id, missing_since, kept, reason FROM folder_journal;
             DROP TABLE folder_journal;
             CREATE TABLE folder_journal (
               path TEXT PRIMARY KEY,
               item_id TEXT NOT NULL,
               missing_since TEXT NOT NULL,
               kept TEXT CHECK (kept IN ('arriving', 'unsure', 'carried')),
               reason TEXT
             ) WITHOUT ROWID;
             INSERT INTO folder_journal SELECT * FROM journal_kept;
             DROP TABLE journal_kept;
             PRAGMA user_version = 11;",
        )
        .unwrap();
}

pub fn wire_type(id: &str, parent: Option<&str>, title_field: Option<&str>) -> WireType {
    WireType {
        id: id.into(),
        parent: parent.map(str::to_string),
        label: None,
        display_hints: Some(WireDisplayHints {
            title_field: title_field.map(str::to_string),
            body_field: None,
            name_from_body: None,
            icon: None,
        }),
        rest: Map::new(),
    }
}

pub fn wire_item(id: &str, type_: &str, state: &str, occurred_at: &str, props: Value) -> WireItem {
    let properties = match props {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    WireItem {
        id: id.into(),
        r#type: type_.into(),
        properties,
        state: state.into(),
        tier: Some("library".into()),
        version: 1,
        schema_version: 1,
        source: "test".into(),
        source_id: None,
        occurred_at: occurred_at.into(),
        created_at: occurred_at.into(),
        updated_at: occurred_at.into(),
        last_activity_at: occurred_at.into(),
        capture_latitude: None,
        capture_longitude: None,
        trashed_at: (state == "trashed").then(|| occurred_at.into()),
        restored_at: None,
        read_only: false,
        read_only_reason: None,
        edges: None,
        fingerprint: None,
    }
}

pub fn corpus_copy(corpus: &Value, items: &Value) -> Connection {
    let conn = conn();
    let catalog = marfa_rules::wire::WireCatalog {
        types: serde_json::from_value(corpus["types"].clone()).unwrap(),
        edge_types: Vec::new(),
    };
    replace_catalog(&conn, &catalog).unwrap();
    for item in items.as_array().unwrap() {
        let wire = wire_item(
            item["id"].as_str().unwrap(),
            item["type"].as_str().unwrap(),
            item["state"].as_str().unwrap_or("active"),
            item["occurred_at"]
                .as_str()
                .unwrap_or("2026-01-01T00:00:00Z"),
            item["properties"].clone(),
        );
        let tags: Vec<String> = item["tags"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|tag| tag.as_str().unwrap().to_string())
            .collect();
        upsert_item(&conn, &wire, Some(&tags), &Indexing::default()).unwrap();
    }
    conn
}

pub fn wire_edge(id: &str, source: &str, target: &str, edge_type: &str) -> WireEdge {
    WireEdge {
        id: id.into(),
        from_id: source.into(),
        to_id: target.into(),
        edge_type: edge_type.into(),
        properties: Map::new(),
        version: 1,
        created_at: "2026-01-01T00:00:00Z".into(),
        updated_at: "2026-01-01T00:00:00Z".into(),
    }
}

pub fn note(id: &str, title: &str, body: &str, occurred_at: &str) -> WireItem {
    wire_item(
        id,
        "core.note",
        "active",
        occurred_at,
        json!({ "title": title, "body": body }),
    )
}
