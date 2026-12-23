# My Analytics

A self-hosted, privacy-first web analytics platform built with Rust, Axum, HTMX, and SQLite.

No cookies, no third-party tracking scripts, and no raw IP addresses stored on disk.

## Features

- Multi-site tracking from a single instance
- Cookieless unique visitor counting using a daily-rotating in-memory salt
- Pageviews, referrers, UTM parameters, devices, browsers, operating systems, countries, scroll depth, and time on page
- Automatic tracking for outbound links, `mailto:` links, file downloads, and SPA navigation
- Custom events via `data-ma-event` HTML attributes or `window.ma()`
- Optional public dashboards per site
- CSV and JSON data exports, plus a JSON stats API with API key support
- Built-in GeoIP country lookup with optional monthly auto-updates
- Optional data retention pruning

## Quick Start with Docker

Create a `.env` file based on `.env.example`, then start the container:

```bash
docker compose up -d
```

On first run, an admin account is created using `ADMIN_USERNAME` and `ADMIN_PASSWORD`. If `ADMIN_PASSWORD` is unset, a random password is generated and printed to the container logs.

## Tracking a Site

Add a site in the **Sites** page, then drop the script tag into your HTML:

```html
<script async defer data-site="YOUR_SITE_ID" src="https://your-analytics-domain/tracker.js"></script>
<noscript>
  <img src="https://your-analytics-domain/api/pixel.gif?s=YOUR_SITE_ID&u=https://your-site/" alt="" referrerpolicy="no-referrer-when-downgrade" />
</noscript>
```

To track custom click events, add a `data-ma-event` attribute to any element:

```html
<a href="/pricing" data-ma-event="pricing_click">Pricing</a>
```

Or trigger events from JavaScript:

```js
window.ma('signup', { plan: 'pro' });
```

## Configuration

| Variable | Description |
| --- | --- |
| `DATABASE_URL` | SQLite connection string |
| `HOST` | Bind address |
| `PORT` | Listen port |
| `ADMIN_USERNAME` | Initial admin username |
| `ADMIN_PASSWORD` | Initial admin password |
| `SECRET_KEY` | Secret used to encrypt session cookies |
| `GEOIP_DB_PATH` | Path to a MaxMind or DB-IP country `.mmdb` file |
| `GEOIP_AUTO_UPDATE` | Automatically download and refresh the free DB-IP country database |
| `DATA_RETENTION_DAYS` | Automatically delete analytics data older than this many days |
| `RUST_LOG` | Log filter level |

## Development

```bash
cargo run
```

Run the test suite:

```bash
cargo test
```
