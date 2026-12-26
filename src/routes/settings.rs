use axum::{
  Extension, Form, Router,
  extract::{Path, State},
  http::HeaderMap,
  response::{Html, IntoResponse, Redirect},
  routing::{get, post},
};
use chrono::Utc;
use minijinja::context;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
  AppState,
  auth::{
    AuthUser, CsrfToken, delete_user_sessions_except, hash_password_async, verify_password_async,
  },
  error::AppError,
  mfa::{
    generate_qr_data_uri, generate_totp_secret, replace_recovery_codes, replace_recovery_codes_tx,
    verify_totp_code,
  },
  privacy::{PeerIp, extract_client_ip, format_ignorable_ip, hash_api_key, parse_ip_or_cidr},
};

#[derive(Debug, sqlx::FromRow)]
struct ApiKeyRow {
  id: String,
  name: String,
  key_prefix: String,
  created_at: String,
}

#[derive(Debug, sqlx::FromRow)]
struct IgnoredIpRow {
  id: String,
  ip: String,
  label: Option<String>,
  created_at: String,
}

pub fn router() -> Router<AppState> {
  Router::new()
    .route("/settings", get(settings_page))
    .route("/settings/password", post(change_password))
    .route("/settings/api-keys", post(create_api_key))
    .route("/settings/api-keys/{id}/delete", post(delete_api_key))
    .route("/settings/ignored-ips", post(add_ignored_ip))
    .route("/settings/ignored-ips/{id}/delete", post(delete_ignored_ip))
    .route("/settings/mfa/setup", post(mfa_setup_start))
    .route("/settings/mfa/confirm", post(mfa_setup_confirm))
    .route(
      "/settings/mfa/recovery-codes",
      post(mfa_regenerate_recovery_codes),
    )
    .route("/settings/mfa/disable", post(mfa_disable))
}

#[derive(Default)]
struct SettingsViewExtras {
  new_token: Option<String>,
  message: Option<String>,
  mfa_qr: Option<String>,
  mfa_secret: Option<String>,
  recovery_codes: Option<Vec<String>>,
}

async fn render_settings(
  state: &AppState,
  user_id: &str,
  csrf_token: &str,
  current_ip: Option<String>,
  extras: SettingsViewExtras,
) -> Result<Html<String>, AppError> {
  let keys = sqlx::query_as::<_, ApiKeyRow>(
    "SELECT id, name, key_prefix, created_at FROM api_keys ORDER BY created_at DESC",
  )
  .fetch_all(&state.db.pool)
  .await?;

  let ignored_ips = sqlx::query_as::<_, IgnoredIpRow>(
    "SELECT id, ip, label, created_at FROM ignored_ips ORDER BY created_at DESC",
  )
  .fetch_all(&state.db.pool)
  .await?;

  let mfa_enabled: i64 = sqlx::query_scalar("SELECT mfa_enabled FROM users WHERE id = ?")
    .bind(user_id)
    .fetch_one(&state.db.pool)
    .await?;

  let remaining_recovery_codes: i64 =
    sqlx::query_scalar("SELECT COUNT(*) FROM recovery_codes WHERE user_id = ? AND used_at IS NULL")
      .bind(user_id)
      .fetch_one(&state.db.pool)
      .await?;

  let html = state.templates.render(
    "settings.html",
    context! {
      api_keys => keys.iter().map(|k| context! {
        id => k.id,
        name => k.name,
        key_prefix => k.key_prefix,
        created_at => k.created_at,
      }).collect::<Vec<_>>(),
      ignored_ips => ignored_ips.iter().map(|i| context! {
        id => i.id,
        ip => i.ip,
        label => i.label.as_deref().unwrap_or(""),
        created_at => i.created_at,
      }).collect::<Vec<_>>(),
      current_ip => current_ip,
      mfa_enabled => mfa_enabled != 0,
      remaining_recovery_codes => remaining_recovery_codes,
      mfa_qr => extras.mfa_qr,
      mfa_secret => extras.mfa_secret,
      recovery_codes => extras.recovery_codes,
      new_token => extras.new_token,
      message => extras.message,
      csrf_token => csrf_token,
    },
  )?;

  Ok(Html(html))
}

