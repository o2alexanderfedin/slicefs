#!/bin/bash
# self-test: offline
# The indicative benchmark table of the release notes (#195).
#   bench.sh ARCHIVE OUT_DIR
#     ARCHIVE  slicefs-vX.Y.Z-linux-x86_64-gnu.tar.gz (the shipped binary)
#     OUT_DIR  new or empty: bench.md (the table) and raw/ (the two logs)
#     In Docker (scripts/release/bench/Dockerfile, the container options and the
#     45 s wait of scripts/docker-linux-test/run.sh): dedup-probe.sh (the same
#     3,000,000-byte file twice) and pool-bench.sh with POOL_BENCH_QUICK=1
#     (4 clients, 8 MiB files, 1 and 2 workers).
#   bench.sh --table POOL_LOG DEDUP_LOG RUNNER_LINE   print the table only
#   bench.sh --self-test   the table of fixture logs (testdata/bench/)
# It fails when a value is missing or when a script fails (a content
# mismatch), never on a slow number: the runners are shared, so the numbers
# are indicative only. Last line: "BENCH ok file=<OUT_DIR>/bench.md".
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

self_test() {
  local tmp; tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  local self="$HERE/bench.sh" fx="$HERE/testdata/bench" runner
  runner=$(cat "$fx/runner.txt")
  tb() { "$BASH" "$self" --table "$@"; }
  echo "bench.sh self-test"
  # The fixtures are the logs of one real run (local Docker, x86_64 glibc binary).
  st_run "the table of a real run" 0 tb "$fx/pool.log" "$fx/dedup.log" "$runner"
  st_has "the runner" "Runner: Linux x86_64, local host, 32 CPUs, Intel(R) Xeon(R) W-3245 CPU @ 3.20GHz (indicative: shared runner)"
  st_line "the header" "| Workers | Write MiB/s | Read MiB/s | Random write MiB/s | Random check MiB/s | Metadata files/s | Peak RSS MiB |"
  st_line "1 worker" "| 1 | 11.0 | 432.4 | 10.4 | 181.8 | 2967.4 | 48 |"
  st_line "2 workers" "| 2 | 9.9 | 780.5 | 19.7 | 230.2 | 3906.2 | 53 |"
  st_has "the dedup line" "the second copy of the same 3000000-byte file added 989 bytes"
  st_has "the first copy" "the first copy added 3023294 bytes"
  st_has "the dedup ratio" "2.00x"
  grep -v '^bench n=2 ' "$fx/pool.log" > "$tmp/no2.log"
  st_run "no line for 2 workers" 1 tb "$tmp/no2.log" "$fx/dedup.log" "$runner"
  st_has "says so" "2 workers"
  sed 's/ read_mbs=[0-9.]* / read_mbs= /' "$fx/pool.log" > "$tmp/noread.log"
  st_run "a missing read value" 1 tb "$tmp/noread.log" "$fx/dedup.log" "$runner"
  st_has "names it" "read_mbs"
  sed 's/ vmhwm_m_mib=[0-9]* / vmhwm_m_mib=na /' "$fx/pool.log" > "$tmp/norss.log"
  st_run "a missing peak RSS value" 1 tb "$tmp/norss.log" "$fx/dedup.log" "$runner"
  sed '/^== after b.bin/,$d' "$fx/dedup.log" > "$tmp/nob.log"
  st_run "no second copy in the dedup log" 1 tb "$fx/pool.log" "$tmp/nob.log" "$runner"
  grep -v '^content ok$' "$fx/dedup.log" > "$tmp/nook.log"
  st_run "no content check in the dedup log" 1 tb "$fx/pool.log" "$tmp/nook.log" "$runner"
  st_run "no runner line" 1 tb "$fx/pool.log" "$fx/dedup.log" ""
  st_run "a slow number is no failure" 0 tb "$(sed 's/ write_mbs=11.0 / write_mbs=0.1 /' "$fx/pool.log" > "$tmp/slow.log"; echo "$tmp/slow.log")" "$fx/dedup.log" "$runner"
  st_done
}

# kv LINE KEY: the value of KEY=VALUE in LINE.
kv() { printf '%s\n' "$1" | tr ' ' '\n' | sed -n "s/^$2=//p" | head -n 1; }

# num WHAT VALUE: VALUE is a number, else stop and name WHAT.
num() { printf '%s\n' "$2" | grep -Eqx '[0-9]+(\.[0-9]+)?' || die "missing value: $1 ('$2')"; echo "$2"; }

