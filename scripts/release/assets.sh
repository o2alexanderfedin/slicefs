#!/bin/bash
# self-test: none (it builds the example; cargo test -p slicefs-cli --example gen_assets tests the content)
# The shell completions and the man pages of every release archive (REL-02, #190).
#   assets.sh OUT    OUT must be new or empty; it gets slicefs.1, completions/, man/
# It runs the example gen_assets with the features of the release binary
# (features.txt), so the pages and the binary come from one feature list.
# Env: CARGO_TARGET_DIR, RUST_STABLE (as build.sh).
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

[ $# = 1 ] || die "usage: assets.sh OUT"
out="$1"
case "$out" in /*) ;; *) out="$PWD/$out" ;; esac
if [ -e "$out" ] && [ -n "$(ls -A "$out")" ]; then
  die "not empty: $out"
fi

. "$REPO_ROOT/scripts/safety/toolchains.sh" >&2
need cargo
need_toolchain "$RUST_STABLE" >&2
features=$(release_features)
[ -n "$features" ] || die "no feature list in scripts/release/features.txt"

mkdir -p "$out"
(cd "$REPO_ROOT" && cargo +"$RUST_STABLE" run --locked -p slicefs-cli --example gen_assets \
  --features "$features" -- "$out" </dev/null >&2)

for f in slicefs.1 completions/slicefs.bash completions/_slicefs completions/slicefs.fish; do
  [ -s "$out/$f" ] || die "missing or empty: $out/$f"
done
pages=$(ls "$out/man" | grep -c '\.1$' || true)
[ "$pages" -ge 1 ] || die "no page in $out/man"
echo "ASSETS ok dir=$out pages=$pages"
