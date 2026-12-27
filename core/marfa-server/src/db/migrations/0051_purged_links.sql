-- What a connector asks to keep past the item's purge.
ALTER TABLE connector_agreements ADD COLUMN link TEXT;

-- No row stands beside an item of its ID. `restored_at` marks one an archive brought.
CREATE TABLE connector_purged_links (
    item_id TEXT NOT NULL,
    source TEXT NOT NULL CHECK (length(source) > 0),
    link TEXT NOT NULL CHECK (length(link) > 0),
    purged_at TEXT NOT NULL,
    restored_at TEXT,
    PRIMARY KEY (item_id, source)
) STRICT, WITHOUT ROWID;

CREATE INDEX connector_purged_links_order
    ON connector_purged_links (source, purged_at, item_id);

CREATE TRIGGER backup_connector_purged_links_inserted AFTER INSERT ON connector_purged_links BEGIN
    INSERT INTO backup_state (id, changes) VALUES (1, 1) ON CONFLICT (id) DO UPDATE SET changes = changes + 1;
END;

CREATE TRIGGER backup_connector_purged_links_deleted AFTER DELETE ON connector_purged_links BEGIN
    INSERT INTO backup_state (id, changes) VALUES (1, 1) ON CONFLICT (id) DO UPDATE SET changes = changes + 1;
END;
