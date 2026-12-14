#!/bin/bash
# Stub of gh for dry-run.sh --self-test. It reads canned outputs from files in
# $STUB_DIR and logs every call to $STUB_LOG. Before the call `workflow run`
# it answers with the *.before files, after it with the *.after files.
# Any call it does not know exits 99, so a self-test can never reach the real gh.
echo "gh $*" >> "$STUB_LOG"
ph=before
# A transient failure: while $STUB_DIR/fail-view holds a number above 0, `run view` fails and counts down.
if [ "$1 $2" = "run view" ] && [ -f "$STUB_DIR/fail-view" ]; then
  left=$(cat "$STUB_DIR/fail-view")
  if [ "$left" -gt 0 ]; then
    echo $((left - 1)) > "$STUB_DIR/fail-view"
    echo "failed to get run: HTTP 504: We couldn't respond to your request in time." >&2
    exit 1
  fi
fi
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
