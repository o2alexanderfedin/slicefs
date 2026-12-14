#!/bin/bash
# Stub of git for dry-run.sh --self-test (see gh-stub.sh). Unknown calls exit 99.
echo "git $*" >> "$STUB_LOG"
ph=before
[ -f "$STUB_DIR/dispatched" ] && ph=after
case "$1" in
  rev-parse) cat "$STUB_DIR/local-head" ;;
  ls-remote)
    case "$*" in
      *--tags*) cat "$STUB_DIR/tags.$ph" ;;
      *refs/heads/*) cat "$STUB_DIR/remote-head" ;;
      *) echo "git stub: unexpected call: $*" >&2; exit 99 ;;
    esac ;;
  *) echo "git stub: unexpected call: $*" >&2; exit 99 ;;
esac
