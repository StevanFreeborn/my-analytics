#!/usr/bin/env bash
set -euo pipefail

DB_PATH="${DB_PATH:-/home/stevan/myanalytics.stevanfreeborn.com/data/my-analytics.db}"
BACKUP_DIR="${BACKUP_DIR:-/home/stevan/myanalytics.stevanfreeborn.com/backups}"
REMOTE_HOST="${REMOTE_HOST:-stevan@ssh.truenas.freeborn.cloud}"
REMOTE_DIR="${REMOTE_DIR:-/mnt/data/users/stevan/backups/myanalytics.stevanfreeborn.com}"
SSH_KEY="${SSH_KEY:-/home/stevan/.ssh/truenas_backup_ed25519}"
RETENTION_DAYS="${RETENTION_DAYS:-14}"

stamp="$(date -u +%Y%m%dT%H%M%SZ)"
backup_file="$BACKUP_DIR/my-analytics-$stamp.db"

mkdir -p "$BACKUP_DIR"

# Online backup: safe while the app is writing to the database.
sqlite3 "$DB_PATH" ".timeout 5000" ".backup '$backup_file'"

if [ "$(sqlite3 "$backup_file" 'PRAGMA integrity_check;')" != "ok" ]; then
    echo "Integrity check failed for $backup_file" >&2
    rm -f "$backup_file"
    exit 1
fi

# Keep a short local window; the remote copy is the real backup.
find "$BACKUP_DIR" -maxdepth 1 -type f -name 'my-analytics-*.db' -mtime "+$RETENTION_DAYS" -delete

# Ship off-box, pruning the remote to match the local window.
rsync -az --delete -e "ssh -i $SSH_KEY -o BatchMode=yes" "$BACKUP_DIR/" "$REMOTE_HOST:$REMOTE_DIR/"

echo "Backed up $DB_PATH to $backup_file and synced to $REMOTE_HOST:$REMOTE_DIR"