table() { # POOL_LOG DEDUP_LOG RUNNER_LINE
  local pool="$1" dedup="$2" runner="$3" n line k rss r v seeded a b ratio
  [ -n "$runner" ] || die "no runner line"
  [ -f "$pool" ] || die "no such file: $pool"
  [ -f "$dedup" ] || die "no such file: $dedup"
  echo "Runner: $runner (indicative: shared runner)"
  echo
  echo "| Workers | Write MiB/s | Read MiB/s | Random write MiB/s | Random check MiB/s | Metadata files/s | Peak RSS MiB |"
  echo "|---|---|---|---|---|---|---|"
  for n in 1 2; do
    line=$(grep -E "^bench n=$n round=1 trace=off arena=default " "$pool" | head -n 1 || true)
    [ -n "$line" ] || die "no bench line for $n workers in $pool"
    r="| $n |"
    for k in write_mbs read_mbs rand_mbs randcheck_mbs meta_fps; do
      v=$(num "$k ($n workers)" "$(kv "$line" "$k")") || exit 1
      r="$r $v |"
    done
    rss=0
    for k in vmhwm_a_mib vmhwm_b_mib vmhwm_m_mib vmhwm_v_mib; do
      v=$(num "$k ($n workers)" "$(kv "$line" "$k")") || exit 1
      [ "$v" -le "$rss" ] || rss=$v
    done
    echo "$r $rss |"
  done
  # The CAS bytes (the bytes of the content store) after each step of dedup-probe.sh.
  cas() { awk -v s="$1" 'index($0, "== " s) == 1 { f = 1; next } /^== / { f = 0 }
    f && /^CAS bytes/ { if (match($0, /\([0-9]+ bytes\)/)) print substr($0, RSTART + 1, RLENGTH - 8) }' "$dedup" | head -n 1; }
  seeded=$(num "CAS bytes after the seed" "$(cas seeded)") || exit 1
  a=$(num "CAS bytes after the first copy" "$(cas "after a.bin")") || exit 1
  b=$(num "CAS bytes after the second copy" "$(cas "after b.bin")") || exit 1
  ratio=$(awk 'index($0, "== after b.bin") == 1 { f = 1; next } f && /^File dedup ratio/ { print $5; exit }' "$dedup")
  [ -n "$ratio" ] || die "missing value: the file dedup ratio after the second copy"
  grep -qx 'content ok' "$dedup" || die "the dedup log has no line 'content ok'"
  echo
  echo "Dedup: the second copy of the same 3000000-byte file added $((b - a)) bytes to the store; the first copy added $((a - seeded)) bytes. File dedup ratio after the second copy: $ratio."
}

run_bench() { # ARCHIVE OUT_DIR
  local arc="$1" out="$2" base dir tmp runner rc=0
  need docker; need tar
  [ -f "$arc" ] || die "no such archive: $arc"
  base=$(basename "$arc")
  case "$base" in slicefs-v*-linux-x86_64-gnu.tar.gz) ;; *) die "not the x86_64 glibc archive: $base" ;; esac
  dir="${base%.tar.gz}"
  if [ -e "$out" ] && [ -n "$(ls -A "$out")" ]; then die "not empty: $out"; fi
  mkdir -p "$out/raw"
  out=$(cd "$out" && pwd)
  tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  tar -xzf "$arc" -C "$tmp" </dev/null
  [ -x "$tmp/$dir/slicefs" ] || die "no executable $dir/slicefs in $base"
  docker build -q -t slicefs-release-bench -f "$HERE/bench/Dockerfile" "$HERE/bench" </dev/null >/dev/null
  echo "bench.sh: $base"
  docker run --rm --device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined \
    -v "$REPO_ROOT/scripts/docker-linux-test":/dk:ro -v "$tmp/$dir":/bin-under-test:ro -v "$out/raw":/out \
    -e IMAGE_OS="${ImageOS:-}" slicefs-release-bench \
    unshare -m --propagation private bash -c '
      set -e
      case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac
      cpu=$(sed -n "s/^model name[[:space:]]*: //p" /proc/cpuinfo | head -n 1)
      echo "Linux $(uname -m), ${IMAGE_OS:-local host}, $(nproc) CPUs, ${cpu:-unknown CPU}" > /out/runner.txt
      bash /dk/dedup-probe.sh /bin-under-test/slicefs > /out/dedup.log 2>&1
      POOL_BENCH_QUICK=1 bash /dk/pool-bench.sh /bin-under-test/slicefs > /out/pool.log 2>&1' </dev/null || rc=$?
  [ "$rc" = 0 ] || { tail -n 20 "$out/raw/dedup.log" "$out/raw/pool.log" 2>/dev/null || true; die "a benchmark script failed (exit $rc)"; }
  table "$out/raw/pool.log" "$out/raw/dedup.log" "$(cat "$out/raw/runner.txt")" > "$out/bench.md"
  cat "$out/bench.md"
  echo "BENCH ok file=$out/bench.md"
}

case "${1:-}" in
  --self-test) self_test ;;
  --table) [ $# = 4 ] || die "usage: bench.sh --table POOL_LOG DEDUP_LOG RUNNER_LINE"; table "$2" "$3" "$4" ;;
  -*|'') die "usage: bench.sh ARCHIVE OUT_DIR | --table POOL_LOG DEDUP_LOG RUNNER_LINE | --self-test" ;;
  *) [ $# = 2 ] || die "usage: bench.sh ARCHIVE OUT_DIR"; run_bench "$1" "$2" ;;
esac
