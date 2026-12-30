-- The restore that brought the document: its time, and the newest event in the log once it had
-- written everything.
ALTER TABLE connector_states ADD COLUMN restored_at TEXT;
ALTER TABLE connector_states ADD COLUMN restored_event_id INTEGER
    CHECK ((restored_event_id IS NULL) = (restored_at IS NULL));
