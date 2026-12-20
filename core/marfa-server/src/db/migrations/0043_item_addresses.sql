-- One row for each web address an item holds in a field whose type is `url`, or in an array of
-- `url` elements, keyed by the SHA-256 digest of the address's normalized form, whatever the
-- item's state. The item write function refreshes an item's rows before it commits.
CREATE TABLE IF NOT EXISTS item_addresses (
    digest BLOB NOT NULL CHECK (length(digest) = 32),
    field TEXT NOT NULL,
    seq INTEGER NOT NULL,
    PRIMARY KEY (digest, field, seq)
) STRICT, WITHOUT ROWID;

CREATE INDEX IF NOT EXISTS item_addresses_item ON item_addresses (seq);

-- The types whose address fields changed, each state's rows walked by `seq` in pages. A lookup
-- reads the rows not yet walked itself, so its answer is exact while the queue drains.
CREATE TABLE IF NOT EXISTS item_addresses_stale (
    type TEXT NOT NULL,
    state TEXT NOT NULL,
    after_seq INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (type, state)
) STRICT, WITHOUT ROWID;

INSERT OR IGNORE INTO item_addresses_stale (type, state)
SELECT DISTINCT type, state FROM items;
