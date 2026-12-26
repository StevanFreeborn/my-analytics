use axum::{
  Json, Router,
  extract::{Query, State},
  http::{HeaderMap, StatusCode, header},
  response::IntoResponse,
  routing::{get, post},
};
use serde::Deserialize;

use crate::{
  AppState,
  error::AppError,
  models::{
    event::{Event, EventPayload},
    pageview::{
      Pageview, PageviewPayload, PageviewUpdatePayload, clamp_duration_ms, clamp_scroll_depth,
      is_valid_http_url,
    },
  },
  privacy::{PeerIp, extract_client_ip, is_bot, parse_ip_or_cidr},
};

pub fn router() -> Router<AppState> {
  Router::new()
    .route("/api/pageview", post(ingest_pageview))
    .route("/api/pageview/update", post(update_pageview))
    .route("/api/event", post(ingest_event))
    .route("/api/pixel.gif", get(pixel))
}

async fn ingest_pageview(
  State(state): State<AppState>,
  PeerIp(peer_ip): PeerIp,
  headers: HeaderMap,
  Json(payload): Json<PageviewPayload>,
) -> Result<impl IntoResponse, AppError> {
  let header_ua = headers
    .get(header::USER_AGENT)
    .and_then(|v| v.to_str().ok());
  let effective_ua = header_ua.unwrap_or("");

  if is_bot(effective_ua) {
    return Ok((StatusCode::OK, Json(serde_json::json!({ "id": null }))));
  }

  let client_ip = extract_client_ip(&headers, peer_ip, &state.config);
  let ip_str = client_ip
    .map(|ip| ip.to_string())
    .unwrap_or_else(|| "unknown".to_string());

  if is_ignored_ip(&state, &ip_str).await? {
    return Ok((StatusCode::OK, Json(serde_json::json!({ "id": null }))));
  }

  if !state.ingest_limiter.allow(&ip_str) {
    return Err(AppError::TooManyRequests);
  }

  let site_id = payload.site_id.as_deref().unwrap_or("default");
  if !site_exists(&state, site_id).await? {
    return Err(AppError::NotFound);
  }

  if !is_valid_http_url(&payload.url) {
    return Err(AppError::BadRequest("Invalid URL".to_string()));
  }

  let (is_unique, visitor_day_hash) = state.visitor_tracker.track(site_id, &ip_str, effective_ua);
  let country = client_ip.and_then(|ip| state.geoip.lookup_country(ip));

  let pv = Pageview::from_payload(
    payload,
    header_ua,
    country,
    is_unique,
    Some(visitor_day_hash),
  );
  let id = pv.id.clone();

  insert_pageview(&state, &pv).await?;

  Ok((StatusCode::OK, Json(serde_json::json!({ "id": id }))))
}

async fn update_pageview(
  State(state): State<AppState>,
  PeerIp(peer_ip): PeerIp,
  headers: HeaderMap,
  Json(payload): Json<PageviewUpdatePayload>,
) -> Result<impl IntoResponse, AppError> {
  let ip_str = extract_client_ip(&headers, peer_ip, &state.config)
    .map(|ip| ip.to_string())
    .unwrap_or_else(|| "unknown".to_string());
  if !state.ingest_limiter.allow(&ip_str) {
    return Err(AppError::TooManyRequests);
  }

  let duration_ms = clamp_duration_ms(payload.duration_ms);
  let scroll_depth = clamp_scroll_depth(payload.scroll_depth);

  sqlx::query(
    "UPDATE pageviews \
     SET duration_ms = COALESCE(?, duration_ms), \
         scroll_depth = COALESCE(?, scroll_depth), \
         exit_page = 1 \
     WHERE id = ?",
  )
  .bind(duration_ms)
  .bind(scroll_depth)
  .bind(&payload.id)
  .execute(&state.db.pool)
  .await?;

  Ok(StatusCode::NO_CONTENT)
}

