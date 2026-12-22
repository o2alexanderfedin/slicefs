#!/bin/bash
# run-macos.sh: sccache with its cache folder (SCCACHE_DIR) on a SliceFS mount
# (condition B) against the same folder on direct disk (condition A), on
# macOS (FSKit through FUSE-T). Issue #705. bash 3.2 and BSD tools. Every
# wait has a bound; a process is stopped only through a pid that this script
# started; cleanup runs on exit.
#
# usage: scripts/bench/build-cache/run-macos.sh [--rounds N] [--work DIR] [--raw DIR]
#                                               [--src COMMIT] [--no-warmup] [--only-b]
#   --rounds N    rounds (default 3); each round: rebuild A, rebuild B, build B,
#                 build A (even rounds: rebuild B, rebuild A, build A, build B)
#   --work DIR    work dir for the source worktree, the target dir, the caches,
#                 the stores and the mounts (default: a new temp dir)
#   --raw DIR     where the raw files go
#                 (default: research_notes/sccache on SliceFS/raw)
#   --src COMMIT  the commit that the runs compile (default 7cc309de)
#   --no-warmup   no untimed warm-up build before round 1
#   --only-b      condition B only (a pilot of the mount path)
# Terms:
#   rebuild = clean target dir + empty sccache cache: all compiles, sccache writes.
#   build   = clean target dir + the cache that the rebuild of the same
#             condition in the same round filled: sccache mostly reads.
#   A = SCCACHE_DIR on direct disk (APFS, in the work dir).
#   B = SCCACHE_DIR on a SliceFS mount; its store is in the work dir (same volume).
# CARGO_TARGET_DIR is on direct disk for A and B (the same path each run).
# The binary under test is target/release/slicefs of this repository (build
# it first: cargo build --release -p slicefs-cli). sccache runs as a separate
# server for each run on a port of its own, in the foreground under
# /usr/bin/time -l, so its CPU includes the rustc processes that it starts.
# The default sccache server and cache of the user are not used.
ROUNDS=3; WORK=; RAW=; SRC=7cc309de11763952febce324ba9b6cbe0a0876bd; WARMUP=1; ONLYB=0
T=3600   # bound of one cargo build, seconds
HERE=$(cd "$(dirname "$0")" && pwd -P); REPO=$(cd "$HERE/../../.." && pwd -P)
usage() { sed -n '2,31p' "$0"; }
ORIG_ARGS="$*"
while [ $# -gt 0 ]; do
  case "$1" in
    --help|-h) usage; exit 0 ;;
    --rounds) ROUNDS=${2:?}; shift ;;
    --work) WORK=${2:?}; shift ;;
    --raw) RAW=${2:?}; shift ;;
    --src) SRC=${2:?}; shift ;;
    --no-warmup) WARMUP=0 ;;
    --only-b) ONLYB=1 ;;
    *) echo "unknown option $1" >&2; usage >&2; exit 2 ;;
  esac
  shift
done
command -v cargo >/dev/null || PATH="$HOME/.cargo/bin:$PATH"
command -v sccache >/dev/null || { echo "no sccache in PATH" >&2; exit 1; }
[ -n "$RAW" ] || RAW="$REPO/research_notes/sccache on SliceFS/raw"
mkdir -p "$RAW"
OWN=0
if [ -z "$WORK" ]; then WORK=$(cd "$(mktemp -d)" && pwd -P); OWN=1; else mkdir -p "$WORK"; WORK=$(cd "$WORK" && pwd -P); fi
B=$WORK/bin/slicefs
OUTF=$RAW/macos-raw.txt
: > "$OUTF"
# The sccache of this script only: its own port and folder, set before any sccache call.
export SCCACHE_IDLE_TIMEOUT=0
export SCCACHE_SERVER_PORT=46990
export SCCACHE_DIR=$WORK/none
unset RUSTC_WRAPPER SCCACHE_START_SERVER SCCACHE_NO_DAEMON
TOOLCHAIN=$(rustup show active-toolchain 2>/dev/null | awk '{print $1}')
export RUSTUP_TOOLCHAIN=$TOOLCHAIN

