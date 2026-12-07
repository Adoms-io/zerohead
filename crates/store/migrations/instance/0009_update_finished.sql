-- When the update the words in `result` are about ended (ms): it finished, went back or did not
-- finish (plan/10 M7). NULL for any other result, and for an update an older zerohead recorded.
ALTER TABLE update_state ADD COLUMN finished_at INTEGER;
