-- Plan 33: Company Skills, usage tracking, run feedback, external skill sources, and skill proposal Inbox items.

ALTER TABLE company_settings ADD COLUMN company_skills_need_approval INTEGER NOT NULL DEFAULT 0;

ALTER TABLE inbox_items ADD COLUMN proposal_id TEXT;

CREATE TABLE skill_uses (
    id         TEXT PRIMARY KEY,
    skill_path TEXT NOT NULL,
    run_id     TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    task_id    TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    agent_id   TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    created_at INTEGER NOT NULL,
    UNIQUE(run_id, skill_path)
);

CREATE INDEX idx_skill_uses_path ON skill_uses (skill_path, created_at DESC);
CREATE INDEX idx_skill_uses_run ON skill_uses (run_id);

CREATE TABLE run_feedback (
    id            TEXT PRIMARY KEY,
    run_id        TEXT NOT NULL UNIQUE REFERENCES runs(id) ON DELETE CASCADE,
    task_id       TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    inbox_item_id TEXT REFERENCES inbox_items(id) ON DELETE SET NULL,
    rating        TEXT NOT NULL CHECK (rating IN ('up', 'down')),
    note          TEXT NOT NULL DEFAULT '',
    skill_path    TEXT,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL
);

CREATE INDEX idx_run_feedback_skill ON run_feedback (skill_path, updated_at DESC);
CREATE INDEX idx_run_feedback_task ON run_feedback (task_id);

CREATE TABLE skill_sources (
    id              TEXT PRIMARY KEY,
    slug            TEXT NOT NULL UNIQUE,
    name            TEXT NOT NULL,
    path            TEXT NOT NULL,
    project_id      TEXT REFERENCES projects(id) ON DELETE SET NULL,
    team_id         TEXT REFERENCES teams(id) ON DELETE SET NULL,
    last_synced_at  INTEGER,
    last_error      TEXT,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);
