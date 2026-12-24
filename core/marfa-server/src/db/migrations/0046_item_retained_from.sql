-- The time the bin's retention counts from where `trashed_at` is not it: a restore of an archive
-- sets it on each item it puts in the bin, and every change of state clears it.
ALTER TABLE items ADD COLUMN retained_from TEXT;

-- An item in the bin with no recorded time gets a full retention from the upgrade, counted from
-- the trusted time where the machine's clock is behind it.
UPDATE items SET retained_from = MAX(
    strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
    COALESCE((SELECT trusted_at FROM clock_trust WHERE id = 1), '')
) WHERE state = 'trashed' AND trashed_at IS NULL;

-- By `id` too, since every item one restore puts in the bin holds the same time.
DROP INDEX items_bin_age;
CREATE INDEX items_bin_age ON items (COALESCE(retained_from, trashed_at), id)
    WHERE state = 'trashed';
