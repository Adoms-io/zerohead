-- Plan 29: the owner's Inbox, employee report-up tracking, and routine notification mode.

ALTER TABLE routines ADD COLUMN notify TEXT NOT NULL DEFAULT 'each_time';

CREATE TABLE inbox_items (
    id           TEXT PRIMARY KEY,
    cause_key    TEXT UNIQUE,
    kind         TEXT NOT NULL,
    source       TEXT NOT NULL,
    title        TEXT NOT NULL,
    body         TEXT NOT NULL DEFAULT '',
    options_json TEXT NOT NULL DEFAULT '[]',
    agent_id     TEXT REFERENCES agents(id) ON DELETE SET NULL,
    task_id      TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    run_id       TEXT REFERENCES runs(id) ON DELETE SET NULL,
    routine_id   TEXT REFERENCES routines(id) ON DELETE SET NULL,
    approval_id  TEXT REFERENCES approvals(id) ON DELETE SET NULL,
    connector_id TEXT REFERENCES connectors(id) ON DELETE SET NULL,
    read_at      INTEGER,
    done_at      INTEGER,
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL
);

CREATE INDEX idx_inbox_items_open ON inbox_items (done_at, read_at, updated_at DESC);
CREATE INDEX idx_inbox_items_agent ON inbox_items (agent_id, source, read_at, done_at);
CREATE INDEX idx_inbox_items_task ON inbox_items (task_id);
CREATE INDEX idx_inbox_items_run ON inbox_items (run_id);

CREATE TABLE agent_reports (
    id              TEXT PRIMARY KEY,
    from_agent_id   TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    to_agent_id     TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    source_task_id  TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    manager_task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    kind            TEXT NOT NULL,
    wait_blocked    INTEGER NOT NULL DEFAULT 0,
    answered_at     INTEGER,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

CREATE INDEX idx_agent_reports_open ON agent_reports (from_agent_id, to_agent_id, answered_at);
CREATE INDEX idx_agent_reports_manager_task ON agent_reports (manager_task_id);
