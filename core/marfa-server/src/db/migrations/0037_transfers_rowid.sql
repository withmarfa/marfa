-- The transfers table is made again as an ordinary table with its small columns first. In a
-- WITHOUT ROWID table the whole row is the key: a lookup that passes a row holding a large preview
-- or request read all of it, and a column kept after a large one needed a walk through its pages.
-- Here an index finds the row by id, and what a read of a transfer's state needs sits in front of the text.
CREATE TABLE transfers_next (
    id TEXT PRIMARY KEY NOT NULL,
    holder_kind TEXT NOT NULL CHECK (holder_kind IN ('key', 'chain')),
    holder_id TEXT NOT NULL,
    holder_scopes TEXT CHECK ((holder_kind = 'chain') = (holder_scopes IS NOT NULL)),
    phase TEXT NOT NULL
        CHECK (phase IN ('queued', 'reading', 'previewed', 'writing', 'completed', 'failed', 'canceled', 'expired')),
    confirm INTEGER NOT NULL CHECK (confirm IN (0, 1)),
    confirmed INTEGER NOT NULL DEFAULT 0 CHECK (confirmed IN (0, 1)),
    cancel_asked INTEGER NOT NULL DEFAULT 0 CHECK (cancel_asked IN (0, 1)),
    blob_hash TEXT,
    file_bytes INTEGER NOT NULL CHECK (file_bytes >= 0),
    records INTEGER,
    sent INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    touched_at TEXT NOT NULL,
    finished_at TEXT,
    request TEXT NOT NULL CHECK (json_valid(request)),
    preview TEXT CHECK (preview IS NULL OR json_valid(preview)),
    report TEXT CHECK (report IS NULL OR json_valid(report)),
    error TEXT CHECK (error IS NULL OR json_valid(error))
) STRICT;

INSERT INTO transfers_next (id, holder_kind, holder_id, holder_scopes, phase, confirm, confirmed,
    cancel_asked, blob_hash, file_bytes, records, sent, created_at, touched_at, finished_at,
    request, preview, report, error)
SELECT id, holder_kind, holder_id, holder_scopes, phase, confirm, confirmed,
    cancel_asked, blob_hash, file_bytes, records, sent, created_at, touched_at, finished_at,
    request, preview, report, error
FROM transfers;

DROP TABLE transfers;
ALTER TABLE transfers_next RENAME TO transfers;

CREATE INDEX transfers_open ON transfers (phase, created_at)
    WHERE phase IN ('queued', 'reading', 'previewed', 'writing');
CREATE INDEX transfers_finished ON transfers (finished_at)
    WHERE finished_at IS NOT NULL;
CREATE INDEX transfers_blob ON transfers (blob_hash)
    WHERE blob_hash IS NOT NULL;
CREATE INDEX transfers_chain ON transfers (holder_id) WHERE holder_kind = 'chain';
