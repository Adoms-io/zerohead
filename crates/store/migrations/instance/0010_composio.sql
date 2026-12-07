-- Install-level Composio project API key (plan/11, milestone 1).
-- `api_key_sealed` is encrypted with `<data dir>/connector.key` bound to ["instance", "composio_key"].
-- Trigger webhook secrets and hook tokens will be added in migration 0011.
CREATE TABLE composio_config (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    api_key_sealed  TEXT,
    key_verified_at INTEGER,
    key_error       TEXT,
    updated_at      INTEGER NOT NULL
);
