use chrono::Utc;
use serde::Deserialize;
use uuid::Uuid;

use crate::privacy::parse_user_agent;

pub const MAX_URL_LEN: usize = 2048;
pub const MAX_REFERRER_LEN: usize = 2048;
pub const MAX_UA_LEN: usize = 512;
pub const MAX_UTM_LEN: usize = 256;
pub const MAX_TIMEZONE_LEN: usize = 64;
pub const MAX_DURATION_MS: i64 = 86_400_000;
pub const MAX_SCROLL_DEPTH: i64 = 100;

pub fn is_valid_http_url(raw: &str) -> bool {
  url::Url::parse(raw)
    .map(|u| matches!(u.scheme(), "http" | "https"))
    .unwrap_or(false)
}

pub fn sanitize_url(raw: &str) -> String {
  let Ok(mut parsed) = url::Url::parse(raw) else {
    return raw.to_string();
  };
  let utm_pairs: Vec<(String, String)> = parsed
    .query_pairs()
    .filter(|(k, _)| k.starts_with("utm_"))
    .map(|(k, v)| (k.into_owned(), v.into_owned()))
    .collect();
  parsed.set_fragment(None);
  if utm_pairs.is_empty() {
    parsed.set_query(None);
  } else {
    let mut serializer = parsed.query_pairs_mut();
    serializer.clear();
    for (k, v) in utm_pairs {
      serializer.append_pair(&k, &v);
    }
  }
  parsed.into()
}

pub fn sanitize_referrer(raw: &str) -> String {
  let trimmed = raw.trim();
  let Ok(mut parsed) = url::Url::parse(trimmed) else {
    return trimmed.to_string();
  };
  parsed.set_query(None);
  parsed.set_fragment(None);
  parsed.into()
}

pub fn truncate_string(s: String, max_chars: usize) -> String {
  if s.chars().count() <= max_chars {
    s
  } else {
    s.chars().take(max_chars).collect()
  }
}

pub fn clamp_duration_ms(v: Option<i64>) -> Option<i64> {
  v.map(|d| d.clamp(0, MAX_DURATION_MS))
}

pub fn clamp_scroll_depth(v: Option<i64>) -> Option<i64> {
  v.map(|s| s.clamp(0, MAX_SCROLL_DEPTH))
}

#[derive(Debug, Deserialize)]
pub struct PageviewPayload {
  pub site_id: Option<String>,
  pub url: String,
  pub referrer: Option<String>,
  pub timezone: Option<String>,
  pub screen_width: Option<i64>,
  pub screen_height: Option<i64>,
  pub duration_ms: Option<i64>,
  pub scroll_depth: Option<i64>,
  pub exit_page: Option<i64>,
  pub utm_source: Option<String>,
  pub utm_medium: Option<String>,
  pub utm_campaign: Option<String>,
  pub utm_content: Option<String>,
  pub utm_term: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PageviewUpdatePayload {
  pub id: String,
  pub duration_ms: Option<i64>,
  pub scroll_depth: Option<i64>,
}

#[derive(Debug)]
pub struct Pageview {
  pub id: String,
  pub site_id: String,
  pub url: String,
  pub path: String,
  pub referrer: Option<String>,
  pub utm_source: Option<String>,
  pub utm_medium: Option<String>,
  pub utm_campaign: Option<String>,
  pub utm_content: Option<String>,
  pub utm_term: Option<String>,
  pub user_agent: Option<String>,
  pub device_type: Option<String>,
  pub browser: Option<String>,
  pub os: Option<String>,
  pub country: Option<String>,
  pub timezone: Option<String>,
  pub screen_width: Option<i64>,
  pub screen_height: Option<i64>,
  pub is_unique_visitor: i64,
  pub visitor_day_hash: Option<String>,
  pub duration_ms: Option<i64>,
  pub scroll_depth: Option<i64>,
  pub timestamp: String,
  pub exit_page: i64,
}

impl Pageview {
  pub fn from_payload(
    payload: PageviewPayload,
    header_ua: Option<&str>,
    country: Option<String>,
    is_unique: bool,
    visitor_day_hash: Option<String>,
  ) -> Self {
    let parsed_url = url::Url::parse(&payload.url).ok();
    let path = parsed_url
      .as_ref()
      .map(|u| u.path().to_string())
      .unwrap_or_else(|| "/".to_string());

    let query_param = |key: &str| -> Option<String> {
      parsed_url.as_ref().and_then(|u| {
        u.query_pairs()
          .find(|(k, _)| k == key)
          .map(|(_, v)| v.into_owned())
      })
    };

    let ua = header_ua.map(|s| truncate_string(s.to_string(), MAX_UA_LEN));
    let (device_type, browser, os) = match ua.as_deref() {
      Some(s) if !s.is_empty() => {
        let (d, b, o) = parse_user_agent(s);
        (Some(d), Some(b), Some(o))
      }
      _ => (None, None, None),
    };

    let clean_url = sanitize_url(&payload.url);

    Self {
      id: Uuid::new_v4().to_string(),
      site_id: payload.site_id.unwrap_or_else(|| "default".to_string()),
      url: truncate_string(clean_url, MAX_URL_LEN),
      path: truncate_string(path, MAX_URL_LEN),
      referrer: payload
        .referrer
        .filter(|r| !r.trim().is_empty())
        .map(|r| truncate_string(sanitize_referrer(&r), MAX_REFERRER_LEN)),
      utm_source: payload
        .utm_source
        .or_else(|| query_param("utm_source"))
        .map(|v| truncate_string(v, MAX_UTM_LEN)),
      utm_medium: payload
        .utm_medium
        .or_else(|| query_param("utm_medium"))
        .map(|v| truncate_string(v, MAX_UTM_LEN)),
      utm_campaign: payload
        .utm_campaign
        .or_else(|| query_param("utm_campaign"))
        .map(|v| truncate_string(v, MAX_UTM_LEN)),
      utm_content: payload
        .utm_content
        .or_else(|| query_param("utm_content"))
        .map(|v| truncate_string(v, MAX_UTM_LEN)),
      utm_term: payload
        .utm_term
        .or_else(|| query_param("utm_term"))
        .map(|v| truncate_string(v, MAX_UTM_LEN)),
      user_agent: None,
      device_type,
      browser,
      os,
      country,
      timezone: payload
        .timezone
        .map(|v| truncate_string(v, MAX_TIMEZONE_LEN)),
      screen_width: payload.screen_width,
      screen_height: payload.screen_height,
      is_unique_visitor: if is_unique { 1 } else { 0 },
      visitor_day_hash,
      duration_ms: clamp_duration_ms(payload.duration_ms),
      scroll_depth: clamp_scroll_depth(payload.scroll_depth),
      timestamp: Utc::now().format("%Y-%m-%d %H:%M:%S").to_string(),
      exit_page: payload.exit_page.unwrap_or(0),
    }
  }
}
