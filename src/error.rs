use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

#[allow(dead_code)]
#[derive(Debug, thiserror::Error)]
pub enum AppError {
  #[error("Database error: {0}")]
  Database(#[from] sqlx::Error),

  #[error("Template error: {0}")]
  Template(#[from] minijinja::Error),

  #[error("Serialization error: {0}")]
  Json(#[from] serde_json::Error),

  #[error("Internal error: {0}")]
  Internal(#[from] anyhow::Error),

  #[error("Bad request: {0}")]
  BadRequest(String),

  #[error("Not found")]
  NotFound,

  #[error("Unauthorized")]
  Unauthorized,

  #[error("Too many requests")]
  TooManyRequests,
}

impl IntoResponse for AppError {
  fn into_response(self) -> Response {
    match &self {
      AppError::BadRequest(_) => {
        tracing::warn!("Client error: {}", self);
        (StatusCode::BAD_REQUEST, self.to_string()).into_response()
      }
      AppError::NotFound => {
        tracing::debug!("Not found: {}", self);
        (StatusCode::NOT_FOUND, self.to_string()).into_response()
      }
      AppError::Unauthorized => {
        tracing::warn!("Unauthorized: {}", self);
        (StatusCode::UNAUTHORIZED, self.to_string()).into_response()
      }
      AppError::TooManyRequests => {
        tracing::warn!("Rate limited: {}", self);
        (StatusCode::TOO_MANY_REQUESTS, self.to_string()).into_response()
      }
      AppError::Database(_) | AppError::Template(_) | AppError::Json(_) | AppError::Internal(_) => {
        tracing::error!("Internal error: {}", self);
        (StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error").into_response()
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use http_body_util::BodyExt;

  #[tokio::test]
  async fn internal_errors_hide_details_from_clients() {
    let res = AppError::Internal(anyhow::anyhow!("SELECT secret FROM users")).into_response();
    assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let body =
      String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert_eq!(body, "Internal Server Error");
    assert!(!body.contains("SELECT secret"));
  }

  #[tokio::test]
  async fn bad_request_preserves_client_message() {
    let res = AppError::BadRequest("Invalid URL".to_string()).into_response();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let body =
      String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert_eq!(body, "Bad request: Invalid URL");
  }
}
