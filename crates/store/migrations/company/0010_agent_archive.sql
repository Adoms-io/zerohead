-- Archiving and deleting an agent (plan/12). An archived agent starts nothing and is deleted for
-- good 30 days later; a deleted agent's row stays so past runs, costs and activity keep its name.

ALTER TABLE agents ADD COLUMN archived_at INTEGER;
ALTER TABLE agents ADD COLUMN deleted_at INTEGER;
