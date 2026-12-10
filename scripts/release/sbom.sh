#!/bin/bash
# self-test: offline
# The CycloneDX SBOM of the shipped binary (REL-04, #188).
#   sbom.sh make VERSION OUT_DIR   cargo cyclonedx for slicefs-cli with the features of the
#                                  release binaries; writes OUT_DIR/slicefs-VERSION.cdx.json, then check
#   sbom.sh check FILE             valid JSON, bomFormat CycloneDX, a component fuser, and the
#                                  (name, version) set equals the set of cargo tree of slicefs-cli
#   sbom.sh --self-test
# Env: CARGO_TREE_OUT (a file with the cargo tree output; replaces the cargo tree call).
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

self_test() {
  local tmp; tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  local self="$HERE/sbom.sh" td="$HERE/testdata/sbom"
  echo "sbom.sh self-test"
  run() { env CARGO_TREE_OUT="$td/tree.txt" "$BASH" "$self" "$@"; }
  st_run "the SBOM equals cargo tree" 0 run check "$td/good.cdx.json"
  jq 'del(.components[] | select(.name == "fuser"))' "$td/good.cdx.json" > "$tmp/nofuser.json"
  grep -v '^fuser ' "$td/tree.txt" > "$tmp/tree-nofuser.txt"
  st_run "no fuser" 1 env CARGO_TREE_OUT="$tmp/tree-nofuser.txt" "$BASH" "$self" check "$tmp/nofuser.json"
  st_has "says so" "no fuser"
  jq 'del(.components[] | select(.name == "libc"))' "$td/good.cdx.json" > "$tmp/missing.json"
  st_run "a crate is missing" 1 run check "$tmp/missing.json"
  st_has "names it" "libc 0.2.180"
  jq '.components += [{"type": "library", "name": "extra-crate", "version": "9.9.9"}]' "$td/good.cdx.json" > "$tmp/extra.json"
  st_run "an extra crate" 1 run check "$tmp/extra.json"
  st_has "names it" "extra-crate 9.9.9"
  jq '(.components[] | select(.name == "anyhow") | .version) = "1.0.99"' "$td/good.cdx.json" > "$tmp/version.json"
  st_run "another version of a crate" 1 run check "$tmp/version.json"
  st_has "names the SBOM version" "anyhow 1.0.99"
  jq '.bomFormat = "SPDX"' "$td/good.cdx.json" > "$tmp/spdx.json"
  st_run "bomFormat SPDX" 1 run check "$tmp/spdx.json"
  st_has "says so" "bomFormat"
  printf '{ "bomFormat": "CycloneDX", \n' > "$tmp/broken.json"
  st_run "not JSON" 1 run check "$tmp/broken.json"
  st_run "a missing file" 1 run check "$tmp/none.json"
  st_run "a bad version for make" 1 run make 1.2.3 "$tmp/out"
  st_run "no arguments" 1 run
  st_done
}

case "${1:-}" in
  --self-test) self_test ;;
  *) die "not done" ;;
esac
