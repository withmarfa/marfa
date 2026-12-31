-- What an import that is writing saves before each write, apart from the transfer's row: that row holds the request and the preview, which every update of it would write again.
CREATE TABLE IF NOT EXISTS transfer_progress (
    transfer_id TEXT PRIMARY KEY NOT NULL REFERENCES transfers (id) ON DELETE CASCADE,
    sent INTEGER NOT NULL,
    touched_at TEXT NOT NULL,
    report TEXT NOT NULL CHECK (json_valid(report))
) STRICT, WITHOUT ROWID;

-- What the report says of each record, beside its counts.
CREATE TABLE IF NOT EXISTS transfer_records (
    transfer_id TEXT NOT NULL REFERENCES transfers (id) ON DELETE CASCADE,
    record INTEGER NOT NULL,
    said TEXT NOT NULL CHECK (json_valid(said)),
    PRIMARY KEY (transfer_id, record)
) STRICT, WITHOUT ROWID;

-- An import that a server left writing: its report is whole.
INSERT OR IGNORE INTO transfer_progress (transfer_id, sent, touched_at, report)
SELECT id, sent, touched_at, report FROM transfers WHERE phase = 'writing' AND report IS NOT NULL;
