use axum::{Router, http::header, response::IntoResponse, routing::get};

use crate::AppState;

pub fn router() -> Router<AppState> {
  Router::new()
    .route("/tracker.js", get(tracker_script))
    .route("/latest.js", get(tracker_script))
    .route("/static/app.js", get(app_script))
}

async fn app_script() -> impl IntoResponse {
  let script = include_str!("../../static/js/app.js");
  (
    [
      (
        header::CONTENT_TYPE,
        "application/javascript; charset=utf-8",
      ),
      (header::CACHE_CONTROL, "public, max-age=3600"),
    ],
    script,
  )
}

async fn tracker_script() -> impl IntoResponse {
  let script = include_str!("../../static/js/tracker.js");
  (
    [
      (
        header::CONTENT_TYPE,
        "application/javascript; charset=utf-8",
      ),
      (header::CACHE_CONTROL, "public, max-age=3600"),
    ],
    script,
  )
}
