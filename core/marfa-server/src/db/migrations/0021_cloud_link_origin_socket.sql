ALTER TABLE cloud_link DROP COLUMN origin_port;
ALTER TABLE cloud_link ADD COLUMN origin_socket TEXT;
