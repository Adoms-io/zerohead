-- Agent onboarding: mark an agent's introduction task and record who last wrote its instructions.

ALTER TABLE agents ADD COLUMN intro_task_id TEXT REFERENCES tasks (id);
ALTER TABLE agents ADD COLUMN instructions_author TEXT;
ALTER TABLE agents ADD COLUMN instructions_updated_at INTEGER;
