CREATE TABLE personal_skill_sources (
    id              TEXT PRIMARY KEY,
    slug            TEXT NOT NULL UNIQUE,
    name            TEXT NOT NULL,
    path            TEXT NOT NULL,
    last_synced_at  INTEGER,
    last_error      TEXT,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

CREATE TABLE personal_skill_uses (
    id              TEXT PRIMARY KEY,
    skill_path      TEXT NOT NULL,
    chat_id         TEXT,
    message_id      TEXT,
    created_at      INTEGER NOT NULL
);

CREATE INDEX idx_personal_skill_uses_skill_path ON personal_skill_uses (skill_path);

CREATE TABLE harness_commands (
    harness         TEXT PRIMARY KEY,
    cli_version     TEXT,
    commands_json   TEXT NOT NULL,
    discovered_at   INTEGER NOT NULL
);

ALTER TABLE standalone_chats ADD COLUMN compaction_summary TEXT;
ALTER TABLE standalone_chats ADD COLUMN compacted_up_to_message_id TEXT;
ALTER TABLE standalone_chats ADD COLUMN context_reset_before_message_id TEXT;
ALTER TABLE standalone_chat_messages ADD COLUMN invocation_json TEXT;
