#!/bin/bash
# Stub of gh for dry-run.sh --self-test. It reads canned outputs from files in
# $STUB_DIR and logs every call to $STUB_LOG. Before the call `workflow run`
# it answers with the *.before files, after it with the *.after files.
# Any call it does not know exits 99, so a self-test can never reach the real gh.
echo "gh $*" >> "$STUB_LOG"
ph=before
[ -f "$STUB_DIR/dispatched" ] && ph=after
case "$1 $2" in
  "release list") cat "$STUB_DIR/release-list.$ph" ;;
  "api repos/selftest/selftest/releases") cat "$STUB_DIR/api-releases.$ph" ;;
  "workflow run") : > "$STUB_DIR/dispatched" ;;
  "run list") cat "$STUB_DIR/run-list.$ph" ;;
  "run view") cat "$STUB_DIR/run-view.json" ;;
  "repo view") echo "selftest/selftest" ;;
  *) echo "gh stub: unexpected call: $*" >&2; exit 99 ;;
esac
