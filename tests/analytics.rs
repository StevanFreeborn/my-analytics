mod common;

use axum::{
  body::Body,
  http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use serde_json::json;
use tower::ServiceExt;

async fn seed_sample_traffic(app: &axum::Router) {
  let ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/125.0.0.0 Safari/537.36";

  let pv1 = json!({
    "site_id": "default",
    "url": "https://example.com/posts/rust?utm_source=hn&utm_medium=social",
    "referrer": "https://news.ycombinator.com/",
    "duration_ms": 15000,
    "scroll_depth": 75
  })
  .to_string();

  let pv2 = json!({
    "site_id": "default",
    "url": "https://example.com/about",
    "duration_ms": 5000,
    "scroll_depth": 50
  })
  .to_string();

  for (ip, body) in [("203.0.113.1", pv1), ("203.0.113.2", pv2)] {
    let res = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri("/api/pageview")
          .header(header::CONTENT_TYPE, "application/json")
          .header(header::USER_AGENT, ua)
          .header("x-forwarded-for", ip)
          .body(Body::from(body))
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
  }

  let ev = json!({
    "site_id": "default",
    "event_name": "newsletter_signup",
    "url": "https://example.com/posts/rust",
    "metadata": { "source": "footer" }
  })
  .to_string();

  let res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/event")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::USER_AGENT, ua)
        .body(Body::from(ev))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn dashboard_renders_metrics_and_breakdowns_for_ingested_data() {
  let app = common::test_app().await;
  seed_sample_traffic(&app).await;
  let cookie = common::login_cookie(&app).await;

  let res = app
    .oneshot(
      Request::builder()
        .uri("/?site=default&range=7d")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();

  assert_eq!(res.status(), StatusCode::OK);
  let html = String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec())
    .unwrap()
    .replace("&#x2f;", "/");

  assert!(html.contains("/posts/rust"));
  assert!(html.contains("/about"));
  assert!(html.contains("news.ycombinator.com"));
  assert!(html.contains("hn"));
  assert!(html.contains("Chrome"));
  assert!(html.contains("newsletter_signup"));
}

#[tokio::test]
async fn htmx_partials_render_and_support_path_filtering() {
  let app = common::test_app().await;
  seed_sample_traffic(&app).await;
  let cookie = common::login_cookie(&app).await;

  for uri in [
    "/partials/metrics?site=default&range=7d",
    "/partials/chart?site=default&range=7d",
    "/partials/pages?site=default&range=7d",
    "/partials/referrers?site=default&range=7d",
    "/partials/countries?site=default&range=7d",
    "/partials/devices?site=default&range=7d",
    "/partials/utm?site=default&range=7d",
    "/partials/events?site=default&range=7d",
  ] {
    let res = app
      .clone()
      .oneshot(
        Request::builder()
          .uri(uri)
          .header(header::COOKIE, &cookie)
          .body(Body::empty())
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(res.status(), StatusCode::OK, "failed for {uri}");
  }

  // Filter pages partial by path=/posts/rust -> should include /posts/rust and exclude /about
  let res = app
    .oneshot(
      Request::builder()
        .uri("/partials/pages?site=default&range=7d&path=/posts/rust")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::OK);
  let html = String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec())
    .unwrap()
    .replace("&#x2f;", "/");
  assert!(html.contains("/posts/rust"));
  assert!(!html.contains("/about"));
}

#[tokio::test]
async fn retention_pruning_deletes_old_rows_only() {
  let (_app, state) = common::test_app_with_state().await;

  sqlx::query(
    "INSERT INTO pageviews (id, site_id, url, path, timestamp) VALUES ('old-1', 'default', 'https://example.com/old', '/old', '2020-01-01 00:00:00')",
  )
  .execute(&state.db.pool)
  .await
  .unwrap();

  sqlx::query(
    "INSERT INTO pageviews (id, site_id, url, path, timestamp) VALUES ('new-1', 'default', 'https://example.com/new', '/new', datetime('now'))",
  )
  .execute(&state.db.pool)
  .await
  .unwrap();

  let deleted = my_analytics::analytics::retention::prune_old_data(&state.db.pool, 30)
    .await
    .unwrap();
  assert_eq!(deleted, 1);

  let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pageviews")
    .fetch_one(&state.db.pool)
    .await
    .unwrap();
  assert_eq!(remaining, 1);
}

#[tokio::test]
async fn bounce_rate_filtered_visitors_and_active_visitors_are_accurate() {
  let (app, state) = common::test_app_with_state().await;

  let first_res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/pageview")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::USER_AGENT, "Mozilla/5.0 Firefox/126.0")
        .header("x-forwarded-for", "203.0.113.50")
        .body(Body::from(
          json!({ "site_id": "default", "url": "https://example.com/" }).to_string(),
        ))
        .unwrap(),
    )
    .await
    .unwrap();
  let first_body: serde_json::Value =
    serde_json::from_slice(&first_res.into_body().collect().await.unwrap().to_bytes()).unwrap();
  let first_id = first_body["id"].as_str().unwrap();

  let _ = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/pageview/update")
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-forwarded-for", "203.0.113.50")
        .body(Body::from(
          json!({ "id": first_id, "duration_ms": 5000, "scroll_depth": 50 }).to_string(),
        ))
        .unwrap(),
    )
    .await
    .unwrap();

  let _ = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/pageview")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::USER_AGENT, "Mozilla/5.0 Firefox/126.0")
        .header("x-forwarded-for", "203.0.113.50")
        .body(Body::from(
          json!({ "site_id": "default", "url": "https://example.com/pricing" }).to_string(),
        ))
        .unwrap(),
    )
    .await
    .unwrap();

  let _ = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/pageview")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::USER_AGENT, "Mozilla/5.0 Chrome/125.0")
        .header("x-forwarded-for", "203.0.113.51")
        .body(Body::from(
          json!({ "site_id": "default", "url": "https://example.com/about" }).to_string(),
        ))
        .unwrap(),
    )
    .await
    .unwrap();

  let base_filter = my_analytics::analytics::metrics::QueryFilter {
    site_id: "default".to_string(),
    start: "2000-01-01 00:00:00".to_string(),
    end: "2099-12-31 23:59:59".to_string(),
    hourly: false,
    path: None,
    referrer: None,
    country: None,
    device: None,
    utm_source: None,
  };
  let all = my_analytics::analytics::metrics::get_core_metrics(&state.db.pool, &base_filter)
    .await
    .unwrap();
  assert_eq!(all.pageviews, 3);
  assert_eq!(all.visitors, 2);
  assert_eq!(all.bounce_rate, 50.0);
  assert_eq!(all.active_visitors, 2);

  let pricing_filter = my_analytics::analytics::metrics::QueryFilter {
    path: Some("/pricing".to_string()),
    ..base_filter.clone()
  };
  let pricing = my_analytics::analytics::metrics::get_core_metrics(&state.db.pool, &pricing_filter)
    .await
    .unwrap();
  assert_eq!(pricing.pageviews, 1);
  assert_eq!(pricing.visitors, 1);
  assert_eq!(pricing.active_visitors, 1);
}

