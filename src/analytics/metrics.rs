use chrono::{Duration, Utc};
use serde::Serialize;
use sqlx::{QueryBuilder, Sqlite, SqlitePool};

#[derive(Debug, Clone)]
pub struct QueryFilter {
  pub site_id: String,
  pub start: String,
  pub end: String,
  pub hourly: bool,
  pub path: Option<String>,
  pub referrer: Option<String>,
  pub country: Option<String>,
  pub device: Option<String>,
  pub utm_source: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CoreMetrics {
  pub visitors: i64,
  pub pageviews: i64,
  pub avg_duration_sec: i64,
  pub avg_scroll_depth: i64,
  pub bounce_rate: f64,
  pub active_visitors: i64,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct TimeseriesPoint {
  pub date: String,
  pub visitors: i64,
  pub pageviews: i64,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct BreakdownRow {
  pub label: String,
  pub count: i64,
  pub visitors: i64,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct EventRow {
  pub event_name: String,
  pub count: i64,
}

pub(crate) fn push_pageview_where<'a>(qb: &mut QueryBuilder<'a, Sqlite>, filter: &'a QueryFilter) {
  qb.push(" WHERE site_id = ")
    .push_bind(&filter.site_id)
    .push(" AND timestamp >= ")
    .push_bind(&filter.start)
    .push(" AND timestamp <= ")
    .push_bind(&filter.end);

  if let Some(ref p) = filter.path {
    qb.push(" AND path = ").push_bind(p);
  }
  if let Some(ref r) = filter.referrer {
    qb.push(" AND referrer = ").push_bind(r);
  }
  if let Some(ref c) = filter.country {
    qb.push(" AND country = ").push_bind(c);
  }
  if let Some(ref d) = filter.device {
    qb.push(" AND device_type = ").push_bind(d);
  }
  if let Some(ref u) = filter.utm_source {
    qb.push(" AND utm_source = ").push_bind(u);
  }
}

#[derive(Debug, Clone, Serialize)]
pub struct DashboardData {
  pub metrics: CoreMetrics,
  pub timeseries: Vec<TimeseriesPoint>,
  pub pages: Vec<BreakdownRow>,
  pub referrers: Vec<BreakdownRow>,
  pub countries: Vec<BreakdownRow>,
  pub devices: Vec<BreakdownRow>,
  pub browsers: Vec<BreakdownRow>,
  pub os_list: Vec<BreakdownRow>,
  pub utm: Vec<BreakdownRow>,
  pub events: Vec<EventRow>,
}

pub struct DashboardCache {
  ttl: std::time::Duration,
  max_entries: usize,
  entries: std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, DashboardData)>>,
}

impl DashboardCache {
  pub fn new(ttl: std::time::Duration, max_entries: usize) -> Self {
    Self {
      ttl,
      max_entries,
      entries: std::sync::Mutex::new(std::collections::HashMap::new()),
    }
  }

  pub fn get(&self, key: &str) -> Option<DashboardData> {
    let now = std::time::Instant::now();
    let guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
    guard
      .get(key)
      .filter(|(exp, _)| *exp > now)
      .map(|(_, data)| data.clone())
  }

  pub fn insert(&self, key: String, data: DashboardData) {
    let now = std::time::Instant::now();
    let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() >= self.max_entries {
      guard.retain(|_, (exp, _)| *exp > now);
    }
    if guard.len() < self.max_entries {
      guard.insert(key, (now + self.ttl, data));
    }
  }
}

pub async fn load_dashboard(
  pool: &SqlitePool,
  filter: &QueryFilter,
) -> Result<DashboardData, sqlx::Error> {
  let (metrics, timeseries, pages, referrers, countries, devices, browsers, os_list, utm, events) =
    tokio::try_join!(
      get_core_metrics(pool, filter),
      get_timeseries(pool, filter),
      get_top_pages(pool, filter),
      get_top_referrers(pool, filter),
      get_country_breakdown(pool, filter),
      get_device_breakdown(pool, filter),
      get_browser_breakdown(pool, filter),
      get_os_breakdown(pool, filter),
      get_utm_breakdown(pool, filter),
      get_top_events(pool, filter),
    )?;

  Ok(DashboardData {
    metrics,
    timeseries,
    pages,
    referrers,
    countries,
    devices,
    browsers,
    os_list,
    utm,
    events,
  })
}

const VISITOR_KEY_SQL: &str =
  "COALESCE(visitor_day_hash, CASE WHEN is_unique_visitor = 1 THEN id ELSE NULL END)";

pub async fn get_core_metrics(
  pool: &SqlitePool,
  filter: &QueryFilter,
) -> Result<CoreMetrics, sqlx::Error> {
  let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(format!(
    "SELECT \
       COUNT(*) AS pageviews, \
       COUNT(DISTINCT {VISITOR_KEY_SQL}) AS visitors, \
       COUNT(DISTINCT visitor_day_hash) AS hashed_visitors, \
       COALESCE(CAST(AVG(duration_ms) / 1000.0 AS INTEGER), 0) AS avg_duration_sec, \
       COALESCE(CAST(AVG(scroll_depth) AS INTEGER), 0) AS avg_scroll_depth \
     FROM pageviews"
  ));
  push_pageview_where(&mut qb, filter);

  let (pageviews, visitors, hashed_visitors, avg_duration_sec, avg_scroll_depth): (
    i64,
    i64,
    i64,
    i64,
    i64,
  ) = qb.build_query_as().fetch_one(pool).await?;

  let mut bounce_qb: QueryBuilder<Sqlite> = QueryBuilder::new(
    "SELECT COUNT(*) FROM ( \
       SELECT visitor_day_hash \
       FROM pageviews",
  );
  push_pageview_where(&mut bounce_qb, filter);
  bounce_qb
    .push(" AND visitor_day_hash IS NOT NULL GROUP BY visitor_day_hash HAVING COUNT(*) = 1)");
  let single_page_visitors: i64 = bounce_qb.build_query_scalar().fetch_one(pool).await?;

  let bounce_rate = if hashed_visitors > 0 {
    ((single_page_visitors as f64 / hashed_visitors as f64) * 1000.0).round() / 10.0
  } else {
    0.0
  };

  let five_min_ago = (Utc::now() - Duration::minutes(5))
    .format("%Y-%m-%d %H:%M:%S")
    .to_string();
  let active_filter = QueryFilter {
    start: five_min_ago,
    end: "9999-12-31 23:59:59".to_string(),
    ..filter.clone()
  };
  let mut active_qb: QueryBuilder<Sqlite> = QueryBuilder::new(format!(
    "SELECT COUNT(DISTINCT {VISITOR_KEY_SQL}) FROM pageviews"
  ));
  push_pageview_where(&mut active_qb, &active_filter);
  let active_visitors: i64 = active_qb.build_query_scalar().fetch_one(pool).await?;

  Ok(CoreMetrics {
    visitors,
    pageviews,
    avg_duration_sec,
    avg_scroll_depth,
    bounce_rate,
    active_visitors,
  })
}

pub async fn get_timeseries(
  pool: &SqlitePool,
  filter: &QueryFilter,
) -> Result<Vec<TimeseriesPoint>, sqlx::Error> {
  let bucket = if filter.hourly {
    "substr(timestamp, 1, 13) || ':00'"
  } else {
    "substr(timestamp, 1, 10)"
  };

  let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(format!(
    "SELECT {bucket} AS date, \
            COUNT(DISTINCT {VISITOR_KEY_SQL}) AS visitors, \
            COUNT(*) AS pageviews \
     FROM pageviews"
  ));
  push_pageview_where(&mut qb, filter);
  qb.push(" GROUP BY date ORDER BY date ASC");

  qb.build_query_as().fetch_all(pool).await
}

async fn get_breakdown(
  pool: &SqlitePool,
  filter: &QueryFilter,
  column: &str,
  fallback: &str,
  non_null_only: bool,
) -> Result<Vec<BreakdownRow>, sqlx::Error> {
  let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(format!(
    "SELECT COALESCE(NULLIF({column}, ''), '{fallback}') AS label, \
            COUNT(*) AS count, \
            COUNT(DISTINCT {VISITOR_KEY_SQL}) AS visitors \
     FROM pageviews"
  ));
  push_pageview_where(&mut qb, filter);
  if non_null_only {
    qb.push(format!(" AND {column} IS NOT NULL AND {column} != ''"));
  }
  qb.push(" GROUP BY label ORDER BY count DESC LIMIT 20");

  qb.build_query_as().fetch_all(pool).await
}

pub async fn get_top_pages(
  pool: &SqlitePool,
  filter: &QueryFilter,
) -> Result<Vec<BreakdownRow>, sqlx::Error> {
  get_breakdown(pool, filter, "path", "/", false).await
}

pub async fn get_top_referrers(
  pool: &SqlitePool,
  filter: &QueryFilter,
) -> Result<Vec<BreakdownRow>, sqlx::Error> {
  get_breakdown(pool, filter, "referrer", "Direct", false).await
}

pub async fn get_country_breakdown(
  pool: &SqlitePool,
  filter: &QueryFilter,
) -> Result<Vec<BreakdownRow>, sqlx::Error> {
  get_breakdown(pool, filter, "country", "Unknown", false).await
}

pub async fn get_device_breakdown(
  pool: &SqlitePool,
  filter: &QueryFilter,
) -> Result<Vec<BreakdownRow>, sqlx::Error> {
  get_breakdown(pool, filter, "device_type", "Unknown", false).await
}

pub async fn get_browser_breakdown(
  pool: &SqlitePool,
  filter: &QueryFilter,
) -> Result<Vec<BreakdownRow>, sqlx::Error> {
  get_breakdown(pool, filter, "browser", "Unknown", false).await
}

pub async fn get_os_breakdown(
  pool: &SqlitePool,
  filter: &QueryFilter,
) -> Result<Vec<BreakdownRow>, sqlx::Error> {
  get_breakdown(pool, filter, "os", "Unknown", false).await
}

pub async fn get_utm_breakdown(
  pool: &SqlitePool,
  filter: &QueryFilter,
) -> Result<Vec<BreakdownRow>, sqlx::Error> {
  get_breakdown(pool, filter, "utm_source", "None", true).await
}

pub async fn get_top_events(
  pool: &SqlitePool,
  filter: &QueryFilter,
) -> Result<Vec<EventRow>, sqlx::Error> {
  let mut qb: QueryBuilder<Sqlite> =
    QueryBuilder::new("SELECT event_name, COUNT(*) AS count FROM events WHERE site_id = ");
  qb.push_bind(&filter.site_id)
    .push(" AND timestamp >= ")
    .push_bind(&filter.start)
    .push(" AND timestamp <= ")
    .push_bind(&filter.end);

  if let Some(ref p) = filter.path {
    qb.push(" AND path = ").push_bind(p);
  }

  qb.push(" GROUP BY event_name ORDER BY count DESC LIMIT 20");
  qb.build_query_as().fetch_all(pool).await
}
