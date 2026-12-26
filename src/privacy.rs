use std::{
  collections::{HashMap, HashSet},
  io::Read,
  net::IpAddr,
  path::Path,
  sync::{Mutex, RwLock},
  time::{Duration, Instant, SystemTime},
};

use axum::http::HeaderMap;
use chrono::{NaiveDate, Utc};
use sha2::{Digest, Sha256};
use tracing::{info, warn};
use uuid::Uuid;

pub fn hex_encode(bytes: &[u8]) -> String {
  const HEX: &[u8; 16] = b"0123456789abcdef";
  let mut out = String::with_capacity(bytes.len() * 2);
  for &b in bytes {
    out.push(HEX[(b >> 4) as usize] as char);
    out.push(HEX[(b & 0x0f) as usize] as char);
  }
  out
}

const DEFAULT_MAX_SEEN_VISITORS: usize = 5_000_000;
const DEFAULT_MAX_RATE_LIMIT_BUCKETS: usize = 100_000;

struct DailyState {
  date: NaiveDate,
  salt: String,
  seen: HashSet<[u8; 32]>,
  cap_warned: bool,
}

/// Privacy-preserving, cookieless unique visitor tracker.
/// Uses a daily-rotating random salt in memory; raw IPs are never persisted.
pub struct VisitorTracker {
  max_seen: usize,
  state: Mutex<DailyState>,
}

impl Default for VisitorTracker {
  fn default() -> Self {
    Self::new()
  }
}

impl VisitorTracker {
  pub fn new() -> Self {
    Self::with_max_seen(DEFAULT_MAX_SEEN_VISITORS)
  }

  pub fn with_max_seen(max_seen: usize) -> Self {
    Self {
      max_seen,
      state: Mutex::new(DailyState {
        date: Utc::now().date_naive(),
        salt: Uuid::new_v4().to_string(),
        seen: HashSet::new(),
        cap_warned: false,
      }),
    }
  }

  /// Returns `(is_unique_today, daily_visitor_hash)` for this visitor on `site_id`.
  pub fn track(&self, site_id: &str, client_ip: &str, user_agent: &str) -> (bool, String) {
    let today = Utc::now().date_naive();
    let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());

    if guard.date != today {
      guard.date = today;
      guard.salt = Uuid::new_v4().to_string();
      guard.seen.clear();
      guard.cap_warned = false;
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

    let hex_hash = hex_encode(&digest);
    if guard.seen.contains(&digest) {
      return (false, hex_hash);
    }

    if guard.seen.len() >= self.max_seen {
      if !guard.cap_warned {
        warn!(
          "VisitorTracker reached daily seen cap ({}); treating additional visitors as non-unique until rollover",
          self.max_seen
        );
        guard.cap_warned = true;
      }
      return (false, hex_hash);
    }

    guard.seen.insert(digest);
    (true, hex_hash)
  }

  /// Returns `true` if this visitor has not been seen today for `site_id`.
  pub fn is_unique_today(&self, site_id: &str, client_ip: &str, user_agent: &str) -> bool {
    self.track(site_id, client_ip, user_agent).0
  }
}

pub struct GeoIpResolver {
  reader: RwLock<Option<maxminddb::Reader<Vec<u8>>>>,
}

impl GeoIpResolver {
  pub fn from_path(path: Option<&str>) -> Self {
    let Some(path) = path.filter(|p| !p.trim().is_empty()) else {
      return Self {
        reader: RwLock::new(None),
      };
    };

    match maxminddb::Reader::open_readfile(path) {
      Ok(reader) => {
        info!("Loaded GeoIP database from '{}'", path);
        Self {
          reader: RwLock::new(Some(reader)),
        }
      }
      Err(err) => {
        warn!(
          "Could not load GeoIP database '{}': {} (country lookup disabled until available)",
          path, err
        );
        Self {
          reader: RwLock::new(None),
        }
      }
    }
  }

  pub fn reload_from_path(&self, path: &str) -> anyhow::Result<()> {
    let reader = maxminddb::Reader::open_readfile(path)?;
    let mut guard = self.reader.write().unwrap_or_else(|e| e.into_inner());
    *guard = Some(reader);
    info!("Reloaded GeoIP database from '{}'", path);
    Ok(())
  }

  pub fn lookup_country(&self, ip: IpAddr) -> Option<String> {
    let guard = self.reader.read().unwrap_or_else(|e| e.into_inner());
    let reader = guard.as_ref()?;
    let country: maxminddb::geoip2::Country = reader.lookup(ip).ok()?;
    country
      .country
      .and_then(|c| c.iso_code)
      .map(|code| code.to_string())
  }
}

pub fn dbip_download_url(date: NaiveDate) -> String {
  format!(
    "https://download.db-ip.com/free/dbip-country-lite-{}.mmdb.gz",
    date.format("%Y-%m")
  )
}

