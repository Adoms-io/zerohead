-- Company database: one file per company, so no table has a company ID column.

CREATE TABLE projects (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    path        TEXT NOT NULL,
    environment TEXT NOT NULL DEFAULT 'local',
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
);

CREATE TABLE agents (
    id                   TEXT PRIMARY KEY,
    name                 TEXT NOT NULL,
    title                TEXT NOT NULL,
    reports_to           TEXT REFERENCES agents (id),
    adapter              TEXT NOT NULL,
    adapter_config       TEXT NOT NULL DEFAULT '{}',
    status               TEXT NOT NULL DEFAULT 'active',
    heartbeat_interval_s INTEGER,
    instructions         TEXT NOT NULL DEFAULT '',
    created_at           INTEGER NOT NULL,
    updated_at           INTEGER NOT NULL
);

CREATE TABLE tasks (
    id                TEXT PRIMARY KEY,
    number            INTEGER NOT NULL UNIQUE,
    title             TEXT NOT NULL,
    description       TEXT NOT NULL DEFAULT '',
    status            TEXT NOT NULL,
    kind              TEXT NOT NULL,
    priority          TEXT NOT NULL,
    project_id        TEXT REFERENCES projects (id),
    assignee_agent_id TEXT REFERENCES agents (id),
    parent_task_id    TEXT REFERENCES tasks (id),
    created_by        TEXT NOT NULL,
    checkout_run_id   TEXT,
    status_version    INTEGER NOT NULL DEFAULT 0,
    created_at        INTEGER NOT NULL,
    updated_at        INTEGER NOT NULL
);
CREATE INDEX tasks_assignee ON tasks (assignee_agent_id);

CREATE TABLE task_blockers (
    task_id            TEXT NOT NULL REFERENCES tasks (id),
    blocked_by_task_id TEXT NOT NULL REFERENCES tasks (id),
    created_at         INTEGER NOT NULL,
    PRIMARY KEY (task_id, blocked_by_task_id)
);

CREATE TABLE task_comments (
    id         TEXT PRIMARY KEY,
    task_id    TEXT NOT NULL REFERENCES tasks (id),
    author     TEXT NOT NULL,
    body       TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX task_comments_task ON task_comments (task_id);

CREATE TABLE wakeups (
    id         TEXT PRIMARY KEY,
    agent_id   TEXT NOT NULL REFERENCES agents (id),
    task_id    TEXT REFERENCES tasks (id),
    reason     TEXT NOT NULL,
    status     TEXT NOT NULL DEFAULT 'pending',
    run_id     TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
-- Pending wakeups for the same agent and task collapse into one.
CREATE UNIQUE INDEX wakeups_one_pending ON wakeups (agent_id, COALESCE(task_id, ''))
    WHERE status = 'pending';

CREATE TABLE runs (
    id            TEXT PRIMARY KEY,
    agent_id      TEXT NOT NULL REFERENCES agents (id),
    task_id       TEXT REFERENCES tasks (id),
    status        TEXT NOT NULL,
    started_at    INTEGER,
    finished_at   INTEGER,
    exit_code     INTEGER,
    error         TEXT,
    session_id    TEXT,
    result_text   TEXT,
    input_tokens  INTEGER,
    output_tokens INTEGER,
    cost_e7       INTEGER,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL
);
CREATE INDEX runs_agent ON runs (agent_id, created_at);

CREATE TABLE activity (
    id          TEXT PRIMARY KEY,
    actor       TEXT NOT NULL,
    action      TEXT NOT NULL,
    entity_type TEXT NOT NULL,
    entity_id   TEXT NOT NULL,
    details     TEXT NOT NULL DEFAULT '{}',
    created_at  INTEGER NOT NULL
);
