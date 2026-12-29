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
GC_ONLY=${ISSUE876_GC_ONLY:-0}
export ISSUE876_GC_SAMPLES=${ISSUE876_GC_SAMPLES:-100}
PROFILE_ARGS=()
[ "$PROFILE" != release ] || PROFILE_ARGS+=(--release)
{
    printf 'base=%s\ncandidate=%s\nprofile=%s\n' "$BASE" "$CAND" "$PROFILE"
    rustc -Vv
    cargo -V
    uname -a
    if [ -r /proc/cpuinfo ]; then grep -m1 'model name' /proc/cpuinfo || :; fi
    printf 'cpus=%s\ngc_only=%s\ngc_samples=%s\n' "$(getconf _NPROCESSORS_ONLN)" "$GC_ONLY" "$ISSUE876_GC_SAMPLES"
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
    # Compile each exact test target and resolve its executable now. Running
    # the binaries directly below prevents Cargo feature-unification changes
    # from triggering compilation during the benchmark phase.
    build_test() {
        local label=$1
        shift
        local json="$OUT/build-$mode-$label.json"
        if ! (cd "$tree" && export CARGO_TARGET_DIR="$WORK/target-$mode" &&
            cargo test --locked "${PROFILE_ARGS[@]}" "$@" --no-run --message-format=json) \
            >"$json" 2>"$OUT/build-$mode-$label.log"; then
            tail -80 "$OUT/build-$mode-$label.log"
            exit 1
        fi
        python3 - "$json" <<'PYJSON' >"$WORK/$mode-$label.bin"
import json, sys
paths = []
for line in open(sys.argv[1]):
    msg = json.loads(line)
    if msg.get("reason") == "compiler-artifact" and msg.get("executable") and msg.get("profile", {}).get("test"):
        paths.append(msg["executable"])
assert len(paths) == 1, paths
print(paths[0])
PYJSON
    }
    if [ "$GC_ONLY" != 1 ]; then
        build_test index -p storage-engine --lib
        build_test cache -p prolly --lib
    fi
    build_test refs -p metadata --test issue876_refs
done
# Both versions are built before timing. Alternate execution order on the
# second pass. No compiler, other test process or build runs during timing.
ORDER=(base candidate candidate base)
if [ "${ISSUE876_SINGLE_PASS:-0}" = 1 ]; then ORDER=(base candidate); fi
run_test() {
    local label=$1 filter=$2
    local binary
    binary=$(cat "$WORK/$mode-$label.bin")
    "$binary" "$filter" --nocapture --test-threads=1
}
for i in "${!ORDER[@]}"; do
    mode=${ORDER[$i]}
    tree="$WORK/$mode"
    (cd "$tree" &&
        if [ "$GC_ONLY" != 1 ]; then
            run_test index issue876_index_reclaim &&
            run_test cache issue876_node_cache &&
            run_test refs issue876_refs || exit 1
        fi
        run_test refs issue876_gc) 2>&1 | tee "$OUT/$mode-$i.log"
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
# Pool the raw GC latency observations instead of averaging quantiles.
# Keep the individual arm results too, to expose drift/outliers.
import math, re
gc = {}
pattern = re.compile(r"ISSUE876_SAMPLE (gc_\S+) \d+ ([0-9.]+)")
for file in sorted(out.glob("*.log")):
    match = re.fullmatch(r"(base|candidate)-(\d+)\.log", file.name)
    if not match:
        continue
    mode, arm = match.groups()
    for name, ns in pattern.findall(file.read_text()):
        gc.setdefault((mode, arm, name), []).append(float(ns))
if gc:
    rows = ["mode,arm,workload,samples,mean_ns,p50_ns,p95_ns,p99_ns,max_ns"]
    def gc_row(mode, arm, name, ns):
        ns = sorted(ns)
        p = lambda percentile: ns[math.ceil(percentile * len(ns) / 100)-1]
        return ",".join([mode, arm, name, str(len(ns)), *[f"{x:.2f}" for x in
                       (statistics.mean(ns), p(50), p(95), p(99), ns[-1])]])
    for (mode, arm, name), ns in sorted(gc.items()):
        assert len(ns) == int(next(r["samples"] for r in data[(mode, name)]))
        rows.append(gc_row(mode, arm, name, ns))
    for mode in ("base", "candidate"):
        for name in sorted({k[2] for k in gc}):
            ns = [v for (m, a, n), values in gc.items() if m == mode and n == name for v in values]
            rows.append(gc_row(mode, "pooled", name, ns))
    gc_report = "\n".join(rows) + "\n"
    (out / "gc-summary.csv").write_text(gc_report)
    print(gc_report)
PY
