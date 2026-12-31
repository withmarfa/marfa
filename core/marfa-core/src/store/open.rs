use super::meta::{
    META_RELEASE, META_STORE_ID, RELEASE, is_release, meta_delete, meta_get, meta_set,
};
use super::queue::raise_queue_seq;
use super::unsent::{folder_unsent, unsendable, untaken, untaken_count};
use crate::error::CoreError;
use crate::file_cache::{Place, volume_is_full};
use marfa_rules::whole_day::{OWN_DAY, own_day};
use rusqlite::functions::FunctionFlags;
use rusqlite::{Connection, config::DbConfig};
use std::collections::HashMap;
use std::path::Path;

pub const SCHEMA: &str = include_str!("../schema.sql");

/// SQLite's `user_version`; a shape change increments it, appends to `SHAPES`
/// and appends its step to `UPGRADES`.
pub const SCHEMA_VERSION: i64 = 34;

pub(crate) const OLDEST_UPGRADED: i64 = 11;

pub(super) const UPGRADES: &[&str] = &[
    JOURNAL_BY_ITEM,
    HOLDS_WAIT_ON,
    MADE_FOR_AND_ORDER,
    CLAIM_ANCHOR,
    TRASH_NAMED_KIND,
    ROW_VERSIONS,
    ITEM_RESTORED_AT,
    FINGERPRINTS,
    FOLDER_BASES,
    LAST_ACTIVITY,
    FOLDER_SHOWN,
    ITEM_READ_ONLY_MARK,
    EVENTS_TAKEN,
    FOLDER_HOLD_KINDS,
    REFUSAL_HEADS,
    CARRIED_RECORDS,
    JOURNAL_UNANSWERED,
    FILL_ASIDE,
    ASIDE_ROWS,
    FILE_VOLUMES,
    MERGED_BASES,
    ROWS_JUDGED,
    KNOWN_AT_SEND,
];

const KNOWN_AT_SEND: &str = "
ALTER TABLE queue ADD COLUMN known_at_send TEXT;
ALTER TABLE answer_receipts ADD COLUMN known_at_send TEXT;
";

// A table that waited for a comparison with no restore found kept what it was to compare in `held_outcomes` alone.
const ROWS_JUDGED: &str = "
ALTER TABLE row_receipts ADD COLUMN whole TEXT;
ALTER TABLE row_receipts ADD COLUMN passed INTEGER NOT NULL DEFAULT 0 CHECK (passed IN (0, 1));
UPDATE row_receipts SET seen = 0, passed = 1
  WHERE EXISTS (SELECT 1 FROM held_outcomes o JOIN held_tables h
                    ON h.item_id = o.item_id AND h.name = o.name AND h.restored = 0
                 WHERE o.item_id = row_receipts.item_id AND o.name = row_receipts.name
                   AND o.id = row_receipts.id);
INSERT OR IGNORE INTO row_receipts
    (write_id, item_id, name, id, batch, at, removal, answered_at, seen, fingerprint, ord, undoes)
  SELECT batch || ':' || ord, item_id, name, id, batch, '', removal, answered_at, 1, fingerprint, ord, undoes
    FROM row_receipts_past;
DROP TABLE row_receipts_past;
DROP TABLE held_outcomes;
DROP INDEX queue_item;
CREATE INDEX queue_item ON queue (item_id, kind);
";

// Null would say that each file was last read on the folder's own volume.
const FILE_VOLUMES: &str = r#"
ALTER TABLE folder_files ADD COLUMN volume TEXT;
ALTER TABLE folder_carried ADD COLUMN volume TEXT;
ALTER TABLE folder_journal ADD COLUMN away TEXT;
UPDATE folder_files SET volume = '"unrecorded"';
UPDATE folder_carried SET volume = '"unrecorded"';
"#;

// folder-documents/version-merged-unproven: a merged or conflicted edit's answer that names no field the file shows apart proves nothing.
const MERGED_BASES: &str = r#"
CREATE INDEX answer_receipts_copies ON answer_receipts (conflicted_copy_id)
  WHERE conflicted_copy_id IS NOT NULL;
UPDATE folder_files SET bases = json_set(bases, '$.held', json((
  SELECT json_group_array(json(iif(
           value ->> 'kept' IS NOT NULL
             OR value ->> '$.how.write' IN (
                  SELECT id FROM queue WHERE conflicted_copy_id IS NOT NULL
                  UNION SELECT write_id FROM answer_receipts WHERE conflicted_copy_id IS NOT NULL),
           json_remove(value, '$.kept', '$.fingerprint'), value)))
    FROM json_each(bases, '$.held'))))
  WHERE bases LIKE '%"answered"%';
UPDATE folder_carried SET bases = json_set(bases, '$.held', json((
  SELECT json_group_array(json(iif(
           value ->> 'kept' IS NOT NULL
             OR value ->> '$.how.write' IN (
                  SELECT id FROM queue WHERE conflicted_copy_id IS NOT NULL
                  UNION SELECT write_id FROM answer_receipts WHERE conflicted_copy_id IS NOT NULL),
           json_remove(value, '$.kept', '$.fingerprint'), value)))
    FROM json_each(bases, '$.held'))))
  WHERE bases LIKE '%"answered"%';
"#;

const ASIDE_ROWS: &str = "
CREATE TABLE aside_rows (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  body TEXT NOT NULL,
  withheld TEXT,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (item_id, name, id)
) WITHOUT ROWID;
CREATE TABLE aside_tables (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  item_type TEXT,
  stamp INTEGER NOT NULL,
  PRIMARY KEY (item_id, name)
) WITHOUT ROWID;
ALTER TABLE row_receipts ADD COLUMN undoes TEXT;
UPDATE row_receipts SET undoes =
  (SELECT CASE WHEN json_valid(q.payload) THEN json_extract(q.payload, '$.batch') END
     FROM queue q WHERE q.id = row_receipts.write_id AND q.kind = 'undo_rows');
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
";

const FILL_ASIDE: &str = "
CREATE TABLE fill_aside (
  subject TEXT NOT NULL CHECK (subject IN ('item', 'edge')),
  id TEXT NOT NULL,
  item_type TEXT,
  edge_type TEXT,
  row TEXT NOT NULL,
  PRIMARY KEY (subject, id)
) WITHOUT ROWID;
ALTER TABLE answer_receipts ADD COLUMN conflicted_copy_id TEXT;
UPDATE answer_receipts SET conflicted_copy_id =
  (SELECT queue.conflicted_copy_id FROM queue WHERE queue.id = answer_receipts.write_id);
";

const JOURNAL_UNANSWERED: &str = "
ALTER TABLE folder_journal RENAME TO folder_journal_before;
CREATE TABLE folder_journal (
  path TEXT NOT NULL,
  item_id TEXT NOT NULL,
  missing_since TEXT NOT NULL,
  kept TEXT CHECK (kept IN ('arriving', 'unsure')),
  reason TEXT,
  identity TEXT,
  content_hash TEXT,
  waits_on TEXT,
  unanswered INTEGER NOT NULL DEFAULT 0 CHECK (unanswered IN (0, 1)),
  PRIMARY KEY (path, item_id)
) WITHOUT ROWID;
INSERT INTO folder_journal (path, item_id, missing_since, kept, reason, identity, content_hash, waits_on)
  SELECT path, item_id, missing_since, kept, reason, identity, content_hash, waits_on
  FROM folder_journal_before;
DROP TABLE folder_journal_before;
CREATE INDEX folder_journal_unsure ON folder_journal (item_id) WHERE kept = 'unsure';
";

