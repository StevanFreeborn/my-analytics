use axum::{
  Form, Router,
  extract::{Path, State},
  http::HeaderMap,
  response::{Html, IntoResponse, Redirect},
  routing::{get, post},
};
use axum_extra::extract::PrivateCookieJar;
use chrono::Utc;
use minijinja::context;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
  AppState,
  auth::{CookieKey, SESSION_COOKIE, hash_password, verify_password},
  error::AppError,
  privacy::{extract_client_ip, format_ignorable_ip, hash_api_key, parse_ip_or_cidr},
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
}

async fn render_settings(
  state: &AppState,
  current_ip: Option<String>,
  new_token: Option<String>,
  message: Option<&str>,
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
      new_token => new_token,
      message => message,
    },
  )?;

  Ok(Html(html))
}

async fn settings_page(
  State(state): State<AppState>,
  headers: HeaderMap,
) -> Result<Html<String>, AppError> {
  let current_ip = extract_client_ip(&headers).map(format_ignorable_ip);
  render_settings(&state, current_ip, None, None).await
}

#[derive(Deserialize)]
struct ChangePasswordForm {
  current_password: String,
  new_password: String,
}

async fn change_password(
  State(state): State<AppState>,
  jar: PrivateCookieJar<CookieKey>,
  Form(form): Form<ChangePasswordForm>,
) -> Result<impl IntoResponse, AppError> {
  let user_id = jar
    .get(SESSION_COOKIE)
    .map(|c| c.value().to_string())
    .ok_or(AppError::Unauthorized)?;

  if form.new_password.trim().len() < 8 {
    return Err(AppError::BadRequest(
      "New password must be at least 8 characters".to_string(),
    ));
  }

  let current_hash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?")
    .bind(&user_id)
    .fetch_one(&state.db.pool)
    .await?;

  if !verify_password(&form.current_password, &current_hash) {
    return Err(AppError::Unauthorized);
  }

  let new_hash = hash_password(&form.new_password)?;
  let now = Utc::now().to_rfc3339();

  sqlx::query("UPDATE users SET password_hash = ?, updated_at = ? WHERE id = ?")
    .bind(&new_hash)
    .bind(&now)
    .bind(&user_id)
    .execute(&state.db.pool)
    .await?;

  Ok(Redirect::to("/settings"))
}

#[derive(Deserialize)]
struct CreateApiKeyForm {
  name: String,
}

async fn create_api_key(
  State(state): State<AppState>,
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

  let current_ip = extract_client_ip(&headers).map(format_ignorable_ip);
  render_settings(
    &state,
    current_ip,
    Some(raw_token),
    Some("API key created. Copy it now, as it will not be shown again."),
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

  Ok(Redirect::to("/settings"))
}
