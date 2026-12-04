ALTER TABLE items ADD COLUMN fingerprint BLOB;
-- The original a client asked this item to be a conflicted copy of.
ALTER TABLE items ADD COLUMN asked_copy_of TEXT;
-- How far the fill of each table's missing fingerprints has come; a table's row goes once it is filled.
CREATE TABLE IF NOT EXISTS fingerprint_fill (
    kind TEXT PRIMARY KEY CHECK (kind IN ('items', 'item_versions', 'edges', 'table_rows')),
    after_seq INTEGER NOT NULL,
    after_id TEXT NOT NULL
) STRICT, WITHOUT ROWID;
INSERT OR IGNORE INTO fingerprint_fill (kind, after_seq, after_id)
    SELECT 'items', 0, '' WHERE EXISTS (SELECT 1 FROM items)
    UNION ALL SELECT 'item_versions', 0, '' WHERE EXISTS (SELECT 1 FROM item_versions)
    UNION ALL SELECT 'edges', 0, '' WHERE EXISTS (SELECT 1 FROM edges)
    UNION ALL SELECT 'table_rows', 0, '' WHERE EXISTS (SELECT 1 FROM table_rows);
