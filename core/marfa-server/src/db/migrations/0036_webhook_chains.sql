-- An app's subscription is held by the refresh chain of the access token that created or last
-- updated it, with that token's scopes. A key's subscription holds neither.
ALTER TABLE webhooks ADD COLUMN chain_id TEXT;
ALTER TABLE webhooks ADD COLUMN chain_scopes TEXT;

-- An app's subscription takes its grant's newest chain and the grant's scopes; one whose grant
-- has no chain left can send nothing, and goes.
UPDATE webhooks SET
    chain_id = COALESCE(
        (SELECT r.chain_id FROM oauth_refresh_tokens r
         JOIN oauth_consents c ON c.client_id = r.client_id AND c.owner_id = r.owner_id
         WHERE c.grant_id = webhooks.grant_id AND r.ended_at IS NULL AND r.rotated_at IS NULL
         ORDER BY r.created_at DESC, r.id DESC LIMIT 1),
        (SELECT t.chain_id FROM oauth_access_tokens t
         JOIN oauth_consents c ON c.client_id = t.client_id AND c.owner_id = t.owner_id
         WHERE c.grant_id = webhooks.grant_id
         ORDER BY t.created_at DESC, t.id DESC LIMIT 1)),
    chain_scopes = (SELECT group_concat(s.value, ' ') FROM oauth_consents c, json_each(c.scopes) s
                    WHERE c.grant_id = webhooks.grant_id)
WHERE grant_id IS NOT NULL;

DELETE FROM webhooks WHERE grant_id IS NOT NULL AND (chain_id IS NULL OR chain_scopes IS NULL);