async fn ingest_event(
  State(state): State<AppState>,
  PeerIp(peer_ip): PeerIp,
  headers: HeaderMap,
  Json(payload): Json<EventPayload>,
) -> Result<impl IntoResponse, AppError> {
  let ua = headers
    .get(header::USER_AGENT)
    .and_then(|v| v.to_str().ok())
    .unwrap_or("");
  if is_bot(ua) {
    return Ok(StatusCode::OK);
  }

  let ip_str = extract_client_ip(&headers, peer_ip, &state.config)
    .map(|ip| ip.to_string())
    .unwrap_or_else(|| "unknown".to_string());
  if is_ignored_ip(&state, &ip_str).await? {
    return Ok(StatusCode::OK);
  }

  if !state.ingest_limiter.allow(&ip_str) {
    return Err(AppError::TooManyRequests);
  }

  let site_id = payload.site_id.as_deref().unwrap_or("default");
  if !site_exists(&state, site_id).await? {
    return Err(AppError::NotFound);
  }

  if !is_valid_http_url(&payload.url) {
    return Err(AppError::BadRequest("Invalid URL".to_string()));
  }

  let event = Event::from_payload(payload)?;

  sqlx::query(
    "INSERT INTO events (id, site_id, event_name, url, path, referrer, metadata, timestamp) \
     VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
  )
  .bind(&event.id)
  .bind(&event.site_id)
  .bind(&event.event_name)
  .bind(&event.url)
  .bind(&event.path)
  .bind(&event.referrer)
  .bind(&event.metadata)
  .bind(&event.timestamp)
  .execute(&state.db.pool)
  .await?;

  Ok(StatusCode::OK)
}

#[derive(Debug, Deserialize)]
pub struct PixelQuery {
  pub s: Option<String>,
  pub u: Option<String>,
  pub r: Option<String>,
  pub tz: Option<String>,
}

async fn pixel(
  State(state): State<AppState>,
  PeerIp(peer_ip): PeerIp,
  headers: HeaderMap,
  Query(q): Query<PixelQuery>,
) -> Result<impl IntoResponse, AppError> {
  let client_ip = extract_client_ip(&headers, peer_ip, &state.config);
  let ip_str = client_ip
    .map(|ip| ip.to_string())
    .unwrap_or_else(|| "unknown".to_string());
  let ignored = is_ignored_ip(&state, &ip_str).await.unwrap_or(false);
  if !ignored && !state.ingest_limiter.allow(&ip_str) {
    return Err(AppError::TooManyRequests);
  }

  let header_ua = headers
    .get(header::USER_AGENT)
    .and_then(|v| v.to_str().ok());

  if !ignored
    && let Some(url) = q.u
    && is_valid_http_url(&url)
    && !is_bot(header_ua.unwrap_or(""))
  {
    let site_id = q.s.as_deref().unwrap_or("default");
    if site_exists(&state, site_id).await.unwrap_or(false) {
      let (is_unique, visitor_day_hash) =
        state
          .visitor_tracker
          .track(site_id, &ip_str, header_ua.unwrap_or(""));
      let country = client_ip.and_then(|ip| state.geoip.lookup_country(ip));

      let payload = PageviewPayload {
        site_id: q.s,
        url,
        referrer: q.r,
        timezone: q.tz,
        screen_width: None,
        screen_height: None,
        duration_ms: None,
        scroll_depth: None,
        exit_page: None,
        utm_source: None,
        utm_medium: None,
        utm_campaign: None,
        utm_content: None,
        utm_term: None,
      };

      let pv = Pageview::from_payload(
        payload,
        header_ua,
        country,
        is_unique,
        Some(visitor_day_hash),
      );
      let _ = insert_pageview(&state, &pv).await;
    }
  }

  let gif: &[u8] = &[
    0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 0x01, 0x00, 0x01, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00,
    0xff, 0xff, 0xff, 0x21, 0xf9, 0x04, 0x01, 0x00, 0x00, 0x00, 0x00, 0x2c, 0x00, 0x00, 0x00, 0x00,
    0x01, 0x00, 0x01, 0x00, 0x00, 0x02, 0x02, 0x44, 0x01, 0x00, 0x3b,
  ];

  Ok((
    [
      (header::CONTENT_TYPE, "image/gif"),
      (header::CACHE_CONTROL, "no-cache, no-store, must-revalidate"),
      (header::PRAGMA, "no-cache"),
    ],
    gif.to_vec(),
  ))
}

