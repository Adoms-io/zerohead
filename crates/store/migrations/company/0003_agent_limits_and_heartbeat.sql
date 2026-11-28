ALTER TABLE agents ADD COLUMN limited_until INTEGER;
ALTER TABLE agents ADD COLUMN heartbeat_set_at INTEGER NOT NULL DEFAULT 0;
UPDATE agents SET heartbeat_set_at = created_at;
