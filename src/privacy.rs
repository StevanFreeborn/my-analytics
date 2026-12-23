use std::{
  collections::{HashMap, HashSet},
  net::IpAddr,
  sync::Mutex,
  time::{Duration, Instant},
};

use axum::http::HeaderMap;
use chrono::{NaiveDate, Utc};
use sha2::{Digest, Sha256};
use tracing::{info, warn};
use uuid::Uuid;

struct DailyState {
  date: NaiveDate,
  salt: String,
  seen: HashSet<[u8; 32]>,
}

/// Privacy-preserving, cookieless unique visitor tracker.
/// Uses a daily-rotating random salt in memory; raw IPs and hashes are never persisted.
pub struct VisitorTracker {
  state: Mutex<DailyState>,
}

impl Default for VisitorTracker {
  fn default() -> Self {
    Self::new()
  }
}

impl VisitorTracker {
  pub fn new() -> Self {
    Self {
      state: Mutex::new(DailyState {
        date: Utc::now().date_naive(),
        salt: Uuid::new_v4().to_string(),
        seen: HashSet::new(),
      }),
    }
  }

  /// Returns `true` if this visitor has not been seen today for `site_id`.
  pub fn is_unique_today(&self, site_id: &str, client_ip: &str, user_agent: &str) -> bool {
    let today = Utc::now().date_naive();
    let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());

    if guard.date != today {
      guard.date = today;
      guard.salt = Uuid::new_v4().to_string();
      guard.seen.clear();
    }

    let mut hasher = Sha256::new();
    hasher.update(guard.salt.as_bytes());
    hasher.update(b"|");
    hasher.update(site_id.as_bytes());
    hasher.update(b"|");
    hasher.update(client_ip.as_bytes());
    hasher.update(b"|");
    hasher.update(user_agent.as_bytes());
    let digest: [u8; 32] = hasher.finalize().into();

    guard.seen.insert(digest)
  }
}

pub struct GeoIpResolver {
  reader: Option<maxminddb::Reader<Vec<u8>>>,
}

impl GeoIpResolver {
  pub fn from_path(path: Option<&str>) -> Self {
    let Some(path) = path.filter(|p| !p.trim().is_empty()) else {
      return Self { reader: None };
    };

    match maxminddb::Reader::open_readfile(path) {
      Ok(reader) => {
        info!("Loaded GeoIP database from '{}'", path);
        Self {
          reader: Some(reader),
        }
      }
      Err(err) => {
        warn!(
          "Could not load GeoIP database '{}': {} (country lookup disabled)",
          path, err
        );
        Self { reader: None }
      }
    }
  }

  pub fn lookup_country(&self, ip: IpAddr) -> Option<String> {
    let reader = self.reader.as_ref()?;
    let country: maxminddb::geoip2::Country = reader.lookup(ip).ok()?;
    country
      .country
      .and_then(|c| c.iso_code)
      .map(|code| code.to_string())
  }
}

pub fn extract_client_ip(headers: &HeaderMap) -> Option<IpAddr> {
  if let Some(ip) = headers
    .get("cf-connecting-ip")
    .and_then(|v| v.to_str().ok())
    .and_then(|s| s.trim().parse::<IpAddr>().ok())
  {
    return Some(ip);
  }

  if let Some(ip) = headers
    .get("x-forwarded-for")
    .and_then(|v| v.to_str().ok())
    .and_then(|s| s.split(',').next())
    .and_then(|s| s.trim().parse::<IpAddr>().ok())
  {
    return Some(ip);
  }

  headers
    .get("x-real-ip")
    .and_then(|v| v.to_str().ok())
    .and_then(|s| s.trim().parse::<IpAddr>().ok())
}

pub fn is_bot(ua: &str) -> bool {
  let lower = ua.to_ascii_lowercase();
  const BOT_MARKERS: &[&str] = &[
    "bot",
    "crawler",
    "spider",
    "slurp",
    "bingpreview",
    "headlesschrome",
    "lighthouse",
    "curl/",
    "wget/",
    "python-requests",
    "go-http-client",
    "uptime",
  ];
  BOT_MARKERS.iter().any(|marker| lower.contains(marker))
}

pub fn parse_user_agent(ua: &str) -> (String, String, String) {
  let lower = ua.to_ascii_lowercase();

  let device_type = if lower.contains("ipad") || lower.contains("tablet") {
    "Tablet"
  } else if lower.contains("mobile") || lower.contains("iphone") || lower.contains("android") {
    "Mobile"
  } else {
    "Desktop"
  };

  let browser = if lower.contains("edg/") || lower.contains("edge/") {
    "Edge"
  } else if lower.contains("opr/") || lower.contains("opera") {
    "Opera"
  } else if lower.contains("firefox/") {
    "Firefox"
  } else if lower.contains("chrome/") || lower.contains("crios/") {
    "Chrome"
  } else if lower.contains("safari/") {
    "Safari"
  } else {
    "Other"
  };

  let os = if lower.contains("windows") {
    "Windows"
  } else if lower.contains("iphone") || lower.contains("ipad") || lower.contains("ios") {
    "iOS"
  } else if lower.contains("android") {
    "Android"
  } else if lower.contains("mac os") || lower.contains("macintosh") {
    "macOS"
  } else if lower.contains("linux") {
    "Linux"
  } else {
    "Other"
  };

  (device_type.to_string(), browser.to_string(), os.to_string())
}

pub fn hash_api_key(token: &str) -> String {
  let digest = Sha256::digest(token.as_bytes());
  digest.iter().map(|b| format!("{b:02x}")).collect()
}

pub struct RateLimiter {
  max_requests: u32,
  window: Duration,
  buckets: Mutex<HashMap<String, (u32, Instant)>>,
}

impl RateLimiter {
  pub fn new(max_requests: u32, window: Duration) -> Self {
    Self {
      max_requests,
      window,
      buckets: Mutex::new(HashMap::new()),
    }
  }

  pub fn allow(&self, key: &str) -> bool {
    let now = Instant::now();
    let mut guard = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.entry(key.to_string()).or_insert((0, now));

    if now.duration_since(entry.1) >= self.window {
      *entry = (1, now);
      return true;
    }

    if entry.0 >= self.max_requests {
      return false;
    }

    entry.0 += 1;
    true
  }
}
