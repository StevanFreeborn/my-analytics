ALTER TABLE pageviews ADD COLUMN visitor_day_hash TEXT;
CREATE INDEX IF NOT EXISTS idx_pageviews_site_hash_ts ON pageviews(site_id, visitor_day_hash, timestamp);
