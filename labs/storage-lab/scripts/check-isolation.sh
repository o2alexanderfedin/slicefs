#!/bin/bash
# Proves that the product does not see the storage lab.
#
# usage: check-isolation.sh [--self-test]
#
# Prints one PASS or FAIL line per check and exits with 1 on a FAIL.
# (a) no member of the root workspace is the lab or is in it, and the lab has
#     a [workspace] of its own. An exclude line in the root file is not needed
#     for that; the line says if it is there.
# (b) cargo metadata of the root lists no package of the lab
# (c) the root Cargo.lock holds no package of the lab. The product has aws-*
#     packages of its own, for crates/storage-s3
# (d) the workspace root and the target directory of the lab are in the lab
# (e) the coverage run tests with --workspace and names no manifest path
# --self-test proves that each check can fail, with changed copies.
set -euo pipefail
PATH="$HOME/.cargo/bin:$PATH"

ROOT=$(cd "$(dirname "$0")/../../.." && pwd -P)
LAB=labs/storage-lab
TOOLCHAIN=+1.100.0
SC=$(mktemp -d "${TMPDIR:-/tmp}/lab-isolation.XXXXXX")
trap 'rm -rf "$SC"' EXIT
BAD=0

pass() { echo "PASS $1: $2"; }
fail() { echo "FAIL $1: $2"; BAD=1; }

# The quoted names of one list of a Cargo.toml: list_of NAME FILE
list_of() {
  awk -v name="$1" '$0 ~ "^[[:space:]]*" name "[[:space:]]*=" { on = 1 }
    on { print } on && /\]/ { exit }' "$2" | grep -oE '"[^"]*"' | tr -d '"' || true
}