// A `carried` row whose binding cannot move loses its row and keeps its binding: with no row, only a walk that finds no carrying file starts a grace.
const CARRIED_RECORDS: &str = "
CREATE TABLE folder_carried (
  item_id TEXT PRIMARY KEY,
  home TEXT NOT NULL,
  carrier TEXT NOT NULL,
  since TEXT NOT NULL,
  identity TEXT,
  content_hash TEXT NOT NULL,
  presentation TEXT,
  blob TEXT,
  written_hash TEXT,
  links TEXT NOT NULL,
  edge_lines TEXT NOT NULL,
  edit_line INTEGER,
  writes TEXT NOT NULL DEFAULT '{}',
  embeds TEXT,
  bases TEXT,
  hold TEXT CHECK (hold IN ('refused', 'refused_locally', 'over_limit', 'base_unproven', 'base_gone', 'copy_withdrawn', 'same_as_copy', 'copy_refused', 'not_utf8', 'holds_nul', 'unreadable', 'edges', 'edges_waiting', 'edges_removing')),
  hold_detail TEXT CHECK ((hold_detail IS NULL) = (hold IS NULL OR hold IN ('base_unproven', 'base_gone', 'copy_withdrawn', 'same_as_copy', 'not_utf8', 'holds_nul')))
) WITHOUT ROWID;
INSERT INTO folder_carried (item_id, home, carrier, since, identity, content_hash, presentation, blob,
    written_hash, links, edge_lines, edit_line, writes, embeds, bases, hold, hold_detail)
  SELECT f.item_id, f.path, j.reason, j.missing_since, f.identity, f.content_hash, f.presentation, f.blob,
    f.written_hash, f.links, f.edge_lines, f.edit_line, f.writes, f.embeds, f.bases, f.hold, f.hold_detail
  FROM folder_journal j JOIN folder_files f ON f.path = j.path AND f.item_id = j.item_id
  WHERE j.kept = 'carried' AND ifnull(j.reason, '') <> ''
    AND (SELECT COUNT(*) FROM folder_files o WHERE o.item_id = f.item_id) = 1
    AND CASE WHEN json_valid(f.writes)
      THEN ifnull(json_type(f.writes, '$.landing'), 'null') = 'null' ELSE 1 END
    AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'folder_taken:' || f.path);
DELETE FROM folder_files WHERE item_id IN (SELECT item_id FROM folder_carried);
ALTER TABLE folder_journal RENAME TO folder_journal_before;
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
  FROM folder_journal_before WHERE kept IS NULL OR kept <> 'carried';
DROP TABLE folder_journal_before;
CREATE INDEX folder_journal_unsure ON folder_journal (item_id) WHERE kept = 'unsure';
CREATE TRIGGER folder_files_not_carried BEFORE INSERT ON folder_files
  WHEN EXISTS (SELECT 1 FROM folder_carried WHERE item_id = NEW.item_id) BEGIN
  SELECT RAISE(ABORT, 'a carried item is bound at a path');
END;
CREATE TRIGGER folder_files_not_carried_update BEFORE UPDATE OF item_id ON folder_files
  WHEN EXISTS (SELECT 1 FROM folder_carried WHERE item_id = NEW.item_id) BEGIN
  SELECT RAISE(ABORT, 'a carried item is bound at a path');
END;
CREATE TRIGGER folder_carried_unbound BEFORE INSERT ON folder_carried
  WHEN EXISTS (SELECT 1 FROM folder_files WHERE item_id = NEW.item_id) BEGIN
  SELECT RAISE(ABORT, 'a bound item is carried');
END;
CREATE TRIGGER folder_carried_unbound_update BEFORE UPDATE OF item_id ON folder_carried
  WHEN NEW.item_id <> OLD.item_id
    AND (EXISTS (SELECT 1 FROM folder_files WHERE item_id = NEW.item_id)
      OR EXISTS (SELECT 1 FROM folder_carried WHERE item_id = NEW.item_id)) BEGIN
  SELECT RAISE(ABORT, 'an item the folder holds is carried');
END;
";

const REFUSAL_HEADS: &str = "
ALTER TABLE body_names ADD COLUMN refused_head INTEGER;
ALTER TABLE body_names ADD COLUMN refused_instance TEXT CHECK ((refused_instance IS NULL) = (refused_head IS NULL));
";

const FOLDER_HOLD_KINDS: &str = "
ALTER TABLE folder_files ADD COLUMN hold TEXT CHECK (hold IN ('refused', 'refused_locally', 'over_limit', 'base_unproven', 'base_gone', 'copy_withdrawn', 'same_as_copy', 'copy_refused', 'not_utf8', 'holds_nul', 'unreadable', 'edges', 'edges_waiting', 'edges_removing'));
ALTER TABLE folder_files ADD COLUMN hold_detail TEXT CHECK ((hold_detail IS NULL) = (hold IS NULL OR hold IN ('base_unproven', 'base_gone', 'copy_withdrawn', 'same_as_copy', 'not_utf8', 'holds_nul')));
UPDATE folder_files SET
  hold = CASE
    WHEN held IN ('unproven: Marfa can''t tell which version of the item this file shows, so it compares the file with each version it holds and keeps the file as a conflicted copy if none matches', 'unproven: its base is unproven') THEN 'base_unproven'
    WHEN held = 'unproven: the conflicted copy asked for it was withdrawn' THEN 'copy_withdrawn'
    WHEN held = 'unproven: it holds the text of a conflicted copy another file here is bound to' THEN 'same_as_copy'
    WHEN substr(held, 1, 10) = 'unproven: ' THEN 'copy_refused'
    WHEN substr(held, 1, 9) = 'judging: ' THEN 'base_gone'
    WHEN held = 'unreadable: it is not UTF-8 text; saved as UTF-8, it is sent' THEN 'not_utf8'
    WHEN held = 'unreadable: it holds a NUL byte, as UTF-16 text does, so it is not read as text; saved as UTF-8 with no NUL, it is sent' THEN 'holds_nul'
    WHEN substr(held, 1, 12) = 'unreadable: ' THEN 'unreadable'
    WHEN substr(held, 1, 16) = 'edges, waiting: ' AND instr(substr(held, 17), 'item_being_removed') > 0
      THEN 'edges_removing'
    WHEN substr(held, 1, 16) = 'edges, waiting: ' THEN 'edges_waiting'
    WHEN substr(held, 1, 7) = 'edges: ' THEN 'edges'
    WHEN substr(held, 1, 79) = 'refused: local item validation: validation (over_request_limit): This write is ' THEN 'over_limit'
    WHEN substr(held, 1, 32) = 'refused: local item validation: ' THEN 'refused_locally'
    ELSE 'refused'
  END,
  hold_detail = CASE
    WHEN held IN ('unproven: Marfa can''t tell which version of the item this file shows, so it compares the file with each version it holds and keeps the file as a conflicted copy if none matches', 'unproven: its base is unproven', 'unproven: the conflicted copy asked for it was withdrawn', 'unproven: it holds the text of a conflicted copy another file here is bound to', 'unreadable: it is not UTF-8 text; saved as UTF-8, it is sent', 'unreadable: it holds a NUL byte, as UTF-16 text does, so it is not read as text; saved as UTF-8 with no NUL, it is sent')
      OR substr(held, 1, 9) = 'judging: ' THEN NULL
    WHEN substr(held, 1, 10) = 'unproven: ' THEN substr(held, 11)
    WHEN substr(held, 1, 12) = 'unreadable: ' THEN substr(held, 13)
    WHEN substr(held, 1, 16) = 'edges, waiting: ' THEN substr(held, 17)
    WHEN substr(held, 1, 7) = 'edges: ' THEN substr(held, 8)
    WHEN substr(held, 1, 79) = 'refused: local item validation: validation (over_request_limit): This write is ' THEN substr(held, 80)
    WHEN substr(held, 1, 32) = 'refused: local item validation: ' THEN substr(held, 33)
    WHEN substr(held, 1, 9) = 'refused: ' THEN substr(held, 10)
    ELSE held
  END
  WHERE held IS NOT NULL;
ALTER TABLE folder_files DROP COLUMN held;
";

const EVENTS_TAKEN: &str = "
CREATE TABLE events_taken (
  subject TEXT NOT NULL CHECK (subject IN ('item', 'edge')),
  id TEXT NOT NULL,
  created_at TEXT NOT NULL,
  version INTEGER NOT NULL,
  removal INTEGER NOT NULL,
  fingerprint TEXT,
  taken_at INTEGER NOT NULL,
  PRIMARY KEY (subject, id, created_at, version, removal)
) WITHOUT ROWID;
CREATE INDEX events_taken_at ON events_taken (taken_at);
";

const ITEM_READ_ONLY_MARK: &str = "
ALTER TABLE items ADD COLUMN read_only_marked INTEGER NOT NULL DEFAULT 0;
ALTER TABLE items ADD COLUMN read_only_reason TEXT;
CREATE INDEX IF NOT EXISTS items_marked ON items (source, type) WHERE read_only_reason IS NOT NULL;
";

