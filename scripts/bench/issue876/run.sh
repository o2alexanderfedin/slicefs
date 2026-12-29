#!/usr/bin/env bash
# Reproducible comparison of exactly the same workloads in separate worktrees.
# Usage: scripts/bench/issue876/run.sh BASE_SHA CANDIDATE_SHA OUT_DIR
# Requires the pinned Rust toolchain and Linux for the RSS metric.
set -euo pipefail
ROOT=$(git rev-parse --show-toplevel)
HERE=$(cd "$(dirname "$0")" && pwd)
BASE=$(git -C "$ROOT" rev-parse "$1^{commit}")
CAND=$(git -C "$ROOT" rev-parse "$2^{commit}")
OUT=$(mkdir -p "$3" && cd "$3" && pwd)
WORK=$(mktemp -d)
cleanup() {
    git -C "$ROOT" worktree remove --force "$WORK/base" 2>/dev/null || :
    git -C "$ROOT" worktree remove --force "$WORK/candidate" 2>/dev/null || :
    rm -rf "$WORK"
}
trap cleanup EXIT
export CARGO_INCREMENTAL=0
PROFILE=${ISSUE876_PROFILE:-release}
case "$PROFILE" in release|dev) ;; *) echo "invalid profile: $PROFILE" >&2; exit 2;; esac
PROFILE_ARGS=()
[ "$PROFILE" != release ] || PROFILE_ARGS+=(--release)
{
    printf 'base=%s\ncandidate=%s\nprofile=%s\n' "$BASE" "$CAND" "$PROFILE"
    rustc -Vv
    cargo -V
    uname -a
    if [ -r /proc/cpuinfo ]; then grep -m1 'model name' /proc/cpuinfo || :; fi
    printf 'cpus=%s\n' "$(getconf _NPROCESSORS_ONLN)"
    printf 'batch-percentiles are percentiles of mean ns/op per batch; ops=1 is operation latency\n'
} | tee "$OUT/environment.txt"
for mode in base candidate; do
    sha=$BASE; [ "$mode" != candidate ] || sha=$CAND
    git -C "$ROOT" worktree add --detach "$WORK/$mode" "$sha"
    tree="$WORK/$mode"
    for c in storage-engine prolly; do
        cp "$HERE/measure.rs" "$tree/crates/$c/src/issue876_measure.rs"
        cp "$ROOT/crates/metadata/tests/support/counting_alloc.rs" "$tree/crates/$c/src/issue876_alloc.rs"
    done
    cp "$HERE/index.rs" "$tree/crates/storage-engine/src/issue876_bench.rs"
    cp "$HERE/cache.rs" "$tree/crates/prolly/src/issue876_bench.rs"
    for file in "$tree/crates/storage-engine/src/index.rs" "$tree/crates/prolly/src/cache.rs"; do
        printf '\n#[cfg(test)]\n#[path = "issue876_bench.rs"]\nmod issue876_bench;\n' >> "$file"
    done
    cp "$HERE/refs.rs" "$tree/crates/metadata/tests/issue876_refs.rs"
    cp "$HERE/measure.rs" "$tree/crates/metadata/tests/issue876_measure.rs"
    cp "$ROOT/crates/metadata/tests/support/counting_alloc.rs" "$tree/crates/metadata/tests/issue876_alloc.rs"
    if [ "$mode" = base ]; then
        python3 - "$tree/crates/metadata/tests/issue876_refs.rs" <<'PY'
from pathlib import Path
import sys
p = Path(sys.argv[1])
s = p.read_text()
old = "    SliceRefs.visit_refs(kind, bytes, visit)"
assert s.count(old) == 1
p.write_text(s.replace(old, "    for (id, k) in SliceRefs.refs(kind, bytes)? { visit(id, k)?; }\n    Ok(())"))
PY
    fi
    # Separate targets: never use another checkout's cached workspace binary.
    # An external compiler cache (e.g. SliceCache) can still be shared.
    (cd "$tree" && export CARGO_TARGET_DIR="$WORK/target-$mode" &&
        cargo test --locked "${PROFILE_ARGS[@]}" -p storage-engine -p prolly --lib --no-run &&
        cargo test --locked "${PROFILE_ARGS[@]}" -p metadata --test issue876_refs --no-run) >"$OUT/build-$mode.log" 2>&1 || {
        tail -80 "$OUT/build-$mode.log"; exit 1;
    }
done
# Compile both before timing; alternate execution order on the second pass.
ORDER=(base candidate candidate base)
if [ "${ISSUE876_SINGLE_PASS:-0}" = 1 ]; then ORDER=(base candidate); fi
for i in "${!ORDER[@]}"; do
    mode=${ORDER[$i]}
    tree="$WORK/$mode"
    (cd "$tree" && export CARGO_TARGET_DIR="$WORK/target-$mode" &&
        cargo test --locked "${PROFILE_ARGS[@]}" -p storage-engine --lib issue876_index_reclaim -- --nocapture --test-threads=1 &&
        cargo test --locked "${PROFILE_ARGS[@]}" -p prolly --lib issue876_node_cache -- --nocapture --test-threads=1 &&
        cargo test --locked "${PROFILE_ARGS[@]}" -p metadata --test issue876_refs -- --nocapture --test-threads=1) 2>&1 | tee "$OUT/$mode-$i.log"
    grep -o 'ISSUE876 .*' "$OUT/$mode-$i.log" > "$OUT/$mode-$i.metrics"
done
python3 - "$OUT" <<'PY'
from pathlib import Path
import statistics, sys
out = Path(sys.argv[1])
data = {}
for file in out.glob("*.metrics"):
    mode = file.name.split("-")[0]
    for line in file.read_text().splitlines():
        _, name, *items = line.split()
        row = {k:float(v) for k,v in (item.split("=", 1) for item in items)}
        data.setdefault((mode,name), []).append(row)
names = sorted({name for mode,name in data})
assert names and all((mode,name) in data for name in names for mode in ("base","candidate"))
lines = ["workload,base_mean_ns,candidate_mean_ns,baseline_over_candidate,base_alloc_calls,candidate_alloc_calls,base_requested_bytes,candidate_requested_bytes,base_peak_heap,candidate_peak_heap,base_p95_ns,candidate_p95_ns,base_p99_ns,candidate_p99_ns"]
for name in names:
    def stat(mode, k):
        return statistics.median(row[k] for row in data[(mode,name)])
    b, c = stat("base","mean_ns"), stat("candidate","mean_ns")
    # Pure single-threaded operations, with fixtures and timing storage
    # outside the measured scope, must not call the heap allocator.
    if name.startswith(("index_remove_run_", "node_hit_", "refs_")):
        assert all(row["allocation_calls"] == 0 for row in data[("candidate",name)]), name
    fields = [name, f"{b:.2f}", f"{c:.2f}", f"{b/c:.3f}"]
    for k in ["allocation_calls","requested_bytes","peak_extra_heap_bytes","p95_ns","p99_ns"]:
        fields += [f"{stat(mode,k):.2f}" for mode in ("base","candidate")]
    lines.append(",".join(fields))
result = "\n".join(lines) + "\n"
(out / "summary.csv").write_text(result)
print(result)
PY