pub fn should_refresh_geoip(path: &str, max_age_days: u64) -> bool {
  let Ok(meta) = std::fs::metadata(path) else {
    return true;
  };
  let Ok(modified) = meta.modified() else {
    return true;
  };
  let Ok(age) = SystemTime::now().duration_since(modified) else {
    return false;
  };
  age >= Duration::from_secs(max_age_days * 86_400)
}

const MAX_GEOIP_DECOMPRESSED_BYTES: u64 = 200 * 1024 * 1024;

pub fn decompress_gzip_bounded(compressed: &[u8], max_bytes: u64) -> anyhow::Result<Vec<u8>> {
  let decoder = flate2::read::GzDecoder::new(compressed);
  let mut out = Vec::new();
  decoder.take(max_bytes + 1).read_to_end(&mut out)?;
  if out.len() as u64 > max_bytes {
    anyhow::bail!("Decompressed GeoIP archive exceeds {} bytes", max_bytes);
  }
  Ok(out)
}

pub async fn update_dbip_database(path: &str, resolver: &GeoIpResolver) -> anyhow::Result<()> {
  let url = dbip_download_url(Utc::now().date_naive());
  info!("Downloading DB-IP Country Lite database from {}", url);

  let client = reqwest::Client::builder()
    .timeout(Duration::from_secs(60))
    .build()?;
  let compressed = client
    .get(&url)
    .send()
    .await?
    .error_for_status()?
    .bytes()
    .await?;
  let decompressed = tokio::task::spawn_blocking(move || {
    decompress_gzip_bounded(&compressed[..], MAX_GEOIP_DECOMPRESSED_BYTES)
  })
  .await??;

  let target = Path::new(path);
  if let Some(parent) = target.parent()
    && !parent.as_os_str().is_empty()
  {
    tokio::fs::create_dir_all(parent).await?;
  }

  let tmp_path = format!("{path}.tmp");
  tokio::fs::write(&tmp_path, &decompressed).await?;

  let tmp_for_check = tmp_path.clone();
  let reader =
    tokio::task::spawn_blocking(move || maxminddb::Reader::open_readfile(&tmp_for_check)).await??;

  tokio::fs::rename(&tmp_path, path).await?;

  {
    let mut guard = resolver.reader.write().unwrap_or_else(|e| e.into_inner());
    *guard = Some(reader);
  }
  info!("Reloaded GeoIP database from '{}'", path);
  Ok(())
}

pub struct PeerIp(pub Option<IpAddr>);

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for PeerIp {
  type Rejection = std::convert::Infallible;

  async fn from_request_parts(
    parts: &mut axum::http::request::Parts,
    _state: &S,
  ) -> Result<Self, Self::Rejection> {
    let ip = parts
      .extensions
      .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
      .map(|ci| ci.0.ip());
    Ok(PeerIp(ip))
  }
}

