#!/bin/bash
# The clippy gate (Phase 21.2, TSAFE-01): the command of job `clippy` in
# .github/workflows/safety.yml (rows linux and macos), and the same run for a
# developer. Three checks:
#   1. clippy on the pinned stable toolchain, every workspace crate and every
#      target, with warnings as errors (vendor/fuser is outside the workspace,
#      so its findings stay warnings);
#   2. no first-party Rust suppressions or Cargo lint overrides (Python 3.11+)
#   3. scripts/safety/unsafe-count.sh: the `unsafe` counts of the code match
#      docs/design/unsafe-review.md.
# Usage: scripts/safety/clippy.sh
# Env:   RUST_STABLE   the toolchain (default: the pin in safety.yml; RUST_STABLE=stable locally)
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd); REPO=$(cd "$HERE/../.." && pwd)
source "$HERE/toolchains.sh"
need_toolchain "$RUST_STABLE" clippy
# need_toolchain skips a toolchain that is there already, also without clippy.
rustup component add --toolchain "$RUST_STABLE" clippy </dev/null
cd "$REPO"

cargo +"$RUST_STABLE" clippy --locked --workspace --all-targets -- -D warnings \
  -D clippy::allow_attributes_without_reason </dev/null

python3 -I "$HERE/no-suppressions.py"
echo "CLIPPY os=$(uname -s) toolchain=$RUST_STABLE result=ok"

# Every `unsafe` token is counted in the review doc (TSAFE-06, D-05).
"$HERE/unsafe-count.sh" </dev/null
