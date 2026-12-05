-- The original each conflicted copy a client asked for was asked for of, kept apart from what is written to the copy.
CREATE TABLE IF NOT EXISTS asked_copies (
    item_seq    INTEGER PRIMARY KEY REFERENCES items (seq) ON DELETE CASCADE,
    original_id TEXT NOT NULL
) STRICT;
