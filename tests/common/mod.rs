use std::{sync::Arc, time::Duration};

use axum::{
  Router,
  body::Body,
  http::{Request, StatusCode, header},
};
use axum_extra::extract::cookie::Key;
use tower::ServiceExt;

use my_analytics::{
  AppState, AppStateInner,
  auth::CookieKey,
  build_app,
  config::Config,
  db::Database,
  privacy::{GeoIpResolver, RateLimiter, VisitorTracker},
  setup, templates,
};

#[allow(dead_code)]
pub async fn test_app() -> Router {
  let (app, _) = test_app_with_state().await;
  app
}

pub async fn test_app_with_state() -> (Router, AppState) {
  let db = Database::new("sqlite::memory:").await.unwrap();
  db.migrate().await.unwrap();

  let config = Config {
    database_url: "sqlite::memory:".to_string(),
    host: "127.0.0.1".to_string(),
    port: 0,
    admin_username: "admin".to_string(),
    admin_password: Some("testpass".to_string()),
    secret_key: None,
    geoip_db_path: None,
    geoip_auto_update: false,
    data_retention_days: None,
    ignore_ips: Vec::new(),
    cookie_secure: false,
    trusted_proxies: vec!["127.0.0.1/32".parse().unwrap()],
    client_ip_header: my_analytics::config::ClientIpHeader::XForwardedFor,
  };

  setup::seed_admin_user(&db, &config).await.unwrap();

  let state: AppState = Arc::new(AppStateInner {
    db,
    config,
    templates: templates::Templates::new().unwrap(),
    cookie_key: CookieKey(Key::generate()),
    visitor_tracker: VisitorTracker::new(),
    geoip: GeoIpResolver::from_path(None),
    login_limiter: RateLimiter::new(10, Duration::from_secs(60)),
    user_login_limiter: RateLimiter::new(10, Duration::from_secs(900)),
    user_mfa_limiter: RateLimiter::new(5, Duration::from_secs(900)),
    ingest_limiter: RateLimiter::new(120, Duration::from_secs(60)),
    public_dashboard_limiter: RateLimiter::new(60, Duration::from_secs(60)),
    dashboard_cache: my_analytics::analytics::metrics::DashboardCache::new(
      Duration::from_secs(30),
      256,
    ),
    ingest_cache: my_analytics::IngestCache::new(),
  });

  (build_app(state.clone()), state)
}

#[allow(dead_code)]
pub async fn fetch_csrf(app: &Router) -> (String, String) {
  let res = app
    .clone()
    .oneshot(
      Request::builder()
        .uri("/login")
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::OK);

  let csrf_cookie = res
    .headers()
    .get_all(header::SET_COOKIE)
    .iter()
    .filter_map(|v| v.to_str().ok())
    .find(|s| s.starts_with("csrf="))
    .expect("expected csrf Set-Cookie header")
    .split(';')
    .next()
    .unwrap()
    .to_string();

  let body_bytes = http_body_util::BodyExt::collect(res.into_body())
    .await
    .unwrap()
    .to_bytes();
  let html = String::from_utf8(body_bytes.to_vec()).unwrap();
  let marker = "name=\"csrf_token\" value=\"";
  let start = html.find(marker).expect("expected csrf_token input") + marker.len();
  let end = start + html[start..].find('"').unwrap();
  let token = html[start..end].to_string();

  (csrf_cookie, token)
}

#[allow(dead_code)]
pub async fn login_with_csrf(app: &Router) -> (String, String) {
  let (csrf_cookie, csrf_token) = fetch_csrf(app).await;
  let response = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/login")
        .header(header::COOKIE, &csrf_cookie)
        .header("x-csrf-token", &csrf_token)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("username=admin&password=testpass"))
        .unwrap(),
    )
    .await
    .unwrap();

  assert_eq!(response.status(), StatusCode::SEE_OTHER);
  let session_cookie = response
    .headers()
    .get_all(header::SET_COOKIE)
    .iter()
    .filter_map(|v| v.to_str().ok())
    .find(|s| s.starts_with("session="))
    .expect("expected session Set-Cookie header on login")
    .split(';')
    .next()
    .unwrap()
    .to_string();

  (format!("{session_cookie}; {csrf_cookie}"), csrf_token)
}

#[allow(dead_code)]
pub async fn login_cookie(app: &Router) -> String {
  login_with_csrf(app).await.0
}