#[tokio::test]
async fn filter_links_url_encode_special_characters() {
  let app = common::test_app().await;

  let _ = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/pageview")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::USER_AGENT, "Mozilla/5.0 Firefox/126.0")
        .body(Body::from(
          json!({
            "site_id": "default",
            "url": "https://example.com/x&site=other&range=12m"
          })
          .to_string(),
        ))
        .unwrap(),
    )
    .await
    .unwrap();

  let cookie = common::login_cookie(&app).await;
  let res = app
    .oneshot(
      Request::builder()
        .uri("/partials/pages?site=default&range=7d")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::OK);
  let html = String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec())
    .unwrap()
    .replace("&#x2f;", "/");
  assert!(html.contains("path=/x%26site%3Dother%26range%3D12m"));
  assert!(!html.contains("&site=other"));
}

#[tokio::test]
async fn breakdown_query_uses_covering_analytics_index() {
  let (_app, state) = common::test_app_with_state().await;

  let plan: Vec<(i64, i64, i64, String)> = sqlx::query_as(
    "EXPLAIN QUERY PLAN \
     SELECT COALESCE(NULLIF(path, ''), '(unknown)') AS label, \
            COUNT(*) AS count, \
            COUNT(DISTINCT COALESCE(visitor_day_hash, CASE WHEN is_unique_visitor = 1 THEN id ELSE NULL END)) AS visitors \
     FROM pageviews \
     WHERE site_id = 'default' AND timestamp >= '2026-01-01 00:00:00' AND timestamp <= '2026-12-31 23:59:59' \
     GROUP BY label ORDER BY count DESC LIMIT 20",
  )
  .fetch_all(&state.db.pool)
  .await
  .unwrap();

  let joined = plan
    .iter()
    .map(|(_, _, _, detail)| detail.as_str())
    .collect::<Vec<_>>()
    .join(" | ");
  assert!(
    joined.contains("COVERING INDEX idx_pageviews_analytics_covering"),
    "expected covering index in plan, got: {joined}"
  );
}

