#!/bin/bash
# self-test: offline
# The checks of a shipped slicefs binary (REL-03, #183, #184), with no network:
#   check-binary.sh BIN V     BIN --version prints "slicefs <V without v>"; BIN --help
#                             exits 0; BIN has the S3 code (CONTEXT [S3 in binaries])
#   check-binary.sh --self-test
# The S3 check: `BIN stats s3://release-check/x` with no --local-dir must fail
# with the NEEDS_LOCAL text of crates/slicefs/src/store_spec.rs (a build with
# s3) and not with its NO_FEATURE text (a build without s3). The check runs
# before any store is opened, so it makes no network call.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

# The two texts of crates/slicefs/src/store_spec.rs (NEEDS_LOCAL, NO_FEATURE).
NEEDS_LOCAL_TEXT='an s3:// store needs --local-dir DIR'
NO_FEATURE_TEXT='s3:// stores need the s3 feature'

self_test() {
  local tmp; tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  local f
  for f in good wrong-version help-fails no-s3; do
    cp "$HERE/testdata/binary/$f" "$tmp/$f"
    chmod 755 "$tmp/$f"
  done
  local self="$HERE/check-binary.sh"
  echo "check-binary.sh self-test"
  st_run "a good binary" 0 "$BASH" "$self" "$tmp/good" v0.1.0
  st_line "result line" "BINARY ok version=v0.1.0 s3=yes"
  st_run "a good binary, other version wanted" 1 "$BASH" "$self" "$tmp/good" v0.1.1
  st_run "a binary with the wrong version" 1 "$BASH" "$self" "$tmp/wrong-version" v0.1.0
  st_has "names the version" "0.1.1"
  st_run "a binary whose --help fails" 1 "$BASH" "$self" "$tmp/help-fails" v0.1.0
  st_has "names --help" "--help"
  st_run "a binary with no S3 code" 1 "$BASH" "$self" "$tmp/no-s3" v0.1.0
  st_has "names the s3 feature" "s3 feature"
  st_run "no such file" 1 "$BASH" "$self" "$tmp/none" v0.1.0
  st_run "a bad version form" 1 "$BASH" "$self" "$tmp/good" 0.1.0
  st_done
}

check_binary() {
  local bin="$1" v="$2" out
  "$BASH" "$HERE/check-version.sh" binary "$v" "$bin" >/dev/null || exit 1
  "$bin" --help >/dev/null 2>&1 </dev/null || die "$bin --help failed"
  if out=$("$bin" stats s3://release-check/x 2>&1 </dev/null); then
    die "the S3 check did not fail: stats of an s3:// store with no --local-dir exited 0"
  fi
  case "$out" in
    *"$NO_FEATURE_TEXT"*) die "no S3 code: the binary was built without the s3 feature ($out)" ;;
    *"$NEEDS_LOCAL_TEXT"*) ;;
    *) die "the S3 check gave an unexpected answer: $out" ;;
  esac
  echo "BINARY ok version=$v s3=yes"
}

case "${1:-}" in
  --self-test) self_test ;;
  *) [ $# = 2 ] || die "usage: check-binary.sh BIN V | --self-test"; check_binary "$1" "$2" ;;
esac
