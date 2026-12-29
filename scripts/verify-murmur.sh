#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mode=${1:-smoke}
case "$mode" in
  doctor|smoke|native|full) ;;
  *) echo "Usage: $0 [doctor|smoke|native|full]" >&2; exit 2 ;;
esac

doctor() {
  cargo --version
  rustc --version
  scripts/check-emblem-boundary.sh
  scripts/check-ui-design-system.sh
  for crate in native server crates/murmur-core; do
    cargo metadata --locked --offline --no-deps --format-version 1 --manifest-path "$crate/Cargo.toml" >/dev/null
  done
}
if [[ $mode == doctor ]]; then doctor; exit; fi

mkdir -p debug/verification
proof=$(mktemp -d "$PWD/debug/verification/$mode.XXXXXXXX")
echo "Evidence: $proof"
scratch=
cleanup() {
  if [[ -n $scratch ]]; then
    if [[ -f $scratch/db/postmaster.pid ]]; then
      pg_ctl -D "$scratch/db" -m fast -w stop || return 1
    fi
    rm -rf -- "$scratch"
  fi
}
check_crate() (
  cd "$1"
  cargo fmt --check
  cargo clippy --locked --all-targets -- -D warnings
  cargo test --locked --no-fail-fast
)
journey() {
  echo "Native: $1 / $2"
  cargo test --locked --manifest-path native/Cargo.toml --test "$1" "$2" -- --exact |
    tee "$proof/$2.log"
  grep -Fq "test $2 ... ok" "$proof/$2.log"
}
verify() {
  git rev-parse HEAD
  git status --short
  doctor
  if [[ $mode == smoke ]]; then
    journey startup save_search_and_reopen_guest_timeline
    journey library record_metadata_participation_and_confirmed_deletion
    journey spines a_guest_is_asked_to_log_in
    journey spines signing_out_drops_what_the_account_left_on_screen
    return
  fi
  check_crate native
  if [[ $mode == native ]]; then return; fi

  for cmd in initdb pg_ctl psql; do command -v "$cmd"; done
  scratch=$(mktemp -d /tmp/murmur-pg.XXXXXXXX)
  initdb -D "$scratch/db" -U postgres -A trust --no-locale -E UTF8
  pg_ctl -D "$scratch/db" -l "$proof/postgres.log" -o "-k $scratch -h ''" -w start
  export TEST_DATABASE_URL="postgresql://postgres@localhost/postgres?host=$scratch"
  psql -X -v ON_ERROR_STOP=1 "$TEST_DATABASE_URL" -c 'SELECT current_database(), version()'
  check_crate server
  check_crate crates/murmur-core
  (cd crates/murmur-core && cargo test --locked --test server -- --ignored --exact server_paginates_equal_timestamps_and_filters_accounts)
}
(
  trap cleanup EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
  verify
) 2>&1 | tee "$proof/run.log"
echo "PASS $mode" | tee -a "$proof/run.log"
