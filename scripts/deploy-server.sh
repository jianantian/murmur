#!/usr/bin/env bash
# Standard zero-drift deployment script for murmur-server.
#
# Guarantees:
# 1. Refuses to deploy uncommitted changes in server/ (production always matches a git commit).
# 2. Runs local clippy (-D warnings) and non-DB unit tests before touching remote.
# 3. Vendors locked dependencies, checksum-syncs Cargo.{toml,lock}, src/, deploy/compose.yaml,
#    and vendor/ to the target host.
# 4. Takes a pre-deploy PostgreSQL backup, compiles --release --offline --locked inside
#    rust:1.97-slim, atomically swaps bin/murmur-server (keeping murmur-server.prev),
#    records git SHA in REVISION, recreates the api container, and smoke-tests live endpoints.
#
# Usage:
#   MURMUR_DEPLOY_HOST=my-server MURMUR_DEPLOY_DIR=/srv/murmur scripts/deploy-server.sh
#   MURMUR_DEPLOY_HOST=my-server MURMUR_DEPLOY_DIR=/srv/murmur scripts/deploy-server.sh --rollback
set -euo pipefail

HOST="${MURMUR_DEPLOY_HOST:?Set MURMUR_DEPLOY_HOST (SSH host alias or user@host)}"
REMOTE_DIR="${MURMUR_DEPLOY_DIR:?Set MURMUR_DEPLOY_DIR (remote service directory)}"
RUST_IMAGE="${MURMUR_RUST_IMAGE:-rust:1.97-slim}"

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo_root"

if [[ "${1:-}" == "--rollback" ]]; then
  echo "==> Rolling back murmur-server on ${HOST}:${REMOTE_DIR}"
  ssh "$HOST" "set -e
    cd '${REMOTE_DIR}'
    test -x bin/murmur-server.prev || { echo 'No previous binary found'; exit 1; }
    cp bin/murmur-server.prev bin/murmur-server.rollback
    chmod 755 bin/murmur-server.rollback
    mv bin/murmur-server.rollback bin/murmur-server
    docker compose up -d --force-recreate api
    sleep 2
    curl -fsS http://127.0.0.1:19000/health >/dev/null
    echo 'Rollback succeeded and /health is 200 OK'
  "
  exit 0
fi

# 1. Enforce zero-drift: server/ must be completely clean in git.
if [[ -n "$(git status --porcelain -- server/)" ]]; then
  echo "ERROR: server/ has uncommitted changes. Commit before deploying to avoid production drift:" >&2
  git status -s -- server/ >&2
  exit 1
fi

rev="$(git rev-parse --short HEAD)"
echo "==> Deploying murmur-server @ ${rev} to ${HOST}:${REMOTE_DIR}"

# 2. Local static analysis & fast unit tests.
echo "==> Running cargo clippy (-D warnings) and unit tests"
cargo clippy --manifest-path server/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path server/Cargo.toml --lib asr_log::tests
cargo test --manifest-path server/Cargo.toml --lib telemetry::tests
cargo test --manifest-path server/Cargo.toml --lib voice_stream::tests
cargo test --manifest-path server/Cargo.toml --lib storage::tests::normalizes_bucket_prefix

# 3. Vendor locked dependencies locally & checksum-sync to remote.
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

echo "==> Vendoring locked dependencies"
cargo vendor --manifest-path server/Cargo.toml --locked "$tmp/vendor" >/dev/null

echo "==> Syncing server/ and compose.yaml to ${HOST}"
rsync -rcz server/Cargo.toml server/Cargo.lock "${HOST}:${REMOTE_DIR}/build/"
rsync -rcz --delete server/src/ "${HOST}:${REMOTE_DIR}/build/src/"
rsync -rcz --delete "$tmp/vendor/" "${HOST}:${REMOTE_DIR}/build/vendor/"
rsync -rcz server/deploy/compose.yaml "${HOST}:${REMOTE_DIR}/compose.yaml"

# 4. Backup DB, compile inside rust container, atomic swap, recreate, smoke-test.
echo "==> Building & restarting on ${HOST}"
ssh "$HOST" "set -e
  cd '${REMOTE_DIR}'
  docker exec murmur-db-1 pg_dump -U postgres murmur > 'backup-pre-${rev}.sql'
  docker run --rm \
    -v '${REMOTE_DIR}/build:/src' \
    -w /src \
    -e CARGO_TARGET_DIR=/src/target-docker \
    '${RUST_IMAGE}' \
    bash -c 'apt-get update -qq && apt-get install -y -qq --no-install-recommends libssl-dev pkg-config >/dev/null && cargo build --release --offline --locked --bin murmur-server'
  if [[ -f bin/murmur-server ]]; then
    cp bin/murmur-server bin/murmur-server.prev
  fi
  cp build/target-docker/release/murmur-server bin/murmur-server.new
  chmod 755 bin/murmur-server.new
  mv bin/murmur-server.new bin/murmur-server
  printf '%s\n' '${rev}' > REVISION
  docker compose up -d --force-recreate api
  sleep 2
  health_status=\$(curl -sS -o /dev/null -w '%{http_code}' http://127.0.0.1:19000/health)
  afterthoughts_status=\$(curl -sS -o /dev/null -w '%{http_code}' http://127.0.0.1:19000/api/v1/afterthoughts)
  telemetry_status=\$(curl -sS -o /dev/null -w '%{http_code}' -X POST http://127.0.0.1:19000/api/v1/telemetry/events -H 'Content-Type: application/json' -d '{\"device\":{\"install_id\":\"deploy-smoke\",\"platform\":\"server\",\"app_version\":\"0.1.0\",\"os_version\":\"linux\",\"locale\":\"zh\"},\"events\":[]}')
  echo \"Smoke checks: /health=\${health_status} /afterthoughts=\${afterthoughts_status} /telemetry=\${telemetry_status}\"
  test \"\${health_status}\" = 200
  test \"\${afterthoughts_status}\" = 401
  test \"\${telemetry_status}\" = 200 -o \"\${telemetry_status}\" = 202
"

echo "==> Deploy succeeded: murmur-server @ ${rev}"
