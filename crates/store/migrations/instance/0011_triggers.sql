-- Composio triggers (plan/11 §6): whether events reach this computer, the webhook subscription
-- at Composio and its signing secret, sealed with `<data dir>/connector.key` bound to
-- ["instance", "composio_webhook_secret"]. Nothing here is ever sent to a client.
ALTER TABLE composio_config ADD COLUMN triggers_on INTEGER NOT NULL DEFAULT 0;
ALTER TABLE composio_config ADD COLUMN triggers_since INTEGER;
ALTER TABLE composio_config ADD COLUMN webhook_subscription_id TEXT;
ALTER TABLE composio_config ADD COLUMN webhook_secret_sealed TEXT;
