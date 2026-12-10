#!/bin/bash
# self-test: offline
# The audit gate of release.yml (REL-03, #187).
#   audit-check.sh --reasons [FILE]   every id in the ignore list of .cargo/audit.toml has a # reason line directly above it
#   audit-check.sh --planted          cargo audit fails on testdata/audit/vulnerable.lock (the gate can fail)
#   audit-check.sh --gate             --reasons, then cargo audit on Cargo.lock (vulnerabilities fail; warnings are printed)
#   audit-check.sh --self-test
# Env: AUDIT_CMD replaces `cargo audit` (the self-test puts a stub there).
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

self_test() {
  local tmp; tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  local self="$HERE/audit-check.sh" td="$HERE/testdata/audit"
  echo "audit-check.sh self-test"
  st_run "reason above every id" 0 "$BASH" "$self" --reasons "$td/reason-ok.toml"
  st_run "an id without a reason" 1 "$BASH" "$self" --reasons "$td/no-reason.toml"
  st_has "names the id" "RUSTSEC-2026-0002"
  st_run "a blank line between reason and id" 1 "$BASH" "$self" --reasons "$td/blank-between.toml"
  st_has "names the id" "RUSTSEC-2026-0003"
  st_run "an empty list" 0 "$BASH" "$self" --reasons "$td/empty.toml"
  st_run "an empty multi-line list" 0 "$BASH" "$self" --reasons "$td/empty-multi.toml"
  st_run "an id on the line of the list" 1 "$BASH" "$self" --reasons "$td/inline.toml"
  st_run "a missing file" 1 "$BASH" "$self" --reasons "$td/none.toml"
  # Stubs for cargo audit.
  printf '#!/bin/bash\necho "Scanning Cargo.lock for vulnerabilities (1 crate dependencies)"\nexit 0\n' > "$tmp/audit-pass"
  printf '#!/bin/bash\necho "Scanning Cargo.lock for vulnerabilities (1 crate dependencies)"\necho "error: 1 vulnerability found!"\nexit 1\n' > "$tmp/audit-vuln"
  printf '#!/bin/bash\necho "error: could not fetch the advisory database"\nexit 1\n' > "$tmp/audit-net"
  chmod +x "$tmp/audit-pass" "$tmp/audit-vuln" "$tmp/audit-net"
  st_run "planted lock fails the audit" 0 env AUDIT_CMD="$tmp/audit-vuln" "$BASH" "$self" --planted
  st_run "an audit that cannot fail" 1 env AUDIT_CMD="$tmp/audit-pass" "$BASH" "$self" --planted
  st_has "says so" "the gate cannot fail"
  st_run "a failing audit with no vulnerability line" 1 env AUDIT_CMD="$tmp/audit-net" "$BASH" "$self" --planted
  st_run "gate passes on a clean audit" 0 env AUDIT_CMD="$tmp/audit-pass" "$BASH" "$self" --gate
  st_run "gate fails on a vulnerability" 1 env AUDIT_CMD="$tmp/audit-vuln" "$BASH" "$self" --gate
  st_done
}

# The rule of scripts/safety/tsan.sh for tsan.supp: an id in the ignore list has a
# comment line directly above it. Ids go on their own lines inside `ignore = [ ... ]`.
cmd_reasons() {
  local file="${1:-$REPO_ROOT/.cargo/audit.toml}"
  [ -f "$file" ] || die "no such file: $file"
  awk -v F="$(basename "$file")" '
    /^[[:space:]]*ignore[[:space:]]*=[[:space:]]*\[/ {
      in_ignore = 1; prev = ""
      rest = $0; sub(/^[^[]*\[/, "", rest)
      if (rest ~ /"/) { print F " line " NR ": put each ignored id on its own line, with a # reason line above it: " $0; bad = 1 }
      if ($0 ~ /\]/) in_ignore = 0
      next
    }
    in_ignore {
      if ($0 ~ /^[[:space:]]*$/) { prev = ""; next }
      if ($0 ~ /^[[:space:]]*#/) { prev = "#"; next }
      if ($0 ~ /^[[:space:]]*\]/) { in_ignore = 0; next }
      if (prev != "#") { print F " line " NR ": no # reason line directly above: " $0; bad = 1 }
      prev = "x"
      if ($0 ~ /\]/) in_ignore = 0
    }
    END { exit bad }
  ' "$file" </dev/null || die "an ignored advisory has no reason (AUDIT FAILED: reasons)"
  echo "AUDIT reasons ok $file"
}

audit_cmd() { ${AUDIT_CMD:-cargo audit} "$@"; }

# The gate must be able to fail: cargo audit on a lock with a known vulnerable
# crate has to report vulnerabilities and exit non-zero. A failure for another
# reason (no network, no advisory database) is not a proof.
cmd_planted() {
  local out rc=0
  out=$(audit_cmd -f "$HERE/testdata/audit/vulnerable.lock" 2>&1 </dev/null) || rc=$?
  printf '%s\n' "$out" | tail -n 8
  if [ "$rc" = 0 ]; then
    die "AUDIT FAILED: the gate cannot fail: cargo audit passed on the planted vulnerable lock"
  fi
  printf '%s\n' "$out" | grep -Eq '[0-9]+ vulnerabilit(y|ies) found' \
    || die "AUDIT FAILED: cargo audit failed on the planted lock, but not with a vulnerability report (no network?)"
  echo "AUDIT planted ok: cargo audit fails on the planted lock"
}

cmd_gate() {
  cmd_reasons
  ( cd "$REPO_ROOT" && audit_cmd </dev/null ) || die "AUDIT FAILED: cargo audit found vulnerabilities in Cargo.lock"
  echo "AUDIT gate ok: 0 vulnerabilities in Cargo.lock"
}

case "${1:-}" in
  --self-test) self_test ;;
  --reasons) cmd_reasons "${2:-}" ;;
  --planted) cmd_planted ;;
  --gate) cmd_gate ;;
  *) die "usage: audit-check.sh --reasons [FILE] | --planted | --gate | --self-test" ;;
esac