out() { echo "$*"; echo "$*" >> "$OUTF"; }
load1() { sysctl -n vm.loadavg | awk '{print $2}'; }
ticks() { ps -o cputime= -p "$1" 2>/dev/null | awk -F: '{s=0; for (i=1;i<=NF;i++) s=s*60+$i; printf "%d", s*100 + 0.5}'; }
sumticks() { local t=0 p x; for p in "$@"; do x=$(ticks "$p"); t=$((t + ${x:-0})); done; echo $t; }
mounted() { mount | grep -qF -e " on $1 (" -e " on ${1#/private} ("; }
kib() { du -sk "$1" 2>/dev/null | cut -f1; }
nfiles() { find "$1" -type f ! -name CACHEDIR.TAG 2>/dev/null | wc -l | tr -d ' '; }
# run <limit-s> <cmd...>: in the background, kill -9 of its own pid after the limit.
run() {
  local lim=$1 s=$SECONDS p; shift
  "$@" & p=$!
  while kill -0 $p 2>/dev/null; do
    if [ $((SECONDS - s)) -ge "$lim" ]; then kill -9 $p 2>/dev/null; wait $p 2>/dev/null; return 124; fi
    sleep 0.2
  done
  wait $p
}
# timel <file>: "real user sys peakfp_mib maxrss_mib" from the output of /usr/bin/time -l.
timel() {
  awk '/ real .* user .* sys/{r=$1; u=$3; s=$5}
       /maximum resident set size/{m=$1}
       /peak memory footprint/{p=$1}
       END{printf "%s %s %s %d %d", r, u, s, p/1048576, m/1048576}' "$1"
}

SP=; DP=; TP=; MNT=; FT=; FSKITD=
stop_server() {
  [ -n "$SP" ] || return 0
  run 60 sccache --stop-server >/dev/null 2>&1
  local i; for i in $(seq 1 100); do kill -0 "$SP" 2>/dev/null || break; sleep 0.2; done
  kill -0 "$SP" 2>/dev/null && kill -9 "$SP" 2>/dev/null
  wait "$SP" 2>/dev/null; SP=
}
cleanup_mount() {
  if [ -n "$MNT" ] && mounted "$MNT"; then run 60 "$B" unmount "$MNT" >/dev/null 2>&1; fi
  [ -n "$TP" ] && { kill -9 "$DP" "$TP" 2>/dev/null; wait "$TP" 2>/dev/null; }
  if [ -n "$MNT" ] && mounted "$MNT"; then umount -f "$MNT" 2>/dev/null; fi
  DP=; TP=
}
cleanup() {
  stop_server
  cleanup_mount
  rm -rf "$WORK"/a-* "$WORK"/b-* "$WORK"/mnt-* "$WORK/target" "$WORK/bin"
  if [ -d "$WORK/src" ]; then git -C "$REPO" worktree remove --force "$WORK/src" 2>/dev/null || rm -rf "$WORK/src"; git -C "$REPO" worktree prune; fi
  [ "$OWN" = 1 ] && rm -rf "$WORK"
}
trap cleanup EXIT

# start_server <dir> <port>: a foreground server under /usr/bin/time -l; SP = its time process.
start_server() {
  export SCCACHE_DIR=$1 SCCACHE_SERVER_PORT=$2
  SCCACHE_START_SERVER=1 SCCACHE_NO_DAEMON=1 /usr/bin/time -l sccache >"$WORK/srv.out" 2>"$WORK/srv.err" </dev/null &
  SP=$!
  local i; for i in $(seq 1 150); do
    run 10 sccache --show-stats >/dev/null 2>&1 && return 0
    kill -0 "$SP" 2>/dev/null || break; sleep 0.2
  done
  tail -5 "$WORK/srv.err" >&2; return 1
}
# mount_at <store> <name>: a fresh daemon under /usr/bin/time -l.
mount_at() {
  local before i
  MNT=$WORK/$2; mkdir -p "$MNT"
  before=$(ps -A -o pid= | tr -d ' ' | sort)
  /usr/bin/time -l "$B" --branch bench mount --store "$1" --backend fskit "$MNT" </dev/null >"$WORK/mount.log" 2>"$WORK/mount.err" &
  TP=$!
  for i in $(seq 1 120); do mounted "$MNT" && break; kill -0 $TP 2>/dev/null || break; sleep 0.5; done
  mounted "$MNT" || { tail -5 "$WORK/mount.log" "$WORK/mount.err" >&2; return 1; }
  DP=$(ps -A -o pid=,ppid= | awk -v p=$TP '$2 == p {print $1; exit}')
  FT=$(ps -A -o pid=,comm= | awk '/go-nfsv4|FskitSrvModule/ {print $1}' | sort | comm -13 <(echo "$before") - | tr '\n' ' ')
  FSKITD=$(ps -A -o pid=,comm= | awk '$2 ~ /\/fskitd$/ {print $1; exit}')
  [ -n "$DP" ]
}
# unmount_at: bounded; sets USEC (seconds of the unmount command) and DAEMON ("real user sys peakfp maxrss").
unmount_at() {
  local i s0=$(python3 -c 'import time; print(time.time())')
  run 120 "$B" unmount "$MNT" >/dev/null 2>&1
  for i in $(seq 1 120); do kill -0 $TP 2>/dev/null || break; sleep 0.5; done
  USEC=$(python3 -c "import time; print('%.2f' % (time.time() - $s0))")
  if kill -0 $TP 2>/dev/null; then cleanup_mount; return 1; fi
  wait $TP 2>/dev/null
  DAEMON=$(timel "$WORK/mount.err")
  DP=; TP=; return 0
}
new_store() { rm -rf "$1" && run 60 "$B" store create "$1" >/dev/null 2>&1 && run 60 "$B" root create "$1" --name bench >/dev/null 2>&1; }

