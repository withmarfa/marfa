ALTER TABLE table_rows ADD COLUMN version INTEGER NOT NULL DEFAULT 1;
-- The highest version given to any row, so none is given again. Empty until a write gives one.
CREATE TABLE IF NOT EXISTS row_version (
    only INTEGER PRIMARY KEY CHECK (only = 1),
    last INTEGER NOT NULL
) STRICT;
