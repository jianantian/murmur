#!/usr/bin/env bash

set -euo pipefail

repository_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"

fail() {
  printf 'FAIL %s\n' "$1" >&2
  exit 1
}

core_root="$repository_root/crates/murmur-core/src"
native_root="$repository_root/native/src"
server_root="$repository_root/server/src"

for required in \
  "$core_root/auth.rs" \
  "$native_root/account.rs" \
  "$server_root/auth.rs" \
  "$server_root/schema.sql"; do
  [[ -f "$required" ]] || fail "required account boundary file is missing"
done

if rg -n -i \
  'client[_-]?secret|kratos_identity|google_sub|apple_sub|wechat_openid|murmur-ios' \
  "$core_root" "$native_root" "$server_root" >/dev/null; then
  fail "product source exposes an Account Platform internal or client secret"
fi

rg -q '"murmur-mobile"' "$core_root/auth.rs" \
  || fail "native client ID is not fixed"
rg -q '"murmur-api"' "$core_root/auth.rs" \
  || fail "native audience is not fixed"

schema="$server_root/schema.sql"
rg -q 'VALUES \(1, 8\)' "$schema" || fail "unexpected schema version"
for table in fragments threads summaries idempotency_keys spine_workspaces spine_messages fragment_media asr_utterances; do
  awk -v table="$table" '
    $0 == "CREATE TABLE IF NOT EXISTS " table " (" { inside=1 }
    inside && /account_id TEXT NOT NULL/ { found=1 }
    /\);/ { inside=0 }
    END { exit !found }
  ' "$schema" || fail "missing account_id on $table"
done

printf 'PASS Murmur Emblem boundary\n'