pub fn extract_client_ip(
  headers: &HeaderMap,
  peer_ip: Option<IpAddr>,
  config: &crate::config::Config,
) -> Option<IpAddr> {
  let effective_peer = peer_ip.unwrap_or(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
  let is_trusted_proxy = config
    .trusted_proxies
    .iter()
    .any(|net| net.contains(effective_peer));

  if !is_trusted_proxy {
    return peer_ip;
  }

  match config.client_ip_header {
    crate::config::ClientIpHeader::CfConnectingIp => headers
      .get("cf-connecting-ip")
      .and_then(|v| v.to_str().ok())
      .and_then(|s| s.trim().parse::<IpAddr>().ok())
      .or(peer_ip),
    crate::config::ClientIpHeader::XForwardedFor => headers
      .get("x-forwarded-for")
      .and_then(|v| v.to_str().ok())
      .and_then(|s| {
        s.rsplit(',')
          .filter_map(|part| part.trim().parse::<IpAddr>().ok())
          .find(|ip| !config.trusted_proxies.iter().any(|net| net.contains(*ip)))
      })
      .or(peer_ip),
    crate::config::ClientIpHeader::XRealIp => headers
      .get("x-real-ip")
      .and_then(|v| v.to_str().ok())
      .and_then(|s| s.trim().parse::<IpAddr>().ok())
      .or(peer_ip),
    crate::config::ClientIpHeader::None => peer_ip,
  }
}

pub fn format_ignorable_ip(ip: IpAddr) -> String {
  match ip {
    IpAddr::V4(v4) => v4.to_string(),
    IpAddr::V6(v6) => ipnetwork::Ipv6Network::new(v6, 64)
      .map(|net| format!("{}/64", net.network()))
      .unwrap_or_else(|_| v6.to_string()),
  }
}

pub fn parse_ip_or_cidr(input: &str) -> Option<ipnetwork::IpNetwork> {
  let trimmed = input.trim();
  if let Ok(net) = trimmed.parse::<ipnetwork::IpNetwork>() {
    return Some(net);
  }
  trimmed
    .parse::<IpAddr>()
    .ok()
    .map(ipnetwork::IpNetwork::from)
}

pub fn ip_matches_rule(ip: IpAddr, rule: &str) -> bool {
  parse_ip_or_cidr(rule).is_some_and(|net| net.contains(ip))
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

  let device_type = if lower.contains("ipad")
    || lower.contains("tablet")
    || (lower.contains("android") && !lower.contains("mobile"))
  {
    "Tablet"
  } else if lower.contains("mobile")
    || lower.contains("iphone")
    || lower.contains("ipod")
    || lower.contains("android")
  {
    "Mobile"
  } else {
    "Desktop"
  };

  let browser = if lower.contains("edg/") || lower.contains("edge/") {
    "Edge"
  } else if lower.contains("opr/") || lower.contains("opera") {
    "Opera"
  } else if lower.contains("firefox/") || lower.contains("fxios/") {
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
  } else if lower.contains("iphone")
    || lower.contains("ipad")
    || lower.contains("ipod")
    || lower.contains("cpu os")
    || lower.contains("iphone os")
    || lower.contains("crios/")
    || lower.contains("fxios/")
  {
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
  hex_encode(&digest)
}

pub struct RateLimiter {
  max_requests: u32,
  window: Duration,
  max_entries: usize,
  buckets: Mutex<HashMap<String, (u32, Instant)>>,
}

impl RateLimiter {
  pub fn new(max_requests: u32, window: Duration) -> Self {
    Self::with_max_entries(max_requests, window, DEFAULT_MAX_RATE_LIMIT_BUCKETS)
  }

  pub fn with_max_entries(max_requests: u32, window: Duration, max_entries: usize) -> Self {
    Self {
      max_requests,
      window,
      max_entries,
      buckets: Mutex::new(HashMap::new()),
    }
  }

  pub fn allow(&self, key: &str) -> bool {
    let now = Instant::now();
    let mut guard = self.buckets.lock().unwrap_or_else(|e| e.into_inner());

    if !guard.contains_key(key) && guard.len() >= self.max_entries {
      guard.retain(|_, (_, start)| now.duration_since(*start) < self.window);
      if guard.len() >= self.max_entries {
        return false;
      }
    }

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

  pub fn is_limited(&self, key: &str) -> bool {
    let now = Instant::now();
    let guard = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
    let Some((count, start)) = guard.get(key) else {
      return false;
    };
    if now.duration_since(*start) >= self.window {
      return false;
    }
    *count >= self.max_requests
  }

  pub fn record_failure(&self, key: &str) {
    let _ = self.allow(key);
  }

  pub fn reset(&self, key: &str) {
    let mut guard = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
    guard.remove(key);
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn rate_limiter_fails_closed_at_cap_and_evicts_expired() {
    let limiter = RateLimiter::with_max_entries(5, Duration::from_millis(20), 2);
    assert!(limiter.allow("ip-1"));
    assert!(limiter.allow("ip-2"));
    assert!(!limiter.allow("ip-3"));

    std::thread::sleep(Duration::from_millis(30));
    assert!(limiter.allow("ip-3"));
  }

  #[test]
  fn visitor_tracker_caps_seen_set() {
    let tracker = VisitorTracker::with_max_seen(2);
    assert!(tracker.track("default", "1.1.1.1", "ua").0);
    assert!(tracker.track("default", "1.1.1.2", "ua").0);
    assert!(!tracker.track("default", "1.1.1.3", "ua").0);
  }

  #[test]
  fn decompress_gzip_bounded_rejects_oversize_payload() {
    use std::io::Write;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(&vec![b'a'; 1024]).unwrap();
    let gz = encoder.finish().unwrap();

    assert!(decompress_gzip_bounded(&gz, 2048).is_ok());
    assert!(decompress_gzip_bounded(&gz, 512).is_err());
  }

  #[test]
  fn parse_user_agent_avoids_ios_substring_false_positives_and_detects_android_tablets() {
    let (device, browser, os) = parse_user_agent(
      "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Bios/1.0 Chrome/120.0.0.0 Safari/537.36",
    );
    assert_eq!(
      (device.as_str(), browser.as_str(), os.as_str()),
      ("Desktop", "Chrome", "Linux")
    );

    let (_, _, os) = parse_user_agent("KudosClient/1.0");
    assert_eq!(os, "Other");

    let (device, browser, os) = parse_user_agent(
      "Mozilla/5.0 (Linux; Android 13; SM-X900) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36",
    );
    assert_eq!(
      (device.as_str(), browser.as_str(), os.as_str()),
      ("Tablet", "Chrome", "Android")
    );

    let (device, browser, os) = parse_user_agent(
      "Mozilla/5.0 (Linux; Android 13; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Mobile Safari/537.36",
    );
    assert_eq!(
      (device.as_str(), browser.as_str(), os.as_str()),
      ("Mobile", "Chrome", "Android")
    );

    let (device, browser, os) = parse_user_agent(
      "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) CriOS/120.0.0.0 Mobile/15E148 Safari/604.1",
    );
    assert_eq!(
      (device.as_str(), browser.as_str(), os.as_str()),
      ("Mobile", "Chrome", "iOS")
    );
  }
}
