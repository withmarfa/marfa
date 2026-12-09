-- `held`: kept while the connector's signing secret did not read, until the server checks it. `failed`: checked and refused.
ALTER TABLE inbound_deliveries ADD COLUMN signature TEXT CHECK (signature IN ('held', 'failed'));

CREATE INDEX IF NOT EXISTS inbound_deliveries_held ON inbound_deliveries (source, seq) WHERE signature = 'held';
