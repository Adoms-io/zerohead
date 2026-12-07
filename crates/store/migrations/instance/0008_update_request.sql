-- A request for an update made by `zerohead update` while the service runs (plan/10 §6): the
-- server takes it (sets it NULL) and follows `phase`. NULL is no request.
ALTER TABLE update_state ADD COLUMN requested_at INTEGER;
