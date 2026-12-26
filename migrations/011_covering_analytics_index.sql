CREATE INDEX IF NOT EXISTS idx_pageviews_analytics_covering ON pageviews(
  site_id,
  timestamp,
  visitor_day_hash,
  is_unique_visitor,
  id,
  path,
  referrer,
  country,
  device_type,
  browser,
  os,
  utm_source,
  duration_ms,
  scroll_depth
);
