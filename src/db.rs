use sqlx::{
  SqlitePool,
  sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
};
use std::{str::FromStr, time::Duration};

pub struct Database {
  pub pool: SqlitePool,
}

impl Database {
  pub async fn new(url: &str) -> anyhow::Result<Self> {
    if let Some(path) = url.strip_prefix("sqlite://./")
      && let Some(parent) = std::path::Path::new(path).parent()
      && !parent.as_os_str().is_empty()
    {
      tokio::fs::create_dir_all(parent).await?;
    }

    if let Some(path) = url.strip_prefix("sqlite:///")
      && let Some(parent) = std::path::Path::new(path).parent()
      && !parent.as_os_str().is_empty()
    {
      tokio::fs::create_dir_all(parent).await?;
    }

    let connect_options = SqliteConnectOptions::from_str(url)?
      .create_if_missing(true)
      .journal_mode(SqliteJournalMode::Wal)
      .synchronous(SqliteSynchronous::Normal)
      .busy_timeout(Duration::from_secs(5))
      .pragma("cache_size", "-64000")
      .pragma("temp_store", "MEMORY")
      .pragma("mmap_size", "268435456");

    let max_connections = if url.contains(":memory:") { 1 } else { 10 };

    let pool = SqlitePoolOptions::new()
      .max_connections(max_connections)
      .acquire_timeout(Duration::from_secs(5))
      .connect_with(connect_options)
      .await?;

    Ok(Self { pool })
  }

  pub async fn migrate(&self) -> anyhow::Result<()> {
    sqlx::migrate!("./migrations").run(&self.pool).await?;
    Ok(())
  }
}
