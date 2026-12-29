#!/usr/bin/env bash
# Run each expensive test in its own optimized process. A missing test fails
# the lane; no reduction in dataset, duration or assertions for CI.
set -euo pipefail
cd "$(dirname "$0")/.."
lane=${1:?usage: extended-tests.sh product|lab}
case "$lane" in
  product) manifest=Cargo.toml ;;
  lab) manifest=labs/storage-lab/Cargo.toml ;;
  *) exit 2 ;;
esac
out=$(mktemp)
trap 'rm -f "$out"' EXIT
count=0
fail=0
while IFS=$'\t' read -r group package target test; do
  [[ "$group" == "$lane" ]] || continue
  count=$((count+1))
  read -r -a args <<< "$target"
  printf '\n=== EXTENDED %s %s %s ===\n' "$package" "$target" "$test"
  if cargo test --release --locked --manifest-path "$manifest" -p "$package" \
      --features extended-tests "${args[@]}" -- --exact "$test" --nocapture --test-threads=1 2>&1 | tee "$out" &&
      grep -q '^test result: ok\. 1 passed; 0 failed; 0 ignored;' "$out"; then
    echo "EXTENDED PASS $package $test"
  else
    echo "EXTENDED FAIL $package $test" >&2
    fail=1
  fi
done < scripts/extended-test-inventory.tsv
[[ "$count" -gt 0 ]] || exit 2
echo "EXTENDED $lane $count cases, status=$fail"
exit "$fail"
