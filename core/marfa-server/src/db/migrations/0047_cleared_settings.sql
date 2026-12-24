-- When each stored setting was cleared, until it is set again, so a restore can tell one cleared
-- since its archive from one never set. An enforcement setting is named `enforcement.<name>`.
CREATE TABLE IF NOT EXISTS cleared_settings (
    name TEXT PRIMARY KEY,
    cleared_at TEXT NOT NULL
) STRICT, WITHOUT ROWID;