// Each item's bindings' tag records, which `folder::shown::upgrade` folds into one in the same transaction.
pub(super) const FOLDER_SHOWN: &str = "
CREATE TABLE folder_shown (
  item_id TEXT PRIMARY KEY,
  record TEXT NOT NULL
) WITHOUT ROWID;
INSERT INTO folder_shown (item_id, record)
  SELECT item_id, json_object('schema_21_tags', json_group_array(json(own))) FROM folder_files
   WHERE own IS NOT NULL AND json_valid(own)
   GROUP BY item_id;
ALTER TABLE folder_files DROP COLUMN own;
";

macro_rules! fill_read_last_activity {
    () => {
        "
UPDATE queue SET read = json_set(read, '$.last_activity_at', json_extract(read, '$.updated_at'))
  WHERE json_valid(read) AND json_type(read, '$.updated_at') = 'text';
"
    };
}

// Each item stands in with its own last change until the refill reads it again.
const LAST_ACTIVITY: &str = concat!(
    "
ALTER TABLE items ADD COLUMN last_activity_at TEXT NOT NULL DEFAULT '';
ALTER TABLE items ADD COLUMN server_last_activity_at TEXT NOT NULL DEFAULT '';
UPDATE items SET server_last_activity_at = updated_at;
UPDATE beneath SET row = json_set(row, '$.last_activity_at', json_extract(row, '$.updated_at'))
  WHERE subject = 'item' AND json_valid(row);
UPDATE held_back SET row = json_set(row, '$.last_activity_at', json_extract(row, '$.updated_at'))
  WHERE subject = 'item' AND json_valid(row);
UPDATE recoveries SET copy = json_set(copy, '$.last_activity_at', json_extract(copy, '$.updated_at'))
  WHERE json_valid(copy);
",
    fill_read_last_activity!(),
    "
CREATE VIEW waiting_activity AS
  SELECT item_id, queued_at FROM queue
   WHERE (verdict IS NULL OR verdict IN ('blocked', 'dead'))
     AND kind IN ('create_item', 'update_item', 'delete_item', 'trash_named_item',
       'restore_item', 'transition_item', 'replace_tags', 'add_tag', 'remove_tag',
       'write_rows');
CREATE TRIGGER queue_activity_insert AFTER INSERT ON queue
  WHEN NEW.item_id IS NOT NULL BEGIN
  UPDATE items SET last_activity_at = max(server_last_activity_at,
      coalesce((SELECT max(queued_at) FROM waiting_activity WHERE item_id = items.id), ''))
   WHERE id = NEW.item_id AND last_activity_at IS NOT max(server_last_activity_at,
      coalesce((SELECT max(queued_at) FROM waiting_activity WHERE item_id = items.id), ''));
END;
CREATE TRIGGER queue_activity_update
  AFTER UPDATE OF verdict, item_id, kind, queued_at ON queue BEGIN
  UPDATE items SET last_activity_at = max(server_last_activity_at,
      coalesce((SELECT max(queued_at) FROM waiting_activity WHERE item_id = items.id), ''))
   WHERE id IN (OLD.item_id, NEW.item_id) AND last_activity_at IS NOT max(server_last_activity_at,
      coalesce((SELECT max(queued_at) FROM waiting_activity WHERE item_id = items.id), ''));
END;
CREATE TRIGGER queue_activity_delete AFTER DELETE ON queue
  WHEN OLD.item_id IS NOT NULL BEGIN
  UPDATE items SET last_activity_at = max(server_last_activity_at,
      coalesce((SELECT max(queued_at) FROM waiting_activity WHERE item_id = items.id), ''))
   WHERE id = OLD.item_id AND last_activity_at IS NOT max(server_last_activity_at,
      coalesce((SELECT max(queued_at) FROM waiting_activity WHERE item_id = items.id), ''));
END;
UPDATE items SET last_activity_at = max(server_last_activity_at,
    coalesce((SELECT max(queued_at) FROM waiting_activity WHERE item_id = items.id), ''));
CREATE INDEX IF NOT EXISTS items_updated ON items (updated_at, id);
CREATE INDEX IF NOT EXISTS items_state_updated ON items (state, updated_at, id);
CREATE INDEX IF NOT EXISTS items_occurred ON items (occurred_at, id);
CREATE INDEX IF NOT EXISTS items_state_occurred ON items (state, occurred_at, id);
CREATE INDEX IF NOT EXISTS items_last_activity ON items (last_activity_at, id);
CREATE INDEX IF NOT EXISTS items_state_last_activity ON items (state, last_activity_at, id);
"
);

// Left NULL, so a folder seeds each binding from its copy before its first catch-up.
const FOLDER_BASES: &str = "ALTER TABLE folder_files ADD COLUMN bases TEXT;";

// Held rows take no version, which the copy cannot know, and stay for the refill to set aside.
const ROW_VERSIONS: &str = "
ALTER TABLE table_rows ADD COLUMN version INTEGER;
ALTER TABLE rows_beneath ADD COLUMN version INTEGER;
ALTER TABLE rows_laid ADD COLUMN version INTEGER;
ALTER TABLE rows_laid ADD COLUMN previous INTEGER;
UPDATE item_tables SET state = 'owed', cursor = NULL WHERE state IN ('filling', 'whole');
";

