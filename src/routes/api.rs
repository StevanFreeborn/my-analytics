use axum::{
  Json, Router,
  extract::{Query, State},
  http::header,
  response::IntoResponse,
  routing::get,
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
  AppState,
  analytics::metrics::{
    get_browser_breakdown, get_core_metrics, get_country_breakdown, get_device_breakdown,
    get_os_breakdown, get_timeseries, get_top_events, get_top_pages, get_top_referrers,
    get_utm_breakdown,
  },
  error::AppError,
  routes::dashboard::DashboardQuery,
};

pub fn router() -> Router<AppState> {
  Router::new()
    .route("/api/v1/stats", get(stats_json))
    .route("/api/export/csv", get(export_csv))
    .route("/api/export/json", get(export_json))
}

async fn stats_json(
  State(state): State<AppState>,
  Query(q): Query<DashboardQuery>,
) -> Result<Json<Value>, AppError> {
  let site_id = q.site.clone().unwrap_or_else(|| "default".to_string());
  let filter = q.to_filter(&site_id);
  let pool = &state.db.pool;

  let metrics = get_core_metrics(pool, &filter).await?;
  let timeseries = get_timeseries(pool, &filter).await?;
  let pages = get_top_pages(pool, &filter).await?;
  let referrers = get_top_referrers(pool, &filter).await?;
  let countries = get_country_breakdown(pool, &filter).await?;
  let devices = get_device_breakdown(pool, &filter).await?;
  let browsers = get_browser_breakdown(pool, &filter).await?;
  let os = get_os_breakdown(pool, &filter).await?;
  let utm = get_utm_breakdown(pool, &filter).await?;
  let events = get_top_events(pool, &filter).await?;

  Ok(Json(json!({
    "site_id": site_id,
    "metrics": metrics,
    "timeseries": timeseries,
    "pages": pages,
    "referrers": referrers,
    "countries": countries,
    "devices": devices,
    "browsers": browsers,
    "os": os,
    "utm": utm,
    "events": events,
  })))
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct ExportRow {
  timestamp: String,
  path: String,
  referrer: Option<String>,
  utm_source: Option<String>,
  device_type: Option<String>,
  browser: Option<String>,
  os: Option<String>,
  country: Option<String>,
  duration_ms: Option<i64>,
  scroll_depth: Option<i64>,
}

async fn fetch_export_rows(
  state: &AppState,
  q: &DashboardQuery,
) -> Result<Vec<ExportRow>, AppError> {
  let site_id = q.site.as_deref().unwrap_or("default");
  let filter = q.to_filter(site_id);

  let rows = sqlx::query_as::<_, ExportRow>(
    "SELECT timestamp, path, referrer, utm_source, device_type, browser, os, country, duration_ms, scroll_depth \
     FROM pageviews \
     WHERE site_id = ? AND timestamp >= ? AND timestamp <= ? \
     ORDER BY timestamp DESC",
  )
  .bind(&filter.site_id)
  .bind(&filter.start)
  .bind(&filter.end)
  .fetch_all(&state.db.pool)
  .await?;

  Ok(rows)
}

fn csv_escape(val: &str) -> String {
  let neutralized = if val.starts_with(['=', '+', '-', '@', '\t', '\r']) {
    format!("'{val}")
  } else {
    val.to_string()
  };

  if neutralized.contains([',', '"', '\n', '\r']) {
    format!("\"{}\"", neutralized.replace('"', "\"\""))
  } else {
    neutralized
  }
}

async fn export_csv(
  State(state): State<AppState>,
  Query(q): Query<DashboardQuery>,
) -> Result<impl IntoResponse, AppError> {
  let rows = fetch_export_rows(&state, &q).await?;
  let mut out = String::from(
    "timestamp,path,referrer,utm_source,device_type,browser,os,country,duration_ms,scroll_depth\n",
  );

  for r in rows {
    out.push_str(&format!(
      "{},{},{},{},{},{},{},{},{},{}\n",
      csv_escape(&r.timestamp),
      csv_escape(&r.path),
      csv_escape(r.referrer.as_deref().unwrap_or("")),
      csv_escape(r.utm_source.as_deref().unwrap_or("")),
      csv_escape(r.device_type.as_deref().unwrap_or("")),
      csv_escape(r.browser.as_deref().unwrap_or("")),
      csv_escape(r.os.as_deref().unwrap_or("")),
      csv_escape(r.country.as_deref().unwrap_or("")),
      r.duration_ms.map(|v| v.to_string()).unwrap_or_default(),
      r.scroll_depth.map(|v| v.to_string()).unwrap_or_default(),
    ));
  }

  Ok((
    [
      (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
      (
        header::CONTENT_DISPOSITION,
        "attachment; filename=\"analytics-export.csv\"",
      ),
    ],
    out,
  ))
}

async fn export_json(
  State(state): State<AppState>,
  Query(q): Query<DashboardQuery>,
) -> Result<impl IntoResponse, AppError> {
  let rows = fetch_export_rows(&state, &q).await?;
  let body = serde_json::to_string_pretty(&rows)?;

  Ok((
    [
      (header::CONTENT_TYPE, "application/json; charset=utf-8"),
      (
        header::CONTENT_DISPOSITION,
        "attachment; filename=\"analytics-export.json\"",
      ),
    ],
    body,
  ))
}

#[cfg(test)]
mod tests {
  use super::csv_escape;

  #[test]
  fn csv_escape_neutralizes_formula_prefixes() {
    assert_eq!(csv_escape("=1+1"), "'=1+1");
    assert_eq!(csv_escape("+cmd"), "'+cmd");
    assert_eq!(csv_escape("-2+3"), "'-2+3");
    assert_eq!(csv_escape("@SUM(A1:A2)"), "'@SUM(A1:A2)");
    assert_eq!(csv_escape("\t1+1"), "'\t1+1");
    assert_eq!(csv_escape("\r1+1"), "\"'\r1+1\"");
    assert_eq!(
      csv_escape("=HYPERLINK(\"http://evil\",\"x\")"),
      "\"'=HYPERLINK(\"\"http://evil\"\",\"\"x\"\")\""
    );
  }

  #[test]
  fn csv_escape_quotes_carriage_return_and_normal_special_chars() {
    assert_eq!(csv_escape("a\rb"), "\"a\rb\"");
    assert_eq!(csv_escape("a,b"), "\"a,b\"");
    assert_eq!(csv_escape("a\"b"), "\"a\"\"b\"");
    assert_eq!(csv_escape("a\nb"), "\"a\nb\"");
    assert_eq!(csv_escape("/blog/post"), "/blog/post");
  }
}
