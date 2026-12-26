#[cfg(windows)]
mod windows_service;

use std::{sync::Arc, time::Duration};

use tracing::{info, warn};
use tracing_subscriber::{EnvFilter, layer::SubscriberExt, util::SubscriberInitExt};

use my_analytics::{
  AppState, AppStateInner,
  analytics::retention::prune_old_data,
  auth::CookieKey,
  build_app,
  config::Config,
  db::Database,
  privacy::{
    GeoIpResolver, RateLimiter, VisitorTracker, should_refresh_geoip, update_dbip_database,
  },
  setup, templates,
};

fn main() -> anyhow::Result<()> {
  let args: Vec<String> = std::env::args().collect();

  if let Some(pos) = args.iter().position(|a| a == "--reset-mfa") {
    let username = args
      .get(pos + 1)
      .ok_or_else(|| anyhow::anyhow!("Usage: my-analytics --reset-mfa <username>"))?
      .clone();
    let rt = tokio::runtime::Runtime::new()?;
    return rt.block_on(async move {
      dotenvy::dotenv().ok();
      let config = Config::from_env();
      let db = Database::new(&config.database_url).await?;
      db.migrate().await?;
      if my_analytics::mfa::reset_mfa_for_user(&db.pool, &username).await? {
        println!("MFA has been reset for user '{username}'.");
      } else {
        println!("User '{username}' not found.");
      }
      Ok(())
    });
  }

  #[cfg(windows)]
  if args.iter().any(|arg| arg == "--service") {
    return windows_service::imp::run(|shutdown_rx, on_ready| {
      let rt = tokio::runtime::Runtime::new()?;
      rt.block_on(run_server(
        async move {
          let _ = shutdown_rx.await;
        },
        Some(on_ready),
      ))
    });
  }

  let rt = tokio::runtime::Runtime::new()?;
  rt.block_on(run_server(setup::handle_graceful_shutdown(), None))
}

async fn run_server(
  shutdown: impl std::future::Future<Output = ()> + Send + 'static,
  on_ready: Option<Box<dyn FnOnce() + Send>>,
) -> anyhow::Result<()> {
  dotenvy::dotenv().ok();

  tracing_subscriber::registry()
    .with(
      EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "my_analytics=info,tower_http=info".into()),
    )
    .with(tracing_subscriber::fmt::layer())
    .init();

  let config = Config::from_env();
  let db = Database::new(&config.database_url).await?;

  db.migrate().await?;
  setup::seed_admin_user(&db, &config).await?;

  let raw_key = setup::get_secret_key(&config).await;
  let cookie_key = CookieKey(raw_key);
  let templates = templates::Templates::new()?;
  let visitor_tracker = VisitorTracker::new();
  let geoip = GeoIpResolver::from_path(config.geoip_db_path.as_deref());
  let state: AppState = Arc::new(AppStateInner {
    db,
    config: config.clone(),
    templates,
    cookie_key,
    visitor_tracker,
    geoip,
    login_limiter: RateLimiter::new(10, Duration::from_secs(60)),
    user_login_limiter: RateLimiter::new(10, Duration::from_secs(900)),
    user_mfa_limiter: RateLimiter::new(5, Duration::from_secs(900)),
    ingest_limiter: RateLimiter::new(120, Duration::from_secs(60)),
    public_dashboard_limiter: RateLimiter::new(60, Duration::from_secs(60)),
    dashboard_cache: my_analytics::analytics::metrics::DashboardCache::new(
      Duration::from_secs(30),
      256,
    ),
    ingest_cache: my_analytics::IngestCache::new(),
  });

  let session_pool = state.db.pool.clone();
  tokio::spawn(async move {
    let mut interval = tokio::time::interval(Duration::from_secs(86_400));
    loop {
      interval.tick().await;
      if let Ok(pruned) = my_analytics::auth::prune_expired_sessions(&session_pool).await
        && pruned > 0
      {
        info!("Pruned {} expired sessions", pruned);
      }
    }
  });

  if let Some(days) = config.data_retention_days {
    let pool = state.db.pool.clone();
    tokio::spawn(async move {
      let mut interval = tokio::time::interval(Duration::from_secs(86_400));
      loop {
        interval.tick().await;
        match prune_old_data(&pool, days).await {
          Ok(deleted) if deleted > 0 => {
            info!("Pruned {} rows older than {} days", deleted, days);
          }
          Ok(_) => {}
          Err(err) => {
            warn!("Data retention pruning failed: {}", err);
          }
        }
      }
    });
  }

  if config.geoip_auto_update
    && let Some(path) = config
      .geoip_db_path
      .clone()
      .filter(|p| !p.trim().is_empty())
  {
    let bg_state = state.clone();
    tokio::spawn(async move {
      let mut interval = tokio::time::interval(Duration::from_secs(86_400));
      loop {
        interval.tick().await;
        if should_refresh_geoip(&path, 30)
          && let Err(err) = update_dbip_database(&path, &bg_state.geoip).await
        {
          warn!("Failed to auto-update GeoIP database: {}", err);
        }
      }
    });
  }

  let app = build_app(state);

  let bind_addr = format!("{}:{}", config.host, config.port);
  let listener = tokio::net::TcpListener::bind(&bind_addr).await?;
  if let Some(on_ready) = on_ready {
    on_ready();
  }
  info!("Starting server on http://{}", bind_addr);

  axum::serve(
    listener,
    app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
  )
  .with_graceful_shutdown(shutdown)
  .await?;

  info!("Server shut down gracefully.");
  Ok(())
}
