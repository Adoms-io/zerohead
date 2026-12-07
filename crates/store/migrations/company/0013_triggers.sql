-- Composio triggers (plan/11 §6, milestones 5-6): a trigger instance at Composio plus the
-- owner's rule for its events, and every event it recorded.

CREATE TABLE triggers (
    id                   TEXT PRIMARY KEY,
    connector_id         TEXT NOT NULL REFERENCES connectors (id) ON DELETE CASCADE,
    slug                 TEXT NOT NULL,
    name                 TEXT NOT NULL,
    -- Composio's id of the trigger instance; events name it in `metadata.trigger_id`.
    composio_trigger_id  TEXT NOT NULL UNIQUE,
    config               TEXT NOT NULL DEFAULT '{}',
    rule                 TEXT NOT NULL DEFAULT 'record' CHECK (rule IN ('record', 'create_task')),
    agent_id             TEXT REFERENCES agents (id),
    template             TEXT,
    -- Never past 60 a day (plan/11 §6); the hour cap is held to the same ceiling.
    per_hour             INTEGER NOT NULL DEFAULT 6 CHECK (per_hour BETWEEN 0 AND 60),
    per_day              INTEGER NOT NULL DEFAULT 30 CHECK (per_day BETWEEN 0 AND 60),
    resume               TEXT NOT NULL DEFAULT 'owner' CHECK (resume IN ('owner', 'auto')),
    paused               INTEGER NOT NULL DEFAULT 0,
    held_cap             TEXT CHECK (held_cap IS NULL OR held_cap IN ('hour', 'day')),
    held_at              INTEGER,
    -- Tasks made before the owner last let it go again do not count toward its caps.
    released_at          INTEGER,
    open_task_id         TEXT REFERENCES tasks (id),
    last_event_at        INTEGER,
    created_at           INTEGER NOT NULL,
    updated_at           INTEGER NOT NULL
);

CREATE TABLE trigger_events (
    id          TEXT PRIMARY KEY,
    trigger_id  TEXT REFERENCES triggers (id) ON DELETE SET NULL,
    -- Each event is handled once (plan/11 §6); rows are kept 30 days, past the 7 days of the rule.
    webhook_id  TEXT NOT NULL UNIQUE,
    event_type  TEXT NOT NULL,
    received_at INTEGER NOT NULL,
    handled_at  INTEGER NOT NULL,
    summary     TEXT NOT NULL,
    outcome     TEXT NOT NULL CHECK (outcome IN
        ('recorded', 'added_to_task', 'created_task', 'held_by_cap', 'own_action', 'not_handled')),
    task_id     TEXT REFERENCES tasks (id),
    detail      TEXT,
    payload     TEXT NOT NULL
);

CREATE INDEX trigger_events_by_trigger ON trigger_events (trigger_id, handled_at);
CREATE INDEX trigger_events_by_time ON trigger_events (handled_at);
