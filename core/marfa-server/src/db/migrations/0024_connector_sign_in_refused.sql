-- A plugin connector's sign-in the provider refused when the server asked for an access token. The
-- word is one of `invalid_grant`, `invalid_client` and `unauthorized_client`. The row stands until a
-- sign-in finishes, and the plugin's removal takes it.
CREATE TABLE connector_sign_in_refusals (
    plugin TEXT PRIMARY KEY REFERENCES plugin_connectors (plugin) ON DELETE CASCADE,
    reason TEXT NOT NULL CHECK (reason IN ('invalid_grant', 'invalid_client', 'unauthorized_client')),
    refused_at TEXT NOT NULL
) STRICT, WITHOUT ROWID;
