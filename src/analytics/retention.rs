use chrono::{Duration, Utc};
use sqlx::SqlitePool;

pub async fn prune_old_data(pool: &SqlitePool, retention_days: u32) -> Result<u64, sqlx::Error> {
  let cutoff = (Utc::now() - Duration::days(retention_days as i64))
    .format("%Y-%m-%d %H:%M:%S")
    .to_string();

  let pv = sqlx::query("DELETE FROM pageviews WHERE timestamp < ?")
    .bind(&cutoff)
    .execute(pool)
    .await?
    .rows_affected();

  let ev = sqlx::query("DELETE FROM events WHERE timestamp < ?")
    .bind(&cutoff)
    .execute(pool)
    .await?
    .rows_affected();

  Ok(pv + ev)
}
