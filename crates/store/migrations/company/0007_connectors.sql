-- Connectors: outside MCP servers a company's agents may use, who may use them, and the record
-- of every call. A credential is stored sealed (XChaCha20-Poly1305, bound to this company and
-- connector); the key lives in a file beside instance.sqlite, never in a database.

CREATE TABLE connectors (
    id                TEXT PRIMARY KEY,
    slug              TEXT NOT NULL UNIQUE,
    name              TEXT NOT NULL,
    url               TEXT NOT NULL,
    auth              TEXT NOT NULL,
    credential_sealed TEXT,
    headers           TEXT NOT NULL DEFAULT '{}',
    enabled           INTEGER NOT NULL DEFAULT 1,
    approval          TEXT NOT NULL,
    preset            TEXT,
    created_at        INTEGER NOT NULL,
    updated_at        INTEGER NOT NULL
);

-- One grant lets one agent use one connector, wholly or by named tools. Without one an agent
-- sees and can call nothing.
CREATE TABLE connector_grants (
    agent_id     TEXT NOT NULL REFERENCES agents (id) ON DELETE CASCADE,
    connector_id TEXT NOT NULL REFERENCES connectors (id) ON DELETE CASCADE,
    scope        TEXT NOT NULL,
    created_at   INTEGER NOT NULL,
    PRIMARY KEY (agent_id, connector_id)
);

CREATE INDEX connector_grants_connector ON connector_grants (connector_id);

-- Every attempted call, whatever came of it. Summaries only. No foreign key on the connector:
-- the record outlives a connector that is removed.
CREATE TABLE connector_calls (
    id               TEXT PRIMARY KEY,
    run_id           TEXT,
    agent_id         TEXT NOT NULL,
    exposed_name     TEXT NOT NULL,
    connector_id     TEXT,
    tool             TEXT,
    started_at       INTEGER NOT NULL,
    duration_ms      INTEGER NOT NULL CHECK (duration_ms >= 0),
    status           TEXT NOT NULL CHECK (status IN
        ('ok', 'tool_error', 'denied', 'needs_approval', 'failed', 'timed_out', 'cancelled')),
    detail           TEXT,
    approved         INTEGER NOT NULL DEFAULT 0,
    approval_id      TEXT,
    arguments_digest TEXT NOT NULL,
    arguments_summary TEXT NOT NULL,
    result_summary   TEXT,
    result_bytes     INTEGER,
    created_at       INTEGER NOT NULL
);

CREATE INDEX connector_calls_connector ON connector_calls (connector_id, id);
CREATE INDEX connector_calls_agent ON connector_calls (agent_id, id);

-- An approval of kind `external_action` carries the outside call it is about (`external`, JSON,
-- set only by the server) and is good for one call: `used_at` is set by the single atomic
-- statement that claims it, or when the connector's address, credential or authentication
-- changes, or the connector is removed. A pending request is unique per agent, connector, tool
-- and arguments.
ALTER TABLE approvals ADD COLUMN external TEXT;
ALTER TABLE approvals ADD COLUMN external_connector_id TEXT;
ALTER TABLE approvals ADD COLUMN external_tool TEXT;
ALTER TABLE approvals ADD COLUMN external_digest TEXT;
ALTER TABLE approvals ADD COLUMN used_at INTEGER;

CREATE UNIQUE INDEX approvals_external_pending
    ON approvals (agent_id, external_connector_id, external_tool, external_digest)
    WHERE external IS NOT NULL AND status = 'pending' AND used_at IS NULL;

CREATE INDEX approvals_external_match
    ON approvals (agent_id, external_connector_id, external_tool, external_digest)
    WHERE external IS NOT NULL;
