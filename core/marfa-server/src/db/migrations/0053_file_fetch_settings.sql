-- The settings of the server's fetch of a file, which any caller that may upload can ask for.
UPDATE settings SET key = 'file' || substr(key, 4)
    WHERE key IN ('mcp_fetch_enabled', 'mcp_fetch_max_bytes', 'mcp_fetch_timeout_seconds');
UPDATE cleared_settings SET name = 'file' || substr(name, 4)
    WHERE name IN ('mcp_fetch_enabled', 'mcp_fetch_max_bytes', 'mcp_fetch_timeout_seconds');
