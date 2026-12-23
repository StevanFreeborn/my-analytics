CREATE TABLE IF NOT EXISTS pageviews (
  id TEXT PRIMARY KEY,
  site_id TEXT NOT NULL DEFAULT 'default',
  url TEXT NOT NULL,
  path TEXT NOT NULL,
  referrer TEXT,
  utm_source TEXT,
  utm_medium TEXT,
  utm_campaign TEXT,
  utm_content TEXT,
  utm_term TEXT,
  user_agent TEXT,
  device_type TEXT,
  browser TEXT,
  os TEXT,
  country TEXT,
  timezone TEXT,
  screen_width INTEGER,
  screen_height INTEGER,
  is_unique_visitor INTEGER NOT NULL DEFAULT 0,
  duration_ms INTEGER,
  scroll_depth INTEGER,
  timestamp TEXT NOT NULL,
  exit_page INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS events (
  id TEXT PRIMARY KEY,
  site_id TEXT NOT NULL DEFAULT 'default',
  event_name TEXT NOT NULL,
  url TEXT NOT NULL,
  path TEXT NOT NULL,
  referrer TEXT,
  metadata TEXT,
  timestamp TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_pageviews_site_timestamp
  ON pageviews (site_id, timestamp);

CREATE INDEX IF NOT EXISTS idx_pageviews_path
  ON pageviews (site_id, path, timestamp);

CREATE INDEX IF NOT EXISTS idx_pageviews_referrer
  ON pageviews (site_id, referrer, timestamp);

CREATE INDEX IF NOT EXISTS idx_pageviews_country
  ON pageviews (site_id, country, timestamp);

CREATE INDEX IF NOT EXISTS idx_pageviews_device
  ON pageviews (site_id, device_type, timestamp);

CREATE INDEX IF NOT EXISTS idx_pageviews_utm_source
  ON pageviews (site_id, utm_source, timestamp);

CREATE INDEX IF NOT EXISTS idx_events_site_timestamp
  ON events (site_id, timestamp);

CREATE INDEX IF NOT EXISTS idx_events_name
  ON events (site_id, event_name, timestamp);
