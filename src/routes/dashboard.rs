use axum::{
  Extension, Router,
  extract::{Path, Query, State},
  response::Html,
  routing::get,
};
use chrono::{Duration, Utc};
use minijinja::context;
use serde::Deserialize;

use crate::{
  AppState,
  analytics::metrics::{
    QueryFilter, get_browser_breakdown, get_core_metrics, get_country_breakdown,
    get_device_breakdown, get_os_breakdown, get_timeseries, get_top_events, get_top_pages,
    get_top_referrers, get_utm_breakdown,
  },
  auth::CsrfToken,
  error::AppError,
  routes::sites::Site,
};

#[derive(Debug, Deserialize, Default)]
pub struct DashboardQuery {
  pub site: Option<String>,
  pub range: Option<String>,
  pub start: Option<String>,
  pub end: Option<String>,
  pub path: Option<String>,
  pub referrer: Option<String>,
  pub country: Option<String>,
  pub device: Option<String>,
  pub utm_source: Option<String>,
}

impl DashboardQuery {
  pub fn to_filter(&self, site_id: &str) -> QueryFilter {
    let now = Utc::now();
    let range = self.range.as_deref().unwrap_or("7d");
    let hourly = range == "today";

    let (start, end) = match range {
      "today" => (
        now.format("%Y-%m-%d 00:00:00").to_string(),
        now.format("%Y-%m-%d 23:59:59").to_string(),
      ),
      "30d" => (
        (now - Duration::days(30))
          .format("%Y-%m-%d %H:%M:%S")
          .to_string(),
        now.format("%Y-%m-%d %H:%M:%S").to_string(),
      ),
      "90d" => (
        (now - Duration::days(90))
          .format("%Y-%m-%d %H:%M:%S")
          .to_string(),
        now.format("%Y-%m-%d %H:%M:%S").to_string(),
      ),
      "12m" => (
        (now - Duration::days(365))
          .format("%Y-%m-%d %H:%M:%S")
          .to_string(),
        now.format("%Y-%m-%d %H:%M:%S").to_string(),
      ),
      "custom" => {
        let s = self
          .start
          .clone()
          .unwrap_or_else(|| (now - Duration::days(7)).format("%Y-%m-%d").to_string());
        let e = self
          .end
          .clone()
          .unwrap_or_else(|| now.format("%Y-%m-%d").to_string());
        (format!("{s} 00:00:00"), format!("{e} 23:59:59"))
      }
      _ => (
        (now - Duration::days(7))
          .format("%Y-%m-%d %H:%M:%S")
          .to_string(),
        now.format("%Y-%m-%d %H:%M:%S").to_string(),
      ),
    };

    QueryFilter {
      site_id: site_id.to_string(),
      start,
      end,
      hourly,
      path: self.path.clone().filter(|s| !s.is_empty()),
      referrer: self.referrer.clone().filter(|s| !s.is_empty()),
      country: self.country.clone().filter(|s| !s.is_empty()),
      device: self.device.clone().filter(|s| !s.is_empty()),
      utm_source: self.utm_source.clone().filter(|s| !s.is_empty()),
    }
  }
}

pub fn public_router() -> Router<AppState> {
  Router::new().route("/public/{domain}", get(public_dashboard_page))
}

