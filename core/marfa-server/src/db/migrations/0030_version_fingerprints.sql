ALTER TABLE items ADD COLUMN fingerprint BLOB;
-- The original a client asked this item to be a conflicted copy of.
ALTER TABLE items ADD COLUMN asked_copy_of TEXT;
ALTER TABLE item_versions ADD COLUMN fingerprint BLOB;
ALTER TABLE edges ADD COLUMN fingerprint BLOB;
ALTER TABLE table_rows ADD COLUMN fingerprint BLOB;
-- How far the fill of each table's missing fingerprints has come; a table's row goes once it is filled.
CREATE TABLE IF NOT EXISTS fingerprint_fill (
    kind TEXT PRIMARY KEY CHECK (kind IN ('items', 'item_versions', 'edges', 'table_rows')),
    after_seq INTEGER NOT NULL,
    after_id TEXT NOT NULL
) STRICT, WITHOUT ROWID;
INSERT INTO fingerprint_fill (kind, after_seq, after_id) VALUES
    ('items', 0, ''), ('item_versions', 0, ''), ('edges', 0, ''), ('table_rows', 0, '');
