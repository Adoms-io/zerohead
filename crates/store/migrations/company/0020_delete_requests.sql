-- Managers (plan/23): the agent an approval of kind `delete_agent` asks to delete for good, as
-- JSON (`DeleteRequest`: its id, and its name and role when asked).
ALTER TABLE approvals ADD COLUMN delete_agent TEXT;
