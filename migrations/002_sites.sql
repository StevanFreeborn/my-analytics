CREATE TABLE IF NOT EXISTS sites (
  id TEXT PRIMARY KEY,
  domain TEXT NOT NULL UNIQUE,
  public_dashboard INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL
);

INSERT OR IGNORE INTO sites (id, domain, public_dashboard, created_at)
VALUES ('default', 'localhost', 0, datetime('now'));
