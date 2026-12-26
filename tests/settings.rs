mod common;

use axum::{
  body::Body,
  http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use tower::ServiceExt;

#[tokio::test]
async fn password_change_updates_admin_credentials() {
  let app = common::test_app().await;
  let (cookie, csrf) = common::login_with_csrf(&app).await;

  let res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/settings/password")
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(
          "current_password=testpass&new_password=newsecret123",
        ))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::SEE_OTHER);

  let (csrf_cookie, csrf_token) = common::fetch_csrf(&app).await;

  // Old password no longer works
  let old_login = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/login")
        .header(header::COOKIE, &csrf_cookie)
        .header("x-csrf-token", &csrf_token)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("x-forwarded-for", "198.51.100.41")
        .body(Body::from("username=admin&password=testpass"))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(old_login.status(), StatusCode::UNAUTHORIZED);

  // New password works
  let new_login = app
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/login")
        .header(header::COOKIE, &csrf_cookie)
        .header("x-csrf-token", &csrf_token)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("x-forwarded-for", "198.51.100.42")
        .body(Body::from("username=admin&password=newsecret123"))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(new_login.status(), StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn api_key_creation_and_bearer_auth_on_stats_api() {
  let app = common::test_app().await;
  let (cookie, csrf) = common::login_with_csrf(&app).await;

  // Create API key via settings
  let res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/settings/api-keys")
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("name=cli-script"))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::OK);
  let html =
    String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();

  // Extract generated token (ma_...)
  let start = html
    .find("ma_")
    .expect("expected generated ma_ token in response");
  let token: String = html[start..]
    .chars()
    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
    .collect();
  assert!(token.len() > 20);

  // Use Bearer token on /api/v1/stats WITHOUT session cookie
  let stats_res = app
    .oneshot(
      Request::builder()
        .uri("/api/v1/stats?site=default&range=7d")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(stats_res.status(), StatusCode::OK);
}

#[tokio::test]
async fn ignored_ip_management_and_ingest_exclusion() {
  let (app, state) = common::test_app_with_state().await;
  let (cookie, csrf) = common::login_with_csrf(&app).await;

  // Add ignored IP via settings
  let res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/settings/ignored-ips")
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("ip=203.0.113.77&label=Home"))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::SEE_OTHER);

  // Pageview from ignored IP is silently dropped
  let payload = serde_json::json!({
    "site_id": "default",
    "url": "https://example.com/secret"
  })
  .to_string();

  let pv_res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/pageview")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::USER_AGENT, "Mozilla/5.0 Firefox/126.0")
        .header("x-forwarded-for", "203.0.113.77")
        .body(Body::from(payload.clone()))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(pv_res.status(), StatusCode::OK);

  let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pageviews")
    .fetch_one(&state.db.pool)
    .await
    .unwrap();
  assert_eq!(count, 0);

  // Remove ignored IP
  let id: String = sqlx::query_scalar("SELECT id FROM ignored_ips WHERE ip = ?")
    .bind("203.0.113.77")
    .fetch_one(&state.db.pool)
    .await
    .unwrap();

  let del_res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri(format!("/settings/ignored-ips/{id}/delete"))
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(del_res.status(), StatusCode::SEE_OTHER);

  // Pageview from that IP is now recorded
  let pv_res2 = app
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/pageview")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::USER_AGENT, "Mozilla/5.0 Firefox/126.0")
        .header("x-forwarded-for", "203.0.113.77")
        .body(Body::from(payload))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(pv_res2.status(), StatusCode::OK);

  let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pageviews")
    .fetch_one(&state.db.pool)
    .await
    .unwrap();
  assert_eq!(count, 1);
}

#[tokio::test]
async fn ipv6_current_ip_suggests_slash_64_and_cidr_excludes_subnet() {
  let (app, state) = common::test_app_with_state().await;
  let (cookie, csrf) = common::login_with_csrf(&app).await;

  // Settings page suggests /64 prefix for IPv6 clients
  let res = app
    .clone()
    .oneshot(
      Request::builder()
        .uri("/settings")
        .header(header::COOKIE, &cookie)
        .header("x-forwarded-for", "2605:a601:2137:6d00:45c7:d443:f713:7ce5")
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::OK);
  let html = String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec())
    .unwrap()
    .replace("&#x2f;", "/");
  assert!(html.contains("2605:a601:2137:6d00::/64"));

  // Add the /64 CIDR
  let add_res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/settings/ignored-ips")
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(
          "ip=2605%3Aa601%3A2137%3A6d00%3A%3A%2F64&label=Home+IPv6",
        ))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(add_res.status(), StatusCode::SEE_OTHER);

  let payload = serde_json::json!({
    "site_id": "default",
    "url": "https://example.com/v6"
  })
  .to_string();

  // Different host in same /64 -> ignored
  let ignored_res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/pageview")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::USER_AGENT, "Mozilla/5.0 Firefox/126.0")
        .header("x-forwarded-for", "2605:a601:2137:6d00:1111:2222:3333:4444")
        .body(Body::from(payload.clone()))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(ignored_res.status(), StatusCode::OK);

  // Different /64 -> recorded
  let allowed_res = app
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/pageview")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::USER_AGENT, "Mozilla/5.0 Firefox/126.0")
        .header("x-forwarded-for", "2605:a601:2137:9999::1")
        .body(Body::from(payload))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(allowed_res.status(), StatusCode::OK);

  let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pageviews")
    .fetch_one(&state.db.pool)
    .await
    .unwrap();
  assert_eq!(count, 1);
}

#[tokio::test]
async fn password_change_requires_at_least_12_characters() {
  let app = common::test_app().await;
  let (cookie, csrf) = common::login_with_csrf(&app).await;

  let res = app
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/settings/password")
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(
          "current_password=testpass&new_password=short11char",
        ))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::BAD_REQUEST);
}
