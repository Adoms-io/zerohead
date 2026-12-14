-- Daily aggregate counts of release binary downloads served by /download/releases/*.
-- Stores no IP addresses, user IDs, or cookies — only integer counters grouped by UTC day,
-- kind ('install' or 'update'), release version, platform, and ISO-3166-1 alpha-2 country code.
CREATE TABLE IF NOT EXISTS download_daily (
  day TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('install', 'update')),
  version TEXT NOT NULL,
  platform TEXT NOT NULL,
  country TEXT NOT NULL,
  count INTEGER NOT NULL DEFAULT 0 CHECK (count >= 0),
  PRIMARY KEY (day, kind, version, platform, country)
);

CREATE INDEX IF NOT EXISTS idx_download_daily_day ON download_daily (day);
CREATE INDEX IF NOT EXISTS idx_download_daily_country ON download_daily (country);
CREATE INDEX IF NOT EXISTS idx_download_daily_platform ON download_daily (platform);
CREATE INDEX IF NOT EXISTS idx_download_daily_version ON download_daily (version);
