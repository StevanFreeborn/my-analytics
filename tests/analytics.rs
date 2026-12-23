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
