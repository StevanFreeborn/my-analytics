use axum::{
  Extension, Form, Router,
  body::Body,
  extract::State,
  http::{HeaderMap, Response, StatusCode},
  response::{Html, IntoResponse, Redirect},
  routing::{get, post},
};
use axum_extra::extract::PrivateCookieJar;
use chrono::Utc;
use minijinja::context;
use serde::Deserialize;

use crate::{
  AppState,
  auth::{
    CookieKey, CsrfToken, PENDING_MFA_COOKIE, SESSION_COOKIE, create_session, delete_session,
    make_pending_mfa_cookie, make_session_cookie, parse_pending_mfa_value,
    remove_pending_mfa_cookie, remove_session_cookie, resolve_session, verify_password_async,
  },
  error::AppError,
  mfa::{consume_recovery_code, verify_totp_code_with_step},
  privacy::{PeerIp, extract_client_ip},
};

pub fn router() -> Router<AppState> {
  Router::new()
    .route("/login", get(login_page))
    .route("/login", post(login_submit))
    .route("/login/mfa", get(mfa_verify_page))
    .route("/login/mfa", post(mfa_verify_submit))
    .route("/logout", post(logout))
}

async fn login_page(
  State(state): State<AppState>,
  Extension(csrf): Extension<CsrfToken>,
  jar: PrivateCookieJar<CookieKey>,
) -> Result<Response<Body>, AppError> {
  if let Some(cookie) = jar.get(SESSION_COOKIE)
    && resolve_session(&state.db.pool, cookie.value())
      .await?
      .is_some()
  {
    return Ok(Redirect::to("/").into_response());
  }

  let html = state
    .templates
    .render("login.html", context! { csrf_token => csrf.0 })?;
  Ok(Html(html).into_response())
}

#[derive(Deserialize)]
pub struct LoginForm {
  pub username: String,
  pub password: String,
}

async fn login_submit(
  State(state): State<AppState>,
  Extension(csrf): Extension<CsrfToken>,
  PeerIp(peer_ip): PeerIp,
  headers: HeaderMap,
  jar: PrivateCookieJar<CookieKey>,
  Form(form): Form<LoginForm>,
) -> Result<Response<Body>, AppError> {
  let ip_key = extract_client_ip(&headers, peer_ip, &state.config)
    .map(|ip| ip.to_string())
    .unwrap_or_else(|| "unknown".to_string());
  if !state.login_limiter.allow(&ip_key) {
    return Err(AppError::TooManyRequests);
  }

  let user_key = form.username.trim().to_ascii_lowercase();
  if state.user_login_limiter.is_limited(&user_key) {
    return Err(AppError::TooManyRequests);
  }

  let row: Option<(String, String, i64)> =
    sqlx::query_as("SELECT id, password_hash, mfa_enabled FROM users WHERE username = ?")
      .bind(&form.username)
      .fetch_optional(&state.db.pool)
      .await?;

  let valid = match row {
    Some((user_id, hash, mfa_enabled))
      if verify_password_async(form.password.clone(), hash.clone()).await =>
    {
      Some((user_id, mfa_enabled != 0))
    }
    _ => None,
  };

  match valid {
    Some((user_id, true)) => {
      state.user_login_limiter.reset(&user_key);
      let jar = jar.add(make_pending_mfa_cookie(
        &user_id,
        state.config.cookie_secure,
      ));
      Ok((jar, Redirect::to("/login/mfa")).into_response())
    }
    Some((user_id, false)) => {
      state.user_login_limiter.reset(&user_key);
      let session_id = create_session(&state.db.pool, &user_id).await?;
      let jar = jar.add(make_session_cookie(&session_id, state.config.cookie_secure));
      Ok((jar, Redirect::to("/")).into_response())
    }
    None => {
      state.user_login_limiter.record_failure(&user_key);
      let html = state.templates.render(
        "login.html",
        context! { error => "Invalid username or password.", csrf_token => csrf.0 },
      )?;
      Ok((StatusCode::UNAUTHORIZED, Html(html)).into_response())
    }
  }
}