#[tokio::test]
async fn batched_retention_prunes_across_multiple_batches() {
  let (_app, state) = common::test_app_with_state().await;

  for i in 0..5 {
    sqlx::query(
      "INSERT INTO pageviews (id, site_id, url, path, timestamp) VALUES (?, 'default', 'https://example.com/old', '/old', '2020-01-01 00:00:00')",
    )
    .bind(format!("old-{i}"))
    .execute(&state.db.pool)
    .await
    .unwrap();
  }

  sqlx::query(
    "INSERT INTO pageviews (id, site_id, url, path, timestamp) VALUES ('new-keep', 'default', 'https://example.com/new', '/new', datetime('now'))",
  )
  .execute(&state.db.pool)
  .await
  .unwrap();

  let deleted = my_analytics::analytics::retention::prune_old_data_batched(&state.db.pool, 30, 2)
    .await
    .unwrap();
  assert_eq!(deleted, 5);

  let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pageviews")
    .fetch_one(&state.db.pool)
    .await
    .unwrap();
  assert_eq!(remaining, 1);
}

#[tokio::test]
async fn bounce_rate_never_exceeds_100_with_legacy_unhashed_rows() {
  let (_app, state) = common::test_app_with_state().await;

  sqlx::query(
    "INSERT INTO pageviews (id, site_id, url, path, is_unique_visitor, visitor_day_hash, timestamp) \
     VALUES ('leg-1', 'default', 'https://example.com/a', '/a', 1, NULL, '2026-12-20 10:00:00'), \
            ('leg-2', 'default', 'https://example.com/b', '/b', 0, NULL, '2026-12-20 10:01:00'), \
            ('leg-3', 'default', 'https://example.com/c', '/c', 0, NULL, '2026-12-20 10:02:00'), \
            ('leg-4', 'default', 'https://example.com/d', '/d', 0, NULL, '2026-12-20 10:03:00'), \
            ('new-1', 'default', 'https://example.com/a', '/a', 1, 'hash-a', '2026-12-26 10:00:00'), \
            ('new-2', 'default', 'https://example.com/b', '/b', 0, 'hash-a', '2026-12-26 10:01:00'), \
            ('new-3', 'default', 'https://example.com/a', '/a', 1, 'hash-b', '2026-12-26 10:02:00')",
  )
  .execute(&state.db.pool)
  .await
  .unwrap();

  let filter = my_analytics::analytics::metrics::QueryFilter {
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
  let metrics = my_analytics::analytics::metrics::get_core_metrics(&state.db.pool, &filter)
    .await
    .unwrap();
  assert_eq!(metrics.pageviews, 7);
  assert_eq!(metrics.visitors, 3);
  assert_eq!(metrics.bounce_rate, 50.0);
}
