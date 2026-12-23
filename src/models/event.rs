use chrono::Utc;
use serde::Deserialize;
use uuid::Uuid;

#[derive(Debug, Deserialize)]
pub struct EventPayload {
  pub site_id: Option<String>,
  pub event_name: String,
  pub url: String,
  pub referrer: Option<String>,
  pub metadata: Option<serde_json::Value>,
}

#[derive(Debug)]
pub struct Event {
  pub id: String,
  pub site_id: String,
  pub event_name: String,
  pub url: String,
  pub path: String,
  pub referrer: Option<String>,
  pub metadata: Option<String>,
  pub timestamp: String,
}

impl Event {
  pub fn from_payload(payload: EventPayload) -> Result<Self, serde_json::Error> {
    let path = url::Url::parse(&payload.url)
      .map(|u| u.path().to_string())
      .unwrap_or_else(|_| "/".to_string());

    let metadata = match payload.metadata {
      Some(v) => Some(serde_json::to_string(&v)?),
      None => None,
    };

    Ok(Self {
      id: Uuid::new_v4().to_string(),
      site_id: payload.site_id.unwrap_or_else(|| "default".to_string()),
      event_name: payload.event_name,
      url: payload.url,
      path,
      referrer: payload.referrer.filter(|r| !r.trim().is_empty()),
      metadata,
      timestamp: Utc::now().format("%Y-%m-%d %H:%M:%S").to_string(),
    })
  }
}
