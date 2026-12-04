#!/bin/bash
# S3-01: the default daemon has no async runtime, no TLS, no HTTP and no S3
# crate. Looks at the normal and build dependencies of slicefs-cli, for every
# platform. The same look at storage-s3 must find some, so the check can fail.
# Usage: scripts/storage-s3/check-daemon.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

# The forbidden crates in the tree of package $1. An error of cargo ends the script.
found() {
  local tree
  tree=$(cargo tree --locked -p "$1" -e normal,build --target all --prefix none --format '{p}' </dev/null)
  grep -E '^(storage-s3|aws-|tokio|rustls|hyper|native-tls|openssl)' <<<"$tree" | cut -d' ' -f1 | sort -u || true
}

bad=$(found slicefs-cli)
if [ -n "$bad" ]; then
  echo "DAEMON FAILED: slicefs-cli depends on: $(echo "$bad" | tr '\n' ' ')"
  exit 1
fi
proof=$(found storage-s3)
for crate in aws-sdk-s3 tokio hyper; do
  if ! grep -qx "$crate" <<<"$proof"; then
    echo "DAEMON FAILED: the check does not see $crate in storage-s3"
    exit 1
  fi
done
echo "DAEMON ok: slicefs-cli has no async, TLS, HTTP or S3 crate"
