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

case "${1:-}" in
  --self-test) self_test ;;
  *) die "not done" ;;
esac
