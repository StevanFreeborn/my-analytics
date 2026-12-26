use std::env;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientIpHeader {
  CfConnectingIp,
  XForwardedFor,
  XRealIp,
  None,
}

impl ClientIpHeader {
  pub fn parse(val: &str) -> Self {
    match val.trim().to_ascii_lowercase().as_str() {
      "cf-connecting-ip" => Self::CfConnectingIp,
      "x-forwarded-for" => Self::XForwardedFor,
      "x-real-ip" => Self::XRealIp,
      "none" => Self::None,
      _ => Self::XForwardedFor,
    }
  }
}

#[derive(Clone, Debug)]
pub struct Config {
  pub database_url: String,
  pub host: String,
  pub port: u16,
  pub admin_username: String,
  pub admin_password: Option<String>,
  pub secret_key: Option<String>,
  pub geoip_db_path: Option<String>,
  pub geoip_auto_update: bool,
  pub data_retention_days: Option<u32>,
  pub ignore_ips: Vec<String>,
  pub cookie_secure: bool,
  pub trusted_proxies: Vec<ipnetwork::IpNetwork>,
  pub client_ip_header: ClientIpHeader,
}

impl Config {
  pub fn from_env() -> Self {
    Self {
      database_url: env::var("DATABASE_URL")
        .unwrap_or_else(|_| "sqlite://./data/my-analytics.db".to_string()),
      host: env::var("HOST").unwrap_or_else(|_| "0.0.0.0".to_string()),
      port: env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(3000),
      admin_username: env::var("ADMIN_USERNAME").unwrap_or_else(|_| "admin".to_string()),
      admin_password: env::var("ADMIN_PASSWORD").ok(),
      secret_key: env::var("SECRET_KEY").ok(),
      geoip_db_path: env::var("GEOIP_DB_PATH").ok(),
      geoip_auto_update: env::var("GEOIP_AUTO_UPDATE")
        .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false),
      data_retention_days: env::var("DATA_RETENTION_DAYS")
        .ok()
        .and_then(|v| v.parse().ok()),
      ignore_ips: env::var("IGNORE_IPS")
        .map(|v| {
          v.split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
        })
        .unwrap_or_default(),
      cookie_secure: env::var("COOKIE_SECURE")
        .map(|v| !matches!(v.to_ascii_lowercase().as_str(), "0" | "false" | "no"))
        .unwrap_or(true),
      trusted_proxies: env::var("TRUSTED_PROXIES")
        .map(|v| {
          v.split(',')
            .filter_map(|s| crate::privacy::parse_ip_or_cidr(s))
            .collect()
        })
        .unwrap_or_default(),
      client_ip_header: env::var("CLIENT_IP_HEADER")
        .map(|v| ClientIpHeader::parse(&v))
        .unwrap_or(ClientIpHeader::XForwardedFor),
    }
  }
}
