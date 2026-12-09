-- The next run's prompt reads the last run on its task (`last_run_with_result`).
CREATE INDEX runs_task ON runs (task_id, id);
