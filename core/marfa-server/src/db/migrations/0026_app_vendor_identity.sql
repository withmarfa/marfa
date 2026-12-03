-- A vendor is bound to the `software_id` the holding client registered, or to
-- the client itself where it registered none. `app_vendor_clients` holds the
-- other clients of that app the owner approved to share the vendor.
ALTER TABLE app_vendors ADD COLUMN software_id TEXT;

UPDATE app_vendors SET software_id = (
    SELECT nullif(c.software_id, '') FROM oauth_clients AS c
    WHERE c.client_id = app_vendors.client_id
)
WHERE client_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS app_vendor_clients (
    vendor TEXT NOT NULL,
    client_id TEXT NOT NULL,
    PRIMARY KEY (vendor, client_id)
) STRICT, WITHOUT ROWID;

CREATE INDEX IF NOT EXISTS app_vendor_clients_client ON app_vendor_clients (client_id);

CREATE TRIGGER IF NOT EXISTS backup_app_vendor_clients_inserted AFTER INSERT ON app_vendor_clients BEGIN
    INSERT INTO backup_state (id, changes) VALUES (1, 1) ON CONFLICT (id) DO UPDATE SET changes = changes + 1;
END;

CREATE TRIGGER IF NOT EXISTS backup_app_vendor_clients_deleted AFTER DELETE ON app_vendor_clients BEGIN
    INSERT INTO backup_state (id, changes) VALUES (1, 1) ON CONFLICT (id) DO UPDATE SET changes = changes + 1;
END;
