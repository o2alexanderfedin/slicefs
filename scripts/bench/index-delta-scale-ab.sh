#!/usr/bin/env bash
# Linux: use exact commits and alternate variants in independent processes.
# Run on an otherwise quiet machine; output is one DELTA_AB row per trial.
set -euo pipefail
cd "$(dirname "$0")/../.."
base=${1:?usage: index-delta-scale-ab.sh BASE_SHA CANDIDATE_SHA}
candidate=${2:?candidate SHA required}
for sha in "$base" "$candidate"; do git cat-file -e "$sha^{commit}"; done
[[ "$base" != "$candidate" ]] || exit 2
harness="$PWD/scripts/bench/index-delta-scale-ab.rs"
dir=$(mktemp -d)
cleanup() {
  git worktree remove --force "$dir/base" 2>/dev/null || true
  git worktree remove --force "$dir/candidate" 2>/dev/null || true
  rm -rf "$dir"
}
trap cleanup EXIT
git worktree add --detach "$dir/base" "$base"
git worktree add --detach "$dir/candidate" "$candidate"
for variant in base candidate; do
  cp "$harness" "$dir/$variant/crates/storage-engine/tests/index_delta_scale_ab.rs"
  (cd "$dir/$variant"; cargo test --release --locked -p storage-engine --test index_delta_scale_ab --no-run)
done
for keys in 64 320 640; do
  for repeat in 1 2 3; do
    order=(base candidate)
    if (( repeat % 2 == 0 )); then order=(candidate base); fi
    for variant in "${order[@]}"; do
      printf 'A/B variant=%s revision=%s keys=%s repeat=%s\n' "$variant" "$(git -C "$dir/$variant" rev-parse HEAD)" "$keys" "$repeat"
      (cd "$dir/$variant"; DELTA_SCALE_KEYS="$keys" cargo test --release --locked -p storage-engine --test index_delta_scale_ab -- --exact index_delta_scale_ab --nocapture --test-threads=1)
    done
  done
done
