use argon2::{
  Argon2,
  password_hash::{
    PasswordHash, PasswordHasher, PasswordVerifier, SaltString,
    rand_core::{OsRng, RngCore},
  },
};
use axum::{
  body::Body,
  extract::{Request, State},
  http::{StatusCode, header},
  middleware::Next,
  response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::cookie::{Cookie, Key, PrivateCookieJar, SameSite};
use chrono::{Duration, Utc};
use sqlx::SqlitePool;

use crate::AppState;

pub const SESSION_COOKIE: &str = "session";
pub const PENDING_MFA_COOKIE: &str = "mfa_pending";
pub const CSRF_COOKIE: &str = "csrf";
pub const SESSION_TTL_DAYS: i64 = 7;
pub const PENDING_MFA_TTL_SECS: i64 = 300;
const MAX_CSRF_BODY_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug)]
pub struct AuthUser {
  pub user_id: String,
  pub session_id: String,
}

#[derive(Clone, Debug)]
pub struct CsrfToken(pub String);

#[derive(Clone)]
pub struct CookieKey(pub Key);

impl axum::extract::FromRef<AppState> for CookieKey {
  fn from_ref(state: &AppState) -> Self {
    state.cookie_key.clone()
  }
}

impl From<CookieKey> for Key {
  fn from(k: CookieKey) -> Self {
    k.0
  }
}

pub fn hash_password(password: &str) -> anyhow::Result<String> {
  let salt = SaltString::generate(&mut OsRng);
  let hash = Argon2::default()
    .hash_password(password.as_bytes(), &salt)
    .map_err(|e| anyhow::anyhow!("Failed to hash password: {}", e))?
    .to_string();

  Ok(hash)
}

pub fn verify_password(password: &str, hash: &str) -> bool {
  let Ok(parsed) = PasswordHash::new(hash) else {
    return false;
  };

  Argon2::default()
    .verify_password(password.as_bytes(), &parsed)
    .is_ok()
}

pub async fn hash_password_async(password: String) -> anyhow::Result<String> {
  tokio::task::spawn_blocking(move || hash_password(&password))
    .await
    .map_err(|e| anyhow::anyhow!("Password hashing task failed: {e}"))?
}

pub async fn verify_password_async(password: String, hash: String) -> bool {
  tokio::task::spawn_blocking(move || verify_password(&password, &hash))
    .await
    .unwrap_or(false)
}

