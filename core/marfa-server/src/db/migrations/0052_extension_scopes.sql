-- `extension.` in a scope names an extension namespace. A literal stored under it named an item type,
-- so it goes from every grant and from what acts for one, which then reaches no extension data.
UPDATE oauth_consents SET scopes = (
    SELECT json_group_array(value) FROM json_each(scopes) WHERE value NOT GLOB 'extension.*'
) WHERE scopes GLOB '*"extension.*' AND json_valid(scopes);
UPDATE oauth_codes SET scopes = (
    SELECT json_group_array(value) FROM json_each(scopes) WHERE value NOT GLOB 'extension.*'
) WHERE scopes GLOB '*"extension.*' AND json_valid(scopes);
UPDATE oauth_device_codes SET scopes = (
    SELECT json_group_array(value) FROM json_each(scopes) WHERE value NOT GLOB 'extension.*'
) WHERE scopes GLOB '*"extension.*' AND json_valid(scopes);
UPDATE oauth_access_tokens SET scopes = (
    SELECT json_group_array(value) FROM json_each(scopes) WHERE value NOT GLOB 'extension.*'
) WHERE scopes GLOB '*"extension.*' AND json_valid(scopes);
UPDATE oauth_refresh_tokens SET scopes = (
    SELECT json_group_array(value) FROM json_each(scopes) WHERE value NOT GLOB 'extension.*'
) WHERE scopes GLOB '*"extension.*' AND json_valid(scopes);

UPDATE webhooks SET held_scopes = coalesce((
    SELECT group_concat(value, ' ')
    FROM json_each('[' || replace(json_quote(held_scopes), ' ', '","') || ']')
    WHERE value NOT GLOB 'extension.*'
), '') WHERE ' ' || held_scopes GLOB '* extension.*';
UPDATE bulk_jobs SET held_scopes = coalesce((
    SELECT group_concat(value, ' ')
    FROM json_each('[' || replace(json_quote(held_scopes), ' ', '","') || ']')
    WHERE value NOT GLOB 'extension.*'
), '') WHERE ' ' || held_scopes GLOB '* extension.*';
UPDATE transfers SET holder_scopes = coalesce((
    SELECT group_concat(value, ' ')
    FROM json_each('[' || replace(json_quote(holder_scopes), ' ', '","') || ']')
    WHERE value NOT GLOB 'extension.*'
), '') WHERE ' ' || holder_scopes GLOB '* extension.*';

-- A grant is narrowed only while its item shows the scopes its consent holds.
UPDATE items SET fingerprint = NULL, properties = jsonb_set(properties, '$.scopes', (
    SELECT jsonb_group_array(value) FROM json_each(properties, '$.scopes')
    WHERE value NOT GLOB 'extension.*'
)) WHERE type = 'system.connection' AND json_valid(properties, 8) AND EXISTS (
    SELECT 1 FROM json_each(properties, '$.scopes') WHERE value GLOB 'extension.*'
);
INSERT INTO fingerprint_fill (kind, after_seq, after_id)
    SELECT 'items', min(seq) - 1, '' FROM items
    WHERE type = 'system.connection' AND fingerprint IS NULL HAVING count(*) > 0
ON CONFLICT (kind) DO UPDATE SET after_seq = min(after_seq, excluded.after_seq);
