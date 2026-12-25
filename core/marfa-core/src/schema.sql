
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);

CREATE TABLE IF NOT EXISTS types (
  id TEXT PRIMARY KEY,
  parent TEXT,
  label TEXT,
  title_field TEXT,
  -- Copied out of `json` when the catalog is written, so a read need not parse it.
  thumbnail_field TEXT,
  json TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS edge_types (
  id TEXT PRIMARY KEY,
  json TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS items (
  seq INTEGER PRIMARY KEY,
  id TEXT NOT NULL UNIQUE,
  type TEXT NOT NULL,
  state TEXT NOT NULL,
  tier TEXT,
  version INTEGER NOT NULL,
  schema_version INTEGER NOT NULL,
  source TEXT NOT NULL,
  source_id TEXT,
  occurred_at TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  properties TEXT NOT NULL,
  capture_latitude REAL,
  capture_longitude REAL,
  trashed_at TEXT,
  read_only INTEGER NOT NULL DEFAULT 0,
  restored_at TEXT,
  -- The later of `server_last_activity_at` and this device's waiting writes
  -- to the item, kept by the `queue_activity_*` triggers.
  last_activity_at TEXT NOT NULL DEFAULT '',
  server_last_activity_at TEXT NOT NULL DEFAULT '',
  -- `read_only` is the part the server answers for the item's source and
  -- type, which `store::read_only` holds; this is the item's own mark, while
  -- the server last answered it in force.
  read_only_marked INTEGER NOT NULL DEFAULT 0,
  read_only_reason TEXT
);
CREATE INDEX IF NOT EXISTS items_type_created ON items (type, created_at);
CREATE INDEX IF NOT EXISTS items_type_updated ON items (type, updated_at);
CREATE INDEX IF NOT EXISTS items_type_occurred_at ON items (type, occurred_at);
-- A list's default order, newest created first with the id breaking ties,
-- read in index order rather than sorted, so a list of the whole copy needs
-- no sort that spills to disk. The second also narrows by state, which
-- every list does unless it asks for all states.
CREATE INDEX IF NOT EXISTS items_created ON items (created_at, id);
CREATE INDEX IF NOT EXISTS items_state_created ON items (state, created_at, id);
-- The same for each other time a list sorts by.
CREATE INDEX IF NOT EXISTS items_updated ON items (updated_at, id);
CREATE INDEX IF NOT EXISTS items_state_updated ON items (state, updated_at, id);
CREATE INDEX IF NOT EXISTS items_occurred ON items (occurred_at, id);
CREATE INDEX IF NOT EXISTS items_state_occurred ON items (state, occurred_at, id);
CREATE INDEX IF NOT EXISTS items_last_activity ON items (last_activity_at, id);
CREATE INDEX IF NOT EXISTS items_state_last_activity ON items (state, last_activity_at, id);
CREATE INDEX IF NOT EXISTS items_tier ON items (tier);
CREATE INDEX IF NOT EXISTS items_read_only ON items (source, type, read_only);
CREATE INDEX IF NOT EXISTS items_marked ON items (source, type) WHERE read_only_reason IS NOT NULL;

CREATE TABLE IF NOT EXISTS edges (
  id TEXT PRIMARY KEY,
  from_id TEXT NOT NULL,
  to_id TEXT NOT NULL,
  edge_type TEXT NOT NULL,
  properties TEXT NOT NULL,
  version INTEGER NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS edges_from ON edges (from_id, edge_type, to_id);
CREATE INDEX IF NOT EXISTS edges_to ON edges (to_id, edge_type);

CREATE TABLE IF NOT EXISTS tags (
  item_id TEXT NOT NULL REFERENCES items (id) ON DELETE CASCADE,
  tag TEXT NOT NULL,
  position INTEGER NOT NULL,
  PRIMARY KEY (item_id, tag)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS tags_tag ON tags (tag);

-- The server's row or edge beneath the writes still waiting on it, as the
-- copy last took it: the copy lays those writes over it, so it cannot say
-- afterwards what a refused one covered.
CREATE TABLE IF NOT EXISTS beneath (
  subject TEXT NOT NULL CHECK (subject IN ('item', 'edge')),
  id TEXT NOT NULL,
  row TEXT NOT NULL,
  PRIMARY KEY (subject, id)
) WITHOUT ROWID;

-- The ids the slice's `beneath` reached by the `parent-of` edges held at the
-- last settle, held as a row or not. Between settles the copy judges a row's
-- place under the root by this alone, so the order its edges arrive in
-- cannot change what it holds.
CREATE TABLE IF NOT EXISTS beneath_reach (
  id TEXT PRIMARY KEY
) WITHOUT ROWID;

-- A refused write's subject whose read-back has not landed. Not a column of
-- `queue`: a refused row can be discarded while the copy still owes the read.
CREATE TABLE IF NOT EXISTS read_backs (
  subject TEXT NOT NULL CHECK (subject IN ('item', 'edge')),
  id TEXT NOT NULL,
  from_id TEXT,
  edge_type TEXT,
  moved INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (subject, id)
) WITHOUT ROWID;

-- `fingerprint` is the answer's; `base` is what the write was made from: `absent`
-- for a create, `proven` with `base_version` and `base_fingerprint`, or
-- `unproven` where the copy held no fingerprint for the version it named.
CREATE TABLE IF NOT EXISTS answer_receipts (
  write_id TEXT PRIMARY KEY,
  subject TEXT NOT NULL CHECK (subject IN ('item', 'edge')),
  id TEXT NOT NULL,
  version INTEGER,
  updated_at TEXT,
  removal INTEGER NOT NULL CHECK (removal IN (0, 1)),
  answered_at INTEGER NOT NULL,
  seen INTEGER NOT NULL DEFAULT 0 CHECK (seen IN (0, 1)),
  fingerprint TEXT,
  kind TEXT,
  body TEXT,
  base TEXT CHECK (base IN ('absent', 'proven', 'unproven')),
  base_version INTEGER,
  base_fingerprint TEXT,
  conflicted_copy_id TEXT
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS answer_receipts_subject ON answer_receipts (subject, id);
CREATE INDEX IF NOT EXISTS answer_receipts_unseen ON answer_receipts (seen, answered_at);
CREATE INDEX IF NOT EXISTS answer_receipts_answered ON answer_receipts (answered_at);
CREATE INDEX IF NOT EXISTS answer_receipts_copies ON answer_receipts (conflicted_copy_id)
  WHERE conflicted_copy_id IS NOT NULL;

-- An event of a row the stream took while a write of this device to that row
-- waited for its answer: an answer recorded after it is shown by it.
CREATE TABLE IF NOT EXISTS events_taken (
  subject TEXT NOT NULL CHECK (subject IN ('item', 'edge')),
  id TEXT NOT NULL,
  created_at TEXT NOT NULL,
  version INTEGER NOT NULL,
  removal INTEGER NOT NULL,
  fingerprint TEXT,
  taken_at INTEGER NOT NULL,
  PRIMARY KEY (subject, id, created_at, version, removal)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS events_taken_at ON events_taken (taken_at);

-- A write recovery queued, kept for its release: `copy` is the item as the
-- copy held it, for a content write, `copy_id` the ID a conflicted copy takes,
-- `found_id` the item a refused recreate named, `phase` what the release
-- sends next, `rebased` where its base is another writer's change the
-- person has not seen, and `next_base` the base an answer gave, taken when the
-- write is blocked.
CREATE TABLE IF NOT EXISTS recoveries (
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

CREATE TABLE IF NOT EXISTS event_anchor (
  only INTEGER PRIMARY KEY CHECK (only = 1),
  id INTEGER NOT NULL,
  print TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS held_back (
  subject TEXT NOT NULL CHECK (subject IN ('item', 'edge')),
  id TEXT NOT NULL,
  row TEXT NOT NULL,
  PRIMARY KEY (subject, id)
) WITHOUT ROWID;

-- What this device's kept answers name, set aside from the start of a fill to
-- its commit and compared only once a restore is found. `item_type` is the
-- item's type, or the type of an edge's from item where the copy held it.
CREATE TABLE IF NOT EXISTS fill_aside (
  subject TEXT NOT NULL CHECK (subject IN ('item', 'edge')),
  id TEXT NOT NULL,
  item_type TEXT,
  edge_type TEXT,
  row TEXT NOT NULL,
  PRIMARY KEY (subject, id)
) WITHOUT ROWID;

-- The state and time of every item the copy held when it was set aside, as the
-- server last answered them, and what trashing one would reach: a `part` is
-- taken only with every host.
CREATE TABLE IF NOT EXISTS held_states (
  id TEXT PRIMARY KEY,
  state TEXT NOT NULL,
  updated_at TEXT NOT NULL
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS held_reaches (
  from_id TEXT NOT NULL,
  to_id TEXT NOT NULL,
  part INTEGER NOT NULL CHECK (part IN (0, 1)),
  PRIMARY KEY (from_id, to_id, part)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS row_receipts (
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
  -- The columns a write that set some of the row's columns set, and the order
  -- the server answered it in.
  patch TEXT,
  ord INTEGER NOT NULL DEFAULT 0,
  -- The batch an undo undid. A write names its own where its undo found the row
  -- as it was before the write.
  undoes TEXT,
  PRIMARY KEY (write_id, id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS row_receipts_batch ON row_receipts (batch);
CREATE INDEX IF NOT EXISTS row_receipts_row ON row_receipts (item_id, name, id);
CREATE INDEX IF NOT EXISTS row_receipts_unseen ON row_receipts (seen, answered_at);
CREATE INDEX IF NOT EXISTS row_receipts_answered ON row_receipts (answered_at);

-- The receipts a later one of the other kind replaced, which only the judging
-- of an undo reads.
CREATE TABLE IF NOT EXISTS row_receipts_past (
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
CREATE INDEX IF NOT EXISTS row_receipts_past_answered ON row_receipts_past (answered_at);

CREATE TABLE IF NOT EXISTS held_rows (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  body TEXT NOT NULL,
  withheld TEXT,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (item_id, name, id)
) WITHOUT ROWID;

-- The final outcome of this device's writes to a row set aside: `patch` the
-- columns a patch outcome sets, `fingerprint` and `at` what the last answer gave.
CREATE TABLE IF NOT EXISTS held_outcomes (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  op TEXT NOT NULL CHECK (op IN ('put', 'patch', 'delete')),
  patch TEXT,
  fingerprint TEXT,
  at TEXT NOT NULL,
  PRIMARY KEY (item_id, name, id)
) WITHOUT ROWID;

-- The row a kept row write is sent against: `version` 0 where the server held
-- none, no `fingerprint` and `expect` the values the key may read where it
-- withholds one, `whole` the row the copy held, `partial` where the copy lacks a
-- value of it, and `rebased` where another writer's change is the base.
CREATE TABLE IF NOT EXISTS row_bases (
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

-- The tables to compare once filled whole. `restored` where a restore was
-- found, rather than only receipts checked.
CREATE TABLE IF NOT EXISTS held_tables (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  restored INTEGER NOT NULL CHECK (restored IN (0, 1)),
  PRIMARY KEY (item_id, name)
) WITHOUT ROWID;

-- The rows this device's kept answers name, set aside where the copy drops them
-- and compared only once a restore is found.
CREATE TABLE IF NOT EXISTS aside_rows (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  body TEXT NOT NULL,
  withheld TEXT,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (item_id, name, id)
) WITHOUT ROWID;

-- Each table of `aside_rows`, with its item's type where the copy held it and a
-- `stamp` that changes each time the copy drops the table's rows.
CREATE TABLE IF NOT EXISTS aside_tables (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  item_type TEXT,
  stamp INTEGER NOT NULL,
  PRIMARY KEY (item_id, name)
) WITHOUT ROWID;

-- Not a child of `items`: a hydration clears the copy and keeps the pins.
CREATE TABLE IF NOT EXISTS pins (
  item_id TEXT PRIMARY KEY
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS table_choices (
  type TEXT NOT NULL,
  name TEXT NOT NULL,
  PRIMARY KEY (type, name)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS item_tables (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('owed', 'filling', 'whole', 'online')),
  cursor TEXT,
  -- What `table_rows` holds of it, so the cap is judged without a scan.
  rows INTEGER NOT NULL DEFAULT 0,
  bytes INTEGER NOT NULL DEFAULT 0,
  revision INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (item_id, name)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS item_tables_state ON item_tables (state);

CREATE TABLE IF NOT EXISTS table_changes (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  seq INTEGER NOT NULL,
  PRIMARY KEY (item_id, name)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS table_changes_seq ON table_changes (seq);

CREATE TRIGGER IF NOT EXISTS item_tables_change_insert AFTER INSERT ON item_tables BEGIN
  INSERT INTO table_changes (item_id, name, seq)
    VALUES (NEW.item_id, NEW.name, (SELECT coalesce(max(seq), 0) + 1 FROM table_changes))
    ON CONFLICT (item_id, name) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS item_tables_change_update AFTER UPDATE ON item_tables
  WHEN OLD.state IS NOT NEW.state OR OLD.rows IS NOT NEW.rows
    OR OLD.bytes IS NOT NEW.bytes OR OLD.revision IS NOT NEW.revision BEGIN
  INSERT INTO table_changes (item_id, name, seq)
    VALUES (NEW.item_id, NEW.name, (SELECT coalesce(max(seq), 0) + 1 FROM table_changes))
    ON CONFLICT (item_id, name) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS item_tables_change_delete AFTER DELETE ON item_tables BEGIN
  INSERT INTO table_changes (item_id, name, seq)
    VALUES (OLD.item_id, OLD.name, (SELECT coalesce(max(seq), 0) + 1 FROM table_changes))
    ON CONFLICT (item_id, name) DO UPDATE SET seq = excluded.seq;
END;

-- `version` is the server's, NULL on a row only this device's waiting writes show.
CREATE TABLE IF NOT EXISTS table_rows (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  body TEXT NOT NULL,
  withheld TEXT,
  updated_at TEXT NOT NULL,
  version INTEGER,
  PRIMARY KEY (item_id, name, id)
) WITHOUT ROWID;

-- Each item id a held row's values name, so a purge of that item finds the
-- rows whose withholding it changes. Any value of an item id's form counts.
CREATE TABLE IF NOT EXISTS row_refs (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  row_id TEXT NOT NULL,
  target TEXT NOT NULL,
  PRIMARY KEY (item_id, name, row_id, target)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS row_refs_target ON row_refs (target);
CREATE TRIGGER IF NOT EXISTS table_rows_refs_gone AFTER DELETE ON table_rows BEGIN
  DELETE FROM row_refs
   WHERE item_id = OLD.item_id AND name = OLD.name AND row_id = OLD.id;
END;

CREATE TABLE IF NOT EXISTS rows_reread (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  answer TEXT,
  PRIMARY KEY (item_id, name, id)
) WITHOUT ROWID;

-- Laid while its write waits, and once taken until the event naming `batch`,
-- whether or not the queue still holds the write, so `ops` and `seq` are here.
-- `version` and `previous` are what the answer said the batch made and replaced.
CREATE TABLE IF NOT EXISTS rows_laid (
  write_id TEXT NOT NULL,
  seq INTEGER NOT NULL,
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  ops TEXT NOT NULL,
  at TEXT NOT NULL,
  batch TEXT,
  version INTEGER,
  previous INTEGER,
  PRIMARY KEY (write_id, id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS rows_laid_row ON rows_laid (item_id, name, id);
CREATE INDEX IF NOT EXISTS rows_laid_batch ON rows_laid (batch) WHERE batch IS NOT NULL;

CREATE TABLE IF NOT EXISTS rows_beneath (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  body TEXT,
  withheld TEXT,
  updated_at TEXT,
  version INTEGER,
  PRIMARY KEY (item_id, name, id)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS rows_dirty (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  PRIMARY KEY (item_id, name, id)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS rows_seen (
  batch TEXT PRIMARY KEY,
  item_id TEXT NOT NULL,
  name TEXT NOT NULL
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS rows_seen_table ON rows_seen (item_id, name);

CREATE TABLE IF NOT EXISTS rows_seen_beneath (
  batch TEXT NOT NULL,
  id TEXT NOT NULL,
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  body TEXT,
  withheld TEXT,
  updated_at TEXT,
  seq INTEGER NOT NULL,
  PRIMARY KEY (batch, id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS rows_seen_beneath_row ON rows_seen_beneath (item_id, name, id, seq);

-- Keyed by rowid = items.seq: an FTS5 column cannot be indexed for a lookup,
-- so deleting by an item_id column would scan the whole index per write.
-- The columns and the tokenizer are the server's, so a query matches the same
-- rows here as there (`search-and-filters.md`).
CREATE VIRTUAL TABLE IF NOT EXISTS items_fts USING fts5 (
  title,
  body,
  description,
  name,
  extra,
  tags,
  tokenize = 'porter unicode61'
);

-- The types an app declares for itself, as the server lists a type. What a
-- copy that has never reached a server checks its writes against beside the
-- types Marfa ships, and what a hydration registers on the instance.
-- Apart from `types`, which a hydration replaces whole.
CREATE TABLE IF NOT EXISTS declared_types (
  id TEXT PRIMARY KEY,
  json TEXT NOT NULL
) WITHOUT ROWID;

-- Not a child of `items`: a hydration clears the copy and the queue survives
-- it, so a foreign key here would delete rows a caller was told were queued.
CREATE TABLE IF NOT EXISTS queue (
  -- Send order. A timestamp would tie under a fast caller. Not the queue
  -- number `queued_seq`: a hydration moves kept row writes ahead.
  seq INTEGER PRIMARY KEY,
  id TEXT NOT NULL UNIQUE,
  -- The `CHECK`s on this table are here because the file outlives every
  -- process that writes it, so two builds cannot disagree about a store.
  kind TEXT NOT NULL CHECK (
    kind IN (
      'create_item',
      'update_item',
      'delete_item',
      'trash_named_item',
      'restore_item',
      'transition_item',
      'create_edge',
      'update_edge',
      'delete_edge',
      'replace_tags',
      'add_tag',
      'remove_tag',
      'write_extension',
      'delete_extension',
      'upload_blob',
      'write_rows',
      'undo_rows'
    )
  ),
  -- An edge write names both endpoints too: an edge create can wait on two
  -- unanswered local creates, which a single subject cannot say.
  item_id TEXT,
  to_id TEXT,
  edge_id TEXT,
  namespace TEXT,
  tag TEXT,
  blob TEXT,
  row_table TEXT,
  batched_with TEXT,
  base_version INTEGER,
  -- `UNIQUE` because the server answers a reused key from the first write's
  -- record: a duplicate would be silently discarded and reported as accepted.
  idempotency_key TEXT NOT NULL UNIQUE,
  -- Kept so a late answer under a spent key is recognized rather than read as
  -- an answer to the attempt under the fresh one.
  spent_keys TEXT,
  payload TEXT NOT NULL,
  -- Tells a refusal the server gave (terminal) from one the drain gave a row
  -- that never went out (releasable without writing twice). `depends_on`
  -- cannot: a server-refused row may carry one too.
  sent INTEGER NOT NULL DEFAULT 0,
  -- A JSON array of queue ids, not a foreign key: `ON DELETE SET NULL` would
  -- let clearing an answered create silently release its waiters, and
  -- `RESTRICT` would refuse a caller clearing their own answered rows. Release
  -- is the drain's decision from the verdicts.
  depends_on TEXT,
  -- Ordering only, apart from `depends_on` because a refusal of the write
  -- ahead is not a refusal of this one.
  follows TEXT,
  -- `{"properties": {...}}`: the copy's values this edit was made against.
  -- The copy cannot say afterwards, because it lays this edit over the row.
  read TEXT,
  verdict TEXT CHECK (
    verdict IS NULL
    OR verdict IN ('accepted', 'merged', 'conflicted', 'refused', 'blocked', 'dead')
  ),
  -- A blocked reason under `blocked`, the server's refusal code verbatim under
  -- `refused`. Not constrained, because the server's codes are an open set;
  -- the blocked reasons are checked when the row is read.
  reason TEXT,
  answer TEXT,
  conflicted_copy_id TEXT,
  conflicts TEXT,
  -- A release must reset this to zero: a released row refused again would
  -- break the `CHECK` and abort its transaction rather than go `dead`.
  refusals INTEGER NOT NULL DEFAULT 0 CHECK (refusals BETWEEN 0 AND 5),
  -- The drains in a row in which this write met an environmental failure. Not
  -- a refusal count: it is never held against the ceiling. An answer that is
  -- not an environmental failure, and every release, set it back to zero; a
  -- `429` leaves it as it was.
  environmental_streak INTEGER NOT NULL DEFAULT 0 CHECK (environmental_streak >= 0),
  environmental_since INTEGER,
  -- When the latest failure of the streak was met, on the same clock. A
  -- failure more than fifteen minutes after it, or after a time the clock has
  -- not reached, begins a new run instead of adding to this one.
  environmental_last INTEGER,
  -- A JSON `{"status": ..., "text": ...}`: the last answer the server gave that was no answer to the write, a `429` included. A failure that was not the write's own leaves it as it was.
  last_failure TEXT,
  -- A number rather than a time, so a clock set back reorders nothing: a drain tests the write sent least recently, a null first.
  last_sent_seq INTEGER,
  queued_at TEXT NOT NULL,
  answered_at TEXT,
  -- The instance the write was made for, so a set-aside that cannot read `meta` still knows it; null takes the next hydration's instance.
  made_for TEXT,
  made_for_origin TEXT,
  -- The queue number, given once by `queue_seq_given` and never changed or
  -- given again. Nullable only because the upgrade adds it.
  queued_seq INTEGER,
  answered_after_seq INTEGER,
  unanswered_sent_at INTEGER,
  claim_anchor INTEGER,
  -- The fingerprint of `base_version` the write names (`device/write-names-fingerprint`).
  base_fingerprint TEXT
);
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
CREATE INDEX IF NOT EXISTS queue_verdict_seq ON queue (verdict, seq);
CREATE INDEX IF NOT EXISTS queue_batched_with ON queue (batched_with);
CREATE INDEX IF NOT EXISTS queue_item ON queue (item_id);
CREATE INDEX IF NOT EXISTS queue_edge ON queue (edge_id);
CREATE INDEX IF NOT EXISTS queue_sent_seq ON queue (last_sent_seq);
CREATE TRIGGER IF NOT EXISTS queue_rows_answered AFTER UPDATE ON queue
  WHEN NEW.kind = 'write_rows'
   AND (OLD.verdict IS NOT NEW.verdict OR OLD.idempotency_key IS NOT NEW.idempotency_key)
BEGIN
  INSERT OR IGNORE INTO rows_dirty (item_id, name, id)
    SELECT item_id, name, id FROM rows_laid WHERE write_id = NEW.id;
END;
CREATE TRIGGER IF NOT EXISTS queue_rows_seen_answered AFTER UPDATE OF verdict, sent ON queue
  WHEN NEW.kind = 'write_rows' AND (OLD.verdict IS NOT NEW.verdict OR OLD.sent IS NOT NEW.sent)
BEGIN
  DELETE FROM rows_seen WHERE item_id = NEW.item_id AND name = NEW.row_table
    AND NOT EXISTS (
      SELECT 1 FROM queue q
       WHERE q.kind = 'write_rows' AND q.item_id = NEW.item_id AND q.row_table = NEW.row_table
         AND q.sent = 1 AND (q.verdict IS NULL OR q.verdict IN ('blocked', 'dead')));
  DELETE FROM rows_seen_beneath WHERE item_id = NEW.item_id AND name = NEW.row_table
    AND NOT EXISTS (
      SELECT 1 FROM rows_laid l JOIN queue q ON q.id = l.write_id
       WHERE l.item_id = rows_seen_beneath.item_id AND l.name = rows_seen_beneath.name
         AND l.id = rows_seen_beneath.id AND l.batch IS NULL
         AND q.sent = 1 AND (q.verdict IS NULL OR q.verdict IN ('blocked', 'dead')));
END;
CREATE TRIGGER IF NOT EXISTS queue_rows_seen_gone AFTER DELETE ON queue
  WHEN OLD.kind = 'write_rows'
BEGIN
  DELETE FROM rows_seen WHERE item_id = OLD.item_id AND name = OLD.row_table
    AND NOT EXISTS (
      SELECT 1 FROM queue q
       WHERE q.kind = 'write_rows' AND q.item_id = OLD.item_id AND q.row_table = OLD.row_table
         AND q.sent = 1 AND (q.verdict IS NULL OR q.verdict IN ('blocked', 'dead')));
  DELETE FROM rows_seen_beneath WHERE item_id = OLD.item_id AND name = OLD.row_table
    AND NOT EXISTS (
      SELECT 1 FROM rows_laid l JOIN queue q ON q.id = l.write_id
       WHERE l.item_id = rows_seen_beneath.item_id AND l.name = rows_seen_beneath.name
         AND l.id = rows_seen_beneath.id AND l.batch IS NULL
         AND q.sent = 1 AND (q.verdict IS NULL OR q.verdict IN ('blocked', 'dead')));
END;
CREATE TRIGGER IF NOT EXISTS queue_rows_gone AFTER DELETE ON queue
  WHEN OLD.kind = 'write_rows'
BEGIN
  DELETE FROM row_bases WHERE write_id = OLD.id;
  INSERT OR IGNORE INTO rows_dirty (item_id, name, id)
    SELECT item_id, name, id FROM rows_laid WHERE write_id = OLD.id AND batch IS NULL;
  DELETE FROM rows_laid WHERE write_id = OLD.id AND batch IS NULL;
END;
CREATE TRIGGER IF NOT EXISTS queue_batch_gone AFTER DELETE ON queue
  WHEN OLD.kind = 'write_rows'
BEGIN
  UPDATE queue SET batched_with = NULL WHERE batched_with = OLD.id;
END;

-- The writes the server marks as activity on their item, while unanswered.
CREATE VIEW IF NOT EXISTS waiting_activity AS
  SELECT item_id, queued_at FROM queue
   WHERE (verdict IS NULL OR verdict IN ('blocked', 'dead'))
     AND kind IN ('create_item', 'update_item', 'delete_item', 'trash_named_item',
       'restore_item', 'transition_item', 'replace_tags', 'add_tag', 'remove_tag',
       'write_rows');
CREATE TRIGGER IF NOT EXISTS queue_activity_insert AFTER INSERT ON queue
  WHEN NEW.item_id IS NOT NULL BEGIN
  UPDATE items SET last_activity_at = max(server_last_activity_at,
      coalesce((SELECT max(queued_at) FROM waiting_activity WHERE item_id = items.id), ''))
   WHERE id = NEW.item_id AND last_activity_at IS NOT max(server_last_activity_at,
      coalesce((SELECT max(queued_at) FROM waiting_activity WHERE item_id = items.id), ''));
END;
CREATE TRIGGER IF NOT EXISTS queue_activity_update
  AFTER UPDATE OF verdict, item_id, kind, queued_at ON queue BEGIN
  UPDATE items SET last_activity_at = max(server_last_activity_at,
      coalesce((SELECT max(queued_at) FROM waiting_activity WHERE item_id = items.id), ''))
   WHERE id IN (OLD.item_id, NEW.item_id) AND last_activity_at IS NOT max(server_last_activity_at,
      coalesce((SELECT max(queued_at) FROM waiting_activity WHERE item_id = items.id), ''));
END;
CREATE TRIGGER IF NOT EXISTS queue_activity_delete AFTER DELETE ON queue
  WHEN OLD.item_id IS NOT NULL BEGIN
  UPDATE items SET last_activity_at = max(server_last_activity_at,
      coalesce((SELECT max(queued_at) FROM waiting_activity WHERE item_id = items.id), ''))
   WHERE id = OLD.item_id AND last_activity_at IS NOT max(server_last_activity_at,
      coalesce((SELECT max(queued_at) FROM waiting_activity WHERE item_id = items.id), ''));
END;
-- No index on `depends_on`: finding rows whose JSON array contains an id is a
-- scan whatever is indexed, and an index would only make it look cheap.

-- Here rather than beside the folder because the mapping, the journal and the
-- queue must change in one transaction.
CREATE TABLE IF NOT EXISTS folder_files (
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
  writes TEXT NOT NULL DEFAULT '{}',
  seen_at TEXT NOT NULL,
  -- The file items the body's embeds named, apart from `links`, since only
  -- an embed new to the body attaches its file. Null where never recorded.
  embeds TEXT,
  -- The versions the file's buffer can be based on; null until seeded.
  bases TEXT,
  -- Why the file is held back. Only the kinds whose words vary carry a detail.
  hold TEXT CHECK (hold IN ('refused', 'refused_locally', 'over_limit', 'base_unproven', 'base_gone', 'copy_withdrawn', 'same_as_copy', 'copy_refused', 'not_utf8', 'holds_nul', 'unreadable', 'edges', 'edges_waiting', 'edges_removing')),
  hold_detail TEXT CHECK ((hold_detail IS NULL) = (hold IS NULL OR hold IN ('base_unproven', 'base_gone', 'copy_withdrawn', 'same_as_copy', 'not_utf8', 'holds_nul'))),
  -- JSON of the volume the file was last read on. Null is the folder's own.
  volume TEXT
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS folder_files_item ON folder_files (item_id);

-- A binding whose only file in the folder is one the scan holds for its name or
-- does not send. Kept by item, so another item's file can be bound at `home`,
-- the path it had; `home` and `carrier` are looked up, never written or removed.
CREATE TABLE IF NOT EXISTS folder_carried (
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
  hold_detail TEXT CHECK ((hold_detail IS NULL) = (hold IS NULL OR hold IN ('base_unproven', 'base_gone', 'copy_withdrawn', 'same_as_copy', 'not_utf8', 'holds_nul'))),
  volume TEXT
) WITHOUT ROWID;
-- An item is bound at a path or carried, never both. A writer that breaks this fails.
CREATE TRIGGER IF NOT EXISTS folder_files_not_carried BEFORE INSERT ON folder_files
  WHEN EXISTS (SELECT 1 FROM folder_carried WHERE item_id = NEW.item_id) BEGIN
  SELECT RAISE(ABORT, 'a carried item is bound at a path');
END;
CREATE TRIGGER IF NOT EXISTS folder_files_not_carried_update BEFORE UPDATE OF item_id ON folder_files
  WHEN EXISTS (SELECT 1 FROM folder_carried WHERE item_id = NEW.item_id) BEGIN
  SELECT RAISE(ABORT, 'a carried item is bound at a path');
END;
CREATE TRIGGER IF NOT EXISTS folder_carried_unbound BEFORE INSERT ON folder_carried
  WHEN EXISTS (SELECT 1 FROM folder_files WHERE item_id = NEW.item_id) BEGIN
  SELECT RAISE(ABORT, 'a bound item is carried');
END;
CREATE TRIGGER IF NOT EXISTS folder_carried_unbound_update BEFORE UPDATE OF item_id ON folder_carried
  WHEN NEW.item_id <> OLD.item_id
    AND (EXISTS (SELECT 1 FROM folder_files WHERE item_id = NEW.item_id)
      OR EXISTS (SELECT 1 FROM folder_carried WHERE item_id = NEW.item_id)) BEGIN
  SELECT RAISE(ABORT, 'an item the folder holds is carried');
END;

-- What a buffer of each item read from the folder could show: the edge and
-- tag lines written under each version line. Kept apart from any binding and
-- removed only with the item's purge.
CREATE TABLE IF NOT EXISTS folder_shown (
  item_id TEXT PRIMARY KEY,
  record TEXT NOT NULL
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS folder_stats (
  path TEXT PRIMARY KEY,
  stat TEXT NOT NULL
) WITHOUT ROWID;

-- An unbound file whose `marfa_id` names an item the copy does not hold and
-- the server answered it does not show, so a pass asks again only once the
-- file's bytes or its id change. A pass drops the row of a file it no longer
-- finds or that is bound.
CREATE TABLE IF NOT EXISTS folder_unheld (
  path TEXT PRIMARY KEY,
  item_id TEXT NOT NULL,
  content_hash TEXT NOT NULL
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS folder_journal (
  path TEXT NOT NULL,
  item_id TEXT NOT NULL,
  missing_since TEXT NOT NULL,
  -- Why a sweep kept the binding: `arriving` until the file's new folder takes it, `unsure` until the person settles it. A pull writes no file over either.
  kept TEXT CHECK (kept IN ('arriving', 'unsure')),
  reason TEXT,
  identity TEXT,
  content_hash TEXT,
  -- The directories an `unsure` row waits on; NULL cannot be released by forgetting a directory.
  waits_on TEXT,
  -- 1 while an `unsure` row waits on a folder that did not answer in time, which a pass then asks again.
  unanswered INTEGER NOT NULL DEFAULT 0 CHECK (unanswered IN (0, 1)),
  -- JSON of the place that cannot be read, where that is what holds an `unsure` row.
  away TEXT,
  PRIMARY KEY (path, item_id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS folder_journal_unsure ON folder_journal (item_id) WHERE kept = 'unsure';

CREATE TABLE IF NOT EXISTS body_names (
  item_id TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('link', 'embed')),
  text TEXT NOT NULL,
  state TEXT NOT NULL CHECK (
    state IN ('resolved', 'pending', 'missing', 'ambiguous', 'unanswered', 'refused')
  ),
  other_id TEXT,
  reason TEXT,
  held INTEGER,
  write_id TEXT,
  -- A refused row's stamp: the server's log head when it refused the edge, on which instance.
  refused_head INTEGER,
  refused_instance TEXT CHECK ((refused_instance IS NULL) = (refused_head IS NULL)),
  PRIMARY KEY (item_id, kind, text)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS body_edges (
  write_id TEXT PRIMARY KEY,
  item_id TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('link', 'embed')),
  other_id TEXT NOT NULL,
  body_write TEXT
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS body_checks (
  write_id TEXT PRIMARY KEY,
  item_id TEXT NOT NULL,
  body TEXT NOT NULL
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS body_pins (
  item_id TEXT PRIMARY KEY
) WITHOUT ROWID;

-- The bytes the file cache keeps for files attached to items, by the hex of
-- their hash, with why the last fetch left them unheld. Kept in the
-- transaction that makes or ends an attachment, and only added to while the
-- copy is not whole, so a trim never takes bytes an attachment not yet
-- arrived again still names.
CREATE TABLE IF NOT EXISTS attachment_bytes (
  hex TEXT PRIMARY KEY,
  miss TEXT
) WITHOUT ROWID;

-- `types_stamp` in `meta` takes a new random value with every change to
-- `types`, in the transaction that makes it, so a rollback restores both and
-- a reader can keep what it read of the types for as long as the stamp holds.
-- Triggers, so a write that goes round `replace_types` moves it too.
CREATE TRIGGER IF NOT EXISTS types_stamp_insert AFTER INSERT ON types BEGIN
  INSERT INTO meta (key, value) VALUES ('types_stamp', hex(randomblob(16)))
    ON CONFLICT (key) DO UPDATE SET value = excluded.value;
END;
CREATE TRIGGER IF NOT EXISTS types_stamp_update AFTER UPDATE ON types BEGIN
  INSERT INTO meta (key, value) VALUES ('types_stamp', hex(randomblob(16)))
    ON CONFLICT (key) DO UPDATE SET value = excluded.value;
END;
CREATE TRIGGER IF NOT EXISTS types_stamp_delete AFTER DELETE ON types BEGIN
  INSERT INTO meta (key, value) VALUES ('types_stamp', hex(randomblob(16)))
    ON CONFLICT (key) DO UPDATE SET value = excluded.value;
END;

CREATE TRIGGER IF NOT EXISTS types_revise_insert AFTER INSERT ON types BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS types_revise_update AFTER UPDATE ON types BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS types_revise_delete AFTER DELETE ON types BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS edge_types_revise_insert AFTER INSERT ON edge_types BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS edge_types_revise_update AFTER UPDATE ON edge_types BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS edge_types_revise_delete AFTER DELETE ON edge_types BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS declared_types_revise_insert AFTER INSERT ON declared_types BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS declared_types_revise_update AFTER UPDATE ON declared_types BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS declared_types_revise_delete AFTER DELETE ON declared_types BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS items_revise_insert AFTER INSERT ON items BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS items_revise_update AFTER UPDATE ON items BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS items_revise_delete AFTER DELETE ON items BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS edges_revise_insert AFTER INSERT ON edges BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS edges_revise_update AFTER UPDATE ON edges BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS edges_revise_delete AFTER DELETE ON edges BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
-- A change to the `parent-of` edges, by any path, owes the slice's `beneath`
-- a settle (`catch_up::settle_beneath`). A count, so a settle clears only the
-- changes it read.
CREATE TRIGGER IF NOT EXISTS edges_beneath_insert AFTER INSERT ON edges
  WHEN NEW.edge_type = 'parent-of'
   AND EXISTS (SELECT 1 FROM meta WHERE key = 'slice_query'
         AND CASE WHEN json_valid(value) THEN json_extract(value, '$.beneath') END IS NOT NULL)
BEGIN
  INSERT INTO meta (key, value) VALUES ('beneath_settle', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS edges_beneath_update AFTER UPDATE ON edges
  WHEN (OLD.edge_type = 'parent-of' OR NEW.edge_type = 'parent-of')
   AND (OLD.from_id IS NOT NEW.from_id OR OLD.to_id IS NOT NEW.to_id
        OR OLD.edge_type IS NOT NEW.edge_type)
   AND EXISTS (SELECT 1 FROM meta WHERE key = 'slice_query'
         AND CASE WHEN json_valid(value) THEN json_extract(value, '$.beneath') END IS NOT NULL)
BEGIN
  INSERT INTO meta (key, value) VALUES ('beneath_settle', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS edges_beneath_delete AFTER DELETE ON edges
  WHEN OLD.edge_type = 'parent-of'
   AND EXISTS (SELECT 1 FROM meta WHERE key = 'slice_query'
         AND CASE WHEN json_valid(value) THEN json_extract(value, '$.beneath') END IS NOT NULL)
BEGIN
  INSERT INTO meta (key, value) VALUES ('beneath_settle', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS tags_revise_insert AFTER INSERT ON tags BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS tags_revise_update AFTER UPDATE ON tags BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS tags_revise_delete AFTER DELETE ON tags BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS pins_revise_insert AFTER INSERT ON pins BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS pins_revise_update AFTER UPDATE ON pins BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS pins_revise_delete AFTER DELETE ON pins BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS queue_revise_insert AFTER INSERT ON queue BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
-- Numbering a write as it is queued is part of queuing it, not a change.
CREATE TRIGGER IF NOT EXISTS queue_revise_update AFTER UPDATE ON queue
  WHEN OLD.queued_seq IS NOT NULL BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;
CREATE TRIGGER IF NOT EXISTS queue_revise_delete AFTER DELETE ON queue
  WHEN OLD.verdict IS NULL OR OLD.verdict IN ('blocked', 'dead') BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;

CREATE TABLE IF NOT EXISTS copy_changes (
  item_id TEXT PRIMARY KEY,
  seq INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS copy_changes_seq ON copy_changes (seq);

CREATE TRIGGER IF NOT EXISTS types_change_insert AFTER INSERT ON types BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT '' AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS types_change_update AFTER UPDATE ON types BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT '' AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS types_change_delete AFTER DELETE ON types BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT '' AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS edge_types_change_insert AFTER INSERT ON edge_types BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT '' AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS edge_types_change_update AFTER UPDATE ON edge_types BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT '' AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS edge_types_change_delete AFTER DELETE ON edge_types BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT '' AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS declared_types_change_insert AFTER INSERT ON declared_types BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT '' AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS declared_types_change_update AFTER UPDATE ON declared_types BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT '' AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS declared_types_change_delete AFTER DELETE ON declared_types BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT '' AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS items_change_insert AFTER INSERT ON items BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT NEW.id AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS items_change_update AFTER UPDATE ON items BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT OLD.id AS id UNION SELECT NEW.id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS items_change_delete AFTER DELETE ON items BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT OLD.id AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS edges_change_insert AFTER INSERT ON edges BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT NEW.from_id AS id UNION SELECT NEW.to_id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS edges_change_update AFTER UPDATE ON edges BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT OLD.from_id AS id UNION SELECT OLD.to_id UNION SELECT NEW.from_id UNION SELECT NEW.to_id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS edges_change_delete AFTER DELETE ON edges BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT OLD.from_id AS id UNION SELECT OLD.to_id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS tags_change_insert AFTER INSERT ON tags BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT NEW.item_id AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS tags_change_update AFTER UPDATE ON tags BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT OLD.item_id AS id UNION SELECT NEW.item_id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS tags_change_delete AFTER DELETE ON tags BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT OLD.item_id AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS pins_change_insert AFTER INSERT ON pins BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT NEW.item_id AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS pins_change_update AFTER UPDATE ON pins BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT OLD.item_id AS id UNION SELECT NEW.item_id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS pins_change_delete AFTER DELETE ON pins BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT OLD.item_id AS id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS queue_change_insert AFTER INSERT ON queue BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT NEW.item_id AS id UNION SELECT NEW.to_id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS queue_change_update AFTER UPDATE ON queue
  WHEN OLD.queued_seq IS NOT NULL BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT OLD.item_id AS id UNION SELECT OLD.to_id UNION SELECT NEW.item_id UNION SELECT NEW.to_id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS queue_change_delete AFTER DELETE ON queue
  WHEN OLD.verdict IS NULL OR OLD.verdict IN ('blocked', 'dead') BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT OLD.item_id AS id UNION SELECT OLD.to_id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;

CREATE TABLE IF NOT EXISTS edge_changes (
  edge_id TEXT PRIMARY KEY,
  seq INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS edge_changes_seq ON edge_changes (seq);

CREATE TRIGGER IF NOT EXISTS edges_edge_change_insert AFTER INSERT ON edges BEGIN
  INSERT INTO edge_changes (edge_id, seq)
    VALUES (NEW.id, (SELECT coalesce(max(seq), 0) + 1 FROM edge_changes))
    ON CONFLICT (edge_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS edges_edge_change_update AFTER UPDATE ON edges BEGIN
  INSERT INTO edge_changes (edge_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM edge_changes)
    FROM (SELECT OLD.id AS id UNION SELECT NEW.id) WHERE id IS NOT NULL
    ON CONFLICT (edge_id) DO UPDATE SET seq = excluded.seq;
END;
CREATE TRIGGER IF NOT EXISTS edges_edge_change_delete AFTER DELETE ON edges BEGIN
  INSERT INTO edge_changes (edge_id, seq)
    VALUES (OLD.id, (SELECT coalesce(max(seq), 0) + 1 FROM edge_changes))
    ON CONFLICT (edge_id) DO UPDATE SET seq = excluded.seq;
END;
