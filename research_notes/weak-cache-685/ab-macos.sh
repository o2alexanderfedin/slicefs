#!/bin/bash
# ab-macos.sh: the A/B of spike #685 on macOS (FSKit on the host): the
# per-reader slot (arm slot) against the shared weak cache (arm weak,
# SLICEFS_CHUNK_CACHE=weak), interleaved, each row next to a direct read.
# usage: ab-macos.sh <slicefs-binary> <OUT>       (OUT is appended)
# env:   ROUNDS (3), SIZES ("32 256", MiB, profile 4/8/32 KiB), CORPORA
#        ("rand text"), T (step limit, 120 s), MAX_SECS (whole run, 3000 s:
#        no new row after it), COMMIT.
# The big profile 1024/4096/16384 runs one more row per corpus and arm
# (mode=hit, 64 MiB files): counters only, no time (owner rule).
# Per row: a new store; a writable mount writes f (the corpus) and g (the
# first half of f, then new bytes) and unmounts; the direct read of the
# source of f; then fresh read-only mounts under /usr/bin/time -l:
#   M1: read f (cold: new mount, plus purge when `sudo -n purge` works),
#       then read f again (warm: the same mount);
#   M3: read f, then g (the decodes of two files that share half).
# CPU: ps -o cputime of the daemon (10 ms steps), ms per MiB. Memory: the
# maximum resident set size and the peak memory footprint of /usr/bin/time -l
# over M1. bash 3.2 and BSD tools; every wait has a bound; a process is
# stopped only through a pid that this script started; no path goes to OUT.
B=${1:?usage: ab-macos.sh <slicefs-binary> <OUT>}
OUTF=${2:?usage: ab-macos.sh <slicefs-binary> <OUT>}
ROUNDS=${ROUNDS:-3}; SIZES=${SIZES:-32 256}; CORPORA=${CORPORA:-rand text}
T=${T:-120}; MAX_SECS=${MAX_SECS:-3000}
BIG=1024/4096/16384
COMMIT=${COMMIT:-$(git rev-parse --short HEAD 2>/dev/null || echo unknown)}
case "$B" in /*) ;; *) B=$(pwd -P)/$B ;; esac
[ -x "$B" ] || { echo "no binary $B" >&2; exit 2; }
W=$(cd "$(mktemp -d)" && pwd -P)

out() { echo "$*"; echo "$*" >> "$OUTF"; }
log() { echo "$*" >&2; }
load1() { sysctl -n vm.loadavg | awk '{print $2}'; }
ticks() { ps -o cputime= -p "$1" 2>/dev/null | awk -F: '{s=0; for (i=1;i<=NF;i++) s=s*60+$i; printf "%d", s*100 + 0.5}'; }
mounted() { mount | grep -qF -e " on $1 (" -e " on ${1#/private} ("; }

cat > "$W/cp.py" <<'PY'
import os, sys
src, dst = sys.argv[1], sys.argv[2]
with open(src, "rb") as a, open(dst, "wb") as b:
    while True:
        d = a.read(1 << 20)
        if not d:
            break
        b.write(d)
    b.flush()
    os.fsync(b.fileno())
PY

# run <limit-s> <cmd...>: the command in the background, kill -9 of its own
# pid after the limit; returns its exit code (124 on the limit).
run() {
  local lim=$1 s=$SECONDS; shift
  "$@" >"$W/step.out" 2>&1 & local p=$!
  while kill -0 $p 2>/dev/null; do
    if [ $((SECONDS - s)) -ge "$lim" ]; then kill -9 $p 2>/dev/null; wait $p 2>/dev/null; return 124; fi
    sleep 0.1
  done
  wait $p
}
timed_dd() {
  python3 -c '
import subprocess, sys, time
a = time.time()
rc = subprocess.call(["dd", "if=" + sys.argv[1], "of=/dev/null", "bs=1m"], stderr=subprocess.DEVNULL)
b = time.time()
if rc:
    sys.exit(rc)
open(sys.argv[2], "w").write(f"{b - a:.4f}\n")
' "$1" "$W/ts"
}
rate() { awk -v s="$1" -v m="$2" 'BEGIN{printf "%.1f", m/s}'; }
msmib() { awk -v c="$1" -v m="$2" 'BEGIN{printf "%.2f", c*10/m}'; }

DP=; TP=; MNT=
waitmnt() {
  local i
  for i in $(seq 1 120); do
    mounted "$MNT" && return 0
    kill -0 "$1" 2>/dev/null || return 1
    sleep 0.5
  done
  return 1
}
stop_mount() {
  local w=$1 i
  run 60 "$B" unmount "$MNT"
  for i in $(seq 1 120); do kill -0 "$w" 2>/dev/null || break; sleep 0.5; done
  if kill -0 "$w" 2>/dev/null; then
    [ -n "$DP" ] && kill -9 "$DP" 2>/dev/null
    kill -9 "$w" 2>/dev/null; wait "$w" 2>/dev/null
    umount -f "$MNT" 2>/dev/null
    DP=; TP=; return 1
  fi
  wait "$w" 2>/dev/null
  DP=; TP=; return 0
}
cleanup() {
  if [ -n "$TP" ] || [ -n "$DP" ]; then
    run 60 "$B" unmount "$MNT"
    [ -n "$DP" ] && kill -9 "$DP" 2>/dev/null
    [ -n "$TP" ] && kill -9 "$TP" 2>/dev/null
    umount -f "$MNT" 2>/dev/null
  fi
  rm -rf "$W"
}
trap cleanup EXIT

PURGE=no
sudo -n purge >/dev/null 2>&1 && PURGE=yes
drop() { [ "$PURGE" = yes ] && sudo -n purge >/dev/null 2>&1; }

# ro_mount <name> <arm>: a fresh read-only FSKit mount under /usr/bin/time -l;
# sets TP (time), DP (daemon) and MNT.
ro_mount() {
  MNT=$W/$1; mkdir -p "$MNT"
  SLICEFS_CHUNK_CACHE=$2 /usr/bin/time -l "$B" mount --store "$W/store" --backend fskit --read-only --follow-interval 0 "$MNT" </dev/null >"$W/$1.log" 2>"$W/$1.err" &
  TP=$!
  waitmnt $TP || return 1
  DP=$(ps -A -o pid=,ppid= | awk -v p=$TP '$2 == p {print $1; exit}')
  [ -n "$DP" ]
}
# read_one <file> <mib>: sets RD (MiB/s) and CPU (daemon ms/MiB).
read_one() {
  local c0 c1 sec
  drop; c0=$(ticks $DP)
  run "$T" timed_dd "$1" || return 1
  c1=$(ticks $DP); read sec < "$W/ts"
  RD=$(rate $sec $2); CPU=$(msmib $((c1 - c0)) $2)
}

out "== spike #685 A/B macOS (FSKit), commit $COMMIT, date $(date -u +%Y-%m-%dT%H:%M:%SZ)"
out "HOST os=$(sw_vers -productVersion) cpus=$(sysctl -n hw.ncpu) load=$(load1) purge=$PURGE sizes=$SIZES rounds=$ROUNDS"
MAX=64; for s in $SIZES; do [ $s -gt $MAX ] && MAX=$s; done
head -c $((MAX * 1048576)) /dev/urandom > "$W/rand"
(tar cf - /usr/share /usr/lib /usr/libexec 2>/dev/null; cat /usr/bin/* 2>/dev/null) | head -c $((MAX * 1048576)) > "$W/text"
head -c $((MAX * 1048576)) /dev/urandom > "$W/other"

N=0; FAILS=0; STOPPED=
row() { # round profile mib corpus arm mode
  local round=$1 prof=$2 mib=$3 corpus=$4 arm=$5 mode=$6 fail= d=- c_rd=- c_cpu=- w_rd=- w_cpu=- rss=- pfp=- m1=- m3=- rc
  N=$((N + 1))
  rm -rf "$W/store"
  head -c $((mib * 1048576)) "$W/$corpus" > "$W/f"
  { head -c $((mib * 524288)) "$W/f"; head -c $((mib * 524288)) "$W/other"; } > "$W/g"
  run "$T" "$B" store create --chunk-profile "$prof" "$W/store" || fail=store_create
  if [ -z "$fail" ]; then
    MNT=$W/m$N-rw; mkdir -p "$MNT"
    "$B" mount --store "$W/store" --backend fskit "$MNT" </dev/null >"$W/m$N-rw.log" 2>&1 &
    DP=$!
    if waitmnt $DP; then
      run "$T" python3 "$W/cp.py" "$W/f" "$MNT/f" || fail=write
      [ -z "$fail" ] && { run "$T" python3 "$W/cp.py" "$W/g" "$MNT/g" || fail=write_g; }
      stop_mount $DP || fail=${fail:-rw_unmount}
    else fail=rw_mount; log "$(tail -5 "$W/m$N-rw.log")"; stop_mount $DP; fi
  fi
  if [ -z "$fail" ] && [ $mode = time ]; then
    drop; run "$T" timed_dd "$W/f" || fail=d_read
    [ -z "$fail" ] && { read sec < "$W/ts"; d=$(rate $sec $mib); }
  fi
  if [ -z "$fail" ]; then
    if ro_mount m$N-a $arm; then
      read_one "$MNT/f" $mib || fail=cold
      c_rd=$RD; c_cpu=$CPU
      [ -z "$fail" ] && { read_one "$MNT/f" $mib || fail=warm; w_rd=$RD; w_cpu=$CPU; }
      [ -z "$fail" ] && { run "$T" cmp -s "$W/f" "$MNT/f" || fail=CONTENT_MISMATCH; }
      stop_mount $TP || fail=${fail:-m1_unmount}
      rss=$(awk '/maximum resident set size/{printf "%d", $1 / 1048576}' "$W/m$N-a.err")
      pfp=$(awk '/peak memory footprint/{printf "%d", $1 / 1048576}' "$W/m$N-a.err")
      m1=$(cat "$W/m$N-a.log" "$W/m$N-a.err" | grep -m1 -o 'pools: .*' | tr ' ' '_')
    else fail=m1_mount; log "$(tail -5 "$W/m$N-a.log" "$W/m$N-a.err")"; stop_mount $TP; fi
  fi
  if [ -z "$fail" ]; then
    if ro_mount m$N-c $arm; then
      read_one "$MNT/f" $mib || fail=m3_f
      [ -z "$fail" ] && { read_one "$MNT/g" $mib || fail=m3_g; }
      [ -z "$fail" ] && { run "$T" cmp -s "$W/g" "$MNT/g" || fail=CONTENT_MISMATCH_g; }
      stop_mount $TP || fail=${fail:-m3_unmount}
      m3=$(cat "$W/m$N-c.log" "$W/m$N-c.err" | grep -m1 -o 'pools: .*' | tr ' ' '_')
    else fail=m3_mount; log "$(tail -5 "$W/m$N-c.log" "$W/m$N-c.err")"; stop_mount $TP; fi
  fi
  [ $mode = hit ] && { c_rd=-; c_cpu=-; w_rd=-; w_cpu=-; }
  local line="MROW mode=$mode r=$round profile=$prof mib=$mib corpus=$corpus arm=$arm d_read=$d cold_read=$c_rd cold_cpu=$c_cpu warm_read=$w_rd warm_cpu=$w_cpu maxrss=$rss peakfp=$pfp load=$(load1) purge=$PURGE m1=${m1:--} m3=${m3:--}"
  [ -n "$fail" ] && { line="$line FAIL=$fail"; FAILS=$((FAILS + 1)); }
  out "$line"
  rm -rf "$W/store" "$W"/m$N-*
}

for round in $(seq $ROUNDS); do
  ORD="slot weak"; [ $((round % 2)) = 0 ] && ORD="weak slot"
  for mib in $SIZES; do for corpus in $CORPORA; do for arm in $ORD; do
    [ $SECONDS -ge "$MAX_SECS" ] && { STOPPED=1; break 4; }
    row $round 4/8/32 $mib $corpus $arm time
  done; done; done
  for corpus in $CORPORA; do for arm in $ORD; do
    [ $SECONDS -ge "$MAX_SECS" ] && { STOPPED=1; break 3; }
    row $round $BIG 64 $corpus $arm hit
  done; done
done
[ -n "$STOPPED" ] && { out "STOPPED max time"; FAILS=$((FAILS + 1)); }
out "done rows=$N fails=$FAILS load=$(load1)"
[ $FAILS = 0 ]