// SQLite cannot alter a CHECK; editing the stored statement is its own way to
// loosen one (https://www.sqlite.org/lang_altertable.html). The table made and
// dropped after moves the schema cookie, so other connections read it again.
const TRASH_NAMED_KIND: &str = "
PRAGMA writable_schema = ON;
UPDATE sqlite_schema
  SET sql = replace(sql, '''delete_item'',', '''delete_item'',
      ''trash_named_item'',')
  WHERE type = 'table' AND name = 'queue';
PRAGMA writable_schema = RESET;
CREATE TABLE schema_moved (only INTEGER);
DROP TABLE schema_moved;
";

const JOURNAL_BY_ITEM: &str = "
ALTER TABLE folder_journal RENAME TO folder_journal_before;
CREATE TABLE folder_journal (
  path TEXT NOT NULL,
  item_id TEXT NOT NULL,
  missing_since TEXT NOT NULL,
  kept TEXT CHECK (kept IN ('arriving', 'unsure', 'carried')),
  reason TEXT,
  identity TEXT,
  content_hash TEXT,
  PRIMARY KEY (path, item_id)
) WITHOUT ROWID;
INSERT INTO folder_journal
  SELECT j.path, j.item_id, j.missing_since, j.kept, j.reason, f.identity, f.content_hash
  FROM folder_journal_before j
  LEFT JOIN folder_files f ON f.path = j.path AND f.item_id = j.item_id;
DROP TABLE folder_journal_before;
";

const HOLDS_WAIT_ON: &str = "
ALTER TABLE folder_journal RENAME TO folder_journal_before;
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
INSERT INTO folder_journal
  SELECT path, item_id, missing_since, kept, reason, identity, content_hash, NULL
  FROM folder_journal_before;
DROP TABLE folder_journal_before;
UPDATE folder_journal
  SET reason = reason || ', and if it is gone, `folders forget` it and settle this file with `folders held`'
  WHERE kept = 'unsure'
    AND reason LIKE '% cannot be reached, and the registry no longer lists it; if its volume is not mounted, mount it';
UPDATE folder_journal
  SET reason = reason || ', then `folders forget` it and settle this file with `folders held`'
  WHERE kept = 'unsure' AND reason LIKE '% cannot be reached; if it is gone, `folders remove` it';
";

macro_rules! fill_made_for {
    () => {
        "
UPDATE queue SET made_for = CASE
    WHEN verdict = 'blocked' AND reason = 'instance_changed' THEN ''
    WHEN verdict = 'blocked' AND reason = 'record_unread'
      THEN ifnull(
        (SELECT value FROM meta WHERE key = 'carried_for_instance'),
        (SELECT value FROM meta WHERE key = 'instance_id' AND value <> '')
      )
    ELSE (SELECT value FROM meta WHERE key = 'instance_id' AND value <> '')
  END;
DELETE FROM meta WHERE key = 'carried_for_instance';
"
    };
}

const MADE_FOR_AND_ORDER: &str = concat!(
    "ALTER TABLE queue ADD COLUMN made_for TEXT;
     ALTER TABLE queue ADD COLUMN made_for_origin TEXT;
     ALTER TABLE queue ADD COLUMN queued_seq INTEGER;
     ALTER TABLE queue ADD COLUMN answered_after_seq INTEGER;
     DROP TRIGGER queue_revise_update;
     CREATE TRIGGER queue_revise_update AFTER UPDATE ON queue
       WHEN OLD.queued_seq IS NOT NULL BEGIN
       INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
         ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
     END;
     DROP TRIGGER queue_change_update;
     CREATE TRIGGER queue_change_update AFTER UPDATE ON queue
       WHEN OLD.queued_seq IS NOT NULL BEGIN
       INSERT INTO copy_changes (item_id, seq)
         SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
         FROM (SELECT OLD.item_id AS id UNION SELECT OLD.to_id UNION SELECT NEW.item_id UNION SELECT NEW.to_id) WHERE id IS NOT NULL
         ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
     END;
     UPDATE queue SET queued_seq = seq;
     CREATE UNIQUE INDEX IF NOT EXISTS queue_queued_seq ON queue (queued_seq);
     CREATE TRIGGER IF NOT EXISTS queue_seq_given AFTER INSERT ON queue BEGIN
       UPDATE queue SET queued_seq = 1 + max(
           ifnull((SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'queue_seq'), 0),
           ifnull((SELECT max(queued_seq) FROM queue), 0))
         WHERE seq = NEW.seq AND queued_seq IS NULL;
       INSERT INTO meta (key, value) SELECT 'queue_seq', queued_seq FROM queue WHERE seq = NEW.seq
         ON CONFLICT (key) DO UPDATE
           SET value = max(CAST(value AS INTEGER), CAST(excluded.value AS INTEGER));
     END;
     INSERT INTO meta (key, value)
       SELECT 'queue_seq', queued_seq FROM queue ORDER BY queued_seq DESC LIMIT 1;",
    fill_made_for!()
);

const CLAIM_ANCHOR: &str = "
ALTER TABLE queue ADD COLUMN unanswered_sent_at INTEGER;
ALTER TABLE queue ADD COLUMN claim_anchor INTEGER;
";

const ITEM_RESTORED_AT: &str = "ALTER TABLE items ADD COLUMN restored_at TEXT;";

// A receipt kept before has no fingerprint and an unproven base, and is judged by number and time.
const FINGERPRINTS: &str = "
ALTER TABLE answer_receipts ADD COLUMN fingerprint TEXT;
ALTER TABLE answer_receipts ADD COLUMN kind TEXT;
ALTER TABLE answer_receipts ADD COLUMN body TEXT;
ALTER TABLE answer_receipts ADD COLUMN base TEXT CHECK (base IN ('absent', 'proven', 'unproven'));
ALTER TABLE answer_receipts ADD COLUMN base_version INTEGER;
ALTER TABLE answer_receipts ADD COLUMN base_fingerprint TEXT;
ALTER TABLE queue ADD COLUMN base_fingerprint TEXT;
ALTER TABLE row_receipts RENAME TO row_receipts_before;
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
  fingerprint TEXT,
  patch TEXT,
  ord INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (write_id, id)
) WITHOUT ROWID;
INSERT INTO row_receipts (write_id, item_id, name, id, batch, at, removal, answered_at, seen)
  SELECT write_id, item_id, name, id, batch, at, removal, answered_at, seen FROM row_receipts_before;
DROP TABLE row_receipts_before;
CREATE INDEX row_receipts_batch ON row_receipts (batch);
CREATE INDEX row_receipts_row ON row_receipts (item_id, name, id);
CREATE INDEX row_receipts_unseen ON row_receipts (seen, answered_at);
CREATE INDEX row_receipts_answered ON row_receipts (answered_at);
CREATE TABLE recoveries (
  write_id TEXT PRIMARY KEY,
  item_id TEXT NOT NULL,
  copy TEXT,
  copy_id TEXT NOT NULL,
  found_id TEXT,
  phase TEXT NOT NULL CHECK (
    phase IN (
      'kept', 'exact', 'merge', 'copy', 'create', 'refused', 'gone', 'occupied', 'unproven'
    )
  ),
  rebased INTEGER NOT NULL DEFAULT 0 CHECK (rebased IN (0, 1)),
  next_base TEXT
) WITHOUT ROWID;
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
CREATE TABLE held_states (
  id TEXT PRIMARY KEY,
  state TEXT NOT NULL,
  updated_at TEXT NOT NULL
) WITHOUT ROWID;
CREATE TABLE held_reaches (
  from_id TEXT NOT NULL,
  to_id TEXT NOT NULL,
  part INTEGER NOT NULL CHECK (part IN (0, 1)),
  PRIMARY KEY (from_id, to_id, part)
) WITHOUT ROWID;
CREATE TABLE row_bases (
  write_id TEXT NOT NULL,
  id TEXT NOT NULL,
  version INTEGER NOT NULL,
  fingerprint TEXT,
  expect TEXT,
  whole TEXT,
  partial INTEGER NOT NULL DEFAULT 0 CHECK (partial IN (0, 1)),
  rebased INTEGER NOT NULL DEFAULT 0 CHECK (rebased IN (0, 1)),
  PRIMARY KEY (write_id, id)
) WITHOUT ROWID;
DROP TRIGGER queue_rows_gone;
CREATE TRIGGER queue_rows_gone AFTER DELETE ON queue
  WHEN OLD.kind = 'write_rows'
BEGIN
  DELETE FROM row_bases WHERE write_id = OLD.id;
  INSERT OR IGNORE INTO rows_dirty (item_id, name, id)
    SELECT item_id, name, id FROM rows_laid WHERE write_id = OLD.id AND batch IS NULL;
  DELETE FROM rows_laid WHERE write_id = OLD.id AND batch IS NULL;
END;
";

/// An item a recovery kept before items held their last activity stands in with its last change.
pub(crate) fn fill_recovery_activity(conn: &Connection) -> Result<(), CoreError> {
    conn.execute(
        "UPDATE recoveries SET copy = json_set(copy, '$.last_activity_at', json_extract(copy, '$.updated_at'))
          WHERE json_valid(copy) AND json_type(copy, '$.last_activity_at') IS NULL",
        [],
    )?;
    Ok(())
}

// A column added to `items` is empty or a stand-in on every row held until the row is read again.
// A folder reads none of these columns, and a stale copy would stop its offline scan.
fn owe_after_upgrade(conn: &Connection, from: i64) -> Result<(), CoreError> {
    if from < 19 {
        super::prove_queued(conn)?;
    }
    if from < 23 && meta_get(conn, crate::folder::settings_file::META_FOLDER)?.is_none() {
        crate::reach::owe_refill(conn)?;
    }
    if from < 22 {
        crate::folder::shown::upgrade(conn)?;
    }
    Ok(())
}

pub(crate) fn queue_since(found: i64) -> Option<(&'static [&'static str], &'static str)> {
    if found == SCHEMA_VERSION {
        Some((&[], ""))
    } else if (22..SCHEMA_VERSION).contains(&found) {
        Some((&["known_at_send"], ""))
    } else if (19..22).contains(&found) {
        Some((&["known_at_send"], fill_read_last_activity!()))
    } else if (15..19).contains(&found) {
        Some((
            &["base_fingerprint", "known_at_send"],
            fill_read_last_activity!(),
        ))
    } else if found == 14 {
        Some((
            &[
                "unanswered_sent_at",
                "claim_anchor",
                "base_fingerprint",
                "known_at_send",
            ],
            fill_read_last_activity!(),
        ))
    } else if upgraded(found) {
        Some((
            &[
                "made_for",
                "made_for_origin",
                "queued_seq",
                "answered_after_seq",
                "unanswered_sent_at",
                "claim_anchor",
                "base_fingerprint",
                "known_at_send",
            ],
            concat!(fill_made_for!(), fill_read_last_activity!()),
        ))
    } else {
        None
    }
}

pub(crate) fn upgraded(found: i64) -> bool {
    (OLDEST_UPGRADED..SCHEMA_VERSION).contains(&found)
}

