use std::{
  pin::Pin,
  task::{Context, Poll},
};

use axum::{
  Json, Router,
  body::Body,
  extract::{Query, State},
  http::header,
  response::IntoResponse,
  routing::get,
};
use futures_util::{Stream, StreamExt};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{QueryBuilder, Sqlite};

use crate::{
  AppState,
  analytics::metrics::{load_dashboard, push_pageview_where},
  error::AppError,
  routes::dashboard::DashboardQuery,
};

const MAX_EXPORT_ROWS: i64 = 100_000;

struct ChannelStream {
  rx: tokio::sync::mpsc::Receiver<Result<String, std::io::Error>>,
}

impl Stream for ChannelStream {
  type Item = Result<String, std::io::Error>;

  fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
    self.rx.poll_recv(cx)
  }
}

pub fn router() -> Router<AppState> {
  Router::new()
    .route("/api/v1/stats", get(stats_json))
    .route("/api/export/csv", get(export_csv))
    .route("/api/export/json", get(export_json))
}

async fn stats_json(
  State(state): State<AppState>,
  Query(q): Query<DashboardQuery>,
) -> Result<Json<Value>, AppError> {
  q.validate()?;
  let site_id = q.site.clone().unwrap_or_else(|| "default".to_string());
  let filter = q.to_filter(&site_id);
  let data = load_dashboard(&state.db.pool, &filter).await?;

  Ok(Json(json!({
    "site_id": site_id,
    "metrics": data.metrics,
    "timeseries": data.timeseries,
    "pages": data.pages,
    "referrers": data.referrers,
    "countries": data.countries,
    "devices": data.devices,
    "browsers": data.browsers,
    "os": data.os_list,
    "utm": data.utm,
    "events": data.events,
  })))
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct ExportRow {
  timestamp: String,
  path: String,
  referrer: Option<String>,
  utm_source: Option<String>,
  device_type: Option<String>,
  browser: Option<String>,
  os: Option<String>,
  country: Option<String>,
  duration_ms: Option<i64>,
  scroll_depth: Option<i64>,
}

fn csv_escape(val: &str) -> String {
  let neutralized = if val.starts_with(['=', '+', '-', '@', '\t', '\r']) {
    format!("'{val}")
  } else {
    val.to_string()
  };

  if neutralized.contains([',', '"', '\n', '\r']) {
    format!("\"{}\"", neutralized.replace('"', "\"\""))
  } else {
    neutralized
  }
}

async fn export_csv(
  State(state): State<AppState>,
  Query(q): Query<DashboardQuery>,
) -> Result<impl IntoResponse, AppError> {
  q.validate()?;
  let site_id = q.site.as_deref().unwrap_or("default");
  let filter = q.to_filter(site_id);
  let pool = state.db.pool.clone();

  let (tx, rx) = tokio::sync::mpsc::channel::<Result<String, std::io::Error>>(32);
  tokio::spawn(async move {
    let header_line =
      "timestamp,path,referrer,utm_source,device_type,browser,os,country,duration_ms,scroll_depth\n"
        .to_string();
    if tx.send(Ok(header_line)).await.is_err() {
      return;
    }

    let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
      "SELECT timestamp, path, referrer, utm_source, device_type, browser, os, country, duration_ms, scroll_depth \
       FROM pageviews",
    );
    push_pageview_where(&mut qb, &filter);
    qb.push(" ORDER BY timestamp DESC LIMIT ")
      .push_bind(MAX_EXPORT_ROWS);

    let mut rows = qb.build_query_as::<ExportRow>().fetch(&pool);
    while let Some(res) = rows.next().await {
      match res {
        Ok(r) => {
          let line = format!(
            "{},{},{},{},{},{},{},{},{},{}\n",
            csv_escape(&r.timestamp),
            csv_escape(&r.path),
            csv_escape(r.referrer.as_deref().unwrap_or("")),
            csv_escape(r.utm_source.as_deref().unwrap_or("")),
            csv_escape(r.device_type.as_deref().unwrap_or("")),
            csv_escape(r.browser.as_deref().unwrap_or("")),
            csv_escape(r.os.as_deref().unwrap_or("")),
            csv_escape(r.country.as_deref().unwrap_or("")),
            r.duration_ms.map(|v| v.to_string()).unwrap_or_default(),
            r.scroll_depth.map(|v| v.to_string()).unwrap_or_default(),
          );
          if tx.send(Ok(line)).await.is_err() {
            return;
          }
        }
        Err(err) => {
          let _ = tx.send(Err(std::io::Error::other(err.to_string()))).await;
          return;
        }
      }
    }
  });

  Ok((
    [
      (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
      (
        header::CONTENT_DISPOSITION,
        "attachment; filename=\"analytics-export.csv\"",
      ),
    ],
    Body::from_stream(ChannelStream { rx }),
  ))
}

async fn export_json(
  State(state): State<AppState>,
  Query(q): Query<DashboardQuery>,
) -> Result<impl IntoResponse, AppError> {
  q.validate()?;
  let site_id = q.site.as_deref().unwrap_or("default");
  let filter = q.to_filter(site_id);
  let pool = state.db.pool.clone();

  let (tx, rx) = tokio::sync::mpsc::channel::<Result<String, std::io::Error>>(32);
  tokio::spawn(async move {
    if tx.send(Ok("[".to_string())).await.is_err() {
      return;
    }

    let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
      "SELECT timestamp, path, referrer, utm_source, device_type, browser, os, country, duration_ms, scroll_depth \
       FROM pageviews",
    );
    push_pageview_where(&mut qb, &filter);
    qb.push(" ORDER BY timestamp DESC LIMIT ")
      .push_bind(MAX_EXPORT_ROWS);

    let mut rows = qb.build_query_as::<ExportRow>().fetch(&pool);
    let mut first = true;
    while let Some(res) = rows.next().await {
      match res {
        Ok(r) => match serde_json::to_string(&r) {
          Ok(encoded) => {
            let chunk = if first {
              first = false;
              encoded
            } else {
              format!(",{encoded}")
            };
            if tx.send(Ok(chunk)).await.is_err() {
              return;
            }
          }
          Err(err) => {
            let _ = tx.send(Err(std::io::Error::other(err.to_string()))).await;
            return;
          }
        },
        Err(err) => {
          let _ = tx.send(Err(std::io::Error::other(err.to_string()))).await;
          return;
        }
      }
    }

    let _ = tx.send(Ok("]".to_string())).await;
  });

  Ok((
    [
      (header::CONTENT_TYPE, "application/json; charset=utf-8"),
      (
        header::CONTENT_DISPOSITION,
        "attachment; filename=\"analytics-export.json\"",
      ),
    ],
    Body::from_stream(ChannelStream { rx }),
  ))
}

