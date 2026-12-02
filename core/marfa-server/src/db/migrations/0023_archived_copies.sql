-- When a check last found the object store keeping the copy archived, so no read answers until it
-- is restored. NULL where the last check found it readable or none found it archived.
ALTER TABLE blob_copies ADD COLUMN archived_at TEXT;

-- Whether the last clean-up of parts found the backup's manifest archived, so it cannot be read.
ALTER TABLE backups ADD COLUMN archived INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1));
