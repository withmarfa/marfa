-- The plugin whose install registered an edge type, which alone changes its words later. NULL is an
-- edge type a person or an app registered, or one nothing here can trace to an install.
ALTER TABLE edge_types ADD COLUMN plugin_name TEXT;

-- An install writes its edge types, its plugin's record and its audit entry at one time. A later
-- version keeps the record's `installed_at`, so the audit log places an edge type it brought.
UPDATE edge_types SET plugin_name = coalesce(
    (
        SELECT p.name FROM plugins AS p, json_each(p.edge_types) AS brought
        WHERE brought.value = edge_types.id
            AND edge_types.created_at IN (p.installed_at, p.updated_at)
    ),
    (
        SELECT a.resource_id FROM audit_log AS a
        WHERE a.action = 'plugin.install' AND a.resource_type = 'plugin'
            AND a.created_at = edge_types.created_at
    )
);

-- With no sign-in declared, nothing but removing the plugin would clear its refusal.
DELETE FROM connector_sign_in_refusals
WHERE plugin IN (
    SELECT name FROM plugins WHERE json_extract(manifest, '$.connector.sign_in') IS NULL
);
