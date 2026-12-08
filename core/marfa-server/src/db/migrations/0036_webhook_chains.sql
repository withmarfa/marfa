-- An app's subscription reads as the refresh chain of the access token that last saved it, when
-- that chain is known, with the scopes it may still read with. A key's subscription holds neither.
-- The fill binds each app's subscription to its grant's newest chain and sets its scopes.
ALTER TABLE webhooks ADD COLUMN chain_id TEXT;
ALTER TABLE webhooks ADD COLUMN held_scopes TEXT;

-- A refresh narrows what its chain holds in the same write.
CREATE INDEX IF NOT EXISTS webhooks_chain ON webhooks (chain_id) WHERE chain_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS transfers_chain ON transfers (holder_id) WHERE holder_kind = 'chain';
