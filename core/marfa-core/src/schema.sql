-- Runs once, in the transaction that makes an empty store; a store at
-- another `user_version` is refused (`store::SCHEMA_VERSION`).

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

-- Each row as `GET /edge-types` lists it.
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
  read_only INTEGER NOT NULL DEFAULT 0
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
CREATE INDEX IF NOT EXISTS items_tier ON items (tier);
-- What `read_only::refresh` asks of the whole copy: which sources and types it
-- holds, and whether any row of one differs from the server's, answered from
-- the index without reading the rows.
CREATE INDEX IF NOT EXISTS items_read_only ON items (source, type, read_only);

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
-- Ends with the to item so the duplicate check finds a triple without reading
-- the from item's other edges of the type.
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
  -- An edge is read through its source's listing of its type.
  from_id TEXT,
  edge_type TEXT,
  -- Whether a refused write owed here was a move, which lets the row go
  -- where the read lands outside the slice.
  moved INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (subject, id)
) WITHOUT ROWID;

-- What the server answered it holds after a write it took, so a server
-- restored to an earlier point is found by what it no longer holds. A change
-- is kept until the stream carries the subject at that version and time or
-- later, and a removal, which a restored server may have undone, is kept
-- whatever the stream carries. A move into the bin is kept as a removal, and
-- a later move out of it lets the removal go. A row the server gave that a
-- read after a refusal found missing is kept as a change with no version.
-- None is kept or read 30 days after its answer, nor once a read of its row
-- says nothing of it.
CREATE TABLE IF NOT EXISTS answer_receipts (
  write_id TEXT PRIMARY KEY,
  subject TEXT NOT NULL CHECK (subject IN ('item', 'edge')),
  id TEXT NOT NULL,
  -- Null for an edge removed, which the answer names no version for, and
  -- for a row found missing.
  version INTEGER,
  -- The server's time on the row the answer named, or for a removal on the
  -- row the read after it found in the bin, then on the event that showed
  -- it. Null where none has been seen.
  updated_at TEXT,
  removal INTEGER NOT NULL CHECK (removal IN (0, 1)),
  -- Milliseconds on the store's clock.
  answered_at INTEGER NOT NULL,
  seen INTEGER NOT NULL DEFAULT 0 CHECK (seen IN (0, 1))
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS answer_receipts_subject ON answer_receipts (subject, id);
CREATE INDEX IF NOT EXISTS answer_receipts_unseen ON answer_receipts (seen, answered_at);
CREATE INDEX IF NOT EXISTS answer_receipts_answered ON answer_receipts (answered_at);

-- The last event the copy took and what it named, which a stream asked from
-- the event before it carries again: a server restored to an earlier point
-- holds another event at that id.
CREATE TABLE IF NOT EXISTS event_anchor (
  only INTEGER PRIMARY KEY CHECK (only = 1),
  id INTEGER NOT NULL,
  print TEXT NOT NULL
);

-- What the copy held, as the server last answered it, when the server was
-- found restored to an earlier point: kept across an interrupted hydration
-- until one has compared it with what the server holds now.
CREATE TABLE IF NOT EXISTS held_back (
  subject TEXT NOT NULL CHECK (subject IN ('item', 'edge')),
  id TEXT NOT NULL,
  row TEXT NOT NULL,
  PRIMARY KEY (subject, id)
) WITHOUT ROWID;

-- `answer_receipts` for each row a row write changed or removed, at the
-- server's time on its batch. A change is kept until the batch's event shows
-- it, and a removal is kept whatever the stream carries, until a later change
-- to the row from this device lets it go.
CREATE TABLE IF NOT EXISTS row_receipts (
  write_id TEXT NOT NULL,
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  batch TEXT NOT NULL,
  at TEXT NOT NULL,
  removal INTEGER NOT NULL CHECK (removal IN (0, 1)),
  -- Milliseconds on the store's clock.
  answered_at INTEGER NOT NULL,
  seen INTEGER NOT NULL DEFAULT 0 CHECK (seen IN (0, 1)),
  PRIMARY KEY (write_id, id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS row_receipts_batch ON row_receipts (batch);
CREATE INDEX IF NOT EXISTS row_receipts_row ON row_receipts (item_id, name, id);
CREATE INDEX IF NOT EXISTS row_receipts_unseen ON row_receipts (seen, answered_at);
CREATE INDEX IF NOT EXISTS row_receipts_answered ON row_receipts (answered_at);

-- `held_back` for table rows: each row as the server last answered it, kept
-- until its table is filled whole again and compared with what the server
-- holds.
CREATE TABLE IF NOT EXISTS held_rows (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  body TEXT NOT NULL,
  withheld TEXT,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (item_id, name, id)
) WITHOUT ROWID;

-- The tables to compare once filled whole. `restored` where a restore was
-- found, rather than only receipts checked.
CREATE TABLE IF NOT EXISTS held_tables (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  restored INTEGER NOT NULL CHECK (restored IN (0, 1)),
  PRIMARY KEY (item_id, name)
) WITHOUT ROWID;

-- Not a child of `items`: a hydration clears the copy and keeps the pins.
CREATE TABLE IF NOT EXISTS pins (
  item_id TEXT PRIMARY KEY
) WITHOUT ROWID;

-- The tables an app holds, by a type as a slice names one and the table's name.
CREATE TABLE IF NOT EXISTS table_choices (
  type TEXT NOT NULL,
  name TEXT NOT NULL,
  PRIMARY KEY (type, name)
) WITHOUT ROWID;

-- Only `filling` and `whole` tables hold rows.
CREATE TABLE IF NOT EXISTS item_tables (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('owed', 'filling', 'whole', 'online')),
  cursor TEXT,
  -- What `table_rows` holds of it, so the cap is judged without a scan.
  rows INTEGER NOT NULL DEFAULT 0,
  bytes INTEGER NOT NULL DEFAULT 0,
  -- Detects row changes that leave the row count and byte size unchanged.
  revision INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (item_id, name)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS item_tables_state ON item_tables (state);

-- Retains each table's latest change after removal so callers learn it is gone.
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

-- `withheld` names columns the server omitted for this key.
CREATE TABLE IF NOT EXISTS table_rows (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  body TEXT NOT NULL,
  withheld TEXT,
  updated_at TEXT NOT NULL,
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

-- The rows a purge reads again, kept on disk until the purge event applies
-- them. `answer` is NULL where the server no longer holds the row.
CREATE TABLE IF NOT EXISTS rows_reread (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  answer TEXT,
  PRIMARY KEY (item_id, name, id)
) WITHOUT ROWID;

-- Laid while its write waits, and once taken until the event naming `batch`,
-- whether or not the queue still holds the write, so `ops` and `seq` are here.
CREATE TABLE IF NOT EXISTS rows_laid (
  write_id TEXT NOT NULL,
  seq INTEGER NOT NULL,
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  ops TEXT NOT NULL,
  at TEXT NOT NULL,
  batch TEXT,
  PRIMARY KEY (write_id, id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS rows_laid_row ON rows_laid (item_id, name, id);
CREATE INDEX IF NOT EXISTS rows_laid_batch ON rows_laid (batch) WHERE batch IS NOT NULL;

-- The server's row beneath laid writes; `body` is NULL where it holds none.
CREATE TABLE IF NOT EXISTS rows_beneath (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  body TEXT,
  withheld TEXT,
  updated_at TEXT,
  PRIMARY KEY (item_id, name, id)
) WITHOUT ROWID;

-- Laid again by `row_writes::flush`.
CREATE TABLE IF NOT EXISTS rows_dirty (
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  id TEXT NOT NULL,
  PRIMARY KEY (item_id, name, id)
) WITHOUT ROWID;

-- Events applied while a sent row write was unanswered, so its answer waits for none.
CREATE TABLE IF NOT EXISTS rows_seen (
  batch TEXT PRIMARY KEY,
  item_id TEXT NOT NULL,
  name TEXT NOT NULL
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS rows_seen_table ON rows_seen (item_id, name);

-- Before-event rows for judging a write whose event precedes its answer.
CREATE TABLE IF NOT EXISTS rows_seen_beneath (
  batch TEXT NOT NULL,
  id TEXT NOT NULL,
  item_id TEXT NOT NULL,
  name TEXT NOT NULL,
  body TEXT,
  withheld TEXT,
  updated_at TEXT,
  -- Counts up per row, so the oldest goes first past the bound.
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
  -- Also in `payload`; columns so outstanding writes can be looked up by them.
  namespace TEXT,
  tag TEXT,
  blob TEXT,
  -- The table a row write or an undo names.
  row_table TEXT,
  -- The write whose batch this one went in, while the queue holds that write;
  -- cleared only where the server is known to have taken none of the batch.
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
  -- A JSON array of `{"row", "column"}`: what a `conflicted` row write replaced unseen.
  conflicts TEXT,
  -- A release must reset this to zero: a released row refused again would
  -- break the `CHECK` and abort its transaction rather than go `dead`.
  refusals INTEGER NOT NULL DEFAULT 0 CHECK (refusals BETWEEN 0 AND 5),
  -- The drains in a row in which this write met an environmental failure. Not
  -- a refusal count: it is never held against the ceiling. An answer that is
  -- not an environmental failure, and every release, set it back to zero; a
  -- `429` leaves it as it was.
  environmental_streak INTEGER NOT NULL DEFAULT 0 CHECK (environmental_streak >= 0),
  -- When the current streak began, in milliseconds on the store's clock: the
  -- first failure of the run. Null while the streak is zero. A write is asked
  -- about only when this is five minutes back or more.
  environmental_since INTEGER,
  -- When the latest failure of the streak was met, on the same clock. A
  -- failure more than fifteen minutes after it, or after a time the clock has
  -- not reached, begins a new run instead of adding to this one.
  environmental_last INTEGER,
  -- A JSON `{"status": ..., "text": ...}`: the last answer the server gave the
  -- write that was no answer to it, a `429` included, `status` null where
  -- nothing answered and `text` null where the body was not text. A failure
  -- that was not the write's own, such as a credential renewal that failed,
  -- leaves it as it was.
  last_failure TEXT,
  -- The number of the write's last send: one past the highest number any write
  -- holds, taken when it is sent. Null for a write never sent. A drain tests a
  -- stuck write with the write sent least recently, the lowest number, a null
  -- first. A number rather than a time, so a clock set back reorders nothing.
  last_sent_seq INTEGER,
  queued_at TEXT NOT NULL,
  answered_at TEXT,
  -- The instance the write was made for, kept with the write so a set-aside
  -- that cannot read `meta` still knows it: null while the copy names none,
  -- which the next hydration's instance takes, and empty where it cannot be
  -- told.
  made_for TEXT,
  -- The origin the writer was opened to reach when the write was made, null
  -- where it was opened with no server. A copy that names no instance holds
  -- the write for another origin's hydration. These four last, as the
  -- upgrade that adds them leaves them.
  made_for_origin TEXT,
  -- The queue number, given once by `queue_seq_given` and never changed or
  -- given again. Nullable only because the upgrade adds it.
  queued_seq INTEGER,
  -- `queue_seq` when the answer was stored: a write numbered at or below it
  -- was queued before the answer. Null while unanswered and for an answer
  -- stored before the store kept it.
  answered_after_seq INTEGER,
  -- When the latest send of this write's key went out, in milliseconds on the
  -- store's clock, written in the transaction that marks the write sent. Null
  -- once the answer to it is recorded; one still set at the next send is a send
  -- whose answer was lost.
  unanswered_sent_at INTEGER,
  -- The time of the latest send of this write's key whose answer was not
  -- `409 idempotency_key_in_flight`, which includes one with no answer
  -- recorded; with none, the first send answered in flight. A claim that send
  -- took can stand a claim's length (`marfa_rules::idempotency`) and the
  -- longest a keyed write stays on the wire after it, so an in-flight answer
  -- counts against the write only from then on. Null until the key is answered
  -- in flight.
  claim_anchor INTEGER
);
CREATE UNIQUE INDEX IF NOT EXISTS queue_queued_seq ON queue (queued_seq);
-- Numbers a write queued without one above every number the store has
-- given, and keeps `queue_seq` in `meta` at the highest, which a cleared
-- write takes with it. A carried write keeps its own number.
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
-- Numbering a send takes one past the highest `last_sent_seq`, which this
-- index reads from its end instead of reading the whole queue.
CREATE INDEX IF NOT EXISTS queue_sent_seq ON queue (last_sent_seq);
-- A row write's verdict or key changing, or the write leaving, lays its rows again.
CREATE TRIGGER IF NOT EXISTS queue_rows_answered AFTER UPDATE ON queue
  WHEN NEW.kind = 'write_rows'
   AND (OLD.verdict IS NOT NEW.verdict OR OLD.idempotency_key IS NOT NEW.idempotency_key)
BEGIN
  INSERT OR IGNORE INTO rows_dirty (item_id, name, id)
    SELECT item_id, name, id FROM rows_laid WHERE write_id = NEW.id;
END;
-- `rows_seen` and `rows_seen_beneath` go once no sent, unanswered write needs them.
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
  INSERT OR IGNORE INTO rows_dirty (item_id, name, id)
    SELECT item_id, name, id FROM rows_laid WHERE write_id = OLD.id AND batch IS NULL;
  DELETE FROM rows_laid WHERE write_id = OLD.id AND batch IS NULL;
END;
CREATE TRIGGER IF NOT EXISTS queue_batch_gone AFTER DELETE ON queue
  WHEN OLD.kind = 'write_rows'
BEGIN
  UPDATE queue SET batched_with = NULL WHERE batched_with = OLD.id;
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
  -- A file item's blob, as its item named it when the file was last written
  -- or sent: `content_hash` is no blob hash, and once the file is gone only
  -- this tells whether another device changed its bytes. Null for a document.
  blob TEXT,
  written_hash TEXT,
  links TEXT NOT NULL,
  edge_lines TEXT NOT NULL,
  edit_line INTEGER,
  held TEXT,
  own TEXT,
  writes TEXT NOT NULL DEFAULT '{}',
  seen_at TEXT NOT NULL,
  -- The file items the body's embeds named, apart from `links`, since only
  -- an embed new to the body attaches its file. Null where never recorded.
  embeds TEXT
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS folder_files_item ON folder_files (item_id);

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

-- One row for each item that went missing at a path, so another item bound
-- at the path, or missing there too, leaves the row as it is.
CREATE TABLE IF NOT EXISTS folder_journal (
  path TEXT NOT NULL,
  item_id TEXT NOT NULL,
  missing_since TEXT NOT NULL,
  -- Why a sweep kept the file's binding: `arriving`, until the folder the
  -- file moved to takes it, `unsure`, with `reason`, held until the person
  -- settles it, or `carried`, while the file at `reason`, which the scan holds or
  -- skips, carries its identity or its item's ID. A pull writes no file over
  -- any of them.
  kept TEXT CHECK (kept IN ('arriving', 'unsure', 'carried')),
  reason TEXT,
  -- The missing file's identity and bytes, as its binding last recorded
  -- them, which a later look for it reads once the binding is gone.
  identity TEXT,
  content_hash TEXT,
  -- The directories an `unsure` row still waits on. NULL means the hold
  -- predates this record and cannot be released by forgetting a directory.
  waits_on TEXT,
  PRIMARY KEY (path, item_id)
) WITHOUT ROWID;

-- What each link and embed in a body written through this copy names: the
-- item it resolved to, by which its edge is still known as the body's once
-- that item is renamed, or why it names none yet, so it is reported and
-- asked again. For a body written elsewhere, the item each link names is
-- recorded just before something it is read by changes. A folder keeps its
-- own record of what each file showed, in `folder_files`.
CREATE TABLE IF NOT EXISTS body_names (
  item_id TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('link', 'embed')),
  -- As the body carries it: a link's text inside `[[ ]]`, or a whole embed.
  text TEXT NOT NULL,
  state TEXT NOT NULL CHECK (
    state IN ('resolved', 'pending', 'missing', 'ambiguous', 'unanswered', 'refused')
  ),
  other_id TEXT,
  reason TEXT,
  -- How many items the copy held that the name names when the server last
  -- answered it, so it is asked again only once that changes.
  held INTEGER,
  -- The write that left the body carrying it, which an edge made from it
  -- waits on while it is unanswered; none for a body written elsewhere.
  write_id TEXT,
  PRIMARY KEY (item_id, kind, text)
) WITHOUT ROWID;

-- The edge writes a body made, so their answer is read back onto the body:
-- a duplicate is the edge standing already, any other refusal is reported.
CREATE TABLE IF NOT EXISTS body_edges (
  write_id TEXT PRIMARY KEY,
  item_id TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('link', 'embed')),
  other_id TEXT NOT NULL,
  -- The body's write it was read from, whose answer says whether that body
  -- is the item's.
  body_write TEXT
) WITHOUT ROWID;

-- An edit based on an earlier version, whose body is read once it is
-- answered, against the body the copy held when it was made.
CREATE TABLE IF NOT EXISTS body_checks (
  write_id TEXT PRIMARY KEY,
  item_id TEXT NOT NULL,
  body TEXT NOT NULL
) WITHOUT ROWID;

-- The rows the body rule pinned to hold what a link or an embed names, let
-- go once no `references` edge reaches them and no `attached-to` edge leaves
-- them. A pin asked for again leaves this.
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

-- `copy_revision` in `meta` moves with every change to a row a folder's pull
-- reads, whoever made it: a catch-up, a hydration, a write laid over the copy
-- before the server answers, a drain's answer or its rollback. A folder watch
-- skips the pull of a pass that finds it where the last pull began. Triggers,
-- because neither the event cursor nor `PRAGMA data_version` sees a change
-- made on the reader's own connection. None on a folder's own tables, which
-- the watch compares by their content.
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
-- A write the server answered is laid over no row, so its leaving the queue
-- changes nothing a pull reads; the update that recorded its answer moved
-- the revision already.
CREATE TRIGGER IF NOT EXISTS queue_revise_delete AFTER DELETE ON queue
  WHEN OLD.verdict IS NULL OR OLD.verdict IN ('blocked', 'dead') BEGIN
  INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
    ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
END;

-- Each item a change to the copy touched, numbered by its latest change, so a
-- folder watch renders only the files a change since its last pull reaches.
-- The triggers on the tables `copy_revision` follows write it, for the same
-- reason. `''` stands for every item, for a change to the types that every
-- file is rendered by. One row an item, so it holds no more rows than the
-- copy has held items; a watch reads past its own number and deletes nothing,
-- since every folder's watch reads it.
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
-- As for `queue_revise_delete`: an answered write leaving the queue renders
-- no file again.
CREATE TRIGGER IF NOT EXISTS queue_change_delete AFTER DELETE ON queue
  WHEN OLD.verdict IS NULL OR OLD.verdict IN ('blocked', 'dead') BEGIN
  INSERT INTO copy_changes (item_id, seq)
    SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
    FROM (SELECT OLD.item_id AS id UNION SELECT OLD.to_id) WHERE id IS NOT NULL
    ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
END;

-- Each edge a change to the copy touched, numbered by its latest change, so
-- an app rereads only the edges changed since it last read
-- (`Core::changes_since`). `copy_changes` names an edge's ends, not the edge,
-- and so cannot name an edge that has gone. One row an edge;
-- the writer, as it opens the store, deletes the rows of edges it no longer
-- holds past the latest changes it keeps once there are twice that many, and
-- records where (`store::prune_edge_changes`).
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
