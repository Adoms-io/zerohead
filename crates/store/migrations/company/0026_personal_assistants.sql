ALTER TABLE tasks ADD COLUMN last_message_at INTEGER;
ALTER TABLE tasks ADD COLUMN promoted_from_task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL;

UPDATE tasks SET last_message_at = updated_at WHERE last_message_at IS NULL;

CREATE INDEX idx_tasks_chat
    ON tasks (assignee_agent_id, status, last_message_at DESC)
    WHERE kind = 'chat';
