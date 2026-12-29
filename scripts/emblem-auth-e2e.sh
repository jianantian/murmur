#!/usr/bin/env bash

# Deterministic API/data acceptance using two access tokens minted by Emblem.
# Token contents are read only from mode-0600 files and are never printed.

set -euo pipefail

MURMUR_API_URL="${MURMUR_API_URL:-http://127.0.0.1:9000}"
TOKEN_A_FILE="${MURMUR_ACCOUNT_A_TOKEN_FILE:-}"
TOKEN_B_FILE="${MURMUR_ACCOUNT_B_TOKEN_FILE:-}"
ACCOUNT_A="${MURMUR_ACCOUNT_A_ID:-}"
ACCOUNT_B="${MURMUR_ACCOUNT_B_ID:-}"
SEED_POSTGRES="${MURMUR_SEED_POSTGRES:-0}"

pass() { printf 'PASS %s\n' "$1"; }
fail() { printf 'FAIL %s\n' "$1" >&2; exit 1; }

for command_name in curl jq mktemp python3; do
  command -v "$command_name" >/dev/null 2>&1 || fail "required command missing: $command_name"
done
for token_file in "$TOKEN_A_FILE" "$TOKEN_B_FILE"; do
  [[ -f "$token_file" ]] || fail "access-token file is required"
  python3 - "$token_file" <<'PY' || fail "access-token file must use mode 0600"
import os
import stat
import sys

raise SystemExit(0 if stat.S_IMODE(os.stat(sys.argv[1]).st_mode) == 0o600 else 1)
PY
done
[[ "$ACCOUNT_A" =~ ^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$ ]] \
  || fail "account A must be canonical UUIDv7"
[[ "$ACCOUNT_B" =~ ^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$ ]] \
  || fail "account B must be canonical UUIDv7"
[[ "$ACCOUNT_A" != "$ACCOUNT_B" ]] || fail "accounts must be distinct"

token_a="$(jq -er '.access_token' "$TOKEN_A_FILE")"
token_b="$(jq -er '.access_token' "$TOKEN_B_FILE")"
temporary_dir="$(mktemp -d)"
chmod 700 "$temporary_dir"
cleanup() {
  find "$temporary_dir" -maxdepth 1 -type f -exec unlink {} \; 2>/dev/null || true
  rmdir "$temporary_dir" 2>/dev/null || true
}
trap cleanup EXIT

request() {
  local token="$1" method="$2" path="$3" output="$4"; shift 4
  curl -sS --max-time 10 -o "$output" -w '%{http_code}' \
    -H "Authorization: Bearer $token" -H 'Content-Type: application/json' \
    -X "$method" "$MURMUR_API_URL/api/v1$path" "$@"
}

unauthenticated="$(curl -sS --max-time 5 -o "$temporary_dir/unauth" -w '%{http_code}' \
  "$MURMUR_API_URL/api/v1/fragments")"
malformed="$(request malformed GET /fragments "$temporary_dir/malformed")"
[[ "$unauthenticated" == 401 && "$malformed" == 401 ]] \
  || fail "missing or malformed bearer token did not fail closed"
pass "missing and malformed bearer tokens fail closed"

key='11111111-1111-4111-8111-111111111111'
status="$(request "$token_a" POST /fragments "$temporary_dir/a-create" \
  -H "Idempotency-Key: $key" -d '{"content":"account-a-only"}')"
[[ "$status" == 201 ]] || fail "account A fragment creation failed with HTTP $status"
fragment_a="$(jq -er '.id' "$temporary_dir/a-create")"

status="$(curl -sS --max-time 10 -D "$temporary_dir/replay.headers" \
  -o "$temporary_dir/a-replay" -w '%{http_code}' \
  -H "Authorization: Bearer $token_a" -H 'Content-Type: application/json' \
  -H "Idempotency-Key: $key" -X POST "$MURMUR_API_URL/api/v1/fragments" \
  -d '{"content":"account-a-only"}')"
[[ "$status" == 201 ]] || fail "idempotent replay failed"
[[ "$(jq -er '.id' "$temporary_dir/a-replay")" == "$fragment_a" ]] \
  || fail "idempotent replay created a second resource"
rg -qi '^Idempotency-Replayed: true' "$temporary_dir/replay.headers" \
  || fail "idempotent replay marker missing"

status="$(request "$token_a" POST /fragments "$temporary_dir/a-conflict" \
  -H "Idempotency-Key: $key" -d '{"content":"changed"}')"
[[ "$status" == 409 ]] || fail "changed idempotent request did not conflict"

status="$(request "$token_b" POST /fragments "$temporary_dir/b-create" \
  -H "Idempotency-Key: $key" -d '{"content":"account-b-only"}')"
