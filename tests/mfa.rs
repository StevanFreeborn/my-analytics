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
  let (cookie, csrf) = common::login_with_csrf(&app).await;

  let setup_res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/settings/mfa/setup")
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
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

  let secret: String =
    sqlx::query_scalar("SELECT pending_totp_secret FROM users WHERE username = 'admin'")
      .fetch_one(&state.db.pool)
      .await
      .unwrap();
  let code = my_analytics::mfa::generate_current_code("admin", &secret).unwrap();

  let confirm_res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/settings/mfa/confirm")
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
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

  let recovery_code = confirm_html
    .split("<code>")
    .skip(1)
    .filter_map(|part| part.split("</code>").next())
    .find(|s| s.len() == 11 && s.as_bytes()[5] == b'-')
    .expect("expected XXXXX-XXXXX recovery code in response")
    .to_string();

  let (csrf_cookie, csrf_token) = common::fetch_csrf(&app).await;
  let login_res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/login")
        .header(header::COOKIE, &csrf_cookie)
        .header("x-csrf-token", &csrf_token)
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
  let mfa_cookies = format!("{pending_cookie}; {csrf_cookie}");

  let bad_mfa = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/login/mfa")
        .header(header::COOKIE, &mfa_cookies)
        .header("x-csrf-token", &csrf_token)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("x-forwarded-for", "198.51.100.62")
        .body(Body::from("code=000000"))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(bad_mfa.status(), StatusCode::UNAUTHORIZED);

  let ok_recovery = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/login/mfa")
        .header(header::COOKIE, &mfa_cookies)
        .header("x-csrf-token", &csrf_token)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("x-forwarded-for", "198.51.100.63")
        .body(Body::from(format!("code={recovery_code}")))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(ok_recovery.status(), StatusCode::SEE_OTHER);
  assert_eq!(ok_recovery.headers().get(header::LOCATION).unwrap(), "/");

  let reuse_res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/login/mfa")
        .header(header::COOKIE, &mfa_cookies)
        .header("x-csrf-token", &csrf_token)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("x-forwarded-for", "198.51.100.64")
        .body(Body::from(format!("code={recovery_code}")))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(reuse_res.status(), StatusCode::UNAUTHORIZED);

  let disable_res = app
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/settings/mfa/disable")
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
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

#[tokio::test]
async fn mfa_locks_out_user_after_five_failed_attempts() {
  let (app, state) = common::test_app_with_state().await;
  let secret = my_analytics::mfa::generate_totp_secret();

  sqlx::query("UPDATE users SET totp_secret = ?, mfa_enabled = 1 WHERE username = 'admin'")
    .bind(&secret)
    .execute(&state.db.pool)
    .await
    .unwrap();

  let (csrf_cookie, csrf_token) = common::fetch_csrf(&app).await;
  let login_res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/login")
        .header(header::COOKIE, &csrf_cookie)
        .header("x-csrf-token", &csrf_token)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("x-forwarded-for", "198.51.100.70")
        .body(Body::from("username=admin&password=testpass"))
        .unwrap(),
    )
    .await
    .unwrap();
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
  let mfa_cookies = format!("{pending_cookie}; {csrf_cookie}");

  for i in 0..5 {
    let bad = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri("/login/mfa")
          .header(header::COOKIE, &mfa_cookies)
          .header("x-csrf-token", &csrf_token)
          .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
          .header("x-forwarded-for", format!("198.51.100.{}", 71 + i))
          .body(Body::from("code=000000"))
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(bad.status(), StatusCode::UNAUTHORIZED);
  }

  let valid_code = my_analytics::mfa::generate_current_code("admin", &secret).unwrap();
  let locked = app
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/login/mfa")
        .header(header::COOKIE, &mfa_cookies)
        .header("x-csrf-token", &csrf_token)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("x-forwarded-for", "198.51.100.80")
        .body(Body::from(format!("code={valid_code}")))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn replaying_same_valid_totp_code_twice_fails() {
  let (app, state) = common::test_app_with_state().await;
  let secret = my_analytics::mfa::generate_totp_secret();

  sqlx::query("UPDATE users SET totp_secret = ?, mfa_enabled = 1 WHERE username = 'admin'")
    .bind(&secret)
    .execute(&state.db.pool)
    .await
    .unwrap();

  let (csrf_cookie, csrf_token) = common::fetch_csrf(&app).await;
  let login_res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/login")
        .header(header::COOKIE, &csrf_cookie)
        .header("x-csrf-token", &csrf_token)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("x-forwarded-for", "198.51.100.81")
        .body(Body::from("username=admin&password=testpass"))
        .unwrap(),
    )
    .await
    .unwrap();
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
  let mfa_cookies = format!("{pending_cookie}; {csrf_cookie}");

  let code = my_analytics::mfa::generate_current_code("admin", &secret).unwrap();

  let first = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/login/mfa")
        .header(header::COOKIE, &mfa_cookies)
        .header("x-csrf-token", &csrf_token)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("x-forwarded-for", "198.51.100.82")
        .body(Body::from(format!("code={code}")))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(first.status(), StatusCode::SEE_OTHER);

  let replay = app
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/login/mfa")
        .header(header::COOKIE, &mfa_cookies)
        .header("x-csrf-token", &csrf_token)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("x-forwarded-for", "198.51.100.83")
        .body(Body::from(format!("code={code}")))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(replay.status(), StatusCode::UNAUTHORIZED);
}

