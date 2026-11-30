-- When the owner first opened a finished run. A failed run needs the owner until this is set.
ALTER TABLE runs ADD COLUMN seen_at INTEGER;
-- Runs from before this column exist are all counted as seen, so upgrading raises no old failures.
UPDATE runs SET seen_at = COALESCE(finished_at, updated_at) WHERE status NOT IN ('queued', 'running');
