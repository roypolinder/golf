#!/usr/bin/env bash
# Deploy / update Polinder Golf on the VPS.
#   git clone <repo> golf && cd golf && ./deploy.sh
#   (later)  git pull && ./deploy.sh
#   ./deploy.sh status      show which slot is live and what is draining
#
# What it does:
#   - checks/installs what it needs (Rust >= 1.99, Node, PostgreSQL client, Caddy must exist)
#   - creates the `golf` PostgreSQL role + database on the local server (password only in the env file)
#   - builds the client (into server/public) and the Rust server, runs the generator tests
#   - installs a new release under /opt/golf/releases, runs the database migrations
#   - ZERO-DOWNTIME: two slots, golf@3200 and golf@3201. The new version starts on the free slot,
#     must pass its health check, then Caddy sends new players to it. The old version gets SIGUSR1:
#     it stops taking new rooms and exits by itself when its running matches are over (max 45 min).
#     Caddy keeps existing game connections open across the reload (stream_close_delay).
#   - writes /etc/caddy/golf.caddy (imported by your Caddyfile), sets up a daily pg_dump backup
#
# Options (env vars): DOMAIN=golf.polinderit.nl SKIP_TESTS=1 SKIP_CLIENT=1
set -euo pipefail

DOMAIN="${DOMAIN:-golf.polinderit.nl}"
APP="golf"
PORTS=(3200 3201)
APP_DIR="/opt/golf"
CONF_DIR="/etc/golf"
ENV_FILE="$CONF_DIR/golf.env"
ACTIVE_FILE="$CONF_DIR/active-port"
SVC_USER="golf"
DB_NAME="golf"
DB_USER="golf"
BACKUP_DIR="/var/backups/golf"
CADDY_SITE="/etc/caddy/golf.caddy"
CADDYFILE="/etc/caddy/Caddyfile"
MIN_RUST="1.99"
SRC="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# Laravel only answers requests for its own host (APP_URL) in production: local checks must say so
probe() { curl -fsS -H "Host: $DOMAIN" "http://127.0.0.1:$1$2"; }

say() { printf '\n\033[1;32m==> %s\033[0m\n' "$*"; }
info() { printf '    %s\n' "$*"; }
warn() { printf '\033[1;33m!!  %s\033[0m\n' "$*"; }
die() { printf '\033[1;31mERROR: %s\033[0m\n' "$*" >&2; exit 1; }
version_ge() { [ "$(printf '%s\n%s\n' "$2" "$1" | sort -V | head -n1)" = "$2" ]; }

SUDO=""
if [ "$(id -u)" -ne 0 ]; then
  command -v sudo >/dev/null || die "Run as root or install sudo."
  SUDO="sudo"
fi

active_port() { $SUDO cat "$ACTIVE_FILE" 2>/dev/null || true; }

if [ "${1:-}" = "status" ]; then
  echo "Live slot: $(active_port || echo none)"
  for p in "${PORTS[@]}"; do
    state=$($SUDO systemctl is-active "$APP@$p" 2>/dev/null || true)
    rel=$($SUDO readlink -f "$APP_DIR/slot-$p" 2>/dev/null || true)
    status=$(probe "$p" /api/status 2>/dev/null | head -c 200 || true)
    echo "  $APP@$p: $state  release=$(basename "${rel:-none}")  $status"
  done
  exit 0
fi

command -v systemctl >/dev/null || die "systemd is required."

# --------------------------------------------------------------- toolchain
say "Checking tools"
# Rust: the learning-platform installs rustup in /usr/local (RUSTUP_HOME/CARGO_HOME); reuse it.
if [ -x /usr/local/cargo/bin/cargo ]; then
  export RUSTUP_HOME=/usr/local/rustup
  export PATH="/usr/local/cargo/bin:$PATH"
  # a writable cargo cache for this user (the shared CARGO_HOME belongs to root)
  if [ "$(id -u)" -ne 0 ]; then export CARGO_HOME="$HOME/.cargo"; mkdir -p "$CARGO_HOME"; else export CARGO_HOME=/usr/local/cargo; fi
