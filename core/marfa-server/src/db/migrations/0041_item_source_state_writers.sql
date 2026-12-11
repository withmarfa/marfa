-- A move between states by a writer other than the server or a key holding the item's source
-- leaves the item no longer its source's alone. The movers a database still holds are the
-- item's last mover, the writer that moved it to the bin and the audit entries of its moves;
-- a writer whose key is gone counts as another.
UPDATE items SET only_source_wrote = 0
WHERE only_source_wrote = 1
    AND EXISTS (
        SELECT 1 FROM (
            SELECT items.state_writer_kind AS kind, items.state_writer_id AS id
            UNION ALL
            SELECT items.trashed_by_kind, items.trashed_by_id
            UNION ALL
            SELECT json_extract(a.actor, '$.kind'), json_extract(a.actor, '$.id')
            FROM audit_log a
            WHERE a.resource_type = 'item' AND a.resource_id = items.id
                AND a.action IN ('item.transition', 'item.delete', 'item.restore')
        ) moved
        WHERE moved.kind IS NOT NULL AND moved.kind <> 'server'
            AND NOT (moved.kind = 'key' AND EXISTS (
                SELECT 1 FROM api_keys k WHERE k.id = moved.id
                    AND (k.source = items.source OR EXISTS (
                        SELECT 1 FROM api_key_sources s
                        WHERE s.key_id = k.id AND s.source = items.source
                    ))
            ))
    );
