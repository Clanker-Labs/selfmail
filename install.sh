#!/usr/bin/env bash
# One-liner install:
#   curl -fsSL https://raw.githubusercontent.com/guilyx/selfmail/master/install.sh | bash
#
# Clones (or updates) the repo, writes a .env if missing, mints a bootstrap API
# key, and starts the service. Idempotent — safe to re-run.
set -euo pipefail

REPO="${SELFMAIL_REPO:-https://github.com/guilyx/selfmail.git}"
DIR="${SELFMAIL_DIR:-$HOME/apps/selfmail}"

command -v docker >/dev/null || { echo "docker is required"; exit 1; }
docker compose version >/dev/null 2>&1 || { echo "the docker compose plugin is required"; exit 1; }

if [ -d "$DIR/.git" ]; then
  echo "==> updating $DIR"
  git -C "$DIR" pull --ff-only
else
  echo "==> cloning into $DIR"
  mkdir -p "$(dirname "$DIR")"
  git clone "$REPO" "$DIR"
fi
cd "$DIR"

if [ ! -f .env ]; then
  echo "==> writing .env with a generated bootstrap key"
  key="smk_$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')"
  cat > .env <<EOF
# Upstream SMTP relay. Sending straight from a home IP is silently discarded by
# large providers, so point this at a relay with reputation.
SMTP_HOST=
SMTP_PORT=587
SMTP_USERNAME=
SMTP_PASSWORD=
SMTP_FROM=selfmail <noreply@localhost>

# Presented by callers as: Authorization: Bearer <key>
SELFMAIL_BOOTSTRAP_API_KEY=$key
SELFMAIL_PORT=8110
EOF
  echo "    bootstrap API key: $key"
fi

echo "==> building and starting"
docker compose up -d --build

port="$(grep -E '^SELFMAIL_PORT=' .env | cut -d= -f2 || echo 8110)"
echo
echo "selfmail is up:  http://127.0.0.1:${port:-8110}"
echo "Set SMTP_HOST in $DIR/.env, then: docker compose up -d"
