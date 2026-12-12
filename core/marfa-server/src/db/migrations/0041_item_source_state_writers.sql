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

-- A trash of a set names its items on one audit entry, and a bulk move names them on its job:
-- an open job by the rows it has passed and the parts it carried, an ended one by the ids its
-- result lists, which it keeps only up to 100 and a canceled job not at all.
UPDATE items SET only_source_wrote = 0
FROM (
    SELECT ids.value AS item_id, json_extract(a.actor, '$.kind') AS kind,
        json_extract(a.actor, '$.id') AS id
    FROM audit_log a, json_each(a.details, '$.ids') ids
    WHERE a.action IN ('items.trash', 'items.trash_named')
    UNION ALL
    SELECT ids.value, iif(j.key_id IS NULL, 'app', 'key'), coalesce(j.key_id, j.grant_id)
    FROM bulk_jobs j, json_each(j.result, '$.ids') ids
    WHERE j.action = 'transition'
    UNION ALL
    SELECT i.item_id, iif(j.key_id IS NULL, 'app', 'key'), coalesce(j.key_id, j.grant_id)
    FROM bulk_jobs j JOIN bulk_job_items i ON i.job_id = j.id AND i.position < j.processed
    WHERE j.action = 'transition'
    UNION ALL
    SELECT n.name, iif(j.key_id IS NULL, 'app', 'key'), coalesce(j.key_id, j.grant_id)
    FROM bulk_jobs j JOIN bulk_job_notes n ON n.job_id = j.id AND n.kind = 'carried'
    WHERE j.action = 'transition'
) moved
WHERE items.id = moved.item_id AND items.only_source_wrote = 1
    AND moved.kind IS NOT NULL AND moved.kind <> 'server'
    AND NOT (moved.kind = 'key' AND EXISTS (
        SELECT 1 FROM api_keys k WHERE k.id = moved.id
            AND (k.source = items.source OR EXISTS (
                SELECT 1 FROM api_key_sources s
                WHERE s.key_id = k.id AND s.source = items.source
            ))
    ));
