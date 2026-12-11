ALTER TABLE agents ADD COLUMN fallback_chain TEXT NOT NULL DEFAULT '[]';
ALTER TABLE agents ADD COLUMN fallback_mode TEXT CHECK (fallback_mode IN ('inherit', 'custom', 'off'));

ALTER TABLE company_settings ADD COLUMN default_fallback_chain TEXT NOT NULL DEFAULT '[]';

ALTER TABLE runs ADD COLUMN effective_adapter TEXT;
ALTER TABLE runs ADD COLUMN effective_model TEXT;
ALTER TABLE runs ADD COLUMN effective_effort TEXT;
ALTER TABLE runs ADD COLUMN fallback_reason TEXT CHECK (fallback_reason IN ('usage_window', 'auth_expired', 'quota_overloaded'));
ALTER TABLE runs ADD COLUMN fallback_index INTEGER;

ALTER TABLE wakeups ADD COLUMN attempted_fallbacks TEXT NOT NULL DEFAULT '[]';
