mod common;

use axum::{
  body::Body,
  http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use tower::ServiceExt;

#[tokio::test]
async fn mfa_setup_login_totp_recovery_code_and_disable_flow() {
  let (app, state) = common::test_app_with_state().await;
  let cookie = common::login_cookie(&app).await;

  // 1. Start MFA setup -> returns QR code + secret
  let setup_res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/settings/mfa/setup")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(setup_res.status(), StatusCode::OK);
  let setup_html = String::from_utf8(
    setup_res
      .into_body()
      .collect()
      .await
      .unwrap()
      .to_bytes()
      .to_vec(),
  )
  .unwrap()
  .replace("&#x2f;", "/");
  assert!(setup_html.contains("data:image/png;base64,"));

  // Fetch pending secret from DB and generate a valid current TOTP code
  let secret: String = sqlx::query_scalar("SELECT totp_secret FROM users WHERE username = 'admin'")
    .fetch_one(&state.db.pool)
    .await
    .unwrap();
  let code = my_analytics::mfa::generate_current_code("admin", &secret).unwrap();

  // 2. Confirm MFA setup with valid TOTP code -> returns 8 recovery codes
  let confirm_res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/settings/mfa/confirm")
        .header(header::COOKIE, &cookie)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(format!("code={code}")))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(confirm_res.status(), StatusCode::OK);
  let confirm_html = String::from_utf8(
    confirm_res
      .into_body()
      .collect()
      .await
      .unwrap()
      .to_bytes()
      .to_vec(),
  )
  .unwrap();

  let recovery_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM recovery_codes")
    .fetch_one(&state.db.pool)
    .await
    .unwrap();
  assert_eq!(recovery_count, 8);

  // Extract first XXXX-XXXX recovery code from rendered HTML
  let recovery_code = confirm_html
    .split("<code>")
    .skip(1)
    .filter_map(|part| part.split("</code>").next())
    .find(|s| s.len() == 9 && s.as_bytes()[4] == b'-')
    .expect("expected XXXX-XXXX recovery code in response")
    .to_string();

  // 3. Logging in now redirects to /login/mfa with pending cookie (not / directly)
  let login_res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/login")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("x-forwarded-for", "198.51.100.61")
        .body(Body::from("username=admin&password=testpass"))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(login_res.status(), StatusCode::SEE_OTHER);
  assert_eq!(
    login_res.headers().get(header::LOCATION).unwrap(),
    "/login/mfa"
  );
  let pending_cookie = login_res
    .headers()
    .get(header::SET_COOKIE)
    .unwrap()
    .to_str()
    .unwrap()
    .split(';')
    .next()
    .unwrap()
    .to_string();

  // 4. Invalid TOTP code is rejected with 401
  let bad_mfa = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/login/mfa")
        .header(header::COOKIE, &pending_cookie)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("x-forwarded-for", "198.51.100.62")
        .body(Body::from("code=000000"))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(bad_mfa.status(), StatusCode::UNAUTHORIZED);

  // 5. Valid recovery code succeeds and grants session cookie
  let ok_recovery = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/login/mfa")
        .header(header::COOKIE, &pending_cookie)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("x-forwarded-for", "198.51.100.63")
        .body(Body::from(format!("code={recovery_code}")))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(ok_recovery.status(), StatusCode::SEE_OTHER);
  assert_eq!(ok_recovery.headers().get(header::LOCATION).unwrap(), "/");

  // 6. Reusing the same recovery code fails (single-use)
  let reuse_res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/login/mfa")
        .header(header::COOKIE, &pending_cookie)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("x-forwarded-for", "198.51.100.64")
        .body(Body::from(format!("code={recovery_code}")))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(reuse_res.status(), StatusCode::UNAUTHORIZED);

  // 7. Disable MFA requires current password
  let disable_res = app
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/settings/mfa/disable")
        .header(header::COOKIE, &cookie)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("current_password=testpass"))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(disable_res.status(), StatusCode::SEE_OTHER);

  let enabled: i64 = sqlx::query_scalar("SELECT mfa_enabled FROM users WHERE username = 'admin'")
    .fetch_one(&state.db.pool)
    .await
    .unwrap();
  assert_eq!(enabled, 0);
}

#[tokio::test]
async fn cli_reset_mfa_clears_secret_and_recovery_codes() {
  let (_app, state) = common::test_app_with_state().await;

  sqlx::query(
    "UPDATE users SET totp_secret = 'JBSWY3DPEHPK3PXP', mfa_enabled = 1 WHERE username = 'admin'",
  )
  .execute(&state.db.pool)
  .await
  .unwrap();

  let reset = my_analytics::mfa::reset_mfa_for_user(&state.db.pool, "admin")
    .await
    .unwrap();
  assert!(reset);

  let (enabled, secret): (i64, Option<String>) =
    sqlx::query_as("SELECT mfa_enabled, totp_secret FROM users WHERE username = 'admin'")
      .fetch_one(&state.db.pool)
      .await
      .unwrap();
  assert_eq!(enabled, 0);
  assert!(secret.is_none());
}
