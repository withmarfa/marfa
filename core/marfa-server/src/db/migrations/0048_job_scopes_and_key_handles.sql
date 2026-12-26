-- An app's job acts within the scopes of the access token that queued it. A key's job holds none.
-- A job an app queued before the upgrade takes its grant's scopes as they stand.
ALTER TABLE bulk_jobs ADD COLUMN held_scopes TEXT;

UPDATE bulk_jobs SET held_scopes = coalesce((
    SELECT group_concat(held.value, ' ')
    FROM oauth_consents AS c,
        json_each(iif(json_valid(c.scopes), c.scopes, '[]')) AS held
    WHERE c.grant_id = bulk_jobs.grant_id
), '')
WHERE grant_id IS NOT NULL AND status IN ('queued', 'in_progress');

-- The uploads and `Idempotency-Key` records of a key an app made go from the key's source to its
-- ID. What is already under such an ID came from another key, whose source that ID is.
DELETE FROM blob_proofs
WHERE holder IN (SELECT id FROM api_keys WHERE oauth_client_id IS NOT NULL);
DELETE FROM idempotency_records
WHERE credential IN (SELECT id FROM api_keys WHERE oauth_client_id IS NOT NULL);

-- One unrevoked key holds a source at a time, so a record from before the key was made is an earlier
-- key's and stays. An upload has no time of its own, so it moves only where its bytes were first
-- stored once the key was made. Nothing moves from a source that another kind of credential is known
-- by, or that has the form of a key's ID: that key's own row may be gone.
CREATE TEMP TABLE key_sources AS
SELECT id, source, created_at FROM api_keys
WHERE oauth_client_id IS NOT NULL AND revoked_at IS NULL
    AND source NOT IN ('local', 'server') AND source NOT GLOB 'owner:*'
    AND source NOT LIKE '________-____-____-____-____________';
UPDATE blob_proofs SET holder = k.id
FROM temp.key_sources AS k, blobs AS b
WHERE holder = k.source AND b.hash = blob_proofs.hash AND b.recorded_at >= k.created_at;
UPDATE idempotency_records SET credential = k.id
FROM temp.key_sources AS k
WHERE credential = k.source AND idempotency_records.created_at >= k.created_at;
DROP TABLE temp.key_sources;