async fn mfa_verify_page(
  State(state): State<AppState>,
  Extension(csrf): Extension<CsrfToken>,
  jar: PrivateCookieJar<CookieKey>,
) -> Result<Response<Body>, AppError> {
  if let Some(cookie) = jar.get(SESSION_COOKIE)
    && resolve_session(&state.db.pool, cookie.value())
      .await?
      .is_some()
  {
    return Ok(Redirect::to("/").into_response());
  }
  let valid_pending = jar
    .get(PENDING_MFA_COOKIE)
    .and_then(|c| parse_pending_mfa_value(c.value(), Utc::now().timestamp()))
    .is_some();
  if !valid_pending {
    return Ok(Redirect::to("/login").into_response());
  }

  let html = state
    .templates
    .render("mfa_verify.html", context! { csrf_token => csrf.0 })?;
  Ok(Html(html).into_response())
}

#[derive(Deserialize)]
pub struct MfaVerifyForm {
  pub code: String,
}

async fn mfa_verify_submit(
  State(state): State<AppState>,
  Extension(csrf): Extension<CsrfToken>,
  PeerIp(peer_ip): PeerIp,
  headers: HeaderMap,
  jar: PrivateCookieJar<CookieKey>,
  Form(form): Form<MfaVerifyForm>,
) -> Result<Response<Body>, AppError> {
  let ip_key = extract_client_ip(&headers, peer_ip, &state.config)
    .map(|ip| ip.to_string())
    .unwrap_or_else(|| "unknown".to_string());
  if !state.login_limiter.allow(&ip_key) {
    return Err(AppError::TooManyRequests);
  }

  let Some(user_id) = jar
    .get(PENDING_MFA_COOKIE)
    .and_then(|c| parse_pending_mfa_value(c.value(), Utc::now().timestamp()))
  else {
    return Ok((jar.add(remove_pending_mfa_cookie()), Redirect::to("/login")).into_response());
  };

  if state.user_mfa_limiter.is_limited(&user_id) {
    return Err(AppError::TooManyRequests);
  }

  let row: Option<(String, Option<String>, i64, Option<i64>)> = sqlx::query_as(
    "SELECT username, totp_secret, mfa_enabled, totp_last_step FROM users WHERE id = ?",
  )
  .bind(&user_id)
  .fetch_optional(&state.db.pool)
  .await?;

  let Some((username, Some(secret), mfa_enabled, last_step)) = row else {
    return Ok(Redirect::to("/login").into_response());
  };

  if mfa_enabled == 0 {
    return Ok(Redirect::to("/login").into_response());
  }

  let code_valid = if let Some(matched_step) =
    verify_totp_code_with_step(&username, &secret, &form.code, last_step)
  {
    sqlx::query("UPDATE users SET totp_last_step = ? WHERE id = ?")
      .bind(matched_step)
      .bind(&user_id)
      .execute(&state.db.pool)
      .await?;
    true
  } else {
    consume_recovery_code(&state.db.pool, &user_id, &form.code).await?
  };

  if code_valid {
    state.user_mfa_limiter.reset(&user_id);
    let session_id = create_session(&state.db.pool, &user_id).await?;
    let jar = jar
      .add(remove_pending_mfa_cookie())
      .add(make_session_cookie(&session_id, state.config.cookie_secure));
    Ok((jar, Redirect::to("/")).into_response())
  } else {
    state.user_mfa_limiter.record_failure(&user_id);
    let html = state.templates.render(
      "mfa_verify.html",
      context! { error => "Invalid authentication or recovery code.", csrf_token => csrf.0 },
    )?;
    Ok((StatusCode::UNAUTHORIZED, Html(html)).into_response())
  }
}

async fn logout(
  State(state): State<AppState>,
  jar: PrivateCookieJar<CookieKey>,
) -> impl IntoResponse {
  if let Some(cookie) = jar.get(SESSION_COOKIE) {
    let _ = delete_session(&state.db.pool, cookie.value()).await;
  }
  let jar = jar
    .add(remove_session_cookie())
    .add(remove_pending_mfa_cookie());
  (jar, Redirect::to("/login"))
}