elif [ -x "$HOME/.cargo/bin/cargo" ]; then
  export PATH="$HOME/.cargo/bin:$PATH"
fi
if ! command -v cargo >/dev/null; then
  say "Installing Rust (rustup, to /usr/local)"
  curl -fsSL https://sh.rustup.rs | $SUDO env RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/usr/local/cargo sh -s -- -y --profile minimal --default-toolchain stable --no-modify-path >/dev/null
  export RUSTUP_HOME=/usr/local/rustup PATH="/usr/local/cargo/bin:$PATH"
  if [ "$(id -u)" -ne 0 ]; then export CARGO_HOME="$HOME/.cargo"; mkdir -p "$CARGO_HOME"; else export CARGO_HOME=/usr/local/cargo; fi
fi
rust_v=$(rustc --version | awk '{print $2}')
if ! version_ge "$rust_v" "$MIN_RUST"; then
  say "Rust $rust_v is too old for Laravel for Rust (needs $MIN_RUST): updating stable"
  if [ -n "${RUSTUP_HOME:-}" ] && [ "$RUSTUP_HOME" = /usr/local/rustup ]; then
    $SUDO env RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/usr/local/cargo /usr/local/cargo/bin/rustup update stable --no-self-update
  else
    rustup update stable --no-self-update
  fi
  rust_v=$(rustc --version | awk '{print $2}')
  version_ge "$rust_v" "$MIN_RUST" || die "Rust $MIN_RUST+ is required (found $rust_v)."
fi
info "Rust $rust_v"

node_ok() { command -v node >/dev/null && node -e 'process.exit(+process.versions.node.split(".")[0] >= 20 ? 0 : 1)'; }
if ! node_ok; then
  if command -v apt-get >/dev/null; then
    say "Installing Node.js 22"
    curl -fsSL https://deb.nodesource.com/setup_22.x | $SUDO -E bash -
    $SUDO apt-get install -y nodejs
  fi
  node_ok || die "Node.js 20+ is required."
fi
info "Node $(node --version)"
command -v psql >/dev/null || die "PostgreSQL not found (the learning-platform setup installs it): apt install postgresql"
$SUDO systemctl is-active --quiet postgresql || $SUDO systemctl start postgresql
command -v caddy >/dev/null || die "Caddy not found (the learning-platform setup installs it)."
caddy_v=$(caddy version | awk '{print $1}' | tr -d v)
version_ge "$caddy_v" "2.7" || warn "Caddy $caddy_v is older than 2.7: running games are cut off on deploys (no stream_close_delay)."
info "Caddy $caddy_v, PostgreSQL $(psql --version | awk '{print $3}')"

# --------------------------------------------------------------- service user + database
if ! id "$SVC_USER" >/dev/null 2>&1; then
  say "Creating system user $SVC_USER"
  $SUDO useradd --system --no-create-home --shell /usr/sbin/nologin "$SVC_USER"
fi
$SUDO install -d -m 750 -o root -g "$SVC_USER" "$CONF_DIR"

