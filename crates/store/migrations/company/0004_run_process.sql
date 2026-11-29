-- The agent process for a run, so a restart can kill what a crash left behind.
-- The start time is decimal text: it does not fit in a SQLite integer.
ALTER TABLE runs ADD COLUMN pid INTEGER;
ALTER TABLE runs ADD COLUMN process_started_at TEXT;
