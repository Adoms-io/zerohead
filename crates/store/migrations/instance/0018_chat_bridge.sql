-- Chat-app bridge (`plan/35`, API level 39): Telegram, Slack, WhatsApp.
-- All bridge state belongs to the install because one bot serves every company.

CREATE TABLE chat_bridges (
    platform             TEXT PRIMARY KEY,
    enabled              INTEGER NOT NULL DEFAULT 1,
    config_json          TEXT NOT NULL DEFAULT '{}',
    secrets_sealed       TEXT,
    bot_label            TEXT,
    paired_chat_id       TEXT,
    paired_user_id       TEXT,
    paired_label         TEXT,
    paired_at            INTEGER,
    pair_code_hash       TEXT,
    pair_code_expires_at INTEGER,
    cursor               TEXT,
    hook_url             TEXT,
    voice_api_key_sealed TEXT,
    last_connected_at    INTEGER,
    last_error           TEXT,
    updated_at           INTEGER NOT NULL
);

CREATE TABLE chat_deliveries (
    id                  TEXT PRIMARY KEY,
    platform            TEXT NOT NULL,
    company_id          TEXT NOT NULL,
    inbox_item_id       TEXT,
    task_id             TEXT,
    approval_id         TEXT,
    kind                TEXT NOT NULL,
    external_chat_id    TEXT NOT NULL,
    external_message_id TEXT NOT NULL,
    text_snapshot       TEXT NOT NULL DEFAULT '',
    resolved_at         INTEGER,
    created_at          INTEGER NOT NULL
);

CREATE INDEX idx_chat_deliveries_message
    ON chat_deliveries (platform, external_message_id);

CREATE INDEX idx_chat_deliveries_inbox
    ON chat_deliveries (platform, company_id, inbox_item_id);

CREATE INDEX idx_chat_deliveries_approval
    ON chat_deliveries (platform, company_id, approval_id);

CREATE TABLE chat_callbacks (
    token        TEXT PRIMARY KEY,
    platform     TEXT NOT NULL,
    company_id   TEXT NOT NULL,
    action_kind  TEXT NOT NULL,
    target_id    TEXT NOT NULL,
    payload_json TEXT NOT NULL DEFAULT '{}',
    expires_at   INTEGER NOT NULL,
    consumed_at  INTEGER,
    created_at   INTEGER NOT NULL
);

CREATE INDEX idx_chat_callbacks_expires
    ON chat_callbacks (expires_at);

CREATE TABLE chat_rate_limits (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    platform   TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE INDEX idx_chat_rate_limits_window
    ON chat_rate_limits (platform, created_at);

CREATE TABLE chat_inbound_seen (
    platform          TEXT NOT NULL,
    external_event_id TEXT NOT NULL,
    created_at        INTEGER NOT NULL,
    PRIMARY KEY (platform, external_event_id)
);

CREATE INDEX idx_chat_inbound_seen_created
    ON chat_inbound_seen (created_at);
