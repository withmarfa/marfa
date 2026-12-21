-- The fingerprint of the event a delivery sends, computed from the logged row when the delivery
-- is queued, so a delivery sent after retention takes the row carries it still. The fill sets it
-- on every delivery that can still be sent.
ALTER TABLE webhook_deliveries ADD COLUMN event_fingerprint TEXT;
