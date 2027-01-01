-- Whether an item that went to the bin with another was archived. One already in the bin reads 0:
-- its earlier state was not kept.
ALTER TABLE items ADD COLUMN archived_before_trash INTEGER NOT NULL DEFAULT 0
    CHECK (archived_before_trash IN (0, 1));