async fn settings_page(
  State(state): State<AppState>,
  Extension(auth): Extension<AuthUser>,
  Extension(csrf): Extension<CsrfToken>,
  PeerIp(peer_ip): PeerIp,
  headers: HeaderMap,
) -> Result<Html<String>, AppError> {
  let current_ip = extract_client_ip(&headers, peer_ip, &state.config).map(format_ignorable_ip);
  render_settings(
    &state,
    &auth.user_id,
    &csrf.0,
    current_ip,
    SettingsViewExtras::default(),
  )
  .await
}

#[derive(Deserialize)]
struct ChangePasswordForm {
  current_password: String,
  new_password: String,
}

async fn change_password(
  State(state): State<AppState>,
  Extension(auth): Extension<AuthUser>,
  Form(form): Form<ChangePasswordForm>,
) -> Result<impl IntoResponse, AppError> {
  if form.new_password.chars().count() < 12 {
    return Err(AppError::BadRequest(
      "New password must be at least 12 characters".to_string(),
    ));
  }

  let current_hash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?")
    .bind(&auth.user_id)
    .fetch_one(&state.db.pool)
    .await?;

  if !verify_password_async(form.current_password, current_hash).await {
    return Err(AppError::Unauthorized);
  }

  let new_hash = hash_password_async(form.new_password).await?;
  let now = Utc::now().to_rfc3339();

  sqlx::query("UPDATE users SET password_hash = ?, updated_at = ? WHERE id = ?")
    .bind(&new_hash)
    .bind(&now)
    .bind(&auth.user_id)
    .execute(&state.db.pool)
    .await?;

  delete_user_sessions_except(&state.db.pool, &auth.user_id, Some(&auth.session_id)).await?;

  Ok(Redirect::to("/settings"))
}

#[derive(Deserialize)]
struct CreateApiKeyForm {
  name: String,
}

async fn create_api_key(
  State(state): State<AppState>,
  Extension(auth): Extension<AuthUser>,
  Extension(csrf): Extension<CsrfToken>,
  PeerIp(peer_ip): PeerIp,
  headers: HeaderMap,
  Form(form): Form<CreateApiKeyForm>,
) -> Result<Html<String>, AppError> {
  let name = form.name.trim().to_string();
  if name.is_empty() {
    return Err(AppError::BadRequest("API key name is required".to_string()));
  }

  let id = Uuid::new_v4().to_string();
  let raw_token = format!("ma_{}", Uuid::new_v4().to_string().replace('-', ""));
  let prefix = raw_token.chars().take(10).collect::<String>();
  let key_hash = hash_api_key(&raw_token);
  let now = Utc::now().to_rfc3339();

  sqlx::query(
    "INSERT INTO api_keys (id, name, key_prefix, key_hash, created_at) VALUES (?, ?, ?, ?, ?)",
  )
  .bind(&id)
  .bind(&name)
  .bind(&prefix)
  .bind(&key_hash)
  .bind(&now)
  .execute(&state.db.pool)
  .await?;

  let current_ip = extract_client_ip(&headers, peer_ip, &state.config).map(format_ignorable_ip);
  render_settings(
    &state,
    &auth.user_id,
    &csrf.0,
    current_ip,
    SettingsViewExtras {
      new_token: Some(raw_token),
      message: Some("API key created. Copy it now, as it will not be shown again.".to_string()),
      ..Default::default()
    },
  )
  .await
}

async fn delete_api_key(
  State(state): State<AppState>,
  Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
  sqlx::query("DELETE FROM api_keys WHERE id = ?")
    .bind(&id)
    .execute(&state.db.pool)
    .await?;

  Ok(Redirect::to("/settings"))
}

