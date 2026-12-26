mod common;

use axum::{
  body::Body,
  http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use serde_json::json;
use tower::ServiceExt;

#[tokio::test]
async fn tracker_js_and_latest_js_are_public_with_cors_and_cache_headers() {
  let app = common::test_app().await;

  for uri in ["/tracker.js", "/latest.js"] {
    let res = app
      .clone()
      .oneshot(
        Request::builder()
          .uri(uri)
          .header(header::ORIGIN, "https://blog.example.com")
          .body(Body::empty())
          .unwrap(),
      )
      .await
      .unwrap();

    assert_eq!(res.status(), StatusCode::OK, "failed for {uri}");
    assert_eq!(
      res
        .headers()
        .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        .unwrap(),
      "*"
    );
    assert!(
      res
        .headers()
        .get(header::CONTENT_TYPE)
        .unwrap()
        .to_str()
        .unwrap()
        .contains("javascript")
    );
  }
}

#[tokio::test]
async fn ingest_pageview_deduplicates_unique_visitors_per_day_and_parses_ua() {
  let (app, state) = common::test_app_with_state().await;

  let payload = json!({
    "site_id": "default",
    "url": "https://example.com/posts/hello?utm_source=hn&utm_medium=social",
    "referrer": "https://news.ycombinator.com/",
    "timezone": "America/Chicago",
    "screen_width": 1440,
    "screen_height": 900
  })
  .to_string();

  let ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/125.0.0.0 Safari/537.36";

  // First hit from IP 203.0.113.10 -> unique visitor
  let res1 = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/pageview")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::USER_AGENT, ua)
        .header("x-forwarded-for", "203.0.113.10")
        .body(Body::from(payload.clone()))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res1.status(), StatusCode::OK);
  let body1: serde_json::Value =
    serde_json::from_slice(&res1.into_body().collect().await.unwrap().to_bytes()).unwrap();
  let id1 = body1["id"].as_str().unwrap().to_string();

  // Second hit from same IP + UA + site -> NOT unique visitor
  let res2 = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/pageview")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::USER_AGENT, ua)
        .header("x-forwarded-for", "203.0.113.10")
        .body(Body::from(payload))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res2.status(), StatusCode::OK);
  let body2: serde_json::Value =
    serde_json::from_slice(&res2.into_body().collect().await.unwrap().to_bytes()).unwrap();
  let id2 = body2["id"].as_str().unwrap().to_string();

  let (path, utm_source, browser, os, device, unique1): (String, Option<String>, Option<String>, Option<String>, Option<String>, i64) =
    sqlx::query_as(
      "SELECT path, utm_source, browser, os, device_type, is_unique_visitor FROM pageviews WHERE id = ?",
    )
    .bind(&id1)
    .fetch_one(&state.db.pool)
    .await
    .unwrap();

  assert_eq!(path, "/posts/hello");
  assert_eq!(utm_source.as_deref(), Some("hn"));
  assert_eq!(browser.as_deref(), Some("Chrome"));
  assert_eq!(os.as_deref(), Some("Windows"));
  assert_eq!(device.as_deref(), Some("Desktop"));
  assert_eq!(unique1, 1);

  let unique2: i64 = sqlx::query_scalar("SELECT is_unique_visitor FROM pageviews WHERE id = ?")
    .bind(&id2)
    .fetch_one(&state.db.pool)
    .await
    .unwrap();
  assert_eq!(unique2, 0);
}

#[tokio::test]
async fn ingest_pageview_filters_known_bots() {
  let (app, state) = common::test_app_with_state().await;

  let payload = json!({
    "site_id": "default",
    "url": "https://example.com/"
  })
  .to_string();

  let res = app
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/pageview")
        .header(header::CONTENT_TYPE, "application/json")
        .header(
          header::USER_AGENT,
          "Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)",
        )
        .body(Body::from(payload))
        .unwrap(),
    )
    .await
    .unwrap();

  assert_eq!(res.status(), StatusCode::OK);

  let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pageviews")
    .fetch_one(&state.db.pool)
    .await
    .unwrap();
  assert_eq!(count, 0);
}

