-- Standalone continuous chats owned by the install (plan/42, API level 42).

CREATE TABLE standalone_chats (
    id                 TEXT PRIMARY KEY,
    title              TEXT NOT NULL,
    adapter            TEXT NOT NULL,
    model              TEXT,
    effort             TEXT,
    company_id         TEXT REFERENCES companies(id) ON DELETE SET NULL,
    harness_session_id TEXT,
    archived_at        INTEGER,
    created_at         INTEGER NOT NULL,
    updated_at         INTEGER NOT NULL,
    last_message_at    INTEGER NOT NULL
);

CREATE INDEX idx_standalone_chats_recent
    ON standalone_chats (archived_at, last_message_at DESC, id DESC);

CREATE INDEX idx_standalone_chats_company
    ON standalone_chats (company_id)
    WHERE company_id IS NOT NULL;

CREATE TABLE standalone_chat_messages (
    id            TEXT PRIMARY KEY,
    chat_id       TEXT NOT NULL REFERENCES standalone_chats(id) ON DELETE CASCADE,
    role          TEXT NOT NULL CHECK (role IN ('user', 'assistant')),
    content       TEXT NOT NULL,
    status        TEXT NOT NULL CHECK (status IN ('complete', 'running', 'failed', 'cancelled')),
    error         TEXT,
    adapter       TEXT,
    model         TEXT,
    effort        TEXT,
    input_tokens  INTEGER,
    output_tokens INTEGER,
    cost_e7       INTEGER,
    created_at    INTEGER NOT NULL,
    finished_at   INTEGER
);

CREATE INDEX idx_standalone_chat_messages_chat
    ON standalone_chat_messages (chat_id, created_at ASC, id ASC);

-- Enforces at most one in-flight assistant turn per chat at the database level.
CREATE UNIQUE INDEX idx_standalone_chat_one_running
    ON standalone_chat_messages (chat_id)
    WHERE role = 'assistant' AND status = 'running';

-- Deleting a company detaches attached chats and wipes their harness_session_id
-- so the next turn starts cleanly with zero leaked company context. Chats are never deleted.
CREATE TRIGGER trg_standalone_chats_detach_on_company_delete
BEFORE DELETE ON companies
BEGIN
    UPDATE standalone_chats
       SET company_id = NULL,
           harness_session_id = NULL,
           updated_at = CAST(strftime('%s', 'now') AS INTEGER) * 1000
     WHERE company_id = OLD.id;
END;
