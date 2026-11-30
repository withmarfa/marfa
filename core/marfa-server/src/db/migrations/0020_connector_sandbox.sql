ALTER TABLE plugin_connectors ADD COLUMN sandbox_mode TEXT CHECK (sandbox_mode IN ('on', 'off'));
ALTER TABLE plugin_connectors ADD COLUMN sandbox_start_sequence INTEGER NOT NULL DEFAULT 0 CHECK (
    (sandbox_mode IS NULL AND sandbox_start_sequence = 0)
    OR (sandbox_mode IS NOT NULL AND sandbox_start_sequence BETWEEN 1 AND 9007199254740991)
);

CREATE INDEX plugin_connectors_reported_sandbox ON plugin_connectors (key_id)
    WHERE sandbox_mode IS NOT NULL;