#[cfg(test)]
mod tests {
  use super::csv_escape;

  #[test]
  fn csv_escape_neutralizes_formula_prefixes() {
    assert_eq!(csv_escape("=1+1"), "'=1+1");
    assert_eq!(csv_escape("+cmd"), "'+cmd");
    assert_eq!(csv_escape("-2+3"), "'-2+3");
    assert_eq!(csv_escape("@SUM(A1:A2)"), "'@SUM(A1:A2)");
    assert_eq!(csv_escape("\t1+1"), "'\t1+1");
    assert_eq!(csv_escape("\r1+1"), "\"'\r1+1\"");
    assert_eq!(
      csv_escape("=HYPERLINK(\"http://evil\",\"x\")"),
      "\"'=HYPERLINK(\"\"http://evil\"\",\"\"x\"\")\""
    );
  }

  #[test]
  fn csv_escape_quotes_carriage_return_and_normal_special_chars() {
    assert_eq!(csv_escape("a\rb"), "\"a\rb\"");
    assert_eq!(csv_escape("a,b"), "\"a,b\"");
    assert_eq!(csv_escape("a\"b"), "\"a\"\"b\"");
    assert_eq!(csv_escape("a\nb"), "\"a\nb\"");
    assert_eq!(csv_escape("/blog/post"), "/blog/post");
  }
}
