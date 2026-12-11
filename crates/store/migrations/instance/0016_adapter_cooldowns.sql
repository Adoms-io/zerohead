CREATE TABLE adapter_cooldowns (
    adapter    TEXT    NOT NULL,
    model_key  TEXT    NOT NULL,
    reason     TEXT    NOT NULL CHECK (reason IN ('auth_expired', 'quota_overloaded')),
    detail     TEXT    NOT NULL DEFAULT '',
    until_at   INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (adapter, model_key, reason)
);
