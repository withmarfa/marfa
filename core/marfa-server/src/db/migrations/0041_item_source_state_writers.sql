-- A move between states by a writer other than the server or a key holding the item's source
-- leaves the item no longer its source's alone; the last mover and the binning writer are all
-- a database keeps of its moves, and a writer whose key is gone counts as another.
UPDATE items SET only_source_wrote = 0
WHERE only_source_wrote = 1
    AND (
        (state_writer_kind IS NOT NULL AND NOT (state_writer_kind = 'key' AND EXISTS (
            SELECT 1 FROM api_keys k WHERE k.id = items.state_writer_id
                AND (k.source = items.source OR EXISTS (
                    SELECT 1 FROM api_key_sources s
                    WHERE s.key_id = k.id AND s.source = items.source
                ))
        )))
        OR (trashed_by_kind IS NOT NULL AND NOT (trashed_by_kind = 'key' AND EXISTS (
            SELECT 1 FROM api_keys k WHERE k.id = items.trashed_by_id
                AND (k.source = items.source OR EXISTS (
                    SELECT 1 FROM api_key_sources s
                    WHERE s.key_id = k.id AND s.source = items.source
                ))
        )))
    );
