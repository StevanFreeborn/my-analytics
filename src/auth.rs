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
pub const SESSION_TTL_DAYS: i64 = 7;
pub const PENDING_MFA_TTL_SECS: i64 = 300;

#[derive(Clone, Debug)]
pub struct AuthUser {
  pub user_id: String,
  pub session_id: String,
}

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
