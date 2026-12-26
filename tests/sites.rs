mod common;

use axum::{
  body::Body,
  http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use tower::ServiceExt;

#[tokio::test]
async fn sites_page_requires_auth() {
  let app = common::test_app().await;

  let response = app
    .oneshot(
      Request::builder()
        .uri("/sites")
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();

  assert_eq!(response.status(), StatusCode::SEE_OTHER);
  assert_eq!(response.headers().get(header::LOCATION).unwrap(), "/login");
}

#[tokio::test]
async fn sites_crud_list_create_toggle_public_and_delete() {
  let (app, state) = common::test_app_with_state().await;
  let (cookie, csrf) = common::login_with_csrf(&app).await;

  // 1. Default site is listed
  let res = app
    .clone()
    .oneshot(
      Request::builder()
        .uri("/sites")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::OK);
  let html =
    String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
  assert!(html.contains("localhost"));

  // 2. Create a new site
  let res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/sites")
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("domain=blog.example.com"))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::SEE_OTHER);

  let (site_id, is_public): (String, i64) =
    sqlx::query_as("SELECT id, public_dashboard FROM sites WHERE domain = ?")
      .bind("blog.example.com")
      .fetch_one(&state.db.pool)
      .await
      .unwrap();
  assert_eq!(is_public, 0);

  // 3. Toggle public_dashboard on
  let res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri(format!("/sites/{}/toggle-public", site_id))
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::SEE_OTHER);

  let is_public: i64 = sqlx::query_scalar("SELECT public_dashboard FROM sites WHERE id = ?")
    .bind(&site_id)
    .fetch_one(&state.db.pool)
    .await
    .unwrap();
  assert_eq!(is_public, 1);

  // 4. Delete site
  let res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri(format!("/sites/{}/delete", site_id))
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(res.status(), StatusCode::SEE_OTHER);

  let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sites WHERE id = ?")
    .bind(&site_id)
    .fetch_one(&state.db.pool)
    .await
    .unwrap();
  assert_eq!(count, 0);
}

#[tokio::test]
async fn adding_empty_domain_returns_bad_request() {
  let app = common::test_app().await;
  let (cookie, csrf) = common::login_with_csrf(&app).await;

  let res = app
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/sites")
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("domain=   "))
        .unwrap(),
    )
    .await
    .unwrap();

  assert_eq!(res.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn analytics_tables_exist_after_migration() {
  let (_app, state) = common::test_app_with_state().await;

  for table in ["sites", "pageviews", "events"] {
    let exists: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?")
        .bind(table)
        .fetch_one(&state.db.pool)
        .await
        .unwrap();
    assert_eq!(exists, 1, "expected table '{}' to exist", table);
  }
}

#[tokio::test]
async fn add_site_rejects_invalid_domain_and_uses_data_confirm() {
  let app = common::test_app().await;
  let (cookie, csrf) = common::login_with_csrf(&app).await;

  let bad = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/sites")
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("domain=x%27)%3Balert(1)%3B(%27"))
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

  let page = app
    .oneshot(
      Request::builder()
        .uri("/sites")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(page.status(), StatusCode::OK);
  let html = String::from_utf8(
    page
      .into_body()
      .collect()
      .await
      .unwrap()
      .to_bytes()
      .to_vec(),
  )
  .unwrap();
  assert!(!html.contains("onsubmit="));
  assert!(html.contains("data-confirm="));
}

#[tokio::test]
async fn delete_site_cascades_data_forbids_default_and_404s_missing() {
  let (app, state) = common::test_app_with_state().await;
  let (cookie, csrf) = common::login_with_csrf(&app).await;

  let default_del = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/sites/default/delete")
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(default_del.status(), StatusCode::BAD_REQUEST);

  let missing_del = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/sites/nonexistent/delete")
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(missing_del.status(), StatusCode::NOT_FOUND);

  let _ = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/sites")
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("domain=cascade.example.com"))
        .unwrap(),
    )
    .await
    .unwrap();

  let site_id: String =
    sqlx::query_scalar("SELECT id FROM sites WHERE domain = 'cascade.example.com'")
      .fetch_one(&state.db.pool)
      .await
      .unwrap();

  sqlx::query(
    "INSERT INTO pageviews (id, site_id, url, path, timestamp) VALUES ('pv-1', ?, 'https://cascade.example.com/', '/', datetime('now'))",
  )
  .bind(&site_id)
  .execute(&state.db.pool)
  .await
  .unwrap();

  sqlx::query(
    "INSERT INTO events (id, site_id, event_name, url, path, timestamp) VALUES ('ev-1', ?, 'click', 'https://cascade.example.com/', '/', datetime('now'))",
  )
  .bind(&site_id)
  .execute(&state.db.pool)
  .await
  .unwrap();

  let del = app
    .oneshot(
      Request::builder()
        .method("POST")
        .uri(format!("/sites/{site_id}/delete"))
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .body(Body::empty())
        .unwrap(),
    )
    .await
    .unwrap();
  assert_eq!(del.status(), StatusCode::SEE_OTHER);

  let pv_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pageviews WHERE site_id = ?")
    .bind(&site_id)
    .fetch_one(&state.db.pool)
    .await
    .unwrap();
  let ev_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE site_id = ?")
    .bind(&site_id)
    .fetch_one(&state.db.pool)
    .await
    .unwrap();
  assert_eq!(pv_count, 0);
  assert_eq!(ev_count, 0);
}
