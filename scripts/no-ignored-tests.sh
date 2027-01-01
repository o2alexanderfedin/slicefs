#!/usr/bin/env bash
# A normal Rust test may not be silently disabled. Miri's unsupported system
# calls are separately conditional and still tested by native Rust.
set -euo pipefail
cd "$(dirname "$0")/.."
if git grep -nE '^[[:space:]]*#\[ignore([[:space:]]*=|\])' -- 'crates/**/*.rs' 'labs/**/*.rs'; then
  echo 'Use an explicit CI lane instead of #[ignore].' >&2
  exit 1
else
  status=$?
  [[ "$status" == 1 ]] || exit "$status"
fi
