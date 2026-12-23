use axum::{Json, Router, extract::State, routing::get};
use serde_json::{Value, json};

use crate::{AppState, error::AppError};

pub fn router() -> Router<AppState> {
  Router::new().route("/health", get(health_check))
}

async fn health_check(State(state): State<AppState>) -> Result<Json<Value>, AppError> {
  let _: i64 = sqlx::query_scalar("SELECT 1")
    .fetch_one(&state.db.pool)
    .await?;

  Ok(Json(json!({ "status": "ok" })))
}
