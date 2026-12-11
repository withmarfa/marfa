-- 1 while the server or a key holding its source wrote every version, tag, extension and table row of the item,
-- and it is no conflicted copy.
ALTER TABLE items ADD COLUMN only_source_wrote INTEGER NOT NULL DEFAULT 0
    CHECK (only_source_wrote IN (0, 1));

-- From the writers the item and its kept versions name; a writer whose key is gone counts as another,
-- and so does a history thinned below one version for each advance.
UPDATE items SET only_source_wrote = 1
WHERE (SELECT count(*) FROM item_versions v WHERE v.item_seq = items.seq) = items.version - 1
    AND (writer_kind IS NULL OR (writer_kind = 'key' AND EXISTS (
        SELECT 1 FROM api_keys k WHERE k.id = items.writer_id
            AND (k.source = items.source OR EXISTS (
                SELECT 1 FROM api_key_sources s WHERE s.key_id = k.id AND s.source = items.source
            ))
    )))
    AND NOT EXISTS (
        SELECT 1 FROM item_versions v WHERE v.item_seq = items.seq
            AND v.writer_kind IS NOT NULL
            AND NOT (v.writer_kind = 'key' AND EXISTS (
                SELECT 1 FROM api_keys k WHERE k.id = v.writer_id
                    AND (k.source = items.source OR EXISTS (
                        SELECT 1 FROM api_key_sources s
                        WHERE s.key_id = k.id AND s.source = items.source
                    ))
            ))
    )
    AND NOT EXISTS (
        SELECT 1 FROM item_tags t WHERE t.item_seq = items.seq AND t.tag = 'conflicted-copy'
    )
    AND NOT EXISTS (SELECT 1 FROM asked_copies a WHERE a.item_seq = items.seq);
