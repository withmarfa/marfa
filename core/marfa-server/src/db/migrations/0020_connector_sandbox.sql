ALTER TABLE plugin_connectors ADD COLUMN sandbox_mode TEXT CHECK (sandbox_mode IN ('on', 'off'));

CREATE INDEX plugin_connectors_reported_sandbox ON plugin_connectors (key_id)
    WHERE sandbox_mode IS NOT NULL;
