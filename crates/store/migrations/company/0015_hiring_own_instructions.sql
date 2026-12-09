-- Hiring and own instructions (plan/21).

-- The agent an approval of kind `hire_agent` asks to hire, as JSON (`HireRequest`), and the
-- agent made from it once approved.
ALTER TABLE approvals ADD COLUMN hire TEXT;

CREATE INDEX approvals_kind_agent ON approvals (kind, agent_id, status);

-- Whether this agent may change its own instructions in any run: 1 or 0 for this agent, NULL
-- to follow the company's setting.
ALTER TABLE agents ADD COLUMN can_edit_own_instructions INTEGER
    CHECK (can_edit_own_instructions IS NULL OR can_edit_own_instructions IN (0, 1));

-- The company's own settings: one row.
CREATE TABLE company_settings (
    id                           INTEGER PRIMARY KEY CHECK (id = 1),
    agents_edit_own_instructions INTEGER NOT NULL DEFAULT 0
        CHECK (agents_edit_own_instructions IN (0, 1)),
    updated_at                   INTEGER
);

INSERT INTO company_settings (id) VALUES (1);
