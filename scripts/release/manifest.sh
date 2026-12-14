#!/bin/bash
# self-test: offline
# The one list of release file names (RESEARCH Pattern 3). assemble and draft
# (plan 50-05) fail when the files differ from this list.
#   manifest.sh vX.Y.Z          the 13 names, one per line: 5 archives, 4 packages
#                               (deb and rpm, x86_64 and aarch64), 2 safety files,
#                               the SBOM, SHA256SUMS
#   manifest.sh vX.Y.Z --pr     the same without the two safety files (a pull request run has no safety logs)
#   manifest.sh --self-test
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

self_test() {
  local self="$HERE/manifest.sh"
  echo "manifest.sh self-test"
  # pkgs V: the four package names of V (deb, then rpm; x86_64, then aarch64).
  pkgs() { local e a; for e in deb rpm; do for a in x86_64 aarch64; do echo "slicefs-$1-linux-$a.$e"; done; done; }
  local want
  want="slicefs-v1.2.3-macos-universal.tar.gz
slicefs-v1.2.3-linux-x86_64-musl.tar.gz
slicefs-v1.2.3-linux-aarch64-musl.tar.gz
slicefs-v1.2.3-linux-x86_64-gnu.tar.gz
slicefs-v1.2.3-linux-aarch64-gnu.tar.gz
$(pkgs v1.2.3)
safety-reports-v1.2.3.tar.gz
SAFETY-REPORT.md
slicefs-v1.2.3.cdx.json
SHA256SUMS"
  st_run "the full list" 0 "$BASH" "$self" v1.2.3
  ST_COUNT=$((ST_COUNT + 1))
  if [ "$ST_OUT" = "$want" ]; then echo "  ok: the 13 names in order"; else st_fail "the 13 names in order"; printf '%s\n' "$ST_OUT" | sed 's/^/      | /'; fi
  st_run "the pull request list" 0 "$BASH" "$self" v1.2.3 --pr
  ST_COUNT=$((ST_COUNT + 1))
  if [ "$(printf '%s\n' "$ST_OUT" | wc -l | tr -d ' ')" = 11 ]; then echo "  ok: 11 names"; else st_fail "11 names"; fi
  st_has "has the archive" "slicefs-v1.2.3-macos-universal.tar.gz"
  for f in $(pkgs v1.2.3); do st_line "has the package $f" "$f"; done
  st_has "has the SBOM" "slicefs-v1.2.3.cdx.json"
  st_has "has the sums" "SHA256SUMS"
  st_hasnt "no safety tarball" "safety-reports-v1.2.3.tar.gz"
  st_hasnt "no safety report" "SAFETY-REPORT.md"
  st_run "a bad version" 1 "$BASH" "$self" 1.2.3
  st_run "a bad version, two parts" 1 "$BASH" "$self" v1.2
  st_run "a prerelease version" 0 "$BASH" "$self" v1.2.3-rc.1
  st_has "has the name" "slicefs-v1.2.3-rc.1-linux-x86_64-gnu.tar.gz"
  for f in $(pkgs v1.2.3-rc.1); do st_line "has the package $f" "$f"; done
  st_run "a shell word as version" 1 "$BASH" "$self" 'v1.2.3;id'
  st_done
}

manifest() {
  local v="$1" pr="$2"
  printf '%s\n' "$v" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$' || die "bad version (want vX.Y.Z or vX.Y.Z-pre): '$v'"
  echo "slicefs-$v-macos-universal.tar.gz"
  echo "slicefs-$v-linux-x86_64-musl.tar.gz"
  echo "slicefs-$v-linux-aarch64-musl.tar.gz"
  echo "slicefs-$v-linux-x86_64-gnu.tar.gz"
  echo "slicefs-$v-linux-aarch64-gnu.tar.gz"
  # The Linux packages of packages.sh (release-dist.yml, artifact pkg-packages).
  echo "slicefs-$v-linux-x86_64.deb"
  echo "slicefs-$v-linux-aarch64.deb"
  echo "slicefs-$v-linux-x86_64.rpm"
  echo "slicefs-$v-linux-aarch64.rpm"
  if [ "$pr" != 1 ]; then
    echo "safety-reports-$v.tar.gz"
    echo "SAFETY-REPORT.md"
  fi
  echo "slicefs-$v.cdx.json"
  echo "SHA256SUMS"
}

case "${1:-}" in
  --self-test) self_test ;;
  v*)
    case "${2:-}" in
      '') manifest "$1" 0 ;;
      --pr) manifest "$1" 1 ;;
      *) die "usage: manifest.sh vX.Y.Z [--pr]" ;;
    esac ;;
  *) die "usage: manifest.sh vX.Y.Z [--pr] | --self-test" ;;
esac