[[ "$status" == 201 ]] || fail "account B fragment creation failed"
fragment_b="$(jq -er '.id' "$temporary_dir/b-create")"
[[ "$fragment_a" != "$fragment_b" ]] || fail "idempotency key leaked across accounts"
pass "idempotent guest upload is scoped to the canonical account"

status="$(request "$token_b" GET "/fragments/$fragment_a" "$temporary_dir/b-cross")"
unknown_status="$(request "$token_b" GET /fragments/00000000-0000-4000-8000-000000000000 "$temporary_dir/b-unknown")"
[[ "$status" == 404 && "$unknown_status" == 404 ]] || fail "cross-account fragment was disclosed"
cmp -s "$temporary_dir/b-cross" "$temporary_dir/b-unknown" \
  || fail "cross-account and unknown fragment responses differ"

request "$token_a" GET /fragments "$temporary_dir/a-list" >/dev/null
request "$token_b" GET /fragments "$temporary_dir/b-list" >/dev/null
jq -e --arg own "$fragment_a" --arg other "$fragment_b" \
  '[.items[].id] | index($own) != null and index($other) == null' "$temporary_dir/a-list" >/dev/null \
  || fail "account A list was not isolated"
jq -e --arg own "$fragment_b" --arg other "$fragment_a" \
  '[.items[].id] | index($own) != null and index($other) == null' "$temporary_dir/b-list" >/dev/null \
  || fail "account B list was not isolated"
pass "fragment reads and listings are account-isolated"

if [[ "$SEED_POSTGRES" == 1 ]]; then
  [[ -n "${PGDATABASE:-}" ]] || fail "set PGDATABASE to the dedicated acceptance database"
  command -v psql >/dev/null || fail "psql is required for database fixtures"
  psql -XqAt -v ON_ERROR_STOP=1 -v account_a="$ACCOUNT_A" -v account_b="$ACCOUNT_B" \
    >"$temporary_dir/seed.json" <<'SQL'
BEGIN;
SELECT gen_random_uuid() AS thread_a, gen_random_uuid() AS thread_b,
       gen_random_uuid() AS summary_a, gen_random_uuid() AS summary_b \gset
INSERT INTO threads (account_id,id,title,created_at,updated_at) VALUES
  (:'account_a', :'thread_a', 'A', now(), now()),
  (:'account_b', :'thread_b', 'B', now(), now());
INSERT INTO summaries (account_id,id,type,date_range_start,date_range_end,content,created_at) VALUES
  (:'account_a', :'summary_a', 'daily', '2001-01-01','2001-01-01','A',now()),
  (:'account_b', :'summary_b', 'daily', '2001-01-02','2001-01-02','B',now())
ON CONFLICT (account_id,type,date_range_start) DO NOTHING;
SELECT id AS summary_a FROM summaries
 WHERE account_id=:'account_a' AND type='daily' AND date_range_start='2001-01-01' \gset
SELECT json_build_object('thread_a', :'thread_a', 'thread_b', :'thread_b', 'summary_a', :'summary_a');
COMMIT;
SQL
  thread_a="$(jq -er '.thread_a' "$temporary_dir/seed.json")"
  thread_b="$(jq -er '.thread_b' "$temporary_dir/seed.json")"
  summary_a="$(jq -er '.summary_a' "$temporary_dir/seed.json")"
  [[ "$(request "$token_b" GET "/threads/$thread_a" "$temporary_dir/thread-cross")" == 404 ]] \
    || fail "cross-account thread was disclosed"
  [[ "$(request "$token_a" POST /threads/merge "$temporary_dir/merge-cross" \
    -d "{\"keep_id\":\"$thread_a\",\"remove_id\":\"$thread_b\"}")" == 404 ]] \
    || fail "cross-account merge was accepted"
  [[ "$(request "$token_b" POST "/threads/$thread_a/refresh" "$temporary_dir/refresh-cross")" == 404 ]] \
    || fail "cross-account refresh was accepted"
  [[ "$(request "$token_b" GET "/summaries/$summary_a" "$temporary_dir/summary-cross")" == 404 ]] \
    || fail "cross-account summary was disclosed"
  pass "thread merge/refresh and summary reads are account-isolated"
fi

[[ "$(request "$token_b" DELETE "/fragments/$fragment_a" "$temporary_dir/delete-cross")" == 404 ]] \
  || fail "cross-account delete was accepted"
[[ "$(request "$token_a" DELETE "/fragments/$fragment_a" "$temporary_dir/delete-own")" == 204 ]] \
  || fail "owner delete failed"
pass "cross-account writes fail without disclosing ownership"
pass "Murmur deterministic Emblem API acceptance complete"
