-- Install-level subscription usage and the devices that receive Web Push.
-- Usage belongs to the owner's subscription, not to one company.

CREATE TABLE usage_windows (
    adapter     TEXT NOT NULL,
    label       TEXT NOT NULL,
    used_pct    REAL NOT NULL,
    resets_at   INTEGER,
    observed_at INTEGER NOT NULL,
    PRIMARY KEY (adapter, label)
);

-- The last limit transition per adapter, so a limit or a clear is announced once.
CREATE TABLE usage_limit_state (
    adapter    TEXT PRIMARY KEY,
    limited    INTEGER NOT NULL,
    label      TEXT,
    used_pct   REAL,
    resets_at  INTEGER,
    updated_at INTEGER NOT NULL
);

CREATE TABLE push_subscriptions (
    id         TEXT PRIMARY KEY,
    device_id  TEXT NOT NULL REFERENCES devices (id) ON DELETE CASCADE,
    endpoint   TEXT NOT NULL UNIQUE,
    p256dh     TEXT NOT NULL,
    auth       TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
