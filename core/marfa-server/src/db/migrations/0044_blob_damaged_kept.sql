-- The bytes of a blob's last written copy that a check found altered, left where they are instead
-- of deleted. No copy names them, so only these rows keep a deletion from removing them.
CREATE TABLE IF NOT EXISTS blob_damaged_kept (
    hash TEXT NOT NULL,
    store_id TEXT NOT NULL REFERENCES stores (id),
    object TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    kept_at TEXT NOT NULL,
    PRIMARY KEY (hash, store_id, object)
) STRICT, WITHOUT ROWID;
