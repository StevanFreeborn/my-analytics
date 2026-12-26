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
  });

  (build_app(state.clone()), state)
}

#[allow(dead_code)]
pub async fn login_cookie(app: &Router) -> String {
  let response = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/login")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("username=admin&password=testpass"))
        .unwrap(),
    )
    .await
    .unwrap();

  assert_eq!(response.status(), StatusCode::SEE_OTHER);
  response
    .headers()
    .get(header::SET_COOKIE)
    .expect("expected Set-Cookie header on login")
    .to_str()
    .unwrap()
    .split(';')
    .next()
    .unwrap()
    .to_string()
}
