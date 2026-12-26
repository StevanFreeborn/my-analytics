mod common;

use axum::{
  body::Body,
  http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use serde_json::json;
use tower::ServiceExt;

async fn ingest_one_pageview(app: &axum::Router) {
  let payload = json!({
    "site_id": "default",
    "url": "https://localhost/hello?utm_source=blog",
    "referrer": "https://example.org/"
  })
  .to_string();

  let res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/pageview")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::USER_AGENT, "Mozilla/5.0 Firefox/126.0")
        .header("x-forwarded-for", "198.51.100.5")
        .body(Body::from(payload))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn public_dashboard_accessible_only_when_enabled() {
  let app = common::test_app().await;
  ingest_one_pageview(&app).await;

  // Private by default -> 404
  let res = app
    .clone()
    .oneshot(
      Request::builder()
        .uri("/public/localhost")
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::NOT_FOUND);

  // Enable public dashboard as admin
  let (cookie, csrf) = common::login_with_csrf(&app).await;
  let res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/sites/default/toggle-public")
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::SEE_OTHER);

  // Now accessible without auth
  let res = app
    .oneshot(
      Request::builder()
        .uri("/public/localhost?range=7d")
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::OK);
  let html = String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec())
    .unwrap()
    .replace("&#x2f;", "/");
  assert!(html.contains("localhost"));
  assert!(html.contains("/hello"));
}

#[tokio::test]
async fn stats_api_returns_json_summary_and_breakdowns() {
  let app = common::test_app().await;
  ingest_one_pageview(&app).await;
  let cookie = common::login_cookie(&app).await;

  let res = app
    .oneshot(
      Request::builder()
        .uri("/api/v1/stats?site=default&range=7d")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();

  assert_eq!(res.status(), StatusCode::OK);
  let body: serde_json::Value =
    serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
  assert_eq!(body["metrics"]["pageviews"], 1);
  assert_eq!(body["metrics"]["visitors"], 1);
  assert_eq!(body["pages"][0]["label"], "/hello");
}

#[tokio::test]
async fn export_csv_and_json_return_filtered_pageviews() {
  let app = common::test_app().await;
  ingest_one_pageview(&app).await;
  let cookie = common::login_cookie(&app).await;

  // CSV export
  let res = app
    .clone()
    .oneshot(
      Request::builder()
        .uri("/api/export/csv?site=default&range=7d")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::OK);
  assert!(
    res
      .headers()
      .get(header::CONTENT_TYPE)
      .unwrap()
      .to_str()
      .unwrap()
      .contains("text/csv")
  );
  let csv =
    String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
  assert!(csv.contains("timestamp,path,referrer,utm_source,device_type,browser,os,country"));
  assert!(csv.contains("/hello"));

  // JSON export
  let res = app
    .oneshot(
      Request::builder()
        .uri("/api/export/json?site=default&range=7d")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::OK);
  let rows: Vec<serde_json::Value> =
    serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
  assert_eq!(rows.len(), 1);
  assert_eq!(rows[0]["path"], "/hello");
}

#[tokio::test]
async fn public_dashboard_validates_custom_dates_and_rate_limits() {
  let (app, state) = common::test_app_with_state().await;

  sqlx::query("UPDATE sites SET public_dashboard = 1 WHERE id = 'default'")
    .execute(&state.db.pool)
    .await
    .unwrap();

  let bad_date = app
    .clone()
    .oneshot(
      Request::builder()
        .uri("/public/localhost?range=custom&start=not-a-date&end=2026-01-01")
        .header("x-forwarded-for", "198.51.100.200")
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(bad_date.status(), StatusCode::BAD_REQUEST);

  let huge_range = app
    .clone()
    .oneshot(
      Request::builder()
        .uri("/public/localhost?range=custom&start=2020-01-01&end=2026-01-01")
        .header("x-forwarded-for", "198.51.100.200")
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(huge_range.status(), StatusCode::BAD_REQUEST);

  for _ in 0..60 {
    let _ = app
      .clone()
      .oneshot(
        Request::builder()
          .uri("/public/localhost?range=7d")
          .header("x-forwarded-for", "198.51.100.201")
          .body(Body::empty())
          .unwrap(),
      )
      .await
      .unwrap();
  }

  let limited = app
    .oneshot(
      Request::builder()
        .uri("/public/localhost?range=7d")
        .header("x-forwarded-for", "198.51.100.201")
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn export_applies_filters_and_streams_rows() {
  let (app, state) = common::test_app_with_state().await;
  let cookie = common::login_cookie(&app).await;

  sqlx::query(
    "INSERT INTO pageviews (id, site_id, url, path, timestamp) VALUES \
     ('e1', 'default', 'https://example.com/only-this', '/only-this', datetime('now')), \
     ('e2', 'default', 'https://example.com/other', '/other', datetime('now'))",
  )
  .execute(&state.db.pool)
  .await
  .unwrap();

  let res = app
    .oneshot(
      Request::builder()
        .uri("/api/export/csv?site=default&range=7d&path=/only-this")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::OK);
  let csv =
    String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
  assert!(csv.contains("/only-this"));
  assert!(!csv.contains("/other"));
}
