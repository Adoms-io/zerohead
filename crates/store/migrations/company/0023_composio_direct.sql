ALTER TABLE company_settings
    ADD COLUMN outside_calls_need_approval INTEGER NOT NULL DEFAULT 1
        CHECK (outside_calls_need_approval IN (0, 1));

ALTER TABLE connectors ADD COLUMN composio_user_id TEXT;
ALTER TABLE connectors
    ADD COLUMN composio_imported INTEGER NOT NULL DEFAULT 0
        CHECK (composio_imported IN (0, 1));

DROP INDEX IF EXISTS connectors_composio_toolkit;
CREATE UNIQUE INDEX connectors_composio_account
    ON connectors (composio_account_id)
    WHERE kind = 'composio' AND composio_account_id IS NOT NULL;