async fn public_dashboard_page(
  State(state): State<AppState>,
  Path(domain): Path<String>,
  Query(q): Query<DashboardQuery>,
) -> Result<Html<String>, AppError> {
  let site = sqlx::query_as::<_, Site>(
    "SELECT id, domain, public_dashboard, created_at FROM sites WHERE domain = ? AND public_dashboard = 1",
  )
  .bind(&domain)
  .fetch_optional(&state.db.pool)
  .await?
  .ok_or(AppError::NotFound)?;

  let filter = q.to_filter(&site.id);
  let pool = &state.db.pool;

  let metrics = get_core_metrics(pool, &filter).await?;
  let timeseries = get_timeseries(pool, &filter).await?;
  let pages = get_top_pages(pool, &filter).await?;
  let referrers = get_top_referrers(pool, &filter).await?;
  let countries = get_country_breakdown(pool, &filter).await?;
  let devices = get_device_breakdown(pool, &filter).await?;
  let browsers = get_browser_breakdown(pool, &filter).await?;
  let os_list = get_os_breakdown(pool, &filter).await?;
  let utm = get_utm_breakdown(pool, &filter).await?;
  let events = get_top_events(pool, &filter).await?;
  let range = q.range.as_deref().unwrap_or("7d");

  let html = state.templates.render(
    "public_dashboard.html",
    context! {
      domain => site.domain,
      selected_site => site.id,
      range => range,
      metrics => metrics,
      timeseries => timeseries,
      pages => pages,
      referrers => referrers,
      countries => countries,
      devices => devices,
      browsers => browsers,
      os_list => os_list,
      utm => utm,
      events => events,
    },
  )?;

  Ok(Html(html))
}

pub fn router() -> Router<AppState> {
  Router::new()
    .route("/", get(dashboard_page))
    .route("/partials/metrics", get(partial_metrics))
    .route("/partials/chart", get(partial_chart))
    .route("/partials/pages", get(partial_pages))
    .route("/partials/referrers", get(partial_referrers))
    .route("/partials/countries", get(partial_countries))
    .route("/partials/devices", get(partial_devices))
    .route("/partials/utm", get(partial_utm))
    .route("/partials/events", get(partial_events))
}

async fn resolve_site_id(state: &AppState, requested: Option<&str>) -> Result<String, AppError> {
  if let Some(id) = requested.filter(|s| !s.is_empty()) {
    return Ok(id.to_string());
  }
  let first: Option<String> =
    sqlx::query_scalar("SELECT id FROM sites ORDER BY created_at ASC LIMIT 1")
      .fetch_optional(&state.db.pool)
      .await?;
  Ok(first.unwrap_or_else(|| "default".to_string()))
}

async fn dashboard_page(
  State(state): State<AppState>,
  Extension(csrf): Extension<CsrfToken>,
  Query(q): Query<DashboardQuery>,
) -> Result<Html<String>, AppError> {
  let sites = sqlx::query_as::<_, Site>(
    "SELECT id, domain, public_dashboard, created_at FROM sites ORDER BY created_at ASC",
  )
  .fetch_all(&state.db.pool)
  .await?;

  let site_id = resolve_site_id(&state, q.site.as_deref()).await?;
  let filter = q.to_filter(&site_id);
  let pool = &state.db.pool;

  let metrics = get_core_metrics(pool, &filter).await?;
  let timeseries = get_timeseries(pool, &filter).await?;
  let pages = get_top_pages(pool, &filter).await?;
  let referrers = get_top_referrers(pool, &filter).await?;
  let countries = get_country_breakdown(pool, &filter).await?;
  let devices = get_device_breakdown(pool, &filter).await?;
  let browsers = get_browser_breakdown(pool, &filter).await?;
  let os_list = get_os_breakdown(pool, &filter).await?;
  let utm = get_utm_breakdown(pool, &filter).await?;
  let events = get_top_events(pool, &filter).await?;

  let range = q.range.as_deref().unwrap_or("7d");

  let html = state.templates.render(
    "dashboard.html",
    context! {
      sites => sites.iter().map(|s| context! { id => s.id, domain => s.domain }).collect::<Vec<_>>(),
      selected_site => site_id,
      range => range,
      start => q.start.unwrap_or_default(),
      end => q.end.unwrap_or_default(),
      filter_path => filter.path,
      filter_referrer => filter.referrer,
      filter_country => filter.country,
      filter_device => filter.device,
      filter_utm_source => filter.utm_source,
      metrics => metrics,
      timeseries => timeseries,
      pages => pages,
      referrers => referrers,
      countries => countries,
      devices => devices,
      browsers => browsers,
      os_list => os_list,
      utm => utm,
      events => events,
      csrf_token => csrf.0,
    },
  )?;

  Ok(Html(html))
}