pub fn open(path: &Path) -> Result<Connection, CoreError> {
    crate::damage::refuse_emptied(path)?;
    let seen = crate::damage::seen();
    let conn = Connection::open(path)?;
    prepare(&conn, Some(Place::Named(path))).map_err(|error| {
        crate::damage::keep_log_if_met(&conn, seen);
        crate::damage::at_path(at_path(error, path), path)
    })?;
    Ok(conn)
}

#[cfg(unix)]
pub(crate) fn open_directory(
    vfs: &crate::directory_vfs::DirectoryVfs,
    label: &Path,
) -> Result<Connection, CoreError> {
    let seen = crate::damage::seen();
    let conn = vfs.open(
        FOLDER_STORE,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
            | rusqlite::OpenFlags::SQLITE_OPEN_CREATE
            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    prepare(&conn, Some(Place::Held(vfs.directory()))).map_err(|error| {
        crate::damage::keep_log_if_met(&conn, seen);
        in_folder(error, label, &conn)
    })?;
    Ok(conn)
}

pub(crate) fn at_path(error: CoreError, path: &Path) -> CoreError {
    match error {
        CoreError::WrongSchema {
            reason,
            unsent,
            folder,
            release,
            ..
        } => CoreError::WrongSchema {
            path: path.display().to_string(),
            reason,
            unsent,
            folder,
            release,
        },
        other => other,
    }
}

#[cfg(unix)]
fn in_folder(error: CoreError, label: &Path, conn: &Connection) -> CoreError {
    match at_path(error, label) {
        CoreError::WrongSchema {
            path,
            reason,
            unsent,
            release,
            ..
        } => match folder_store(conn) {
            Ok(folder) => CoreError::WrongSchema {
                path,
                reason,
                unsent: unsent.and(folder_unsent(conn)),
                folder: Some(folder),
                release,
            },
            Err(error) => error,
        },
        CoreError::StoreDamaged { path, reason, .. } if path.is_empty() => {
            CoreError::StoreDamaged {
                path: label.display().to_string(),
                reason,
                unsent: folder_unsent(conn),
                set_aside_stopped: false,
            }
        }
        other => other,
    }
}

#[cfg(unix)]
pub(crate) const FOLDER_TABLES: [&str; 6] = [
    "folder_files",
    "folder_carried",
    "folder_journal",
    "folder_stats",
    "pins",
    "folder_shown",
];

#[cfg(unix)]
fn folder_store(conn: &Connection) -> Result<crate::FolderStore, CoreError> {
    if meta_get(conn, crate::folder::settings_file::META_FOLDER)?.is_none() {
        return Ok(crate::FolderStore::Unnamed);
    }
    if upgraded(version(conn)?) {
        return Ok(crate::FolderStore::Upgradable);
    }
    Ok(match uncarried(conn)? {
        Some(table) if version(conn)? > SCHEMA_VERSION => crate::FolderStore::Newer(table.into()),
        Some(table) => crate::FolderStore::Uncarried(table.into()),
        None => crate::FolderStore::Replaceable,
    })
}

#[cfg(unix)]
fn uncarried(conn: &Connection) -> Result<Option<&'static str>, CoreError> {
    let held = held_shape(conn)?;
    let built = built_columns()?;
    for table in FOLDER_TABLES {
        if held.contains_key(table) && built.get(table) != Some(&columns(conn, table)?) {
            return Ok(Some(table));
        }
    }
    if held.contains_key("folder_files") && crate::folder::state::unreadable_record(conn)?.is_some()
    {
        return Ok(Some("folder_files"));
    }
    Ok(None)
}

/// Opens another process's store to read: makes no store and applies no schema. Read-only in SQLite rather than by promise, because a read-write
/// connection that closes last checkpoints the writer's journal into the file.
/// SQLite may still create the WAL's two side files, which a WAL reader needs.
pub fn open_to_read(path: &Path) -> Result<Connection, CoreError> {
    crate::damage::refuse_emptied(path)?;
    let seen = crate::damage::seen();
    let conn = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| {
        CoreError::Invalid(format!(
            "{} is not a store to read ({error}); a reading open never makes one",
            path.display()
        ))
    })?;
    read_checked(&conn, path, Place::Named(path))
        .inspect_err(|_| crate::damage::keep_log_if_met(&conn, seen))?;
    Ok(conn)
}

pub(crate) fn refusal(path: &Path) -> Result<Option<CoreError>, CoreError> {
    let conn = open_refused(path)?;
    match version(&conn)? {
        SCHEMA_VERSION => Ok(None),
        0 if !holds_tables(&conn)? => Ok(None),
        found if upgraded(found) => Ok(None),
        found => Ok(Some(at_path(refused(&conn, found), path))),
    }
}

/// Opens to read, whatever the store's shape, for the caller that holds its writer lock. SQLite may make a `-shm` index beside a log to read it.
pub(crate) fn open_refused(path: &Path) -> Result<Connection, CoreError> {
    crate::damage::refuse_emptied(path)?;
    let flags =
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let logged = ["-wal", "-journal"]
        .iter()
        .any(|suffix| suffixed(path, suffix).symlink_metadata().is_ok());
    // Without a log the file alone is the store, and the caller's writer
    // lock keeps it so: read as immutable, SQLite makes no log beside it.
    let conn = match path.to_str() {
        Some(name) if !logged => Connection::open_with_flags(
            format!(
                "file:{}?immutable=1",
                name.replace('%', "%25")
                    .replace('?', "%3f")
                    .replace('#', "%23")
            ),
            flags | rusqlite::OpenFlags::SQLITE_OPEN_URI,
        )?,
        _ => Connection::open_with_flags(path, flags)?,
    };
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    Ok(conn)
}

pub(crate) fn refused_file_budget(path: &Path) -> Option<crate::FileBudget> {
    let conn = open_refused(path).ok()?;
    let text: String = conn
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            [crate::file_cache::META_BUDGET],
            |row| row.get(0),
        )
        .ok()?;
    Some(crate::FileBudget::stored(Some(&text))).filter(|setting| setting.to_stored().is_some())
}

pub(crate) fn removal_writes(path: &Path) -> Option<Vec<crate::UnsentWrite>> {
    let Ok(conn) = open_refused(path) else {
        return None;
    };
    let Ok(tables) = conn.query_row("SELECT COUNT(*) FROM sqlite_schema", [], |row| {
        row.get::<_, i64>(0)
    }) else {
        return None;
    };
    if tables == 0 {
        return Some(Vec::new());
    }
    untaken(&conn)
}

// The path and registry identify folder stores even when their pages do not read.
pub(crate) fn refuse_folders(path: &Path) -> Result<(), CoreError> {
    let bound = || {
        open_refused(path).is_ok_and(|conn| {
            meta_get(&conn, crate::folder::settings_file::META_FOLDER)
                .ok()
                .flatten()
                .is_some()
        })
    };
    if kept_by_folder(path) || bound() {
        return Err(folders(path));
    }
    Ok(())
}

fn folders(path: &Path) -> CoreError {
    CoreError::Invalid(format!(
        "{} is a folder's store: remove the folder instead (`marfa folders remove`), which keeps its registry and its files in step, and add it again",
        path.display()
    ))
}

fn kept_by_folder(path: &Path) -> bool {
    let named = |name: Option<&std::ffi::OsStr>, expected: &str| {
        name.and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case(expected))
    };
    if !named(path.file_name(), FOLDER_STORE) {
        return false;
    }
    let state = path
        .parent()
        .filter(|state| !state.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if named(state.file_name(), crate::folder::STATE_DIR) {
        return true;
    }
    let Ok(here) = std::fs::metadata(state) else {
        return false;
    };
    crate::folder::registry::listing().iter().any(|entry| {
        std::fs::metadata(entry.dir.join(crate::folder::STATE_DIR))
            .is_ok_and(|listed| same_file(&listed, &here))
    })
}

#[cfg(unix)]
fn same_file(one: &std::fs::Metadata, other: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    (one.dev(), one.ino()) == (other.dev(), other.ino())
}

#[cfg(not(unix))]
fn same_file(_: &std::fs::Metadata, _: &std::fs::Metadata) -> bool {
    false
}

