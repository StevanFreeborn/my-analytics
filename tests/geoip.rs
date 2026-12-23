use chrono::NaiveDate;
use my_analytics::privacy::{GeoIpResolver, dbip_download_url, should_refresh_geoip};

#[test]
fn dbip_download_url_formats_year_and_month() {
  let date = NaiveDate::from_ymd_opt(2026, 3, 15).unwrap();
  assert_eq!(
    dbip_download_url(date),
    "https://download.db-ip.com/free/dbip-country-lite-2026-03.mmdb.gz"
  );
}

#[test]
fn should_refresh_geoip_returns_true_when_file_missing() {
  assert!(should_refresh_geoip("nonexistent-geoip-file.mmdb", 30));
}

#[test]
fn geoip_resolver_handles_missing_file_gracefully() {
  let resolver = GeoIpResolver::from_path(Some("nonexistent-geoip-file.mmdb"));
  assert!(
    resolver
      .lookup_country("8.8.8.8".parse().unwrap())
      .is_none()
  );
  assert!(
    resolver
      .reload_from_path("nonexistent-geoip-file.mmdb")
      .is_err()
  );
}
