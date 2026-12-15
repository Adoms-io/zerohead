ALTER TABLE tasks ADD COLUMN model_override TEXT;
ALTER TABLE tasks ADD COLUMN effort_override TEXT;
ALTER TABLE tasks ADD COLUMN model_override_set_by TEXT;

ALTER TABLE runs ADD COLUMN model_source TEXT
    CHECK (model_source IS NULL OR model_source IN ('agent_default', 'task_override', 'fallback'));