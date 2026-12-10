-- Agents may hire without the owner's approval (the owner, 2026-12-10): off by default.
ALTER TABLE company_settings ADD COLUMN agents_hire_without_approval INTEGER NOT NULL DEFAULT 0
    CHECK (agents_hire_without_approval IN (0, 1));