# check_members ROOT_TOML LAB_TOML
check_members() {
  local m n=0 line="not there"
  while IFS= read -r m; do
    [ -n "$m" ] || continue
    n=$((n + 1))
    # A wildcard in the first part of the name can reach the lab too.
    case "${m#./}" in
      crates/* | benchmarks/* | vendor/*) ;;
      labs | labs/* | *[*?[]*)
        fail a "the member $m of the root workspace can reach the lab"
        return ;;
    esac
  done <<<"$(list_of members "$1")
$(list_of default-members "$1")"
  if [ "$n" = 0 ]; then
    fail a "the root workspace has no member list"
  elif ! grep -qxF '[workspace]' "$2"; then
    fail a "the lab has no [workspace] of its own"
  else
    if list_of exclude "$1" | grep -qxF "$LAB"; then line="there"; fi
    pass a "no member of the root workspace reaches the lab (exclude line: $line)"
  fi
}

# check_packages METADATA_JSON
check_packages() {
  local bad
  if ! bad=$(jq -r --arg d "/$LAB/" \
    '.packages[] | select(.manifest_path | contains($d)) | .name' "$1" 2>/dev/null); then
    fail b "the metadata of the root cannot be read"
  elif [ -n "$bad" ]; then
    fail b "the root workspace lists $(echo "$bad" | tr '\n' ' ')"
  else
    pass b "the root workspace lists no package of the lab"
  fi
}

# check_lock LOCK_FILE
check_lock() {
  local bad
  if [ ! -s "$1" ]; then
    fail c "there is no root Cargo.lock"
    return
  fi
  bad=$(grep -E '^name = "(lab-.*|s3-lane)"$' "$1" || true)
  if [ -n "$bad" ]; then
    fail c "the root Cargo.lock holds $(echo "$bad" | tr '\n' ' ')"
  else
    pass c "the root Cargo.lock holds no package of the lab"
  fi
}

# check_dirs METADATA_JSON LAB_DIR
check_dirs() {
  local ws target
  ws=$(jq -r .workspace_root "$1" || true)
  target=$(jq -r .target_directory "$1" || true)
  if [ "$ws" != "$2" ]; then
    fail d "the workspace root of the lab is ${ws:-unknown}"
  elif [ "${target#"$2"/}" = "$target" ]; then
    fail d "the target directory of the lab is ${target:-unknown}"
  else
    pass d "the workspace root and the target directory are in the lab"
  fi
}

# check_coverage SCRIPT
check_coverage() {
  local code
  code=$(grep -vE '^[[:space:]]*#' "$1" || true)
  if ! grep -qE 'cargo (test|nextest run) --workspace' <<<"$code"; then
    fail e "the coverage run does not test with --workspace"
  elif grep -qE -- "--manifest-path|$LAB" <<<"$code"; then
    fail e "the coverage run names a manifest path or the lab"
  else
    pass e "the coverage run stays in the root workspace"
  fi
}

# metadata MANIFEST OUT [ARG...]
metadata() {
  local manifest=$1 out=$2
  shift 2
  cargo "$TOOLCHAIN" metadata --format-version 1 --no-deps --manifest-path "$manifest" "$@" \
    >"$out" </dev/null || echo '{}' >"$out"
}

run_all() {
  check_members "$ROOT/Cargo.toml" "$ROOT/$LAB/Cargo.toml"
  metadata "$ROOT/Cargo.toml" "$SC/root.json" --locked
  check_packages "$SC/root.json"
  check_lock "$ROOT/Cargo.lock"
  metadata "$ROOT/$LAB/Cargo.toml" "$SC/lab.json"
  check_dirs "$SC/lab.json" "$ROOT/$LAB"
  check_coverage "$ROOT/scripts/docker-linux-test/coverage.sh"
}

WRONG=0
# expect PASS|FAIL ID COMMAND...
expect() {
  local want=$1 id=$2 got
  shift 2
  got=$("$@")
  if [ "${got%%:*}" = "$want $id" ]; then
    echo "ok   $want expected: $got"
  else
    echo "BAD  $want expected: $got"
    WRONG=1
  fi
}

self_test() {
  local lab_toml="$ROOT/$LAB/Cargo.toml"
  local cov="$ROOT/scripts/docker-linux-test/coverage.sh"
  local m
  for m in "$LAB" "$LAB/crates/facade" "./$LAB/" 'labs/*' 'labs/*/crates/*' '*/*' 'l*/storage-lab'; do
    sed "s|^members = \[|&\"$m\",|" "$ROOT/Cargo.toml" >"$SC/root.toml"
    expect FAIL a check_members "$SC/root.toml" "$lab_toml"
  done
  expect PASS a check_members "$ROOT/Cargo.toml" "$lab_toml"
  echo '[package]' >"$SC/lab.toml"
  expect FAIL a check_members "$ROOT/Cargo.toml" "$SC/lab.toml"

  local pkg='{"packages":[{"name":"x","manifest_path":"/r/%s/Cargo.toml"}]}'
  # shellcheck disable=SC2059
  printf "$pkg" "$LAB/crates/facade" >"$SC/m.json"
  expect FAIL b check_packages "$SC/m.json"
  # shellcheck disable=SC2059
  printf "$pkg" crates/prolly >"$SC/m.json"
  expect PASS b check_packages "$SC/m.json"
  echo '{}' >"$SC/m.json"
  expect FAIL b check_packages "$SC/m.json"

  for m in lab-facade s3-lane; do
    { cat "$ROOT/Cargo.lock"; echo "name = \"$m\""; } >"$SC/lock"
    expect FAIL c check_lock "$SC/lock"
  done
  expect PASS c check_lock "$ROOT/Cargo.lock"
  expect FAIL c check_lock "$SC/no-such-file"

  echo '{"workspace_root":"/r","target_directory":"/r/target"}' >"$SC/m.json"
  expect FAIL d check_dirs "$SC/m.json" "/r/$LAB"
  echo "{\"workspace_root\":\"/r/$LAB\",\"target_directory\":\"/r/target\"}" >"$SC/m.json"
  expect FAIL d check_dirs "$SC/m.json" "/r/$LAB"
  echo "{\"workspace_root\":\"/r/$LAB\",\"target_directory\":\"/r/$LAB/target\"}" >"$SC/m.json"
  expect PASS d check_dirs "$SC/m.json" "/r/$LAB"
  echo '{}' >"$SC/m.json"
  expect FAIL d check_dirs "$SC/m.json" "/r/$LAB"

  expect PASS e check_coverage "$cov"
  sed -E 's/cargo (test|nextest run) --workspace/cargo \1/g' "$cov" >"$SC/cov.sh"
  expect FAIL e check_coverage "$SC/cov.sh"
  { cat "$cov"; echo "cargo test --manifest-path $LAB/Cargo.toml"; } >"$SC/cov.sh"
  expect FAIL e check_coverage "$SC/cov.sh"
  [ "$WRONG" = 0 ] || { echo "self-test: BAD"; exit 1; }
  echo "self-test: ok"
}

case "${1:-}" in
  "") run_all; exit "$BAD" ;;
  --self-test) self_test ;;
  *) echo "usage: check-isolation.sh [--self-test]" >&2; exit 2 ;;
esac
