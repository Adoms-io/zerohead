-- Composio connectors beside MCP connectors, and per-company monthly Composio call counts
-- (plan/11, milestones 2-3). Triggers tables come in migration 0013.

ALTER TABLE connectors ADD COLUMN kind TEXT NOT NULL DEFAULT 'mcp'
    CHECK (kind IN ('mcp', 'composio'));
ALTER TABLE connectors ADD COLUMN composio_toolkit TEXT;
ALTER TABLE connectors ADD COLUMN composio_version TEXT;
ALTER TABLE connectors ADD COLUMN composio_account_id TEXT;
ALTER TABLE connectors ADD COLUMN composio_account_status TEXT
    CHECK (composio_account_status IS NULL OR composio_account_status IN
        ('pending', 'active', 'expired', 'failed', 'disconnected'));
ALTER TABLE connectors ADD COLUMN composio_auth_config_id TEXT;

-- One Composio connector per toolkit per company.
CREATE UNIQUE INDEX connectors_composio_toolkit
    ON connectors (composio_toolkit)
    WHERE kind = 'composio' AND composio_toolkit IS NOT NULL;

-- Per-company monthly Composio tool call counts (UTC YYYY-MM).
CREATE TABLE composio_usage (
    month      TEXT PRIMARY KEY,
    call_count INTEGER NOT NULL DEFAULT 0 CHECK (call_count >= 0),
    updated_at INTEGER NOT NULL
);
