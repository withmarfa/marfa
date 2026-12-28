-- How many items have moved from one type to another, so a move changes the reach only of a
-- credential that reads one of the two.
CREATE TABLE IF NOT EXISTS type_moves (
    from_type TEXT NOT NULL,
    to_type TEXT NOT NULL,
    moves INTEGER NOT NULL,
    PRIMARY KEY (from_type, to_type)
) STRICT, WITHOUT ROWID;