/// Removes the logs first, so none is left beside a name a new store can take; a symbolic link is removed, never what it leads to.
pub(crate) fn remove(path: &Path) -> Result<(), CoreError> {
    for suffix in STORE_FILES.iter().rev() {
        crate::remove_name(&suffixed(path, suffix))?;
    }
    Ok(())
}

/// The store file, then the logs SQLite keeps beside it. A log is read into whatever store holds its name, so each one moves with its store.
pub(crate) const STORE_FILES: [&str; 4] = ["", "-journal", "-wal", "-shm"];

pub(crate) fn suffixed(path: &Path, suffix: &str) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

const MOST_SET_ASIDE: u32 = 1000;

/// The first `<store><label>-<n>` from 1 whose store file and logs are all absent, so a copy set aside before is never overwritten or mistaken for part of this one.
pub(crate) fn free_set_aside(path: &Path, label: &str) -> Result<std::path::PathBuf, CoreError> {
    for n in 1..=MOST_SET_ASIDE {
        let aside = suffixed(path, &format!("{label}-{n}"));
        let mut free = true;
        for suffix in STORE_FILES {
            let name = suffixed(&aside, suffix);
            match name.symlink_metadata() {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(CoreError::Store(format!(
                        "{} cannot be set aside: {} cannot be checked: {error}",
                        path.display(),
                        name.display()
                    )));
                }
                Ok(_) => free = false,
            }
        }
        if free {
            return Ok(aside);
        }
    }
    Err(CoreError::Store(format!(
        "{} cannot be set aside: {MOST_SET_ASIDE} copies set aside beside it are left; remove them first",
        path.display()
    )))
}

/// Sets the old store aside, logs first so none is left beside a store that is not its own; puts it back if the new store cannot be made, and removes it only once it has been.
pub(crate) fn replace(path: &Path) -> Result<Connection, CoreError> {
    let given = open_refused(path).ok().and_then(|old| given_seq(&old));
    let aside = free_set_aside(path, ".refused")?;
    let mut moved = Vec::new();
    for suffix in STORE_FILES.iter().rev() {
        let (from, to) = (suffixed(path, suffix), suffixed(&aside, suffix));
        match std::fs::rename(&from, &to) {
            Ok(()) => moved.push(*suffix),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                let unmoved = restore_set_aside(path, &aside, &moved);
                return Err(CoreError::Store(format!(
                    "{} cannot be set aside: {error}{unmoved}",
                    from.display()
                )));
            }
        }
    }
    let made = (|| -> Result<Connection, CoreError> {
        crate::owner_only(path)?;
        let conn = open(path)?;
        raise_queue_seq(&conn, given)?;
        // After the new store's files exist, so a failure leaves a partial
        // store to clean up.
        #[cfg(debug_assertions)]
        if crate::fault::fails(|| "replace-refused-make") {
            return Err(CoreError::Store("replace-refused-make".into()));
        }
        Ok(conn)
    })();
    match made {
        Ok(conn) => {
            for suffix in &moved {
                let _ = std::fs::remove_file(suffixed(&aside, suffix));
            }
            Ok(conn)
        }
        Err(error) => {
            for suffix in STORE_FILES.iter().rev() {
                let _ = std::fs::remove_file(suffixed(path, suffix));
            }
            let unmoved = restore_set_aside(path, &aside, &moved);
            Err(CoreError::Store(format!(
                "{} cannot be replaced: {error}{unmoved}",
                path.display()
            )))
        }
    }
}

fn given_seq(conn: &Connection) -> Option<i64> {
    conn.query_row(
        "SELECT max(
           ifnull((SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'queue_seq'), 0),
           ifnull((SELECT max(seq) FROM queue), 0))",
        [],
        |row| row.get::<_, i64>(0),
    )
    .ok()
    .filter(|top| *top > 0)
}

fn restore_set_aside(path: &Path, aside: &Path, moved: &[&str]) -> String {
    let mut order: Vec<&str> = moved.to_vec();
    order.sort_by_key(|suffix| STORE_FILES.iter().position(|one| one == suffix));
    let stranded: Vec<String> = order
        .into_iter()
        .filter_map(|suffix| {
            let from = suffixed(aside, suffix);
            std::fs::rename(&from, suffixed(path, suffix))
                .err()
                .map(|error| format!("{} ({error})", from.display()))
        })
        .collect();
    if stranded.is_empty() {
        String::new()
    } else {
        format!(
            "; the old store could not be put back and is still at {}",
            stranded.join(", ")
        )
    }
}

#[cfg(unix)]
pub(crate) const FOLDER_STORE: &str = "core.sqlite";

#[cfg(unix)]
pub(crate) const FOLDER_STORE_MADE: &str = "core.sqlite.replacing";

#[cfg(unix)]
pub(crate) fn refused_folder_meta(
    vfs: &crate::directory_vfs::DirectoryVfs,
    keys: &[&str],
) -> Result<HashMap<String, String>, CoreError> {
    let conn = vfs.open(
        FOLDER_STORE,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    meta_of(&conn, keys)
}

#[cfg(unix)]
fn meta_of(conn: &Connection, keys: &[&str]) -> Result<HashMap<String, String>, CoreError> {
    let mut held = HashMap::new();
    for key in keys {
        if let Some(value) = meta_get(conn, key)? {
            held.insert((*key).to_string(), value);
        }
    }
    Ok(held)
}

pub(crate) fn without_log(conn: &Connection) -> Result<(), CoreError> {
    let mode: String = conn.query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))?;
    if !mode.eq_ignore_ascii_case("delete") {
        return Err(CoreError::Store(
            "another process has it open, so its log cannot be let go; try again once that process ends".into(),
        ));
    }
    Ok(())
}

/// The new store is made whole under another name, then takes the old one's in one rename, so a failure or a crash leaves one whole store at the name.
#[cfg(unix)]
pub(crate) fn replace_folder_store(
    state: &crate::directory::Directory,
    label: &Path,
    carried: impl Fn(&str) -> bool,
) -> Result<HashMap<String, String>, CoreError> {
    let unreplaced = |reason: String| {
        CoreError::Store(format!("{} cannot be replaced: {reason}", label.display()))
    };
    crate::damage::refuse_emptied_in(state, label)?;
    let vfs = crate::directory_vfs::DirectoryVfs::new(state.file())?;
    let named = |store: &str, suffix: &str| std::path::PathBuf::from(format!("{store}{suffix}"));
    let log_beside = |store: &str| {
        ["-wal", "-journal"]
            .into_iter()
            .map(|suffix| named(store, suffix))
            .find(|log| state.entry_kind(log).is_ok())
    };
    // A store a replacement left part made is that replacement's, never the person's.
    let clear_made = || {
        for suffix in STORE_FILES {
            let _ = state.unlink(&named(FOLDER_STORE_MADE, suffix));
        }
    };
    let seen = crate::damage::seen();
    let old = vfs.open(
        FOLDER_STORE,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    old.busy_timeout(std::time::Duration::from_secs(5))?;
    let given = given_seq(&old);
    let read = (|| -> Result<(HashMap<String, String>, Vec<&'static str>), CoreError> {
        if let Some(table) = uncarried(&old)? {
            return Err(CoreError::Store(format!(
                "its table {table} is not of this build's shape"
            )));
        }
        let held = held_shape(&old)?;
        let tables = FOLDER_TABLES
            .into_iter()
            .filter(|table| held.contains_key(*table))
            .collect();
        let mut statement = old.prepare("SELECT key, value FROM meta")?;
        let kept = statement
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get(1)?)))?
            .filter(|row| row.as_ref().map_or(true, |(key, _)| carried(key)))
            .collect::<rusqlite::Result<_>>()?;
        Ok((kept, tables))
    })();
    let (kept, tables) = read.map_err(|error| {
        crate::damage::keep_log_if_met(&old, seen);
        unreplaced(format!(
            "what it records of the folder cannot be read: {error}"
        ))
    })?;
    without_log(&old).map_err(|error| unreplaced(error.to_string()))?;
    if let Some(log) = log_beside(FOLDER_STORE) {
        return Err(unreplaced(format!(
            "its log {} is still beside it",
            log.display()
        )));
    }
    let _ = state.unlink(&named(FOLDER_STORE, "-shm"));
    clear_made();
    let made = (|| -> Result<(), CoreError> {
        let conn = vfs.open(
            FOLDER_STORE_MADE,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
                | rusqlite::OpenFlags::SQLITE_OPEN_CREATE
                | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        prepare(&conn, Some(Place::Held(vfs.directory())))?;
        let tx = conn.unchecked_transaction()?;
        for (key, value) in &kept {
            meta_set(&tx, key, value)?;
        }
        for table in &tables {
            carry_rows(&old, &tx, table)?;
        }
        raise_queue_seq(&tx, given)?;
        tx.commit()?;
        without_log(&conn)?;
        drop(conn);
        // After the new store's file exists, so a failure leaves one to clear.
        #[cfg(debug_assertions)]
        if crate::fault::fails(|| "replace-refused-make") {
            return Err(CoreError::Store("replace-refused-make".into()));
        }
        if let Some(log) = log_beside(FOLDER_STORE_MADE) {
            return Err(CoreError::Store(format!(
                "the new store's log {} is still beside it",
                log.display()
            )));
        }
        let _ = state.unlink(&named(FOLDER_STORE_MADE, "-shm"));
        state
            .rename(
                Path::new(FOLDER_STORE_MADE),
                state,
                Path::new(FOLDER_STORE),
                false,
            )
            .map_err(|error| CoreError::Store(error.to_string()))
    })();
    crate::damage::keep_log_if_met(&old, seen);
    drop(old);
    if let Err(error) = made {
        clear_made();
        return Err(unreplaced(error.to_string()));
    }
    let _ = state.sync();
    Ok(kept)
}

