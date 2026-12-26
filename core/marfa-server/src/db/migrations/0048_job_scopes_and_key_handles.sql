-- An app's job acts within the scopes of the access token that queued it, for that token's refresh
-- chain. A key's job holds neither. A job an app queued before the upgrade takes its grant's scopes
-- as they stand, and no chain.
ALTER TABLE bulk_jobs ADD COLUMN chain_id TEXT;
ALTER TABLE bulk_jobs ADD COLUMN held_scopes TEXT;

UPDATE bulk_jobs SET held_scopes = coalesce((
    SELECT group_concat(held.value, ' ')
    FROM oauth_consents AS c,
        json_each(iif(json_valid(c.scopes), c.scopes, '[]')) AS held
    WHERE c.grant_id = bulk_jobs.grant_id
), '')
WHERE grant_id IS NOT NULL AND status IN ('queued', 'in_progress');

-- The uploads and `Idempotency-Key` records of a key an app made go from the key's source to its
-- ID, where the source names that key and nothing else: no key's ID, no other key an app made and
-- no other kind of credential.
CREATE TEMP TABLE key_sources AS
SELECT k.id, k.source FROM api_keys AS k
WHERE k.oauth_client_id IS NOT NULL AND k.revoked_at IS NULL
    AND k.source NOT IN ('local', 'server')
    AND k.source NOT LIKE 'owner:%' AND k.source NOT LIKE 'oauth:%'
    AND NOT EXISTS (
        SELECT 1 FROM api_keys AS other
        WHERE other.id = k.source
            OR (other.source = k.source AND other.id <> k.id AND other.oauth_client_id IS NOT NULL)
    );
UPDATE OR IGNORE blob_proofs SET holder = k.id
FROM temp.key_sources AS k WHERE holder = k.source;
UPDATE OR IGNORE idempotency_records SET credential = k.id
FROM temp.key_sources AS k WHERE credential = k.source;
DROP TABLE temp.key_sources;
