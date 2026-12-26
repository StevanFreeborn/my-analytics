pub mod analytics;
pub mod auth;
pub mod config;
pub mod db;
pub mod error;
pub mod mfa;
pub mod models;
pub mod privacy;
pub mod routes;
pub mod setup;
pub mod templates;

use std::{
  collections::HashSet,
  sync::{Arc, RwLock},
};

use axum::{Router, middleware};
use ipnetwork::IpNetwork;
use tower_http::{
  cors::{Any, CorsLayer},
  trace::TraceLayer,
};

use crate::{
  auth::CookieKey,
  config::Config,
  db::Database,
  privacy::{GeoIpResolver, RateLimiter, VisitorTracker},
};

pub type AppState = Arc<AppStateInner>;

#[derive(Default)]
pub struct IngestCache {
  pub ignored_networks: RwLock<Option<Arc<Vec<IpNetwork>>>>,
  pub site_ids: RwLock<Option<Arc<HashSet<String>>>>,
}

impl IngestCache {
  pub fn new() -> Self {
    Self::default()
  }

  pub fn invalidate_ignored_ips(&self) {
    if let Ok(mut guard) = self.ignored_networks.write() {
      *guard = None;
    }
  }

  pub fn invalidate_sites(&self) {
    if let Ok(mut guard) = self.site_ids.write() {
      *guard = None;
    }
  }
}

pub struct AppStateInner {
  pub db: Database,
  pub config: Config,
  pub templates: templates::Templates,
  pub cookie_key: CookieKey,
  pub visitor_tracker: VisitorTracker,
  pub geoip: GeoIpResolver,
  pub login_limiter: RateLimiter,
  pub user_login_limiter: RateLimiter,
  pub user_mfa_limiter: RateLimiter,
  pub ingest_limiter: RateLimiter,
  pub public_dashboard_limiter: RateLimiter,
  pub dashboard_cache: analytics::metrics::DashboardCache,
  pub ingest_cache: IngestCache,
}

pub fn build_app(state: AppState) -> Router {
  let tracking_cors = CorsLayer::new()
    .allow_origin(Any)
    .allow_methods(Any)
    .allow_headers(Any);

  let tracking = Router::new()
    .merge(routes::script::router())
    .merge(routes::ingest::router())
    .layer(axum::extract::DefaultBodyLimit::max(16 * 1024))
    .layer(tracking_cors);

  let auth_routes = routes::auth::router().route_layer(middleware::from_fn_with_state(
    state.clone(),
    auth::csrf_protection,
  ));

  let public = Router::new()
    .merge(routes::health::router())
    .merge(auth_routes)
    .merge(routes::dashboard::public_router());

  let api = Router::new()
    .merge(routes::api::router())
    .route_layer(middleware::from_fn_with_state(
      state.clone(),
      auth::require_auth_or_api_key,
    ));

  let protected = Router::new()
    .merge(routes::dashboard::router())
    .merge(routes::sites::router())
    .merge(routes::settings::router())
    .route_layer(middleware::from_fn_with_state(
      state.clone(),
      auth::csrf_protection,
    ))
    .route_layer(middleware::from_fn_with_state(
      state.clone(),
      auth::require_auth,
    ));

  Router::new()
    .merge(tracking)
    .merge(public)
    .merge(api)
    .merge(protected)
    .layer(middleware::from_fn_with_state(
      state.clone(),
      security_headers,
    ))
    .layer(TraceLayer::new_for_http())
    .with_state(state)
}

async fn security_headers(
  axum::extract::State(state): axum::extract::State<AppState>,
  request: axum::extract::Request,
  next: middleware::Next,
) -> axum::response::Response {
  let mut response = next.run(request).await;
  let headers = response.headers_mut();
  headers.insert(
    axum::http::HeaderName::from_static("x-frame-options"),
    axum::http::HeaderValue::from_static("DENY"),
  );
  headers.insert(
    axum::http::HeaderName::from_static("x-content-type-options"),
    axum::http::HeaderValue::from_static("nosniff"),
  );
  headers.insert(
    axum::http::HeaderName::from_static("referrer-policy"),
    axum::http::HeaderValue::from_static("strict-origin-when-cross-origin"),
  );
  headers.insert(
    axum::http::HeaderName::from_static("content-security-policy"),
    axum::http::HeaderValue::from_static(
      "default-src 'self'; script-src 'self' https://unpkg.com https://cdn.jsdelivr.net; style-src 'self' 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'",
    ),
  );
  if state.config.cookie_secure {
    headers.insert(
      axum::http::HeaderName::from_static("strict-transport-security"),
      axum::http::HeaderValue::from_static("max-age=31536000; includeSubDomains"),
    );
  }
  response
}
