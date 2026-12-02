-- The files the last run's backup was put without, as a JSON array of their hashes. NULL where
-- that run put a whole backup or put none.
ALTER TABLE backup_state ADD COLUMN lost TEXT;
