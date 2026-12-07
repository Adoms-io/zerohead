-- How this install updates itself (plan/10 §6). One row, id 1, made when something is first
-- written; no row reads as "unset": the mode is automatic, nothing was ever checked.
CREATE TABLE update_state (
    id            INTEGER PRIMARY KEY CHECK (id = 1),
    -- 'off', 'notify' or 'auto'. NULL is unset, which reads as automatic.
    mode          TEXT CHECK (mode IN ('off', 'notify', 'auto')),
    -- When the last check ended (ms), and the last time it got a good answer.
    checked_at    INTEGER,
    checked_ok_at INTEGER,
    -- The last check's words ("Up to date.") and, when it got no good answer, its error.
    result        TEXT,
    error         TEXT,
    -- A later signed release found, as a version.
    available     TEXT,
    -- A version not tried again until a later one appears.
    skip          TEXT,
    -- 'idle' only, for now: the server's phases come with the server's side (no CHECK, so they
    -- need no table rebuild).
    phase         TEXT NOT NULL DEFAULT 'idle'
);
