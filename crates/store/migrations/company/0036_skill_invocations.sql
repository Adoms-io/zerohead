ALTER TABLE tasks ADD COLUMN invoked_skill_path TEXT;
ALTER TABLE tasks ADD COLUMN invocation_json TEXT;
ALTER TABLE task_comments ADD COLUMN invocation_json TEXT;
