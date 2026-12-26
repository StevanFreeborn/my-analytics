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
  let (csrf_cookie, csrf_token) = common::fetch_csrf(&app).await;

  for _ in 0..10 {
    let res = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri("/login")
          .header(header::COOKIE, &csrf_cookie)
          .header("x-csrf-token", &csrf_token)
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
        .header(header::COOKIE, &csrf_cookie)
        .header("x-csrf-token", &csrf_token)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("x-forwarded-for", "198.51.100.99")
        .body(Body::from("username=admin&password=wrong"))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(blocked.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn replaying_cookie_after_logout_is_rejected() {
  let app = common::test_app().await;
  let (cookie, csrf) = common::login_with_csrf(&app).await;

  let logout_res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/logout")
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(logout_res.status(), StatusCode::SEE_OTHER);

  let replay_res = app
    .oneshot(
      Request::builder()
        .uri("/")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(replay_res.status(), StatusCode::SEE_OTHER);
  assert_eq!(
    replay_res.headers().get(header::LOCATION).unwrap(),
    "/login"
  );
}

#[tokio::test]
async fn password_change_invalidates_other_sessions() {
  let app = common::test_app().await;
  let (cookie_a, csrf_a) = common::login_with_csrf(&app).await;
  let cookie_b = common::login_cookie(&app).await;

  let change_res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/settings/password")
        .header(header::COOKIE, &cookie_a)
        .header("x-csrf-token", &csrf_a)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(
          "current_password=testpass&new_password=newsecret123",
        ))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(change_res.status(), StatusCode::SEE_OTHER);

  // Current session A remains valid
  let a_res = app
    .clone()
    .oneshot(
      Request::builder()
        .uri("/")
        .header(header::COOKIE, &cookie_a)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(a_res.status(), StatusCode::OK);

  // Other session B is invalidated
  let b_res = app
    .oneshot(
      Request::builder()
        .uri("/")
        .header(header::COOKIE, &cookie_b)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(b_res.status(), StatusCode::SEE_OTHER);
  assert_eq!(b_res.headers().get(header::LOCATION).unwrap(), "/login");
}

#[tokio::test]
async fn expired_session_is_rejected() {
  let (app, state) = common::test_app_with_state().await;
  let cookie = common::login_cookie(&app).await;

  sqlx::query("UPDATE sessions SET expires_at = '2020-01-01T00:00:00+00:00'")
    .execute(&state.db.pool)
    .await
    .unwrap();

  let res = app
    .oneshot(
      Request::builder()
        .uri("/")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::SEE_OTHER);
  assert_eq!(res.headers().get(header::LOCATION).unwrap(), "/login");
}

#[tokio::test]
async fn untrusted_peer_cannot_bypass_rate_limit_with_forged_cf_header() {
  let app = common::test_app().await;
  let (csrf_cookie, csrf_token) = common::fetch_csrf(&app).await;
  let peer: std::net::SocketAddr = "198.51.100.50:40000".parse().unwrap();

  for i in 0..10 {
    let mut req = Request::builder()
      .method("POST")
      .uri("/login")
      .header(header::COOKIE, &csrf_cookie)
      .header("x-csrf-token", &csrf_token)
      .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
      .header("cf-connecting-ip", format!("203.0.113.{}", i + 1))
      .body(Body::from("username=admin&password=wrong"))
      .unwrap();
    req
      .extensions_mut()
      .insert(axum::extract::ConnectInfo(peer));

    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
  }

  let mut blocked_req = Request::builder()
    .method("POST")
    .uri("/login")
    .header(header::COOKIE, &csrf_cookie)
    .header("x-csrf-token", &csrf_token)
    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
    .header("cf-connecting-ip", "203.0.113.99")
    .body(Body::from("username=admin&password=wrong"))
    .unwrap();
  blocked_req
    .extensions_mut()
    .insert(axum::extract::ConnectInfo(peer));

  let blocked = app.oneshot(blocked_req).await.unwrap();
  assert_eq!(blocked.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn post_without_csrf_token_is_rejected() {
  let app = common::test_app().await;

  let login_res = app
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
  assert_eq!(login_res.status(), StatusCode::FORBIDDEN);

  let cookie = common::login_cookie(&app).await;
  let site_res = app
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/sites")
        .header(header::COOKIE, &cookie)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("domain=csrf-test.example.com"))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(site_res.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn cross_site_fetch_or_origin_is_rejected() {
  let app = common::test_app().await;
  let (cookie, csrf) = common::login_with_csrf(&app).await;

  let res = app
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/sites")
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .header("sec-fetch-site", "cross-site")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("domain=evil.example.com"))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn responses_include_security_headers_and_sri_without_inline_scripts() {
  let app = common::test_app().await;

  let login_res = app
    .clone()
    .oneshot(
      Request::builder()
        .uri("/login")
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(login_res.status(), StatusCode::OK);
  assert_eq!(login_res.headers().get("x-frame-options").unwrap(), "DENY");
  assert_eq!(
    login_res.headers().get("x-content-type-options").unwrap(),
    "nosniff"
  );
  assert_eq!(
    login_res.headers().get("referrer-policy").unwrap(),
    "strict-origin-when-cross-origin"
  );
  let csp = login_res
    .headers()
    .get("content-security-policy")
    .expect("expected CSP header")
    .to_str()
    .unwrap();
  assert!(csp.contains("frame-ancestors 'none'"));
  assert!(csp.contains("default-src 'self'"));

  let cookie = common::login_cookie(&app).await;
  let dash_res = app
    .oneshot(
      Request::builder()
        .uri("/")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(dash_res.status(), StatusCode::OK);
  let html = String::from_utf8(
    http_body_util::BodyExt::collect(dash_res.into_body())
      .await
      .unwrap()
      .to_bytes()
      .to_vec(),
  )
  .unwrap();
  assert!(html.contains("integrity=\"sha384-"));
  assert!(!html.contains("<script>"));
}

#[tokio::test]
async fn csrf_accepts_x_forwarded_host_from_trusted_proxy_and_rejects_untrusted() {
  let app = common::test_app().await;
  let (csrf_cookie, csrf_token) = common::fetch_csrf(&app).await;

  let trusted_res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/login")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(header::COOKIE, &csrf_cookie)
        .header(header::HOST, "localhost:3000")
        .header("x-forwarded-host", "analytics.example.com")
        .header(header::ORIGIN, "https://analytics.example.com")
        .body(Body::from(format!(
          "csrf_token={csrf_token}&username=admin&password=test-password"
        )))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(trusted_res.status(), StatusCode::UNAUTHORIZED);

  let mut untrusted_req = Request::builder()
    .method("POST")
    .uri("/login")
    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
    .header(header::COOKIE, &csrf_cookie)
    .header(header::HOST, "localhost:3000")
    .header("x-forwarded-host", "evil.example")
    .header(header::ORIGIN, "https://evil.example")
    .body(Body::from(format!(
      "csrf_token={csrf_token}&username=admin&password=test-password"
    )))
    .unwrap();
  untrusted_req
    .extensions_mut()
    .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
      [198, 51, 100, 9],
      12345,
    ))));
  let untrusted_res = app.oneshot(untrusted_req).await.unwrap();
  assert_eq!(untrusted_res.status(), StatusCode::FORBIDDEN);
}