# stats_line <json>: the fields of `sccache --show-stats --stats-format json`.
stats_line() {
  python3 -I -c '
import json, sys
d = json.load(open(sys.argv[1])); s = d["stats"]
n = lambda k: sum(s[k]["counts"].values()) if isinstance(s.get(k), dict) else s.get(k, 0)
print("hits=%d misses=%d requests=%d not_cacheable=%d compilations=%d writes=%d write_errors=%d read_errors=%d timeouts=%d cache_errors=%d compile_fails=%d cache_size_kib=%d" % (
  n("cache_hits"), n("cache_misses"), s["compile_requests"], s["requests_not_cacheable"],
  s["compilations"], s["cache_writes"], s["cache_write_errors"], s["cache_read_errors"],
  s["cache_timeouts"], n("cache_errors"), s["compile_fails"], (d.get("cache_size") or 0) // 1024))
' "$1"
}

# one <round> <kind> <cond> <port>
one() {
  local r=$1 kind=$2 cond=$3 port=$4 cache store=$WORK/b-store-r$1 name=r$1-$2-$3
  local f0=0 f1=0 rc ld
  rm -rf "$WORK/target"
  if [ "$cond" = A ]; then
    cache=$WORK/a-cache-r$r
    [ "$kind" = rebuild ] && { rm -rf "$cache"; mkdir -p "$cache"; }
  else
    [ "$kind" = rebuild ] && { new_store "$store" || { out "FAIL run=$name step=store"; return 1; }; }
    mount_at "$store" "mnt-r$r-$kind" || { out "FAIL run=$name step=mount"; return 1; }
    cache=$MNT/sccache; mkdir -p "$cache"
  fi
  start_server "$cache" "$port" || { out "FAIL run=$name step=server"; cleanup_mount; return 1; }
  run 30 sccache --zero-stats >/dev/null 2>&1
  ld=$(load1)
  [ "$cond" = B ] && f0=$(sumticks $FT $FSKITD)
  ( cd "$WORK/src" && RUSTC_WRAPPER=sccache CARGO_INCREMENTAL=0 CARGO_TARGET_DIR="$WORK/target" \
      run "$T" /usr/bin/time -l cargo build --workspace >"$WORK/cargo.out" 2>"$WORK/cargo.err" )
  rc=$?
  [ "$cond" = B ] && f1=$(sumticks $FT $FSKITD)
  run 30 sccache --show-stats --stats-format json > "$RAW/stats-$name.json" 2>/dev/null
  stop_server
  set -- $(timel "$WORK/cargo.err"); local cw=$1 cu=$2 cs=$3 cpf=$4
  set -- $(timel "$WORK/srv.err"); local su=$2 ss=$3 spf=$4
  local st; st=$(stats_line "$RAW/stats-$name.json" 2>/dev/null) || st="stats=missing"
  local entries plain; entries=$(nfiles "$cache"); plain=$(kib "$cache")
  local extra=""
  if [ "$cond" = B ]; then
    unmount_at || { out "FAIL run=$name step=unmount"; }
    set -- $DAEMON
    extra="daemon_user=$2 daemon_sys=$3 daemon_peakfp_mib=$4 daemon_maxrss_mib=$5 fuset_cpu=$(awk -v t=$((f1 - f0)) 'BEGIN{printf "%.2f", t/100}') unmount_sec=$USEC store_kib=$(kib "$store")"
  fi
  [ "$rc" = 0 ] || { out "FAIL run=$name step=cargo rc=$rc"; tail -20 "$WORK/cargo.err" | sed 's/^/CARGOERR /' >> "$OUTF"; }
  out "RUN r=$r kind=$kind cond=$cond rc=$rc load=$ld wall=$cw cargo_user=$cu cargo_sys=$cs cargo_peakfp_mib=$cpf server_user=$su server_sys=$ss server_peakfp_mib=$spf $st entries=$entries plain_kib=$plain $extra"
  [ "$rc" = 0 ]
}

main() {
  [ -x "$REPO/target/release/slicefs" ] || { echo "FAIL=no_binary (cargo build --release -p slicefs-cli)"; return 1; }
  mkdir -p "$WORK/bin" && cp "$REPO/target/release/slicefs" "$B" || return 1
  if [ ! -d "$WORK/src" ]; then git -C "$REPO" worktree add -q --detach "$WORK/src" "$SRC" || return 1; fi
  ( cd "$WORK/src" && run 600 cargo fetch -q ) || { echo "FAIL=fetch"; return 1; }
  out "== run-macos.sh date=$(date -u +%Y-%m-%dT%H:%M:%SZ) rounds=$ROUNDS warmup=$WARMUP only_b=$ONLYB"
  out "CMD scripts/bench/build-cache/run-macos.sh $ORIG_ARGS"
  out "SLICEFS version=$("$B" --version | awk '{print $2}') commit=${BIN_COMMIT:-$(git -C "$REPO" rev-parse --short=8 HEAD)}"
  out "SOURCE commit=$(git -C "$WORK/src" rev-parse --short=8 HEAD) cmd=cargo_build_--workspace profile=debug CARGO_INCREMENTAL=0"
  out "TOOLS rustc=$(rustc -V | tr ' ' '_') cargo=$(cargo -V | tr ' ' '_') sccache=$(sccache --version | awk '{print $2}') toolchain=$TOOLCHAIN"
  out "HOST os=$(sw_vers -productVersion) kernel=$(uname -r) cpus=$(sysctl -n hw.ncpu) cpu=$(sysctl -n machdep.cpu.brand_string | tr ' ' '_') mem_mib=$(( $(sysctl -n hw.memsize) / 1048576 )) load=$(load1)"
  out "HOST fuset=$(pkgutil --pkgs | grep -E '^org\.fuse-t\.' | tr '\n' ' ') backend=fskit purge=no workfs=$(diskutil info "$(df "$WORK" | tail -1 | awk '{print $1}')" 2>/dev/null | awk -F: '/File System Personality/{gsub(/^ +/,"",$2); print $2}' | tr ' ' '_')"
  if [ "$WARMUP" = 1 ]; then
    rm -rf "$WORK/target"
    local s0=$SECONDS
    ( cd "$WORK/src" && CARGO_INCREMENTAL=0 CARGO_TARGET_DIR="$WORK/target" run "$T" cargo build -q --workspace >/dev/null 2>&1 )
    out "WARMUP rc=$? sec=$((SECONDS - s0)) (no sccache; not a result)"
    rm -rf "$WORK/target"
  fi
  local fails=0 r p
  for r in $(seq "$ROUNDS"); do
    p=$((47000 + r * 10))
    if [ "$ONLYB" = 1 ]; then
      one $r rebuild B $((p + 1)) || fails=$((fails + 1))
      one $r build B $((p + 2)) || fails=$((fails + 1))
    elif [ $((r % 2)) = 1 ]; then
      one $r rebuild A $((p + 1)) || fails=$((fails + 1))
      one $r rebuild B $((p + 2)) || fails=$((fails + 1))
      one $r build B $((p + 3)) || fails=$((fails + 1))
      one $r build A $((p + 4)) || fails=$((fails + 1))
    else
      one $r rebuild B $((p + 1)) || fails=$((fails + 1))
      one $r rebuild A $((p + 2)) || fails=$((fails + 1))
      one $r build A $((p + 3)) || fails=$((fails + 1))
      one $r build B $((p + 4)) || fails=$((fails + 1))
    fi
    rm -rf "$WORK/a-cache-r$r" "$WORK/b-store-r$r" "$WORK"/mnt-r$r-*
  done
  out "done fails=$fails load=$(load1) date=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  [ $fails = 0 ]
}

# The host load every 60 s, bounded (information only).
( i=0; while [ $i -lt 1000 ]; do echo "LOAD $(date -u +%H:%M:%S) $(sysctl -n vm.loadavg)" >> "$WORK/load.txt"; sleep 60; i=$((i + 1)); done ) &
LOADP=$!
main; rc=$?
{ kill $LOADP; wait $LOADP; } 2>/dev/null
cat "$WORK/load.txt" >> "$OUTF" 2>/dev/null
# No host path in the raw files.
sed -i '' -e "s#$WORK#<work>#g" -e "s#$REPO#<repo>#g" -e "s#$HOME#~#g" "$OUTF" "$RAW"/stats-*.json 2>/dev/null
echo "raw output: $RAW (rc=$rc)"
exit $rc
