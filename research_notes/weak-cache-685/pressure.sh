#!/bin/bash
# pressure.sh: one pressure event at a full tail cap (spike #685): runs the
# ignored test pressure_at_full_cap in release and appends its PRESSURE lines
# to <out>. usage: pressure.sh <out>   (from the repository root)
set -euo pipefail
OUTF=${1:?usage: pressure.sh <out>}
{ echo "== pressure at full cap, commit $(git rev-parse --short HEAD), host $(uname -sm), date $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  cargo test -q --release -p chunk-store --test weak_cache_read -- --ignored --nocapture pressure_at_full_cap 2>&1 | grep -E '^PRESSURE|test result'
} | tee -a "$OUTF"
