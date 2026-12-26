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
