-- Routines (plan/20): work an agent is given at set clock times, and the link from a task to the
-- routine that made it.

CREATE TABLE routines (
    id            TEXT PRIMARY KEY,
    title         TEXT NOT NULL CHECK (length(title) BETWEEN 1 AND 200),
    instructions  TEXT NOT NULL DEFAULT '',
    agent_id      TEXT NOT NULL REFERENCES agents (id),
    kind          TEXT NOT NULL CHECK (kind IN ('daily', 'weekdays', 'every_hours')),
    -- Minutes after midnight in `time_zone`, for `daily` and `weekdays`.
    at_minute     INTEGER CHECK (at_minute IS NULL OR at_minute BETWEEN 0 AND 1439),
    -- Bit 0 is Monday, for `weekdays`.
    days          INTEGER CHECK (days IS NULL OR days BETWEEN 1 AND 127),
    every_hours   INTEGER CHECK (every_hours IS NULL OR every_hours BETWEEN 1 AND 24),
    time_zone     TEXT NOT NULL,
    -- `every_hours` counts from here: when the schedule was saved.
    anchor_at     INTEGER NOT NULL,
    paused        INTEGER NOT NULL DEFAULT 0,
    -- Unset while paused.
    next_due_at   INTEGER,
    last_outcome  TEXT CHECK (last_outcome IS NULL OR last_outcome IN ('created', 'skipped', 'paused')),
    last_note     TEXT,
    last_at       INTEGER,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL,
    CHECK ((kind = 'daily' AND at_minute IS NOT NULL)
        OR (kind = 'weekdays' AND at_minute IS NOT NULL AND days IS NOT NULL)
        OR (kind = 'every_hours' AND every_hours IS NOT NULL))
);

CREATE INDEX routines_due ON routines (paused, next_due_at);

-- The routine that made a task, and the due time it was made for (the time Run now was pressed,
-- for a task made by hand). The one-hour gap and the 24-a-day limit are counted on that time.
ALTER TABLE tasks ADD COLUMN routine_id TEXT REFERENCES routines (id) ON DELETE SET NULL;
ALTER TABLE tasks ADD COLUMN routine_slot_at INTEGER;

CREATE INDEX tasks_by_routine ON tasks (routine_id, routine_slot_at);
