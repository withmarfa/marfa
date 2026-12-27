-- When a plugin's connector was last assigned to a host or resumed: its silence counts from no
-- earlier than this.
ALTER TABLE plugin_connectors ADD COLUMN expected_from TEXT;

-- Foreign keys are off while a migration runs, so each table that hangs off a registration is
-- cleared by name.
--
-- A registration under a key no connector host minted goes. A key's row is deleted a while after
-- the key ends, and then its audit entry says who minted it. With neither, the registration stays.
DELETE FROM connectors WHERE id IN (
    SELECT c.id FROM connectors AS c LEFT JOIN api_keys AS k ON k.id = c.key_id
    WHERE iif(k.id IS NOT NULL, k.made_by_host IS NULL, EXISTS (
        SELECT 1 FROM audit_log AS a
        WHERE a.resource_type = 'key' AND a.resource_id = c.key_id AND a.action = 'key.create'
            AND json_extract(a.details, '$.host') IS NULL
    ))
);
DELETE FROM connector_runs WHERE connector_id NOT IN (SELECT id FROM connectors);
DELETE FROM connector_holds WHERE connector_id NOT IN (SELECT id FROM connectors);
DELETE FROM inbound_sources WHERE connector_id NOT IN (SELECT id FROM connectors);
DELETE FROM inbound_endpoints WHERE source NOT IN (SELECT source FROM inbound_sources);
DELETE FROM inbound_deliveries WHERE endpoint_id NOT IN (SELECT id FROM inbound_endpoints);
DELETE FROM inbound_bodies WHERE delivery_seq NOT IN (SELECT seq FROM inbound_deliveries);

-- The newest registration of each source stands for every older one: it takes their runs, of which
-- the newest 100 stay, and the source's endpoints with their deliveries.
CREATE TEMP TABLE superseded AS
SELECT c.id AS id, (
    SELECT newest.id FROM connectors AS newest
    WHERE newest.source = c.source ORDER BY newest.seq DESC LIMIT 1
) AS by_id
FROM connectors AS c;
DELETE FROM temp.superseded WHERE id = by_id;

UPDATE connector_runs SET connector_id = s.by_id
FROM temp.superseded AS s WHERE connector_runs.connector_id = s.id;
DELETE FROM connector_runs WHERE seq IN (
    SELECT seq FROM (
        SELECT seq, row_number() OVER (
            PARTITION BY connector_id ORDER BY reported_at DESC, seq DESC
        ) AS place
        FROM connector_runs
    ) WHERE place > 100
);
UPDATE inbound_sources SET connector_id = s.by_id
FROM temp.superseded AS s WHERE inbound_sources.connector_id = s.id;
DELETE FROM connector_holds WHERE connector_id IN (SELECT id FROM temp.superseded);
DELETE FROM connectors WHERE id IN (SELECT id FROM temp.superseded);
DROP TABLE temp.superseded;

INSERT INTO inbound_sources (source, connector_id)
SELECT source, id FROM connectors WHERE source NOT IN (SELECT source FROM inbound_sources);

CREATE UNIQUE INDEX connectors_source ON connectors (source);
