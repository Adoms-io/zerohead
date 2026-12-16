-- Full sub-agent control (plan/49): the owner can give managing agents the run, budget,
-- connector-grant, reparent and run tools for the agents strictly below them.
ALTER TABLE company_settings ADD COLUMN agents_full_subagent_control INTEGER NOT NULL DEFAULT 0
    CHECK (agents_full_subagent_control IN (0, 1));

-- NULL follows the company setting; 0 turns it off for this agent; 1 turns it on.
ALTER TABLE agents ADD COLUMN full_subagent_control INTEGER
    CHECK (full_subagent_control IS NULL OR full_subagent_control IN (0, 1));