pub fn generate_session_id() -> String {
  let mut bytes = [0u8; 32];
  OsRng.fill_bytes(&mut bytes);
  bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub async fn create_session(pool: &SqlitePool, user_id: &str) -> Result<String, sqlx::Error> {
  let session_id = generate_session_id();
  let now = Utc::now();
  let now_str = now.to_rfc3339();
  let expires_str = (now + Duration::days(SESSION_TTL_DAYS)).to_rfc3339();

  sqlx::query(
    "INSERT INTO sessions (id, user_id, created_at, expires_at, last_seen_at) VALUES (?, ?, ?, ?, ?)",
  )
  .bind(&session_id)
  .bind(user_id)
  .bind(&now_str)
  .bind(&expires_str)
  .bind(&now_str)
  .execute(pool)
  .await?;

  Ok(session_id)
}

pub async fn resolve_session(
  pool: &SqlitePool,
  session_id: &str,
) -> Result<Option<AuthUser>, sqlx::Error> {
  let now = Utc::now();
  let now_str = now.to_rfc3339();

  let row: Option<(String, String)> = sqlx::query_as(
    "SELECT s.user_id, s.expires_at \
     FROM sessions s \
     INNER JOIN users u ON u.id = s.user_id \
     WHERE s.id = ?",
  )
  .bind(session_id)
  .fetch_optional(pool)
  .await?;

  let Some((user_id, expires_at)) = row else {
    return Ok(None);
  };

  if expires_at <= now_str {
    let _ = delete_session(pool, session_id).await;
    return Ok(None);
  }

  let new_expires = (now + Duration::days(SESSION_TTL_DAYS)).to_rfc3339();
  let _ = sqlx::query("UPDATE sessions SET last_seen_at = ?, expires_at = ? WHERE id = ?")
    .bind(&now_str)
    .bind(&new_expires)
    .bind(session_id)
    .execute(pool)
    .await;

  Ok(Some(AuthUser {
    user_id,
    session_id: session_id.to_string(),
  }))
}

pub async fn delete_session(pool: &SqlitePool, session_id: &str) -> Result<(), sqlx::Error> {
  sqlx::query("DELETE FROM sessions WHERE id = ?")
    .bind(session_id)
    .execute(pool)
    .await?;
  Ok(())
}

pub async fn delete_user_sessions_except(
  pool: &SqlitePool,
  user_id: &str,
  keep_session_id: Option<&str>,
) -> Result<(), sqlx::Error> {
  match keep_session_id {
    Some(keep) => {
      sqlx::query("DELETE FROM sessions WHERE user_id = ? AND id != ?")
        .bind(user_id)
        .bind(keep)
        .execute(pool)
        .await?;
    }
    None => {
      sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(user_id)
        .execute(pool)
        .await?;
    }
  }
  Ok(())
}

pub async fn prune_expired_sessions(pool: &SqlitePool) -> Result<u64, sqlx::Error> {
  let now_str = Utc::now().to_rfc3339();
  let affected = sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
    .bind(&now_str)
    .execute(pool)
    .await?
    .rows_affected();
  Ok(affected)
}

pub async fn require_auth(
  State(state): State<AppState>,
  jar: PrivateCookieJar<CookieKey>,
  mut request: Request<Body>,
  next: Next,
) -> Response {
  if let Some(cookie) = jar.get(SESSION_COOKIE)
    && let Ok(Some(auth_user)) = resolve_session(&state.db.pool, cookie.value()).await
  {
    request.extensions_mut().insert(auth_user);
    return next.run(request).await;
  }

  Redirect::to("/login").into_response()
}

pub async fn require_auth_or_api_key(
  State(state): State<AppState>,
  jar: PrivateCookieJar<CookieKey>,
  mut request: Request<Body>,
  next: Next,
) -> Response {
  if let Some(cookie) = jar.get(SESSION_COOKIE)
    && let Ok(Some(auth_user)) = resolve_session(&state.db.pool, cookie.value()).await
  {
    request.extensions_mut().insert(auth_user);
    return next.run(request).await;
  }

  if let Some(auth_header) = request
    .headers()
    .get(header::AUTHORIZATION)
    .and_then(|v| v.to_str().ok())
    && let Some(token) = auth_header.strip_prefix("Bearer ")
  {
    let hashed = crate::privacy::hash_api_key(token.trim());
    let valid: Result<i64, _> =
      sqlx::query_scalar("SELECT COUNT(*) FROM api_keys WHERE key_hash = ?")
        .bind(&hashed)
        .fetch_one(&state.db.pool)
        .await;
    if matches!(valid, Ok(count) if count > 0) {
      return next.run(request).await;
    }
  }

  StatusCode::UNAUTHORIZED.into_response()
}

pub fn make_session_cookie(session_id: &str, secure: bool) -> Cookie<'static> {
  Cookie::build((SESSION_COOKIE, session_id.to_owned()))
    .path("/")
    .http_only(true)
    .secure(secure)
    .same_site(SameSite::Lax)
    .max_age(time::Duration::days(SESSION_TTL_DAYS))
    .build()
}

pub fn remove_session_cookie() -> Cookie<'static> {
  let mut c = Cookie::build((SESSION_COOKIE, ""))
    .path("/")
    .http_only(true)
    .build();

  c.make_removal();

  c
}

pub fn make_pending_mfa_cookie(user_id: &str, secure: bool) -> Cookie<'static> {
  let issued_at = Utc::now().timestamp();
  let value = format!("{user_id}|{issued_at}");
  Cookie::build((PENDING_MFA_COOKIE, value))
    .path("/login")
    .http_only(true)
    .secure(secure)
    .same_site(SameSite::Lax)
    .max_age(time::Duration::seconds(PENDING_MFA_TTL_SECS))
    .build()
}

pub fn parse_pending_mfa_value(val: &str, now_unix: i64) -> Option<String> {
  let (user_id, issued_str) = val.rsplit_once('|')?;
  let issued_at: i64 = issued_str.parse().ok()?;
  if now_unix - issued_at > PENDING_MFA_TTL_SECS || issued_at > now_unix + 60 {
    return None;
  }
  Some(user_id.to_string())
}

pub fn remove_pending_mfa_cookie() -> Cookie<'static> {
  let mut c = Cookie::build((PENDING_MFA_COOKIE, ""))
    .path("/login")
    .http_only(true)
    .build();

  c.make_removal();

  c
}

