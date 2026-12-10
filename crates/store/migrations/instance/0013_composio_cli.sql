-- Composio through its CLI (plan/28). `calls_via` is `cli` or `key`: which path link,
-- listings and tool calls use. Null keeps the old rule (a stored project key). `cli_email` is
-- who `composio whoami` named. Neither column holds a key.
ALTER TABLE composio_config ADD COLUMN calls_via TEXT;
ALTER TABLE composio_config ADD COLUMN cli_email TEXT;
