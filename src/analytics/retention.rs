use chrono::{Duration, Utc};
use sqlx::SqlitePool;

const DEFAULT_BATCH_SIZE: i64 = 5_000;

pub async fn prune_old_data(pool: &SqlitePool, retention_days: u32) -> Result<u64, sqlx::Error> {
  prune_old_data_batched(pool, retention_days, DEFAULT_BATCH_SIZE).await
}

pub async fn prune_old_data_batched(
  pool: &SqlitePool,
  retention_days: u32,
  batch_size: i64,
) -> Result<u64, sqlx::Error> {
  let cutoff = (Utc::now() - Duration::days(retention_days as i64))
    .format("%Y-%m-%d %H:%M:%S")
    .to_string();

  let mut total = 0u64;

  loop {
    let deleted = sqlx::query(
      "DELETE FROM pageviews WHERE rowid IN (SELECT rowid FROM pageviews WHERE timestamp < ? LIMIT ?)",
    )
    .bind(&cutoff)
    .bind(batch_size)
    .execute(pool)
    .await?
    .rows_affected();

    total += deleted;
    if deleted < batch_size as u64 {
      break;
    }
    tokio::task::yield_now().await;
  }

  loop {
    let deleted = sqlx::query(
      "DELETE FROM events WHERE rowid IN (SELECT rowid FROM events WHERE timestamp < ? LIMIT ?)",
    )
    .bind(&cutoff)
    .bind(batch_size)
    .execute(pool)
    .await?
    .rows_affected();

    total += deleted;
    if deleted < batch_size as u64 {
      break;
    }
    tokio::task::yield_now().await;
  }

  if total > 0 {
    let _ = sqlx::query("PRAGMA optimize").execute(pool).await;
  }

  Ok(total)
}
