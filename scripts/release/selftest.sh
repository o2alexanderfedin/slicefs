#!/bin/bash
# self-test: offline
# Run every self-test of scripts/release (found by the header line on line 2
# or 3 of each .sh and .py file) and the offline gates on the real repo files.
#   selftest.sh            all of it; the last line is "SELFTEST ok files=<n>"
#   selftest.sh --self-test   the cases of this runner
# Env: RELEASE_DIR (the folder to scan; default scripts/release),
# SELFTEST_NO_GATES=1 (skip the repo gates; the runner's own test sets it).
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

self_test() {
  local tmp; tmp=$(new_tmpdir)
  trap 'rm -rf "$tmp"' EXIT
  echo "selftest.sh self-test"
  mkdir "$tmp/none" "$tmp/nohdr" "$tmp/bad"
  printf '#!/bin/bash\n# self-test: none (a fixture)\n' > "$tmp/none/a.sh"
  printf '#!/bin/bash\necho no header\n' > "$tmp/nohdr/a.sh"
  printf '#!/bin/bash\n# self-test: offline\necho "case failed"; exit 1\n' > "$tmp/bad/a.sh"
  st_run "a file with no header" 1 env RELEASE_DIR="$tmp/nohdr" SELFTEST_NO_GATES=1 "$BASH" "$HERE/selftest.sh"
  st_has "names the file" "a.sh"
  st_run "a self-test that fails" 1 env RELEASE_DIR="$tmp/bad" SELFTEST_NO_GATES=1 "$BASH" "$HERE/selftest.sh"
  st_run "a folder of 'none' files" 0 env RELEASE_DIR="$tmp/none" SELFTEST_NO_GATES=1 "$BASH" "$HERE/selftest.sh"
  st_has "last line" "SELFTEST ok files=1"
  st_done
}

case "${1:-}" in
  --self-test) self_test ;;
  *) die "not done" ;;
esac
