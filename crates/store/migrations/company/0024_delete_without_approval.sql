-- Managers may delete agents below them without the owner's approval: off by default.
ALTER TABLE company_settings ADD COLUMN agents_delete_without_approval INTEGER NOT NULL DEFAULT 0
    CHECK (agents_delete_without_approval IN (0, 1));
