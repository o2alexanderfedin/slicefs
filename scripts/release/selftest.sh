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
  trap "rm -rf '$tmp'" EXIT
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

run_all() {
  local dir="${RELEASE_DIR:-$HERE}" n=0 bad=0 f name hdr kind out
  # 1. every script has a header; collect the files first.
  local files=()
  for f in "$dir"/*.sh "$dir"/*.py; do
    [ -f "$f" ] || continue
    files+=("$f")
    hdr=$(sed -n '2,3p' "$f" | grep -E '^# self-test: (offline|macos|none \(.+\))$' | head -n 1 || true)
    if [ -z "$hdr" ]; then
      echo "SELFTEST FAILED: $(basename "$f") has no header line '# self-test: offline|macos|none (<reason>)' on line 2 or 3" >&2
      bad=1
    fi
  done
  [ "$bad" = 0 ] || exit 1
  # 2. the runner's own cases, only for the real folder.
  if [ -z "${RELEASE_DIR:-}" ]; then
    "$BASH" "$HERE/selftest.sh" --self-test || exit 1
  fi
  # 3. each self-test.
  for f in ${files[@]+"${files[@]}"}; do
    name=$(basename "$f")
    kind=$(sed -n '2,3p' "$f" | sed -n -E 's/^# self-test: (offline|macos|none).*$/\1/p' | head -n 1)
    n=$((n + 1))
    case "$kind" in
      none) echo "SELFTEST $name none"; continue ;;
      macos) if [ "$(uname -s)" != Darwin ]; then echo "SELFTEST $name macos-only"; continue; fi ;;
    esac
    if [ "$name" = selftest.sh ]; then echo "SELFTEST $name ok"; continue; fi
    case "$name" in
      *.py) python3 -I "$f" --self-test > "${TMPDIR:-/tmp}/slicefs-st.$$" 2>&1 </dev/null && out=0 || out=$? ;;
      *) "$BASH" "$f" --self-test > "${TMPDIR:-/tmp}/slicefs-st.$$" 2>&1 </dev/null && out=0 || out=$? ;;
    esac
    if [ "$out" = 0 ]; then
      echo "SELFTEST $name ok"
    else
      cat "${TMPDIR:-/tmp}/slicefs-st.$$"
      echo "SELFTEST FAILED: $name"
      bad=1
    fi
    rm -f "${TMPDIR:-/tmp}/slicefs-st.$$"
  done
  # 4. the offline gates on the real repo files.
  if [ -z "${RELEASE_DIR:-}" ] && [ -z "${SELFTEST_NO_GATES:-}" ]; then
    gate() { # NAME CMD...
      local g="$1"; shift
      if "$@" > "${TMPDIR:-/tmp}/slicefs-st.$$" 2>&1 </dev/null; then
        echo "SELFTEST gate $g ok"
      else
        cat "${TMPDIR:-/tmp}/slicefs-st.$$"; echo "SELFTEST FAILED: gate $g"; bad=1
      fi
      rm -f "${TMPDIR:-/tmp}/slicefs-st.$$"
    }
    gate "workspace-versions" "$BASH" "$HERE/check-version.sh" members
    gate "audit-reasons" "$BASH" "$HERE/audit-check.sh" --reasons
    gate "workflow-structure" python3 -I "$HERE/check-workflow.py" "$REPO_ROOT/.github/workflows/release.yml"
  fi
  [ "$bad" = 0 ] || exit 1
  echo "SELFTEST ok files=$n"
}

case "${1:-}" in
  --self-test) self_test ;;
  '') run_all ;;
  *) die "usage: selftest.sh | selftest.sh --self-test" ;;
esac
