# My Analytics

A self-hosted, privacy-first web analytics platform built with Rust, Axum, HTMX, and SQLite.

No cookies, no third-party tracking scripts, and no raw IP addresses stored on disk.

[![Support my work on Grounds for Support](https://img.shields.io/badge/Support_my_work-Grounds_for_Support-141413?style=for-the-badge)](https://groundsforsupport.stevanfreeborn.com)

[![Watch My Analytics Overview Demo](https://share.stevanfreeborn.com/my-analytics/01-overview.png)](https://share.stevanfreeborn.com/my-analytics/01-overview.mp4)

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

### Walkthroughs

<details>
<summary>Filtering &amp; Drilldowns (pages, referrers, UTM campaigns)</summary>

[![Watch Filtering & Drilldowns Demo](https://share.stevanfreeborn.com/my-analytics/02-filtering-and-drilldown.png)](https://share.stevanfreeborn.com/my-analytics/02-filtering-and-drilldown.mp4)

</details>

<details>
<summary>Custom Events, Breakdowns &amp; Live Tracking</summary>

[![Watch Custom Events, Breakdowns & Live Tracking Demo](https://share.stevanfreeborn.com/my-analytics/03-events-and-live-tracking.png)](https://share.stevanfreeborn.com/my-analytics/03-events-and-live-tracking.mp4)

</details>

<details>
<summary>Managing Sites, Embed Snippets &amp; Public Dashboards</summary>

[![Watch Managing Sites, Embed Snippets & Public Dashboards Demo](https://share.stevanfreeborn.com/my-analytics/04-sites-and-public-dashboard.png)](https://share.stevanfreeborn.com/my-analytics/04-sites-and-public-dashboard.mp4)

</details>

<details>
<summary>CSV/JSON Exports, API Keys &amp; Settings</summary>

[![Watch CSV/JSON Exports, API Keys & Settings Demo](https://share.stevanfreeborn.com/my-analytics/05-settings-api-keys-and-export.png)](https://share.stevanfreeborn.com/my-analytics/05-settings-api-keys-and-export.mp4)

</details>

## Installation

My Analytics ships as a Docker image and as a single-file binary for Linux and Windows. Prebuilt binaries are attached to each GitHub Release.

### Docker

Create a `.env` file based on `.env.example`, then start the container:

```bash
docker compose up -d
```

### Linux (`systemd`)

1. Download `my-analytics-linux-x86_64` or `my-analytics-linux-arm64` from the latest release to `/usr/local/bin/my-analytics` and make it executable.
2. Create a service user and data directory:

```bash
sudo useradd --system --no-create-home --shell /usr/sbin/nologin my-analytics
sudo mkdir -p /var/lib/my-analytics /etc/my-analytics
sudo chown my-analytics:my-analytics /var/lib/my-analytics
```

3. Copy `.env.example` to `/etc/my-analytics/env` and set your values.
4. Copy `deploy/my-analytics.service` to `/etc/systemd/system/my-analytics.service`, then enable and start it:

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now my-analytics
```

### Windows Service

1. Download `my-analytics-windows-x86_64.exe` from the latest release to `C:\Program Files\MyAnalytics\my-analytics.exe`.
2. Place a `.env` file alongside the binary (or set system environment variables).
3. Register and start the service from an elevated Command Prompt:

```cmd
sc.exe create MyAnalytics binPath= "\"C:\Program Files\MyAnalytics\my-analytics.exe\" --service" start= auto
sc.exe start MyAnalytics
```

On first run, an admin account is created using `ADMIN_USERNAME` and `ADMIN_PASSWORD`. If `ADMIN_PASSWORD` is unset, a random password is generated and printed to the logs.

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
| `IGNORE_IPS` | Comma-separated IP addresses or CIDRs to exclude from tracking |
| `COOKIE_SECURE` | Set the `Secure` flag on session cookies (default `true`) |
| `TRUSTED_PROXIES` | Comma-separated proxy CIDRs allowed to supply forwarding headers |
| `CLIENT_IP_HEADER` | Forwarding header to trust from `TRUSTED_PROXIES` (`cf-connecting-ip`, `x-forwarded-for`, `x-real-ip`, `none`) |
| `RUST_LOG` | Log filter level |

## Development

```bash
cargo run
```

Run the test suite:

```bash
cargo test
```

## Support

My Analytics is free and open source. If you're using it and getting value out of it, you can support my work at [groundsforsupport.stevanfreeborn.com](https://groundsforsupport.stevanfreeborn.com).
