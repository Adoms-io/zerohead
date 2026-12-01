-- The agent harnesses (the vendors' command-line agents) the owner connected on purpose.
-- A harness with no row here is not connected, and no agent runs through it.

CREATE TABLE harness_connections (
    harness       TEXT PRIMARY KEY,
    path          TEXT NOT NULL,
    version       TEXT NOT NULL,
    connected_at  INTEGER NOT NULL,
    -- The settings file zerohead added its entry to (Cursor's mcp.json), if any.
    settings_file TEXT
);