say "Setting up the database"
password=""
if $SUDO test -f "$ENV_FILE"; then
  url=$($SUDO sed -n 's/^DATABASE_URL=//p' "$ENV_FILE" | head -n1)
  if [[ $url =~ ^postgres(ql)?://$DB_USER:([^@]+)@ ]]; then password=${BASH_REMATCH[2]}; fi
fi
[ -n "$password" ] || password=$(head -c 48 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 32)
[[ $password =~ ^[A-Za-z0-9]+$ ]] || die "The database password in $ENV_FILE must be letters and digits only."
$SUDO runuser -u postgres -- psql -q -v ON_ERROR_STOP=1 <<SQL
DO \$\$
BEGIN
  IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = '$DB_USER') THEN
    CREATE ROLE $DB_USER LOGIN PASSWORD '$password';
  ELSE
    ALTER ROLE $DB_USER WITH LOGIN PASSWORD '$password';
  END IF;
END
\$\$;
SQL
if ! $SUDO runuser -u postgres -- psql -tAc "SELECT 1 FROM pg_database WHERE datname = '$DB_NAME'" | grep -q 1; then
  $SUDO runuser -u postgres -- createdb --owner="$DB_USER" "$DB_NAME"
fi
DATABASE_URL="postgres://$DB_USER:$password@localhost:5432/$DB_NAME"
PGPASSWORD=$password psql -h localhost -U "$DB_USER" -d "$DB_NAME" -tAc 'SELECT 1' >/dev/null \
  || die "Cannot log in to PostgreSQL as $DB_USER over localhost; check pg_hba.conf allows password logins."
info "Database $DB_NAME owned by $DB_USER (password stored in $ENV_FILE only)"

# --------------------------------------------------------------- config (kept across deploys)
set_env() { # set_env KEY VALUE: add or replace a line in the env file
  if $SUDO grep -q "^$1=" "$ENV_FILE"; then
    $SUDO sed -i "s|^$1=.*|$1=$2|" "$ENV_FILE"
  else
    echo "$1=$2" | $SUDO tee -a "$ENV_FILE" >/dev/null
  fi
}
if ! $SUDO test -f "$ENV_FILE"; then
  say "Writing $ENV_FILE"
  $SUDO tee "$ENV_FILE" >/dev/null <<ENV
# Polinder Golf production settings (read by golf@<port>.service; SERVER_PORT comes from the unit).
APP_ENV=production
APP_DEBUG=false
APP_URL=https://$DOMAIN
APP_KEY=base64:$(head -c 32 /dev/urandom | base64)
DB_CONNECTION=pgsql
DATABASE_URL=$DATABASE_URL
SERVER_HOST=127.0.0.1
ALLOWED_ORIGINS=https://$DOMAIN
# How long an old version may keep running matches after a deploy before it hands them over.
DRAIN_MAX_MINUTES=45
ENV
fi
set_env DATABASE_URL "$DATABASE_URL"
$SUDO chown root:"$SVC_USER" "$ENV_FILE"
$SUDO chmod 640 "$ENV_FILE"

# --------------------------------------------------------------- build
cd "$SRC"
if [ -z "${SKIP_CLIENT:-}" ]; then
  say "Building the client"
  (cd client && npm ci --no-audit --no-fund && npm run build)
fi
[ -f server/public/index.html ] || die "server/public/index.html missing: the client build failed."
say "Building the server (release)"
(cd server && cargo build --release --locked)
if [ -z "${SKIP_TESTS:-}" ]; then
  say "Testing the course generator (SKIP_TESTS=1 to skip)"
  (cd server && cargo test --release --locked course -- --skip print_holes) || die "Tests failed, not deploying."
fi

# --------------------------------------------------------------- release
SHA=$(git -C "$SRC" rev-parse --short HEAD 2>/dev/null || echo local)
RELEASE="$APP_DIR/releases/$(date +%Y%m%d-%H%M%S)-$SHA"
say "Installing release $(basename "$RELEASE")"
$SUDO install -d -m 755 "$RELEASE/bin"
$SUDO install -m 755 "server/target/release/$APP" "$RELEASE/bin/$APP"
$SUDO cp -r server/public "$RELEASE/public"
$SUDO chown -R root:root "$APP_DIR"
$SUDO chmod -R go-w,a+rX "$APP_DIR"

run_app() { # run the release binary as the service user with the production config
  $SUDO runuser -u "$SVC_USER" -- bash -c "set -a; . '$ENV_FILE'; set +a; cd '$RELEASE' && ./bin/$APP $*"
}
say "Applying database migrations"
run_app migrate --force

# --------------------------------------------------------------- systemd (template: one unit per slot/port)
$SUDO tee "/etc/systemd/system/$APP@.service" >/dev/null <<UNIT
[Unit]
Description=Polinder Golf (slot %i)
After=network-online.target postgresql.service
Wants=network-online.target postgresql.service

[Service]
Type=simple
User=$SVC_USER
Group=$SVC_USER
EnvironmentFile=$ENV_FILE
Environment=SERVER_PORT=%i
WorkingDirectory=$APP_DIR/slot-%i
ExecStart=$APP_DIR/slot-%i/bin/$APP serve
# exit 0 after a finished drain must not restart the old version
Restart=on-failure
RestartSec=2
# SIGTERM hands the rooms over to the other slot (players reconnect automatically)
TimeoutStopSec=20
LimitNOFILE=65536
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
PrivateTmp=true
PrivateDevices=true
ProtectKernelTunables=true
ProtectKernelModules=true
ProtectKernelLogs=true
ProtectControlGroups=true
ProtectClock=true
ProtectHostname=true
RestrictNamespaces=true
RestrictRealtime=true
RestrictSUIDSGID=true
LockPersonality=true
MemoryDenyWriteExecute=true
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX
CapabilityBoundingSet=
SystemCallArchitectures=native
SystemCallFilter=@system-service
UMask=0077
MemoryMax=768M

[Install]
WantedBy=multi-user.target
UNIT
$SUDO systemctl daemon-reload
# the old single-slot unit name, if a previous version of this script used it
$SUDO systemctl disable --now "$APP.service" >/dev/null 2>&1 || true

OLD=$(active_port)
NEW=${PORTS[0]}
[ "$OLD" = "${PORTS[0]}" ] && NEW=${PORTS[1]}
if $SUDO systemctl is-active --quiet "$APP@$NEW"; then
  info "Slot $NEW is still draining a previous version: handing its rooms over first"
  $SUDO systemctl stop "$APP@$NEW"
fi
if ss -ltn 2>/dev/null | grep -q ":$NEW "; then
  die "Port $NEW is used by another program. Free it or change PORTS in deploy.sh."
fi

say "Starting the new version on slot $NEW"
$SUDO ln -sfn "$RELEASE" "$APP_DIR/slot-$NEW"
$SUDO systemctl reset-failed "$APP@$NEW" >/dev/null 2>&1 || true
$SUDO systemctl start "$APP@$NEW"
ok=""
for _ in $(seq 1 30); do
  if probe "$NEW" /up >/dev/null 2>&1 && probe "$NEW" /api/status >/dev/null 2>&1; then ok=1; break; fi
  sleep 0.5
done
if [ -z "$ok" ]; then
  $SUDO journalctl -u "$APP@$NEW" -n 40 --no-pager || true
  echo "--- /up and /api/status answered:"
  probe "$NEW" /up 2>&1 | head -c 300 || true; echo
  probe "$NEW" /api/status 2>&1 | head -c 300 || true; echo
  $SUDO systemctl stop "$APP@$NEW" || true
  $SUDO rm -rf "$RELEASE"
  die "The new version failed its health check. Nothing changed: the old version keeps running."
fi
info "Healthy: http://127.0.0.1:$NEW"

# --------------------------------------------------------------- Caddy: switch traffic
say "Pointing Caddy ($DOMAIN) at slot $NEW"
$SUDO tee "$CADDY_SITE" >/dev/null <<CADDY
# Managed by golf deploy.sh (slot $NEW); changes are overwritten on the next deploy.
$DOMAIN {
	reverse_proxy 127.0.0.1:$NEW {
		# game traffic must never be buffered
		flush_interval -1
		# keep running games connected to the old version across this reload
		stream_close_delay 50m
	}
	encode zstd gzip
	header {
		Strict-Transport-Security "max-age=31536000"
		X-Content-Type-Options "nosniff"
		Referrer-Policy "strict-origin-when-cross-origin"
		Content-Security-Policy "default-src 'self'; connect-src 'self' wss://$DOMAIN; img-src 'self' data: blob:; style-src 'self' 'unsafe-inline'; script-src 'self'; worker-src 'self' blob:"
		-Server
	}
	@assets path /assets/*
	header @assets Cache-Control "public, max-age=31536000, immutable"
}
CADDY
if ! $SUDO test -f "$CADDYFILE" || $SUDO grep -q '/usr/share/caddy' "$CADDYFILE"; then
  printf '# Sites are kept in separate files.\nimport %s\n' "$CADDY_SITE" | $SUDO tee "$CADDYFILE" >/dev/null
elif ! $SUDO grep -qF "import $CADDY_SITE" "$CADDYFILE"; then
  printf '\nimport %s\n' "$CADDY_SITE" | $SUDO tee -a "$CADDYFILE" >/dev/null
  info "Added the site to $CADDYFILE"
fi
if ! $SUDO caddy validate --config "$CADDYFILE" --adapter caddyfile >/dev/null 2>&1; then
  $SUDO caddy validate --config "$CADDYFILE" --adapter caddyfile 2>&1 | tail -5 || true
  $SUDO systemctl stop "$APP@$NEW"
  die "Caddy rejected the configuration; the old version keeps running."
fi
$SUDO systemctl reload-or-restart caddy
echo "$NEW" | $SUDO tee "$ACTIVE_FILE" >/dev/null
$SUDO systemctl enable "$APP@$NEW" >/dev/null 2>&1

# --------------------------------------------------------------- drain the old version
if [ -n "$OLD" ] && [ "$OLD" != "$NEW" ]; then
  $SUDO systemctl disable "$APP@$OLD" >/dev/null 2>&1 || true
  if $SUDO systemctl is-active --quiet "$APP@$OLD"; then
    rooms=$(probe "$OLD" /api/status 2>/dev/null | sed -n 's/.*"rooms":\([0-9]*\).*/\1/p')
    say "Draining slot $OLD (${rooms:-0} room(s)): it exits by itself when those matches are over"
    $SUDO systemctl kill -s SIGUSR1 "$APP@$OLD"
  fi
fi

# --------------------------------------------------------------- backups
say "Daily database backup to $BACKUP_DIR"
$SUDO install -d -m 700 -o postgres -g postgres "$BACKUP_DIR"
$SUDO tee /usr/local/sbin/golf-backup >/dev/null <<EOF
#!/usr/bin/env bash
# Daily PostgreSQL dump of Polinder Golf. Restore with:
#   sudo -u postgres pg_restore --clean --if-exists -d $DB_NAME <file>
set -euo pipefail
file=$BACKUP_DIR/$DB_NAME-\$(date +%Y%m%d-%H%M%S).dump
runuser -u postgres -- pg_dump --format=custom --file="\$file.partial" $DB_NAME
mv "\$file.partial" "\$file"
find $BACKUP_DIR -name '$DB_NAME-*.dump' -mtime +14 -delete
EOF
$SUDO chmod 750 /usr/local/sbin/golf-backup
$SUDO tee /etc/systemd/system/golf-backup.service >/dev/null <<EOF
[Unit]
Description=Polinder Golf database backup
After=postgresql.service

[Service]
Type=oneshot
ExecStart=/usr/local/sbin/golf-backup
EOF
$SUDO tee /etc/systemd/system/golf-backup.timer >/dev/null <<EOF
[Unit]
Description=Daily Polinder Golf database backup

[Timer]
OnCalendar=*-*-* 03:40:00
RandomizedDelaySec=10m
Persistent=true

[Install]
WantedBy=timers.target
EOF
$SUDO systemctl daemon-reload
$SUDO systemctl enable --now golf-backup.timer >/dev/null 2>&1

# keep the 5 newest releases, never the ones a slot still uses
keep=$( { $SUDO readlink -f "$APP_DIR/slot-${PORTS[0]}" 2>/dev/null; $SUDO readlink -f "$APP_DIR/slot-${PORTS[1]}" 2>/dev/null; } || true)
for old in $($SUDO sh -c "ls -1dt '$APP_DIR'/releases/*/ 2>/dev/null | tail -n +6"); do
  old=${old%/}
  echo "$keep" | grep -qx "$old" || $SUDO rm -rf "$old"
done

say "Done: https://$DOMAIN is live on slot $NEW"
echo "  DNS: make sure $DOMAIN has an A record pointing to this server."
echo "  Logs: sudo journalctl -u $APP@$NEW -f      Status: ./deploy.sh status"
echo "  Invite friends: https://$DOMAIN/r/CODE"
