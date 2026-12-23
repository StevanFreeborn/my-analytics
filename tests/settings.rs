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
  let cookie = common::login_cookie(&app).await;

  let res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/settings/password")
        .header(header::COOKIE, &cookie)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(
          "current_password=testpass&new_password=newsecret123",
        ))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::SEE_OTHER);

  // Old password no longer works
  let old_login = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/login")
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
  let cookie = common::login_cookie(&app).await;

  // Create API key via settings
  let res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/settings/api-keys")
        .header(header::COOKIE, &cookie)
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