pub fn make_csrf_cookie(token: &str, secure: bool) -> Cookie<'static> {
  Cookie::build((CSRF_COOKIE, token.to_owned()))
    .path("/")
    .http_only(true)
    .secure(secure)
    .same_site(SameSite::Lax)
    .build()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
  if a.len() != b.len() {
    return false;
  }
  let mut diff = 0u8;
  for (x, y) in a.iter().zip(b.iter()) {
    diff |= x ^ y;
  }
  diff == 0
}

fn is_cross_origin(
  headers: &axum::http::HeaderMap,
  peer_ip: Option<std::net::IpAddr>,
  config: &crate::config::Config,
) -> bool {
  if let Some(sfs) = headers
    .get("sec-fetch-site")
    .and_then(|v| v.to_str().ok())
    .map(|v| v.trim().to_ascii_lowercase())
    && sfs != "same-origin"
    && sfs != "none"
  {
    return true;
  }

  if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
    let Ok(url) = url::Url::parse(origin) else {
      return true;
    };
    let Some(origin_host) = url.host_str() else {
      return true;
    };
    let origin_authority = match url.port() {
      Some(port) => format!("{origin_host}:{port}"),
      None => origin_host.to_string(),
    };

    let host_matches = headers
      .get(header::HOST)
      .and_then(|v| v.to_str().ok())
      .is_some_and(|host| origin_authority.eq_ignore_ascii_case(host.trim()));

    if host_matches {
      return false;
    }

    let effective_peer = peer_ip.unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    let is_trusted_proxy = config
      .trusted_proxies
      .iter()
      .any(|net| net.contains(effective_peer));

    let forwarded_host_matches = is_trusted_proxy
      && headers
        .get("x-forwarded-host")
        .and_then(|v| v.to_str().ok())
        .and_then(|h| h.split(',').next())
        .is_some_and(|host| origin_authority.eq_ignore_ascii_case(host.trim()));

    if forwarded_host_matches {
      return false;
    }

    if headers.contains_key(header::HOST)
      || (is_trusted_proxy && headers.contains_key("x-forwarded-host"))
    {
      return true;
    }
  }

  false
}

pub async fn csrf_protection(
  State(state): State<AppState>,
  crate::privacy::PeerIp(peer_ip): crate::privacy::PeerIp,
  jar: PrivateCookieJar<CookieKey>,
  mut request: Request<Body>,
  next: Next,
) -> Response {
  let method = request.method().clone();

  if method == axum::http::Method::GET
    || method == axum::http::Method::HEAD
    || method == axum::http::Method::OPTIONS
  {
    if let Some(cookie) = jar.get(CSRF_COOKIE) {
      request
        .extensions_mut()
        .insert(CsrfToken(cookie.value().to_string()));
      return next.run(request).await;
    }

    let token = generate_session_id();
    request.extensions_mut().insert(CsrfToken(token.clone()));
    let response = next.run(request).await;
    let jar = jar.add(make_csrf_cookie(&token, state.config.cookie_secure));
    return (jar, response).into_response();
  }

  if is_cross_origin(request.headers(), peer_ip, &state.config) {
    return StatusCode::FORBIDDEN.into_response();
  }

  let Some(expected_cookie) = jar.get(CSRF_COOKIE) else {
    return StatusCode::FORBIDDEN.into_response();
  };
  let expected = expected_cookie.value().to_string();

  let header_token = request
    .headers()
    .get("x-csrf-token")
    .and_then(|v| v.to_str().ok())
    .map(str::to_owned);

  let (mut parts, body) = request.into_parts();
  let submitted = if let Some(tok) = header_token {
    request = Request::from_parts(parts, body);
    Some(tok)
  } else {
    let Ok(bytes) = axum::body::to_bytes(body, MAX_CSRF_BODY_BYTES).await else {
      return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let tok = url::form_urlencoded::parse(&bytes)
      .find(|(k, _)| k == "csrf_token")
      .map(|(_, v)| v.into_owned());
    parts.extensions.insert(CsrfToken(expected.clone()));
    request = Request::from_parts(parts, Body::from(bytes));
    tok
  };

  let Some(submitted) = submitted else {
    return StatusCode::FORBIDDEN.into_response();
  };

  if !constant_time_eq(submitted.as_bytes(), expected.as_bytes()) {
    return StatusCode::FORBIDDEN.into_response();
  }

  request.extensions_mut().insert(CsrfToken(expected));
  next.run(request).await
}
