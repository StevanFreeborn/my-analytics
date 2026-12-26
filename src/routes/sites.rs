use axum::{
  Extension, Form, Router,
  extract::{Path, State},
  response::{Html, IntoResponse, Redirect},
  routing::{get, post},
};
use chrono::Utc;
use minijinja::context;
use serde::Deserialize;
use uuid::Uuid;

use crate::{AppState, auth::CsrfToken, error::AppError};

#[derive(Debug, sqlx::FromRow)]
pub struct Site {
  pub id: String,
  pub domain: String,
  pub public_dashboard: i64,
  pub created_at: String,
}

pub fn router() -> Router<AppState> {
  Router::new()
    .route("/sites", get(sites_page))
    .route("/sites", post(add_site))
    .route("/sites/{id}/toggle-public", post(toggle_public))
    .route("/sites/{id}/delete", post(delete_site))
}

async fn sites_page(
  State(state): State<AppState>,
  Extension(csrf): Extension<CsrfToken>,
) -> Result<Html<String>, AppError> {
  let sites = sqlx::query_as::<_, Site>(
    "SELECT id, domain, public_dashboard, created_at FROM sites ORDER BY created_at ASC",
  )
  .fetch_all(&state.db.pool)
  .await?;

  let html = state.templates.render(
    "sites.html",
    context! {
      sites => sites.iter().map(|s| {
        let formatted = chrono::DateTime::parse_from_rfc3339(&s.created_at)
          .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
          .unwrap_or_else(|_| s.created_at.clone());
        context! {
          id => s.id,
          domain => s.domain,
          public_dashboard => s.public_dashboard != 0,
          created_at => formatted,
        }
      }).collect::<Vec<_>>(),
      csrf_token => csrf.0,
    },
  )?;

  Ok(Html(html))
}

#[derive(Deserialize)]
pub struct AddSiteForm {
  pub domain: String,
}

fn is_valid_domain(domain: &str) -> bool {
  if domain.is_empty() || domain.len() > 253 {
    return false;
  }
  if domain.starts_with('.') || domain.ends_with('.') {
    return false;
  }
  domain.split('.').all(|label| {
    !label.is_empty()
      && label.len() <= 63
      && !label.starts_with('-')
      && !label.ends_with('-')
      && label
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
  })
}

async fn add_site(
  State(state): State<AppState>,
  Form(form): Form<AddSiteForm>,
) -> Result<impl IntoResponse, AppError> {
  let domain = form.domain.trim().to_ascii_lowercase();
  if !is_valid_domain(&domain) {
    return Err(AppError::BadRequest(
      "A valid hostname is required".to_string(),
    ));
  }

  let id = Uuid::new_v4().to_string().replace('-', "");
  let now = Utc::now().to_rfc3339();

  sqlx::query("INSERT INTO sites (id, domain, public_dashboard, created_at) VALUES (?, ?, 0, ?)")
    .bind(&id)
    .bind(&domain)
    .bind(&now)
    .execute(&state.db.pool)
    .await?;

  state.ingest_cache.invalidate_sites();

  Ok(Redirect::to("/sites"))
}

async fn toggle_public(
  State(state): State<AppState>,
  Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
  sqlx::query("UPDATE sites SET public_dashboard = CASE WHEN public_dashboard = 0 THEN 1 ELSE 0 END WHERE id = ?")
    .bind(&id)
    .execute(&state.db.pool)
    .await?;

  Ok(Redirect::to("/sites"))
}

async fn delete_site(
  State(state): State<AppState>,
  Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
  if id == "default" {
    return Err(AppError::BadRequest(
      "Cannot delete the default site".to_string(),
    ));
  }

  let mut tx = state.db.pool.begin().await?;

  let res = sqlx::query("DELETE FROM sites WHERE id = ?")
    .bind(&id)
    .execute(&mut *tx)
    .await?;

  if res.rows_affected() == 0 {
    return Err(AppError::NotFound);
  }

  sqlx::query("DELETE FROM pageviews WHERE site_id = ?")
    .bind(&id)
    .execute(&mut *tx)
    .await?;

  sqlx::query("DELETE FROM events WHERE site_id = ?")
    .bind(&id)
    .execute(&mut *tx)
    .await?;

  tx.commit().await?;

  state.ingest_cache.invalidate_sites();

  Ok(Redirect::to("/sites"))
}