#[tokio::test]
async fn update_pageview_records_duration_scroll_and_exit_page() {
  let (app, state) = common::test_app_with_state().await;

  let create_payload = json!({
    "site_id": "default",
    "url": "https://example.com/about"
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
        .body(Body::from(create_payload))
        .unwrap(),
    )
    .await
    .unwrap();
  let body: serde_json::Value =
    serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
  let id = body["id"].as_str().unwrap().to_string();

  let update_payload = json!({
    "id": id,
    "duration_ms": 12500,
    "scroll_depth": 80
  })
  .to_string();

  let res = app
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/pageview/update")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(update_payload))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::NO_CONTENT);

  let (duration, scroll, exit): (Option<i64>, Option<i64>, i64) =
    sqlx::query_as("SELECT duration_ms, scroll_depth, exit_page FROM pageviews WHERE id = ?")
      .bind(&id)
      .fetch_one(&state.db.pool)
      .await
      .unwrap();
  assert_eq!(duration, Some(12500));
  assert_eq!(scroll, Some(80));
  assert_eq!(exit, 1);
}

#[tokio::test]
async fn ingest_custom_event_stores_metadata() {
  let (app, state) = common::test_app_with_state().await;

  let payload = json!({
    "site_id": "default",
    "event_name": "signup_click",
    "url": "https://example.com/pricing",
    "metadata": { "plan": "pro" }
  })
  .to_string();

  let res = app
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/event")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::USER_AGENT, "Mozilla/5.0 Firefox/126.0")
        .body(Body::from(payload))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::OK);

  let (name, path, meta): (String, String, Option<String>) =
    sqlx::query_as("SELECT event_name, path, metadata FROM events LIMIT 1")
      .fetch_one(&state.db.pool)
      .await
      .unwrap();
  assert_eq!(name, "signup_click");
  assert_eq!(path, "/pricing");
  assert!(meta.unwrap().contains("pro"));
}