#[derive(Deserialize)]
struct AddIgnoredIpForm {
  ip: String,
  label: Option<String>,
}

async fn add_ignored_ip(
  State(state): State<AppState>,
  Form(form): Form<AddIgnoredIpForm>,
) -> Result<impl IntoResponse, AppError> {
  let ip = form.ip.trim().to_string();
  if parse_ip_or_cidr(&ip).is_none() {
    return Err(AppError::BadRequest(
      "Valid IP address or CIDR range is required".to_string(),
    ));
  }
  let label = form
    .label
    .map(|l| l.trim().to_string())
    .filter(|l| !l.is_empty());
  let id = Uuid::new_v4().to_string();
  let now = Utc::now().to_rfc3339();

  sqlx::query("INSERT OR IGNORE INTO ignored_ips (id, ip, label, created_at) VALUES (?, ?, ?, ?)")
    .bind(&id)
    .bind(&ip)
    .bind(&label)
    .bind(&now)
    .execute(&state.db.pool)
    .await?;

  state.ingest_cache.invalidate_ignored_ips();

  Ok(Redirect::to("/settings"))
}

async fn delete_ignored_ip(
  State(state): State<AppState>,
  Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
  sqlx::query("DELETE FROM ignored_ips WHERE id = ?")
    .bind(&id)
    .execute(&state.db.pool)
    .await?;

  state.ingest_cache.invalidate_ignored_ips();

  Ok(Redirect::to("/settings"))
}

async fn mfa_setup_start(
  State(state): State<AppState>,
  Extension(auth): Extension<AuthUser>,
  Extension(csrf): Extension<CsrfToken>,
  PeerIp(peer_ip): PeerIp,
  headers: HeaderMap,
) -> Result<Html<String>, AppError> {
  let (username, mfa_enabled): (String, i64) =
    sqlx::query_as("SELECT username, mfa_enabled FROM users WHERE id = ?")
      .bind(&auth.user_id)
      .fetch_one(&state.db.pool)
      .await?;

  if mfa_enabled != 0 {
    return Err(AppError::BadRequest(
      "MFA is already enabled. Disable it with your password before re-enrolling.".to_string(),
    ));
  }

  let secret = generate_totp_secret();
  let qr_username = username.clone();
  let qr_secret = secret.clone();
  let qr = tokio::task::spawn_blocking(move || generate_qr_data_uri(&qr_username, &qr_secret))
    .await
    .map_err(|e| AppError::Internal(anyhow::anyhow!("QR task failed: {e}")))?
    .map_err(AppError::Internal)?;

  sqlx::query("UPDATE users SET pending_totp_secret = ? WHERE id = ?")
    .bind(&secret)
    .bind(&auth.user_id)
    .execute(&state.db.pool)
    .await?;

  let current_ip = extract_client_ip(&headers, peer_ip, &state.config).map(format_ignorable_ip);
  render_settings(
    &state,
    &auth.user_id,
    &csrf.0,
    current_ip,
    SettingsViewExtras {
      mfa_qr: Some(qr),
      mfa_secret: Some(secret),
      ..Default::default()
    },
  )
  .await
}

#[derive(Deserialize)]
struct MfaConfirmForm {
  code: String,
}

