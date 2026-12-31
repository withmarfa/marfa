-- When a check last could not read the copy though its store answered. NULL once a check has read it, or new bytes took its place.
ALTER TABLE blob_copies ADD COLUMN unread_at TEXT;

CREATE INDEX IF NOT EXISTS blob_copies_unread ON blob_copies (hash) WHERE unread_at IS NOT NULL;
