-- A spreadsheet import or export the server runs: what was asked, how far it went and what it reported.
-- `blob_hash` holds an import's file while the transfer is open, and a completed export's file while the transfer is kept.
CREATE TABLE IF NOT EXISTS transfers (
    id TEXT PRIMARY KEY NOT NULL,
    -- Who started it: a key or an app's refresh chain, the credentials the item API accepts.
    holder_kind TEXT NOT NULL CHECK (holder_kind IN ('key', 'chain')),
    holder_id TEXT NOT NULL,
    -- A chain's scopes, the narrowest any token of the chain has presented since the start.
    holder_scopes TEXT CHECK ((holder_kind = 'chain') = (holder_scopes IS NOT NULL)),
    phase TEXT NOT NULL
        CHECK (phase IN ('queued', 'reading', 'previewed', 'writing', 'completed', 'failed', 'canceled', 'expired')),
    request TEXT NOT NULL CHECK (json_valid(request)),
    -- Whether the import runs on to write without waiting for a confirm.
    confirm INTEGER NOT NULL CHECK (confirm IN (0, 1)),
    -- Whether a confirm has asked for the write of a previewed import.
    confirmed INTEGER NOT NULL DEFAULT 0 CHECK (confirmed IN (0, 1)),
    -- Whether a cancel was asked of a transfer that was reading or writing, which the runner then ends.
    cancel_asked INTEGER NOT NULL DEFAULT 0 CHECK (cancel_asked IN (0, 1)),
    blob_hash TEXT,
    -- The size of the file, which an open transfer holds in memory.
    file_bytes INTEGER NOT NULL CHECK (file_bytes >= 0),
    records INTEGER,
    sent INTEGER NOT NULL DEFAULT 0,
    preview TEXT CHECK (preview IS NULL OR json_valid(preview)),
    report TEXT CHECK (report IS NULL OR json_valid(report)),
    error TEXT CHECK (error IS NULL OR json_valid(error)),
    created_at TEXT NOT NULL,
    touched_at TEXT NOT NULL,
    finished_at TEXT
) STRICT, WITHOUT ROWID;

CREATE INDEX IF NOT EXISTS transfers_open ON transfers (phase, created_at)
    WHERE phase IN ('queued', 'reading', 'previewed', 'writing');
CREATE INDEX IF NOT EXISTS transfers_finished ON transfers (finished_at)
    WHERE finished_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS transfers_blob ON transfers (blob_hash)
    WHERE blob_hash IS NOT NULL;