async fn mfa_setup_confirm(
  State(state): State<AppState>,
  Extension(auth): Extension<AuthUser>,
  Extension(csrf): Extension<CsrfToken>,
  PeerIp(peer_ip): PeerIp,
  headers: HeaderMap,
  Form(form): Form<MfaConfirmForm>,
) -> Result<Html<String>, AppError> {
  let (username, secret): (String, Option<String>) =
    sqlx::query_as("SELECT username, pending_totp_secret FROM users WHERE id = ?")
      .bind(&auth.user_id)
      .fetch_one(&state.db.pool)
      .await?;

  let Some(secret) = secret else {
    return Err(AppError::BadRequest("Start MFA setup first".to_string()));
  };

  if !verify_totp_code(&username, &secret, &form.code) {
    return Err(AppError::BadRequest(
      "Invalid verification code. Please try again.".to_string(),
    ));
  }

  let mut tx = state.db.pool.begin().await?;
  sqlx::query(
    "UPDATE users SET totp_secret = ?, pending_totp_secret = NULL, mfa_enabled = 1, totp_last_step = NULL WHERE id = ?",
  )
  .bind(&secret)
  .bind(&auth.user_id)
  .execute(&mut *tx)
  .await?;

  let codes = replace_recovery_codes_tx(&mut tx, &auth.user_id).await?;
  sqlx::query("DELETE FROM sessions WHERE user_id = ? AND id != ?")
    .bind(&auth.user_id)
    .bind(&auth.session_id)
    .execute(&mut *tx)
    .await?;
  tx.commit().await?;
  let current_ip = extract_client_ip(&headers, peer_ip, &state.config).map(format_ignorable_ip);

  render_settings(
    &state,
    &auth.user_id,
    &csrf.0,
    current_ip,
    SettingsViewExtras {
      recovery_codes: Some(codes),
      message: Some(
        "MFA enabled. Save these recovery codes now, as they will not be shown again.".to_string(),
      ),
      ..Default::default()
    },
  )
  .await
}

#[derive(Deserialize)]
struct PasswordConfirmForm {
  current_password: String,
}

async fn mfa_regenerate_recovery_codes(
  State(state): State<AppState>,
  Extension(auth): Extension<AuthUser>,
  Extension(csrf): Extension<CsrfToken>,
  PeerIp(peer_ip): PeerIp,
  headers: HeaderMap,
  Form(form): Form<PasswordConfirmForm>,
) -> Result<Html<String>, AppError> {
  let current_hash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?")
    .bind(&auth.user_id)
    .fetch_one(&state.db.pool)
    .await?;

  if !verify_password_async(form.current_password, current_hash).await {
    return Err(AppError::Unauthorized);
  }

  let codes = replace_recovery_codes(&state.db.pool, &auth.user_id).await?;
  let current_ip = extract_client_ip(&headers, peer_ip, &state.config).map(format_ignorable_ip);

  render_settings(
    &state,
    &auth.user_id,
    &csrf.0,
    current_ip,
    SettingsViewExtras {
      recovery_codes: Some(codes),
      message: Some(
        "Recovery codes regenerated. Save them now, as previous codes are no longer valid."
          .to_string(),
      ),
      ..Default::default()
    },
  )
  .await
}

async fn mfa_disable(
  State(state): State<AppState>,
  Extension(auth): Extension<AuthUser>,
  Form(form): Form<PasswordConfirmForm>,
) -> Result<impl IntoResponse, AppError> {
  let current_hash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?")
    .bind(&auth.user_id)
    .fetch_one(&state.db.pool)
    .await?;

  if !verify_password_async(form.current_password, current_hash).await {
    return Err(AppError::Unauthorized);
  }

  let mut tx = state.db.pool.begin().await?;
  sqlx::query(
    "UPDATE users SET totp_secret = NULL, pending_totp_secret = NULL, mfa_enabled = 0, totp_last_step = NULL WHERE id = ?",
  )
  .bind(&auth.user_id)
  .execute(&mut *tx)
  .await?;

  sqlx::query("DELETE FROM recovery_codes WHERE user_id = ?")
    .bind(&auth.user_id)
    .execute(&mut *tx)
    .await?;

  sqlx::query("DELETE FROM sessions WHERE user_id = ? AND id != ?")
    .bind(&auth.user_id)
    .bind(&auth.session_id)
    .execute(&mut *tx)
    .await?;
  tx.commit().await?;

  Ok(Redirect::to("/settings"))
}
