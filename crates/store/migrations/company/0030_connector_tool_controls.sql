-- Per-tool disable list on each connector (empty = all tools enabled by default).
ALTER TABLE connectors
    ADD COLUMN disabled_tools_json TEXT NOT NULL DEFAULT '[]';

-- Company-wide switch for granular per-agent / per-tool connector access (off by default).
ALTER TABLE company_settings
    ADD COLUMN granular_connector_access INTEGER NOT NULL DEFAULT 0
    CHECK (granular_connector_access IN (0, 1));

-- Preserve existing granular restrictions for companies that already customized access
-- prior to API level 41 so upgrading never silently widens access.
UPDATE company_settings
SET granular_connector_access = 1
WHERE agents_use_all_connectors = 0
   OR EXISTS (SELECT 1 FROM connector_grants)
   OR EXISTS (SELECT 1 FROM agents WHERE use_all_connectors IS NOT NULL);
