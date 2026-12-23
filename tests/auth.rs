mod common;

use axum::{
  body::Body,
  http::{Request, StatusCode, header},
};
use tower::ServiceExt;

#[tokio::test]
async fn dashboard_redirects_to_login_when_unauthenticated() {
  let app = common::test_app().await;

  let response = app
    .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
    .await
    .unwrap();

  assert_eq!(response.status(), StatusCode::SEE_OTHER);
  assert_eq!(response.headers().get(header::LOCATION).unwrap(), "/login");
}

#[tokio::test]
async fn auth_routes_do_not_expose_wildcard_cors() {
  let app = common::test_app().await;

  let response = app
    .oneshot(
      Request::builder()
        .uri("/login")
        .header(header::ORIGIN, "https://evil.example")
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();

  assert_eq!(response.status(), StatusCode::OK);
  assert!(
    response
      .headers()
      .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
      .is_none(),
    "auth routes should not expose Access-Control-Allow-Origin"
  );
}

#[tokio::test]
async fn login_rate_limits_excessive_attempts_per_ip() {
  let app = common::test_app().await;

  for _ in 0..10 {
    let res = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri("/login")
          .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
          .header("x-forwarded-for", "198.51.100.99")
          .body(Body::from("username=admin&password=wrong"))
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
  }

  let blocked = app
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/login")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("x-forwarded-for", "198.51.100.99")
        .body(Body::from("username=admin&password=wrong"))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(blocked.status(), StatusCode::TOO_MANY_REQUESTS);
}