async fn partial_metrics(
  State(state): State<AppState>,
  Query(q): Query<DashboardQuery>,
) -> Result<Html<String>, AppError> {
  let site_id = resolve_site_id(&state, q.site.as_deref()).await?;
  let metrics = get_core_metrics(&state.db.pool, &q.to_filter(&site_id)).await?;
  Ok(Html(state.templates.render(
    "partials/metrics.html",
    context! { metrics => metrics },
  )?))
}

async fn partial_chart(
  State(state): State<AppState>,
  Query(q): Query<DashboardQuery>,
) -> Result<Html<String>, AppError> {
  let site_id = resolve_site_id(&state, q.site.as_deref()).await?;
  let timeseries = get_timeseries(&state.db.pool, &q.to_filter(&site_id)).await?;
  Ok(Html(state.templates.render(
    "partials/chart.html",
    context! { timeseries => timeseries },
  )?))
}

async fn partial_pages(
  State(state): State<AppState>,
  Query(q): Query<DashboardQuery>,
) -> Result<Html<String>, AppError> {
  let site_id = resolve_site_id(&state, q.site.as_deref()).await?;
  let pages = get_top_pages(&state.db.pool, &q.to_filter(&site_id)).await?;
  Ok(Html(state.templates.render(
    "partials/pages.html",
    context! { pages => pages, selected_site => site_id, range => q.range.unwrap_or_else(|| "7d".into()) },
  )?))
}

async fn partial_referrers(
  State(state): State<AppState>,
  Query(q): Query<DashboardQuery>,
) -> Result<Html<String>, AppError> {
  let site_id = resolve_site_id(&state, q.site.as_deref()).await?;
  let referrers = get_top_referrers(&state.db.pool, &q.to_filter(&site_id)).await?;
  Ok(Html(state.templates.render(
    "partials/referrers.html",
    context! { referrers => referrers },
  )?))
}

async fn partial_countries(
  State(state): State<AppState>,
  Query(q): Query<DashboardQuery>,
) -> Result<Html<String>, AppError> {
  let site_id = resolve_site_id(&state, q.site.as_deref()).await?;
  let countries = get_country_breakdown(&state.db.pool, &q.to_filter(&site_id)).await?;
  Ok(Html(state.templates.render(
    "partials/countries.html",
    context! { countries => countries },
  )?))
}

async fn partial_devices(
  State(state): State<AppState>,
  Query(q): Query<DashboardQuery>,
) -> Result<Html<String>, AppError> {
  let site_id = resolve_site_id(&state, q.site.as_deref()).await?;
  let filter = q.to_filter(&site_id);
  let devices = get_device_breakdown(&state.db.pool, &filter).await?;
  let browsers = get_browser_breakdown(&state.db.pool, &filter).await?;
  let os_list = get_os_breakdown(&state.db.pool, &filter).await?;
  Ok(Html(state.templates.render(
    "partials/devices.html",
    context! { devices => devices, browsers => browsers, os_list => os_list },
  )?))
}

async fn partial_utm(
  State(state): State<AppState>,
  Query(q): Query<DashboardQuery>,
) -> Result<Html<String>, AppError> {
  let site_id = resolve_site_id(&state, q.site.as_deref()).await?;
  let utm = get_utm_breakdown(&state.db.pool, &q.to_filter(&site_id)).await?;
  Ok(Html(
    state
      .templates
      .render("partials/utm.html", context! { utm => utm })?,
  ))
}

async fn partial_events(
  State(state): State<AppState>,
  Query(q): Query<DashboardQuery>,
) -> Result<Html<String>, AppError> {
  let site_id = resolve_site_id(&state, q.site.as_deref()).await?;
  let events = get_top_events(&state.db.pool, &q.to_filter(&site_id)).await?;
  Ok(Html(state.templates.render(
    "partials/events.html",
    context! { events => events },
  )?))
}
