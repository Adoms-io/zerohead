CREATE TABLE attachments (
    id          TEXT PRIMARY KEY,
    task_id     TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    run_id      TEXT REFERENCES runs(id) ON DELETE SET NULL,
    comment_id  TEXT REFERENCES task_comments(id) ON DELETE SET NULL,
    agent_id    TEXT REFERENCES agents(id) ON DELETE SET NULL,
    kind        TEXT NOT NULL CHECK (kind IN ('image', 'video', 'link')),
    title       TEXT NOT NULL,
    caption     TEXT,
    mime_type   TEXT,
    file_name   TEXT,
    bytes       INTEGER,
    sha256      TEXT,
    url         TEXT,
    created_at  INTEGER NOT NULL,
    CHECK (
        (kind = 'link' AND url IS NOT NULL AND file_name IS NULL AND mime_type IS NULL AND bytes IS NULL)
        OR
        (kind IN ('image', 'video') AND url IS NULL AND file_name IS NOT NULL AND mime_type IS NOT NULL AND bytes > 0)
    )
);

CREATE INDEX idx_attachments_task
    ON attachments (task_id, created_at ASC, id ASC);

CREATE INDEX idx_attachments_run
    ON attachments (run_id, created_at ASC, id ASC)
    WHERE run_id IS NOT NULL;

CREATE INDEX idx_attachments_comment
    ON attachments (comment_id, created_at ASC, id ASC)
    WHERE comment_id IS NOT NULL;
