-- Shared install-level voice transcription configuration (API level 53).
-- `api_key_sealed` is encrypted with `<data dir>/connector.key` bound to
-- `["instance", "voice", "transcription_key"]`.
-- `provider` intentionally omits a SQL CHECK constraint so future providers can
-- be added in Rust without recreating the table.
CREATE TABLE voice_config (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    mode            TEXT NOT NULL DEFAULT 'off' CHECK (mode IN ('off', 'local', 'api')),
    provider        TEXT NOT NULL DEFAULT 'openai_compatible',
    whisper_path    TEXT,
    api_url         TEXT,
    api_key_sealed  TEXT,
    updated_at      INTEGER NOT NULL
);
