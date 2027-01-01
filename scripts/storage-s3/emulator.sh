#!/bin/bash
# The tests of crates/storage-s3, of storage-cli and of slicefs-cli (feature s3)
# on real S3 servers in Docker (S3-02). The servers listen on 127.0.0.1 only, on
# a free port, with test keys.
#
#   emulator.sh test [server...]   run the live S3 tests (default: both servers)
#
# <server> is versitygw or rustfs. The script makes one container for each, with
# a name of its own, and removes it by that name at the end, also after a failure.
# Env: RUST_STABLE      the toolchain (default: the pin in safety.yml)
#      PROCESS_SECONDS  how long the process test runs (default: 30)
set -euo pipefail
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd); REPO=$(cd "$HERE/../.." && pwd)
access=storage-access-key
secret=storage-secret-key
# The test file of slicefs-cli that runs on the servers.
front=s3_front_tests

# VersityGW 1.11.0 and RustFS 1.0.7, by the digest of the multi-platform index.
versitygw_image=versity/versitygw@sha256:8319a530d08d537426e2f855bae5280709795dc73a3f0c347973ef915d6343c5
rustfs_image=rustfs/rustfs@sha256:69bd3c4d8d79b74723bfd68c9fbd9085155d4d4b44a5a136d87502f3075cc68c

usage() { sed -n '2,11p' "${BASH_SOURCE[0]}" >&2; exit 2; }

create() {
  case "$1" in
    versitygw) docker create --name "$name" -p 127.0.0.1::7070 -v /data \
      -e ROOT_ACCESS_KEY="$access" -e ROOT_SECRET_KEY="$secret" \
      "$versitygw_image" --port :7070 posix /data ;;
    rustfs) docker create --name "$name" -p 127.0.0.1::9000 -v /data \
      -e RUSTFS_ACCESS_KEY="$access" -e RUSTFS_SECRET_KEY="$secret" \
      -e RUSTFS_CONSOLE_ENABLE=false "$rustfs_image" /data ;;
  esac
}

run() {
  local name="slicefs-storage-s3-$1-$$" port i
  create "$1" </dev/null >/dev/null
  # shellcheck disable=SC2064
  trap "docker rm -f -v $name >/dev/null" EXIT
  trap 'exit 130' INT TERM HUP
  docker start "$name" >/dev/null
  port=$(docker port "$name" | sed -n 's/.*127\.0\.0\.1://p' | head -n 1)
  export S3_LANE_ENDPOINT="http://127.0.0.1:$port"
  export S3_LANE_ACCESS_KEY="$access" S3_LANE_SECRET_KEY="$secret"
  # The server is ready when it gives an answer that is not 503. RustFS gives
  # 503 ("Service not ready") for a time after it accepts connections, and a
  # test that starts then fails at its first request.
  local code=000
  for ((i = 0; i < 60; i++)); do
    code=$(curl -s -o /dev/null -w '%{http_code}' --noproxy '*' --max-time 2 \
      "$S3_LANE_ENDPOINT/" || true)
    case "$code" in 000 | 503) ;; *) break ;; esac
    sleep 0.5
  done
  case "$code" in
    000 | 503) echo "S3 $1: the server is not ready after 30 s (HTTP $code)" >&2; return 1 ;;
  esac
  cargo +"$RUST_STABLE" test --release --locked -p storage-s3 --features live-s3-tests --test emulator \
    --no-fail-fast -- --nocapture --test-threads 1 </dev/null
  # 16 writer processes, collectors and readers, and some are killed.
  PROCESS_SECONDS="${PROCESS_SECONDS:-30}" cargo +"$RUST_STABLE" test --release --locked -p storage-cli --features live-s3-tests \
    --test processes -- --nocapture --exact an_s3_server </dev/null
  # SliceFS on the server (plan 41-25): slicefs logs in with the standard chain
  # of AWS only, so the keys of the lane are exported under those names for this
  # run. Include the 1 GiB bounded-memory case.
  AWS_ACCESS_KEY_ID="$access" AWS_SECRET_ACCESS_KEY="$secret" AWS_REGION=us-east-1 \
    cargo +"$RUST_STABLE" test --release --locked -p slicefs-cli --features live-s3-tests --test "$front" \
    -- --nocapture --test-threads 1 </dev/null
}

[ "${1:-}" = test ] || usage
shift
servers=("$@")
[ $# -gt 0 ] || servers=(versitygw rustfs)
for s in "${servers[@]}"; do
  case "$s" in versitygw | rustfs) ;; *) usage ;; esac
done
source "$REPO/scripts/safety/toolchains.sh"
need_toolchain "$RUST_STABLE"
cd "$REPO"
# Build first, so no server waits for the compiler.
cargo +"$RUST_STABLE" test --release --locked -p storage-s3 -p storage-cli --features storage-s3/live-s3-tests,storage-cli/live-s3-tests --no-run </dev/null
cargo +"$RUST_STABLE" test --release --locked -p slicefs-cli --features live-s3-tests --test "$front" --no-run </dev/null
failed=0
for s in "${servers[@]}"; do
  # Not in an `if`: that would switch off `set -e` in the subshell.
  set +e
  (set -e; run "$s")
  status=$?
  set -e
  if [ "$status" -eq 0 ]; then
    echo "S3 $s: PASS"
  else
    echo "S3 $s: FAIL ($status)"
    failed=1
  fi
done
exit "$failed"
