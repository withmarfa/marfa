-- The minutes between runs the owner chose for a plugin's connector; null follows what the plugin declares.
ALTER TABLE plugin_connectors ADD COLUMN run_every_minutes INTEGER CHECK (run_every_minutes IS NULL OR run_every_minutes BETWEEN 5 AND 1440);
