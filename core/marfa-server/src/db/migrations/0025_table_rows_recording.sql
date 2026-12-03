-- Columns whose existing text values `table-row-cleanup` is recording item references for.
CREATE TABLE IF NOT EXISTS table_rows_recording (
    table_seq INTEGER NOT NULL,
    name      TEXT NOT NULL,
    after_id  TEXT,
    PRIMARY KEY (table_seq, name)
) STRICT, WITHOUT ROWID;
