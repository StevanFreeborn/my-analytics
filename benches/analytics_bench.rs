use std::{sync::Arc, time::Duration};

use axum::{
  body::Body,
  http::{Request, header},
};
use axum_extra::extract::cookie::Key;
use criterion::{Criterion, black_box, criterion_group, criterion_main};
use serde_json::json;
use tokio::runtime::Runtime;
use tower::ServiceExt;

use my_analytics::{
  AppState, AppStateInner,
  analytics::metrics::{QueryFilter, get_core_metrics, load_dashboard},
  auth::CookieKey,
  build_app,
  config::Config,
  db::Database,
  privacy::{GeoIpResolver, RateLimiter, VisitorTracker, is_bot, parse_user_agent},
  templates,
};

async fn bench_state() -> AppState {
  let db = Database::new("sqlite::memory:").await.unwrap();
  db.migrate().await.unwrap();

  let config = Config {
    database_url: "sqlite::memory:".to_string(),
    host: "127.0.0.1".to_string(),
    port: 0,
    admin_username: "admin".to_string(),
    admin_password: Some("benchpass".to_string()),
    secret_key: None,
    geoip_db_path: None,
    geoip_auto_update: false,
    data_retention_days: None,
    ignore_ips: Vec::new(),
    cookie_secure: false,
    trusted_proxies: vec!["127.0.0.1/32".parse().unwrap()],
    client_ip_header: my_analytics::config::ClientIpHeader::XForwardedFor,
  };

  Arc::new(AppStateInner {
    db,
    config,
    templates: templates::Templates::new().unwrap(),
    cookie_key: CookieKey(Key::generate()),
    visitor_tracker: VisitorTracker::new(),
    geoip: GeoIpResolver::from_path(None),
    login_limiter: RateLimiter::new(100_000, Duration::from_secs(60)),
    user_login_limiter: RateLimiter::new(100_000, Duration::from_secs(900)),
    user_mfa_limiter: RateLimiter::new(100_000, Duration::from_secs(900)),
    ingest_limiter: RateLimiter::new(1_000_000, Duration::from_secs(60)),
    public_dashboard_limiter: RateLimiter::new(100_000, Duration::from_secs(60)),
    dashboard_cache: my_analytics::analytics::metrics::DashboardCache::new(
      Duration::from_secs(30),
      256,
    ),
    ingest_cache: my_analytics::IngestCache::new(),
  })
}

fn bench_privacy(c: &mut Criterion) {
  let ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/125.0.0.0 Safari/537.36";

  let mut group = c.benchmark_group("privacy");
  group.bench_function("parse_user_agent", |b| {
    b.iter(|| parse_user_agent(black_box(ua)))
  });
  group.bench_function("is_bot", |b| b.iter(|| is_bot(black_box(ua))));

  let tracker = VisitorTracker::new();
  group.bench_function("visitor_dedup", |b| {
    b.iter(|| {
      tracker.is_unique_today(
        black_box("default"),
        black_box("203.0.113.10"),
        black_box(ua),
      )
    })
  });

  let limiter = RateLimiter::new(u32::MAX, Duration::from_secs(60));
  group.bench_function("rate_limiter", |b| {
    b.iter(|| limiter.allow(black_box("203.0.113.10")))
  });
  group.finish();
}

fn bench_http_and_analytics(c: &mut Criterion) {
  let rt = Runtime::new().unwrap();
  let state = rt.block_on(bench_state());
  let app = build_app(state.clone());

  let mut group = c.benchmark_group("http");
  group.bench_function("health", |b| {
    b.to_async(&rt).iter(|| async {
      let res = app
        .clone()
        .oneshot(
          Request::builder()
            .uri("/health")
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
      black_box(res.status())
    })
  });

  let ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/125.0.0.0 Safari/537.36";
  let payload = json!({
    "site_id": "default",
    "url": "https://example.com/posts/bench?utm_source=bench",
    "referrer": "https://news.ycombinator.com/",
    "duration_ms": 12000,
    "scroll_depth": 75
  })
  .to_string();

  group.bench_function("ingest_pageview", |b| {
    b.to_async(&rt).iter(|| async {
      let res = app
        .clone()
        .oneshot(
          Request::builder()
            .method("POST")
            .uri("/api/pageview")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::USER_AGENT, ua)
            .header("x-forwarded-for", "203.0.113.42")
            .body(Body::from(payload.clone()))
            .unwrap(),
        )
        .await
        .unwrap();
      black_box(res.status())
    })
  });
  group.finish();

  // Seed 1,000 rows in a fresh DB for deterministic aggregation benchmarking
  let agg_state = rt.block_on(async {
    let s = bench_state().await;
    let mut tx = s.db.pool.begin().await.unwrap();
    for i in 0..1000 {
      sqlx::query(
        "INSERT INTO pageviews (id, site_id, url, path, referrer, device_type, browser, os, is_unique_visitor, duration_ms, scroll_depth, timestamp) \
         VALUES (?, 'default', 'https://example.com/p', ?, 'https://news.ycombinator.com/', 'Desktop', 'Chrome', 'Windows', ?, 12000, 75, '2026-12-22 12:00:00')",
      )
      .bind(format!("pv-{i}"))
      .bind(format!("/post-{}", i % 20))
      .bind(i % 2)
      .execute(&mut *tx)
      .await
      .unwrap();
    }
    tx.commit().await.unwrap();
    s
  });

  let filter = QueryFilter {
    site_id: "default".to_string(),
    start: "2026-12-01 00:00:00".to_string(),
    end: "2026-12-31 23:59:59".to_string(),
    hourly: false,
    path: None,
    referrer: None,
    country: None,
    device: None,
    utm_source: None,
  };

  let mut agg_group = c.benchmark_group("analytics");
  agg_group.bench_function("core_metrics_1k_rows", |b| {
    b.to_async(&rt).iter(|| async {
      let m = get_core_metrics(&agg_state.db.pool, black_box(&filter))
        .await
        .unwrap();
      black_box(m)
    })
  });
  agg_group.bench_function("load_dashboard_1k_rows", |b| {
    b.to_async(&rt).iter(|| async {
      let d = load_dashboard(&agg_state.db.pool, black_box(&filter))
        .await
        .unwrap();
      black_box(d)
    })
  });
  agg_group.finish();
}

criterion_group!(benches, bench_privacy, bench_http_and_analytics);
criterion_main!(benches);
