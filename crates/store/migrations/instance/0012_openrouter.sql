-- The install's OpenRouter API key (plan/15, milestone 2).
-- `api_key_sealed` is encrypted with `<data dir>/connector.key` bound to ["instance", "openrouter_key"].
CREATE TABLE openrouter_config (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    api_key_sealed  TEXT,
    key_verified_at INTEGER,
    key_error       TEXT,
    updated_at      INTEGER NOT NULL
);
