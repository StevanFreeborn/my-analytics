use chrono::Utc;
use serde::Deserialize;
use uuid::Uuid;

use crate::privacy::parse_user_agent;

#[derive(Debug, Deserialize)]
pub struct PageviewPayload {
  pub site_id: Option<String>,
  pub url: String,
  pub referrer: Option<String>,
  pub timezone: Option<String>,
  pub screen_width: Option<i64>,
  pub screen_height: Option<i64>,
  pub user_agent: Option<String>,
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

    let ua = payload
      .user_agent
      .or_else(|| header_ua.map(|s| s.to_string()));
    let (device_type, browser, os) = match ua.as_deref() {
      Some(s) if !s.is_empty() => {
        let (d, b, o) = parse_user_agent(s);
        (Some(d), Some(b), Some(o))
      }
      _ => (None, None, None),
    };

    Self {
      id: Uuid::new_v4().to_string(),
      site_id: payload.site_id.unwrap_or_else(|| "default".to_string()),
      url: payload.url,
      path,
      referrer: payload.referrer.filter(|r| !r.trim().is_empty()),
      utm_source: payload.utm_source.or_else(|| query_param("utm_source")),
      utm_medium: payload.utm_medium.or_else(|| query_param("utm_medium")),
      utm_campaign: payload.utm_campaign.or_else(|| query_param("utm_campaign")),
      utm_content: payload.utm_content.or_else(|| query_param("utm_content")),
      utm_term: payload.utm_term.or_else(|| query_param("utm_term")),
      user_agent: ua,
      device_type,
      browser,
      os,
      country,
      timezone: payload.timezone,
      screen_width: payload.screen_width,
      screen_height: payload.screen_height,
      is_unique_visitor: if is_unique { 1 } else { 0 },
      duration_ms: payload.duration_ms,
      scroll_depth: payload.scroll_depth,
      timestamp: Utc::now().format("%Y-%m-%d %H:%M:%S").to_string(),
      exit_page: payload.exit_page.unwrap_or(0),
    }
  }
}