async fn is_ignored_ip(state: &AppState, ip: &str) -> Result<bool, sqlx::Error> {
  let Ok(parsed_ip) = ip.parse::<std::net::IpAddr>() else {
    return Ok(false);
  };

  let cached = state
    .ingest_cache
    .ignored_networks
    .read()
    .ok()
    .and_then(|g| g.clone());

  let networks = if let Some(nets) = cached {
    nets
  } else {
    let db_rules: Vec<String> = sqlx::query_scalar("SELECT ip FROM ignored_ips")
      .fetch_all(&state.db.pool)
      .await?;
    let mut parsed = Vec::with_capacity(state.config.ignore_ips.len() + db_rules.len());
    for rule in state.config.ignore_ips.iter().chain(db_rules.iter()) {
      if let Some(net) = parse_ip_or_cidr(rule) {
        parsed.push(net);
      }
    }
    let arc = std::sync::Arc::new(parsed);
    if let Ok(mut guard) = state.ingest_cache.ignored_networks.write() {
      *guard = Some(arc.clone());
    }
    arc
  };

  Ok(networks.iter().any(|net| net.contains(parsed_ip)))
}

async fn site_exists(state: &AppState, site_id: &str) -> Result<bool, sqlx::Error> {
  let cached = state
    .ingest_cache
    .site_ids
    .read()
    .ok()
    .and_then(|g| g.clone());

  let sites = if let Some(set) = cached {
    set
  } else {
    let rows: Vec<String> = sqlx::query_scalar("SELECT id FROM sites")
      .fetch_all(&state.db.pool)
      .await?;
    let arc = std::sync::Arc::new(rows.into_iter().collect::<std::collections::HashSet<_>>());
    if let Ok(mut guard) = state.ingest_cache.site_ids.write() {
      *guard = Some(arc.clone());
    }
    arc
  };

  Ok(sites.contains(site_id))
}

async fn insert_pageview(state: &AppState, pv: &Pageview) -> Result<(), sqlx::Error> {
  sqlx::query(
    "INSERT INTO pageviews \
     (id, site_id, url, path, referrer, utm_source, utm_medium, utm_campaign, utm_content, utm_term, \
      user_agent, device_type, browser, os, country, timezone, screen_width, screen_height, \
      is_unique_visitor, visitor_day_hash, duration_ms, scroll_depth, timestamp, exit_page) \
     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
  )
  .bind(&pv.id)
  .bind(&pv.site_id)
  .bind(&pv.url)
  .bind(&pv.path)
  .bind(&pv.referrer)
  .bind(&pv.utm_source)
  .bind(&pv.utm_medium)
  .bind(&pv.utm_campaign)
  .bind(&pv.utm_content)
  .bind(&pv.utm_term)
  .bind(&pv.user_agent)
  .bind(&pv.device_type)
  .bind(&pv.browser)
  .bind(&pv.os)
  .bind(&pv.country)
  .bind(&pv.timezone)
  .bind(pv.screen_width)
  .bind(pv.screen_height)
  .bind(pv.is_unique_visitor)
  .bind(&pv.visitor_day_hash)
  .bind(pv.duration_ms)
  .bind(pv.scroll_depth)
  .bind(&pv.timestamp)
  .bind(pv.exit_page)
  .execute(&state.db.pool)
  .await?;

  Ok(())
}
