-- Every agent can use every enabled connector by default (the owner, 2026-12-10).
ALTER TABLE company_settings ADD COLUMN agents_use_all_connectors INTEGER NOT NULL DEFAULT 1
    CHECK (agents_use_all_connectors IN (0, 1));

-- NULL follows the company setting; 0 turns it off for this agent; 1 turns it on.
ALTER TABLE agents ADD COLUMN use_all_connectors INTEGER
    CHECK (use_all_connectors IS NULL OR use_all_connectors IN (0, 1));
