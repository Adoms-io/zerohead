-- Per-task Git worktrees and optional execution sandboxes (plan/34).
-- Existing projects migrate with workspace_mode = 'in_place' so existing setups stay unchanged.
ALTER TABLE projects ADD COLUMN workspace_mode TEXT NOT NULL DEFAULT 'in_place';
ALTER TABLE projects ADD COLUMN base_branch TEXT;
ALTER TABLE projects ADD COLUMN environment_config TEXT;

ALTER TABLE agents ADD COLUMN workspace_mode TEXT;
ALTER TABLE tasks ADD COLUMN workspace_mode TEXT;

ALTER TABLE runs ADD COLUMN worktree_branch TEXT;
ALTER TABLE runs ADD COLUMN runtime_kind TEXT NOT NULL DEFAULT 'local';
ALTER TABLE runs ADD COLUMN runtime_handle TEXT;

ALTER TABLE company_settings ADD COLUMN default_workspace_mode TEXT NOT NULL DEFAULT 'worktree';
ALTER TABLE company_settings ADD COLUMN low_trust_requires_sandbox INTEGER NOT NULL DEFAULT 0
    CHECK (low_trust_requires_sandbox IN (0, 1));

CREATE TABLE task_worktrees (
    task_id           TEXT PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
    project_id        TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    path              TEXT NOT NULL,
    branch            TEXT NOT NULL,
    base_branch       TEXT NOT NULL,
    base_commit       TEXT NOT NULL,
    status            TEXT NOT NULL DEFAULT 'active',
    pr_url            TEXT,
    created_at        INTEGER NOT NULL,
    updated_at        INTEGER NOT NULL,
    cleaned_at        INTEGER,
    stale_notified_at INTEGER
);

CREATE INDEX idx_task_worktrees_project_status ON task_worktrees (project_id, status);
CREATE INDEX idx_task_worktrees_status_updated ON task_worktrees (status, updated_at);