/// Copies every row of `table` from `from` to `to`, whose tables are of the same shape. Two connections, since a folder's store is opened through a
/// file system that refuses `ATTACH`.
#[cfg(unix)]
fn carry_rows(from: &Connection, to: &Connection, table: &str) -> Result<(), CoreError> {
    let columns = {
        let mut statement = to.prepare("SELECT name FROM pragma_table_info(?1)")?;
        statement
            .query_map([table], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let list = columns
        .iter()
        .map(|column| format!("\"{column}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let marks = (1..=columns.len())
        .map(|at| format!("?{at}"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut read = from.prepare(&format!("SELECT {list} FROM \"{table}\""))?;
    let mut write = to.prepare(&format!(
        "INSERT INTO \"{table}\" ({list}) VALUES ({marks})"
    ))?;
    let mut rows = read.query([])?;
    while let Some(row) = rows.next()? {
        let values = (0..columns.len())
            .map(|at| row.get::<_, rusqlite::types::Value>(at))
            .collect::<rusqlite::Result<Vec<_>>>()?;
        write.execute(rusqlite::params_from_iter(values))?;
    }
    Ok(())
}

#[cfg(unix)]
pub(crate) fn read_directory(
    vfs: &crate::directory_vfs::DirectoryVfs,
    label: &Path,
) -> Result<Connection, CoreError> {
    let seen = crate::damage::seen();
    let conn = vfs.open(
        FOLDER_STORE,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    read_checked(&conn, label, Place::Held(vfs.directory())).map_err(|error| {
        crate::damage::keep_log_if_met(&conn, seen);
        in_folder(error, label, &conn)
    })?;
    Ok(conn)
}

/// SQLite's default 2 MiB page cache holds a few thousand rows, so a listing of a larger copy would read every page again from the file.
fn tune(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch("PRAGMA cache_size = -32768;")?;
    conn.set_prepared_statement_cache_capacity(256);
    // Without it, a bound `LIMIT` makes a cached statement plan again at every reuse (SQLite 3.55.0).
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG, true)?;
    conn.create_scalar_function(
        OWN_DAY,
        2,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |context| {
            let text = |at| context.get_raw(at).as_str().ok();
            Ok(text(0)
                .zip(text(1))
                .and_then(|(text, zone)| own_day(text, zone)))
        },
    )?;
    Ok(())
}

// SQLite's default for `wal_autocheckpoint`.
const LOG_PAGES: i64 = 1000;

// The pages the log may hold while a caller writes much: 32 MiB, which a nearly full disk still has room for beside the store. At the default, each checkpoint writes the same pages again, and flushes the disk's own cache each time.
const LONG_LOG_PAGES: i64 = 8_192;

pub(crate) fn lengthen_log_interval(conn: &Connection) -> Result<(), CoreError> {
    set_log_interval(conn, LONG_LOG_PAGES)
}

// Gives back the default interval and empties a log longer than that allows, without waiting on a reader that holds it. On Apple platforms that also moves what the log held from the drive's cache to the drive. A write about to be sent never relies on it (`Core::flush_before_sending`), so a failure is a warning and never the caller's.
pub(crate) fn restore_log_interval(conn: &Connection) {
    let restored = set_log_interval(conn, LOG_PAGES).and_then(|()| {
        #[cfg(debug_assertions)]
        if crate::fault::fails(|| "log-checkpoint") {
            return Err(CoreError::Store("log-checkpoint".into()));
        }
        crate::reclaim::empty_log_past(conn, LOG_PAGES)
    });
    if let Err(error) = &restored {
        crate::telemetry::unemptied!(error);
    }
}

fn set_log_interval(conn: &Connection, pages: i64) -> Result<(), CoreError> {
    Ok(conn.execute_batch(&format!("PRAGMA wal_autocheckpoint = {pages}"))?)
}

/// Every write to an indexed table in a transaction keeps a statement journal, which SQLite moves past 64 KiB to a temporary file where each later statement writes its pages again.
/// The journal is held in memory instead. SQLite reads the setting only when the transaction starts to write, so it cannot change inside one; the default returns once the transaction ends, since a statement that clears a large copy could hold most of it in memory.
pub(crate) fn with_journals_in_memory<T>(
    conn: &mut Connection,
    write: impl FnOnce(&rusqlite::Transaction) -> Result<T, CoreError>,
) -> Result<T, CoreError> {
    conn.execute_batch("PRAGMA temp_store = MEMORY;")?;
    let written = (|| -> Result<T, CoreError> {
        let tx = conn.transaction()?;
        let written = write(&tx)?;
        tx.commit()?;
        Ok(written)
    })();
    let restored = conn.execute_batch("PRAGMA temp_store = DEFAULT;");
    let written = written?;
    restored?;
    Ok(written)
}

fn read_checked(conn: &Connection, path: &Path, place: Place<'_>) -> Result<(), CoreError> {
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    let no_schema = || {
        CoreError::Invalid(format!(
            "{} is not a store: it has no schema to read",
            path.display()
        ))
    };
    let found = version(conn)
        .map_err(|error| crate::damage::at_path(on_volume(error, Some(place)), path))?;
    if found != SCHEMA_VERSION {
        let has_meta: bool = conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'meta')",
                [],
                |row| row.get(0),
            )
            .map_err(|error| crate::damage::at_path(error.into(), path))?;
        if !has_meta {
            return Err(no_schema());
        }
        return Err(at_path(refused(conn, found), path));
    }
    tune(conn)
}

pub fn data_version(conn: &Connection) -> Result<i64, CoreError> {
    Ok(conn.query_row("PRAGMA data_version", [], |row| row.get(0))?)
}

pub fn open_in_memory() -> Result<Connection, CoreError> {
    let conn = Connection::open_in_memory()?;
    prepare(&conn, None)?;
    Ok(conn)
}

pub(crate) fn on_volume(error: rusqlite::Error, place: Option<Place<'_>>) -> CoreError {
    if matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::CannotOpen | rusqlite::ErrorCode::SystemIoFailure)
    ) && place.is_some_and(volume_is_full)
    {
        return CoreError::StorageFull(error.to_string());
    }
    error.into()
}

/// Reads the store's version before anything that writes to it, so a store this build refuses is left as found.
pub(super) fn prepare(conn: &Connection, place: Option<Place<'_>>) -> Result<(), CoreError> {
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    let found = version(conn).map_err(|error| on_volume(error, place))?;
    let step = match found {
        SCHEMA_VERSION => Step::None,
        0 if !holds_tables(conn)? => Step::Make,
        found if upgraded(found) => Step::Upgrade,
        found => return Err(refused(conn, found)),
    };
    // SQLite keeps the mode a store had when it cannot use WAL, and says so
    // only in the answer: an in-memory store answers `memory`.
    let mode: String = conn
        .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
        .map_err(|error| on_volume(error, place))?;
    let mode = if crate::fault::named("wal-unavailable").is_some() {
        "delete".into()
    } else {
        mode
    };
    if mode != "wal" && mode != "memory" {
        return Err(CoreError::Store(format!(
            "the store could not be put in write-ahead mode and stays in {mode} mode, so it cannot be kept here"
        )));
    }
    // `NORMAL` leaves commits unsynced; Apple's `fsync` lets a checkpoint land out of order.
    conn.execute_batch("PRAGMA synchronous = FULL; PRAGMA checkpoint_fullfsync = ON;")?;
    tune(conn)?;
    match step {
        Step::None => {}
        Step::Make => make(conn)?,
        Step::Upgrade => upgrade(conn, OLDEST_UPGRADED, UPGRADES, owe_after_upgrade)?,
    }
    if meta_get(conn, META_STORE_ID)?.is_none() {
        meta_set(
            conn,
            META_STORE_ID,
            &uuid::Uuid::now_v7().simple().to_string(),
        )?;
    }
    // The record only names this build in a later refusal, so a store that
    // cannot take it (a full disk, a read-only file, a busy writer) still
    // opens. A record that cannot be renewed is removed where it can be, so
    // it never names a release that was not the last to save the store.
    if meta_get(conn, META_RELEASE).ok().flatten().as_deref() != Some(RELEASE)
        && meta_set(conn, META_RELEASE, RELEASE).is_err()
    {
        let _ = meta_delete(conn, META_RELEASE);
    }
    Ok(())
}

enum Step {
    None,
    Make,
    Upgrade,
}

pub(super) fn make(conn: &Connection) -> Result<(), CoreError> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    // Another program may have made it between the read and the lock.
    match version(&tx)? {
        SCHEMA_VERSION => return Ok(()),
        0 if !holds_tables(&tx)? => {}
        found => return Err(refused(&tx, found)),
    }
    tx.execute_batch(SCHEMA)?;
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn make_marked(path: &Path, marks: &[(&str, &str)]) -> Result<(), CoreError> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    let not_empty = || {
        CoreError::Store(format!(
            "{} is not empty, so no store is made there",
            path.display()
        ))
    };
    // Before the log mode is set, which writes to a file that holds a store.
    let place = Some(Place::Named(path));
    if version(&conn).map_err(|error| on_volume(error, place))? != 0 || holds_tables(&conn)? {
        return Err(not_empty());
    }
    // SQLite keeps the mode a store had when it cannot use WAL, and says so
    // only in the answer: an in-memory store answers `memory`.
    let mode: String = conn
        .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
        .map_err(|error| on_volume(error, place))?;
    let mode = if crate::fault::named("wal-unavailable").is_some() {
        "delete".into()
    } else {
        mode
    };
    if mode != "wal" && mode != "memory" {
        return Err(CoreError::Store(format!(
            "the store could not be put in write-ahead mode and stays in {mode} mode, so it cannot be kept here"
        )));
    }
    let tx = rusqlite::Transaction::new_unchecked(&conn, rusqlite::TransactionBehavior::Immediate)?;
    if version(&tx)? != 0 || holds_tables(&tx)? {
        return Err(not_empty());
    }
    tx.execute_batch(SCHEMA)?;
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    meta_set(
        &tx,
        META_STORE_ID,
        &uuid::Uuid::now_v7().simple().to_string(),
    )?;
    for (key, value) in marks {
        meta_set(&tx, key, value)?;
    }
    tx.commit()?;
    without_log(&conn)
}

/// `then` is given the version found, inside the transaction that raises it.
pub(super) fn upgrade(
    conn: &Connection,
    oldest: i64,
    steps: &[&str],
    then: fn(&Connection, i64) -> Result<(), CoreError>,
) -> Result<(), CoreError> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    let target = oldest + steps.len() as i64;
    // Another program may have upgraded it between the read and the lock.
    let found = version(&tx)?;
    if found == target {
        return Ok(());
    }
    let Some(from) = usize::try_from(found - oldest)
        .ok()
        .filter(|from| *from < steps.len())
    else {
        return Err(refused(&tx, found));
    };
    for step in &steps[from..] {
        tx.execute_batch(step)?;
    }
    then(&tx, found)?;
    tx.pragma_update(None, "user_version", target)?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
}

