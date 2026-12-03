-- Each name a body's link or embed may give a placed file, folded. `live` is whether the placed item is outside the bin.
CREATE TABLE IF NOT EXISTS placement_names (
    name     TEXT NOT NULL,
    live     INTEGER NOT NULL CHECK (live IN (0, 1)),
    edge_seq INTEGER NOT NULL REFERENCES edges (seq) ON DELETE CASCADE,
    -- Whether the name is the whole path, and whether it is the file name with its extension.
    whole    INTEGER NOT NULL CHECK (whole IN (0, 1)),
    file     INTEGER NOT NULL CHECK (file IN (0, 1)),
    PRIMARY KEY (name, live, edge_seq)
) STRICT, WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS placement_names_of_edge ON placement_names (edge_seq);

CREATE TRIGGER IF NOT EXISTS placement_names_item_state AFTER UPDATE OF state ON items
WHEN (OLD.state IN ('active', 'archived')) <> (NEW.state IN ('active', 'archived'))
BEGIN
    UPDATE placement_names SET live = NEW.state IN ('active', 'archived')
     WHERE edge_seq IN (SELECT seq FROM edges WHERE from_id = NEW.id AND edge_type = 'in-folder');
END;