#[tokio::test]
async fn pixel_gif_records_pageview_and_returns_transparent_gif() {
  let (app, state) = common::test_app_with_state().await;

  let res = app
    .oneshot(
      Request::builder()
        .uri("/api/pixel.gif?s=default&u=https%3A%2F%2Fexample.com%2Fnoscript")
        .header(header::USER_AGENT, "Mozilla/5.0 Safari/605.1.15")
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();

  assert_eq!(res.status(), StatusCode::OK);
  assert_eq!(
    res.headers().get(header::CONTENT_TYPE).unwrap(),
    "image/gif"
  );

  let path: String = sqlx::query_scalar("SELECT path FROM pageviews LIMIT 1")
    .fetch_one(&state.db.pool)
    .await
    .unwrap();
  assert_eq!(path, "/noscript");
}

#[tokio::test]
async fn ingest_rejects_unknown_site_id() {
  let (app, state) = common::test_app_with_state().await;

  let payload = json!({
    "site_id": "nonexistent-site",
    "url": "https://example.com/"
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
        .body(Body::from(payload))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::NOT_FOUND);

  let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pageviews")
    .fetch_one(&state.db.pool)
    .await
    .unwrap();
  assert_eq!(count, 0);
}

#[tokio::test]
async fn tracker_js_supports_ma_ignore_opt_out() {
  let app = common::test_app().await;

  let res = app
    .oneshot(
      Request::builder()
        .uri("/tracker.js")
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::OK);
  let js = String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
  assert!(js.contains("ma_ignore"));
}

#[tokio::test]
async fn pixel_drops_unknown_site_and_rate_limits() {
  let (app, state) = common::test_app_with_state().await;

  let res = app
    .clone()
    .oneshot(
      Request::builder()
        .uri("/api/pixel.gif?s=no-such-site&u=https%3A%2F%2Fexample.com%2Fghost")
        .header(header::USER_AGENT, "Mozilla/5.0 Safari/605.1.15")
        .header("x-forwarded-for", "198.51.100.10")
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::OK);

  let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pageviews")
    .fetch_one(&state.db.pool)
    .await
    .unwrap();
  assert_eq!(count, 0);

  for _ in 0..120 {
    let _ = app
      .clone()
      .oneshot(
        Request::builder()
          .uri("/api/pixel.gif?s=default&u=https%3A%2F%2Fexample.com%2Fok")
          .header(header::USER_AGENT, "Mozilla/5.0 Safari/605.1.15")
          .header("x-forwarded-for", "198.51.100.11")
          .body(Body::empty())
          .unwrap(),
      )
      .await
      .unwrap();
  }

  let limited = app
    .oneshot(
      Request::builder()
        .uri("/api/pixel.gif?s=default&u=https%3A%2F%2Fexample.com%2Fextra")
        .header(header::USER_AGENT, "Mozilla/5.0 Safari/605.1.15")
        .header("x-forwarded-for", "198.51.100.11")
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn update_pageview_clamps_duration_and_scroll_depth() {
  let (app, state) = common::test_app_with_state().await;

  let pv_res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/pageview")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::USER_AGENT, "Mozilla/5.0 Firefox/126.0")
        .body(Body::from(
          json!({ "site_id": "default", "url": "https://example.com/clamp" }).to_string(),
        ))
        .unwrap(),
    )
    .await
    .unwrap();
  let body: serde_json::Value =
    serde_json::from_slice(&pv_res.into_body().collect().await.unwrap().to_bytes()).unwrap();
  let id = body["id"].as_str().unwrap();

  let upd = app
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/pageview/update")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
          json!({
            "id": id,
            "duration_ms": 999_999_999_999i64,
            "scroll_depth": 1_000_000i64
          })
          .to_string(),
        ))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(upd.status(), StatusCode::NO_CONTENT);

  let (duration_ms, scroll_depth): (i64, i64) =
    sqlx::query_as("SELECT duration_ms, scroll_depth FROM pageviews WHERE id = ?")
      .bind(id)
      .fetch_one(&state.db.pool)
      .await
      .unwrap();
  assert_eq!(duration_ms, 86_400_000);
  assert_eq!(scroll_depth, 100);
}

#[tokio::test]
async fn ingest_rejects_oversize_body_and_non_http_url() {
  let app = common::test_app().await;

  let big = "a".repeat(20 * 1024);
  let oversize_res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/pageview")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::USER_AGENT, "Mozilla/5.0 Firefox/126.0")
        .body(Body::from(
          json!({ "site_id": "default", "url": format!("https://example.com/{big}") }).to_string(),
        ))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(oversize_res.status(), StatusCode::PAYLOAD_TOO_LARGE);

  let bad_scheme = app
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/pageview")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::USER_AGENT, "Mozilla/5.0 Firefox/126.0")
        .body(Body::from(
          json!({ "site_id": "default", "url": "javascript:alert(1)" }).to_string(),
        ))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(bad_scheme.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn bot_cannot_bypass_filtering_with_payload_user_agent() {
  let (app, state) = common::test_app_with_state().await;

  let payload = json!({
    "site_id": "default",
    "url": "https://example.com/bot-spoof",
    "user_agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Firefox/126.0"
  })
  .to_string();

  let res = app
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/pageview")
        .header(header::CONTENT_TYPE, "application/json")
        .header(
          header::USER_AGENT,
          "Googlebot/2.1 (+http://www.google.com/bot.html)",
        )
        .body(Body::from(payload))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::OK);

  let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pageviews")
    .fetch_one(&state.db.pool)
    .await
    .unwrap();
  assert_eq!(count, 0);
}

#[tokio::test]
async fn ingest_strips_non_utm_query_params_and_raw_user_agent() {
  let (app, state) = common::test_app_with_state().await;

  let res = app
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/pageview")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::USER_AGENT, "Mozilla/5.0 Firefox/126.0")
        .body(Body::from(
          json!({
            "site_id": "default",
            "url": "https://example.com/reset?token=secret123&utm_source=newsletter#frag",
            "referrer": "https://gitea.example.com/repo/commit/abc?__cf_chl_tk=secret#top"
          })
          .to_string(),
        ))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::OK);

  let (url, referrer, ua): (String, Option<String>, Option<String>) =
    sqlx::query_as("SELECT url, referrer, user_agent FROM pageviews LIMIT 1")
      .fetch_one(&state.db.pool)
      .await
      .unwrap();
  assert_eq!(url, "https://example.com/reset?utm_source=newsletter");
  assert_eq!(
    referrer.as_deref(),
    Some("https://gitea.example.com/repo/commit/abc")
  );
  assert!(ua.is_none());
}

#[tokio::test]
async fn ignored_ip_is_checked_before_rate_limiter() {
  let (app, state) = common::test_app_with_state().await;

  sqlx::query("INSERT INTO ignored_ips (ip, label, created_at) VALUES (?, ?, ?)")
    .bind("198.51.100.77")
    .bind("owner")
    .bind("2026-01-01T00:00:00Z")
    .execute(&state.db.pool)
    .await
    .unwrap();
  state.ingest_cache.invalidate_ignored_ips();

  for _ in 0..125 {
    let res = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri("/api/pageview")
          .header(header::CONTENT_TYPE, "application/json")
          .header(header::USER_AGENT, "Mozilla/5.0 Firefox/126.0")
          .header("x-forwarded-for", "198.51.100.77")
          .body(Body::from(
            json!({ "site_id": "default", "url": "https://example.com/ignored" }).to_string(),
          ))
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
  }

  let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pageviews")
    .fetch_one(&state.db.pool)
    .await
    .unwrap();
  assert_eq!(count, 0);
}