pub(crate) fn holds_tables(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table')",
        [],
        |row| row.get(0),
    )
}

pub(crate) fn refused(conn: &Connection, found: i64) -> CoreError {
    // Closing would otherwise checkpoint the log into a store this build refuses.
    let _ = conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true);
    CoreError::WrongSchema {
        path: String::new(),
        reason: format!(
            "it is at schema version {found}, and this build reads schema version {SCHEMA_VERSION}{}",
            unsendable(conn)
        ),
        unsent: untaken_count(conn),
        folder: None,
        release: meta_get(conn, META_RELEASE)
            .ok()
            .flatten()
            .filter(|release| is_release(release)),
    }
}

pub(crate) fn store_id(conn: &Connection) -> Result<String, CoreError> {
    meta_get(conn, META_STORE_ID)?.ok_or_else(|| {
        CoreError::Store("the store has no id; open it once with this build's writer".into())
    })
}

type Shape = HashMap<String, String>;

/// Without comments or whitespace outside quoted strings and names: SQLite records a statement as written, comments included, so those must not count as a change of shape.
pub(super) fn statement(sql: &str) -> String {
    let mut kept = String::with_capacity(sql.len());
    let mut rest = sql.chars().peekable();
    while let Some(character) = rest.next() {
        let closing = match character {
            '\'' | '"' | '`' => Some(character),
            '[' => Some(']'),
            _ => None,
        };
        if let Some(closing) = closing {
            kept.push(character);
            for inside in rest.by_ref() {
                kept.push(inside);
                if inside == closing {
                    break;
                }
            }
        } else if character == '-' && rest.peek() == Some(&'-') {
            rest.by_ref().find(|&skipped| skipped == '\n');
        } else if character == '/' && rest.peek() == Some(&'*') {
            rest.next();
            let mut last = ' ';
            rest.by_ref()
                .find(|&skipped| std::mem::replace(&mut last, skipped) == '*' && skipped == '/');
        } else if !character.is_whitespace() {
            kept.push(character);
        }
    }
    kept
}

pub(super) fn held_shape(conn: &Connection) -> rusqlite::Result<Shape> {
    held_statements(conn, "table")
}

/// Keyed by lowercase name, since SQLite folds the case of ASCII letters in a name.
fn held_statements(conn: &Connection, kind: &str) -> rusqlite::Result<Shape> {
    let mut query =
        conn.prepare("SELECT name, sql FROM sqlite_master WHERE type = ?1 AND sql IS NOT NULL")?;
    let rows = query.query_map([kind], |row| {
        Ok((
            row.get::<_, String>(0)?.to_ascii_lowercase(),
            statement(&row.get::<_, String>(1)?),
        ))
    })?;
    rows.collect()
}

#[cfg(unix)]
type Columns = Vec<(String, String, bool, Option<String>, i64, i64)>;

#[cfg(unix)]
fn columns(conn: &Connection, table: &str) -> rusqlite::Result<Columns> {
    let mut query = conn.prepare(
        "SELECT lower(name), upper(type), \"notnull\", dflt_value, pk, hidden
         FROM pragma_table_xinfo(?1) ORDER BY cid",
    )?;
    let rows = query.query_map([table], |row| {
        Ok((
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get(3)?,
            row.get(4)?,
            row.get(5)?,
        ))
    })?;
    rows.collect()
}

#[cfg(unix)]
fn built_columns() -> Result<&'static HashMap<&'static str, Columns>, CoreError> {
    static BUILT: std::sync::OnceLock<HashMap<&'static str, Columns>> = std::sync::OnceLock::new();
    if let Some(built) = BUILT.get() {
        return Ok(built);
    }
    let conn = Connection::open_in_memory()?;
    conn.execute_batch(SCHEMA)?;
    let built = FOLDER_TABLES
        .into_iter()
        .map(|table| Ok((table, columns(&conn, table)?)))
        .collect::<rusqlite::Result<_>>()?;
    Ok(BUILT.get_or_init(|| built))
}