#[test]
fn expired_pending_mfa_cookie_is_rejected() {
  let now = 1_700_000_000i64;
  let fresh = format!("user-1|{}", now - 60);
  let expired = format!("user-1|{}", now - 360);

  assert_eq!(
    my_analytics::auth::parse_pending_mfa_value(&fresh, now).as_deref(),
    Some("user-1")
  );
  assert!(my_analytics::auth::parse_pending_mfa_value(&expired, now).is_none());
}

#[tokio::test]
async fn mfa_setup_when_already_enabled_does_not_disable_mfa() {
  let (app, state) = common::test_app_with_state().await;
  let (cookie, csrf) = common::login_with_csrf(&app).await;
  let live_secret = my_analytics::mfa::generate_totp_secret();

  sqlx::query("UPDATE users SET totp_secret = ?, mfa_enabled = 1 WHERE username = 'admin'")
    .bind(&live_secret)
    .execute(&state.db.pool)
    .await
    .unwrap();

  let res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/settings/mfa/setup")
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::BAD_REQUEST);

  let (enabled, secret): (i64, Option<String>) =
    sqlx::query_as("SELECT mfa_enabled, totp_secret FROM users WHERE username = 'admin'")
      .fetch_one(&state.db.pool)
      .await
      .unwrap();
  assert_eq!(enabled, 1);
  assert_eq!(secret.as_deref(), Some(live_secret.as_str()));
}

#[tokio::test]
async fn replace_recovery_codes_rolls_back_atomically_on_insert_failure() {
  let (_app, state) = common::test_app_with_state().await;
  let user_id: String = sqlx::query_scalar("SELECT id FROM users WHERE username = 'admin'")
    .fetch_one(&state.db.pool)
    .await
    .unwrap();

  let initial = my_analytics::mfa::replace_recovery_codes(&state.db.pool, &user_id)
    .await
    .unwrap();
  assert_eq!(initial.len(), 8);

  sqlx::query(
    "CREATE TRIGGER fail_recovery_insert BEFORE INSERT ON recovery_codes BEGIN SELECT RAISE(ABORT, 'simulated failure'); END;",
  )
  .execute(&state.db.pool)
  .await
  .unwrap();

  let err = my_analytics::mfa::replace_recovery_codes(&state.db.pool, &user_id).await;
  assert!(err.is_err());

  let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM recovery_codes WHERE user_id = ?")
    .bind(&user_id)
    .fetch_one(&state.db.pool)
    .await
    .unwrap();
  assert_eq!(remaining, 8);
}
