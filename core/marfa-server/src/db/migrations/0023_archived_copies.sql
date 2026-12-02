-- When a check last found the object store keeping the copy archived, so no read answers until it
-- is restored. NULL where the last check found it readable or none found it archived.
ALTER TABLE blob_copies ADD COLUMN archived_at TEXT;

-- The backups of a store whose manifest the last clean-up of parts found archived, so it cannot be
-- read. A backup is named here whether or not a row of `backups` records it.
CREATE TABLE archived_manifests (
    store_id TEXT NOT NULL,
    name TEXT NOT NULL,
    PRIMARY KEY (store_id, name)
) WITHOUT ROWID;
