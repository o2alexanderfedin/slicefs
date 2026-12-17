#!/bin/bash
# cold-read-macos.sh: a first macOS baseline of cold reads on a host FUSE-T
# mount with the FSKit backend (plan 55-05, io-performance.md). The rows are
# not comparable with the Linux rows of cold-read.sh: other OS, other FUSE
# layer, other "cold", other text corpus.
# usage: cold-read-macos.sh <slicefs-binary> <OUT>      (OUT is appended)
# env:   ROUNDS (3), MIB (256), PROFILES ("4/8/32 1024/4096/16384"),
#        CORPORA ("rand text"), CFGS ("on off"; off = --pools false),
#        WORK (default: a new mktemp -d dir), T (step limit, 300 s),
#        MAX_SECS (whole-run limit, 7200 s: no new row after it),
#        COMMIT (default: the short sha of the current tree).
# Method (also written to OUT as the METHOD line):
#   cold  = a new FSKit mount for each read, plus `purge` of the file cache
#           when `sudo -n purge` works (purge=yes);
#   CPU   = `ps -o cputime` of the daemon before and after the read (10 ms
#           steps), in ms per MiB;
#   peak RSS = "maximum resident set size" of `/usr/bin/time -l` over the
#           read-only mount, which only reads (ro_maxrss); it also counts
#           pages that the allocator freed (MADV_FREE) and the kernel did not
#           take back yet, so the row also has "peak memory footprint" of the
#           same output (ro_peakfp), the memory that macOS charges.
#   direct = the same dd read of the source file on the plain file system
#           (APFS) of WORK, right before the SliceFS read, the same purge;
#           with purge=no both read their backing bytes from the file cache
#           (the source file; the pack files that the writer just wrote), so
#           the ratio is the cost of the SliceFS path over the same bytes.
# Each row: a new store; a writable mount writes the file (python copy with
# fsync) and unmounts; a direct read of the source; a fresh
# `mount --read-only --follow-interval 0` under `/usr/bin/time -l` reads the
# file with dd bs=1m, then cmp. Fields: *_read MiB/s; ro_cpu daemon ms/MiB;
# *_dcpu ms/MiB of the dd reader (user + sys); ro_tx = time ratio
# SliceFS/direct; ro_cx = CPU ratio (daemon + reader) / direct reader. The
# order of on and off is reversed in even rounds, as in ab.sh.
# bash 3.2 and BSD tools: no timeout, no mountpoint, no date +%N. Every wait
# and every step has a bound: each step runs in a process group of its own
# (python3 setpgid, then exec), and at its limit the whole group is stopped
# (kill -9 of the group: the step and its children, for example the dd of a
# timed read). A process is stopped only through a pid or a group that this
# script started. The cleanup never deletes the run dir while a mount under
# it is still there. No path is written to OUT.
B=${1:?usage: cold-read-macos.sh <slicefs-binary> <OUT>}
OUTF=${2:?usage: cold-read-macos.sh <slicefs-binary> <OUT>}
ROUNDS=${ROUNDS:-3}; MIB=${MIB:-256}
PROFILES=${PROFILES:-4/8/32 1024/4096/16384}; CORPORA=${CORPORA:-rand text}; CFGS=${CFGS:-on off}
T=${T:-300}; MAX_SECS=${MAX_SECS:-7200}
COMMIT=${COMMIT:-$(git rev-parse --short HEAD 2>/dev/null || echo unknown)}
case "$B" in /*) ;; *) B=$(pwd -P)/$B ;; esac
[ -x "$B" ] || { echo "no binary $B" >&2; exit 2; }
if [ -n "${WORK:-}" ]; then mkdir -p "$WORK"; W=$(cd "$WORK" && pwd -P); OWN=0
else W=$(cd "$(mktemp -d)" && pwd -P); OWN=1; fi
echo "run dir: $W" >&2

out() { echo "$*"; echo "$*" >> "$OUTF"; }
log() { echo "$*" >&2; }
load1() { sysctl -n vm.loadavg | awk '{print $2}'; }
# cputime "[[H:]M:]SS.cc" in 10 ms ticks.
ticks() { ps -o cputime= -p "$1" 2>/dev/null | awk -F: '{s=0; for (i=1;i<=NF;i++) s=s*60+$i; printf "%d", s*100 + 0.5}'; }
msmib() { awk -v c="$1" -v m="$MIB" 'BEGIN{printf "%.1f", c*10/m}'; }
# mount(8) shows the path of an FSKit mount with or without the /private
# prefix (FUSE-T 1.2.9 shows it with the prefix).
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

# run <limit-s> <cmd...>: the command (a program, not a shell function) in
# the background in a process group of its own, stopped with kill -9 of the
# group after <limit-s>; returns its exit code (124 on the limit). The group
# has the pid of the command: python3 makes the group and then becomes the
# command (exec). The command writes its own time stamps where a time is
# needed.
SETPG='import os, sys; os.setpgid(0, 0); os.execvp(sys.argv[1], sys.argv[1:])'
run() {
  local lim=$1 s=$SECONDS; shift
  python3 -c "$SETPG" "$@" >"$W/step.out" 2>&1 & local p=$!
  while kill -0 $p 2>/dev/null; do
    if [ $((SECONDS - s)) -ge "$lim" ]; then
      kill -9 -- -$p 2>/dev/null || kill -9 $p 2>/dev/null
      wait $p 2>/dev/null; return 124
    fi
    sleep 0.1
  done
  wait $p
}

# timed_dd.py <file> <ts>: dd bs=1m to /dev/null, timed by one python process
# (no python start inside the timed part); writes "<seconds> <dd user+sys
# seconds>" to <ts>. A script, not a shell function, so that run stops it
# and its dd as one process group.
cat > "$W/timed_dd.py" <<'PY'
import resource, subprocess, sys, time
r0 = resource.getrusage(resource.RUSAGE_CHILDREN)
a = time.time()
rc = subprocess.call(["dd", "if=" + sys.argv[1], "of=/dev/null", "bs=1m"], stderr=subprocess.DEVNULL)
b = time.time()
r1 = resource.getrusage(resource.RUSAGE_CHILDREN)
if rc:
    sys.exit(rc)
c = (r1.ru_utime - r0.ru_utime) + (r1.ru_stime - r0.ru_stime)
open(sys.argv[2], "w").write(f"{b - a:.4f} {c:.4f}\n")
PY
ratio() { awk -v a="$1" -v b="$2" 'BEGIN{if (b > 0) printf "%.2f", a/b; else print "-"}'; }
perm() { awk -v c="$1" -v m="$MIB" 'BEGIN{printf "%.2f", c*1000/m}'; }
rate() { awk -v s="$1" -v m="$MIB" 'BEGIN{printf "%.1f", m/s}'; }

DP=; TP=; MNT=
# waitmnt: at most 60 s; stops early when the process $1 ends.
waitmnt() {
  local i
  for i in $(seq 1 120); do
    mounted "$MNT" && return 0
    kill -0 "$1" 2>/dev/null || return 1
    sleep 0.5
  done
  return 1
}
# stop_mount <pid to wait for>: unmount within 60 s, wait at most 60 s for
# the pid to end; else kill -9 of the daemon and the pid, and umount -f.
stop_mount() {
  local w=$1 i
  run 60 "$B" unmount "$MNT"
  for i in $(seq 1 120); do kill -0 "$w" 2>/dev/null || break; sleep 0.5; done
  if kill -0 "$w" 2>/dev/null; then
    [ -n "$DP" ] && kill -9 "$DP" 2>/dev/null
    kill -9 "$w" 2>/dev/null; wait "$w" 2>/dev/null
    run 60 umount -f "$MNT"
    DP=; TP=; return 1
  fi
  wait "$w" 2>/dev/null
  DP=; TP=
  # The daemon ended, but FSKit can keep the mount entry (seen on a 4 GiB
  # row of 55-07): unmount it again, bounded; a mount that stays is a fail.
  if mounted "$MNT"; then
    run 60 "$B" unmount "$MNT"
    mounted "$MNT" && return 1
  fi
  return 0
}

# A mount under the run dir (with or without the /private prefix).
mount_under_run_dir() { mount | grep -qF -e " on $W/" -e " on ${W#/private}/"; }
cleanup() {
  if [ -n "$TP" ] || [ -n "$DP" ]; then
    run 60 "$B" unmount "$MNT"
    [ -n "$DP" ] && kill -9 "$DP" 2>/dev/null
    [ -n "$TP" ] && kill -9 "$TP" 2>/dev/null
    run 60 umount -f "$MNT"
  fi
  # Never delete into a mount: a failed unmount keeps the run dir.
  if [ "$OWN" = 1 ]; then
    if mount_under_run_dir; then
      echo "a mount under the run dir is still there; the run dir is kept: $W" >&2
    else
      rm -rf "$W"
    fi
  fi
}
trap cleanup EXIT

PURGE=no
sudo -n purge >/dev/null 2>&1 && PURGE=yes
drop() { [ "$PURGE" = yes ] && sudo -n purge >/dev/null 2>&1; }

out "== macOS baseline (FSKit), commit $COMMIT, date $(date -u +%Y-%m-%dT%H:%M:%SZ)"
out "HOST os=$(sw_vers -productVersion) cpus=$(sysctl -n hw.ncpu) load=$(load1) backend=fskit purge=$PURGE mib=$MIB rounds=$ROUNDS"
out "METHOD cold=a new FSKit mount for each read (plus purge of the file cache when purge=yes); direct=the same dd read of the source file on APFS right before each SliceFS read, the same purge (purge=no: both read their backing bytes from the file cache); reader cpu=user+sys of dd from getrusage; cpu=ps -o cputime of the daemon before and after the read, 10 ms steps, in ms/MiB (the slicefs daemon only: the CPU of the FUSE-T/FSKit extension is not counted); peak RSS=maximum resident set size of /usr/bin/time -l over the read-only mount, which only reads (it counts freed MADV_FREE pages too), and peak memory footprint of the same output; text corpus=tar of /usr/share /usr/lib /usr/libexec plus /usr/bin/*; not comparable with the Linux rows"

head -c $((MIB * 1048576)) /dev/urandom > "$W/rand"
(tar cf - /usr/share /usr/lib /usr/libexec 2>/dev/null; cat /usr/bin/* 2>/dev/null) | head -c $((MIB * 1048576)) > "$W/text"
for c in $CORPORA; do
  [ "$(stat -f %z "$W/$c")" = $((MIB * 1048576)) ] || { out "FAIL=corpus_size $c"; exit 1; }
done

N=0; FAILS=0; STOPPED=
one_row() { # $1 round, $2 profile, $3 corpus, $4 cfg
  local round=$1 prof=$2 corpus=$3 cfg=$4 fail= rd=- cp=- dc=- tx=- cx=- d_rd=- d_dc=- rss=- pfp=- pools=- c0 c1 sec cs dsec dcs rc
  local G=()
  N=$((N + 1))
  [ "$cfg" = off ] && G=(--pools false)
  rm -rf "$W/store"
  run "$T" "$B" store create --chunk-profile "$prof" "$W/store" || { fail=store_create; log "$(tail -3 "$W/step.out")"; }
  # The writable mount: write the file, unmount.
  if [ -z "$fail" ]; then
    MNT=$W/m$N-rw; mkdir -p "$MNT"
    "$B" ${G[@]+"${G[@]}"} mount --store "$W/store" --backend fskit "$MNT" </dev/null >"$W/m$N-rw.log" 2>&1 &
    DP=$!
    if waitmnt $DP; then
      run "$T" python3 "$W/cp.py" "$W/$corpus" "$MNT/f"; rc=$?
      [ $rc = 0 ] || { fail=write; [ $rc = 124 ] && fail=write_time; }
      stop_mount $DP || fail=${fail:-rw_unmount}
    else
      fail=mount; log "$(tail -5 "$W/m$N-rw.log")"; stop_mount $DP
    fi
  fi
  # The direct read of the source, right before the SliceFS read.
  if [ -z "$fail" ]; then
    drop
    run "$T" python3 "$W/timed_dd.py" "$W/$corpus" "$W/ts" || fail=d_read
    [ -z "$fail" ] && { read dsec dcs < "$W/ts"; d_rd=$(rate $dsec); d_dc=$(perm $dcs); }
  fi
  # A fresh read-only mount under /usr/bin/time -l that only reads.
  if [ -z "$fail" ]; then
    MNT=$W/m$N-ro; mkdir -p "$MNT"
    /usr/bin/time -l "$B" ${G[@]+"${G[@]}"} mount --store "$W/store" --backend fskit --read-only --follow-interval 0 "$MNT" </dev/null >"$W/m$N-ro.log" 2>"$W/m$N-ro.err" &
    TP=$!
    if waitmnt $TP; then
      DP=$(ps -A -o pid=,ppid= | awk -v p=$TP '$2 == p {print $1; exit}')
      if [ -z "$DP" ]; then fail=daemon_pid
      else
        drop
        c0=$(ticks $DP)
        run "$T" python3 "$W/timed_dd.py" "$MNT/f" "$W/ts"; rc=$?
        c1=$(ticks $DP)
        if [ $rc != 0 ]; then fail=ro_read; [ $rc = 124 ] && fail=ro_read_time
        else
          read sec cs < "$W/ts"
          rd=$(rate $sec); cp=$(msmib $((c1 - c0))); dc=$(perm $cs)
          tx=$(ratio $sec $dsec)
          cx=$(awk -v c=$cs -v t=$((c1 - c0)) -v d=$dcs 'BEGIN{if (d > 0) printf "%.2f", (c + t/100)/d; else print "-"}')
          run "$T" cmp -s "$W/$corpus" "$MNT/f"; rc=$?
          [ $rc = 0 ] || { fail=CONTENT_MISMATCH; [ $rc = 124 ] && fail=cmp_time; }
        fi
      fi
      stop_mount $TP || fail=${fail:-unmount}
      rss=$(awk '/maximum resident set size/{printf "%d", $1 / 1048576}' "$W/m$N-ro.err")
      pfp=$(awk '/peak memory footprint/{printf "%d", $1 / 1048576}' "$W/m$N-ro.err")
      pools=$(cat "$W/m$N-ro.log" "$W/m$N-ro.err" | grep -m1 -o 'pools: .*' | tr ' ' '_')
    else
      fail=ro_mount; log "$(tail -5 "$W/m$N-ro.log" "$W/m$N-ro.err")"; stop_mount $TP
    fi
  fi
  local line="MROW r=$round profile=$prof corpus=$corpus cfg=$cfg d_read=$d_rd d_dcpu=$d_dc ro_read=$rd ro_cpu=$cp ro_dcpu=$dc ro_tx=$tx ro_cx=$cx ro_maxrss=${rss:--} ro_peakfp=${pfp:--} load=$(load1) purge=$PURGE ro_pools=${pools:--}"
  case "$fail" in
    "") ;;
    CONTENT_MISMATCH) line="$line CONTENT_MISMATCH"; FAILS=$((FAILS + 1)) ;;
    *) line="$line FAIL=$fail"; FAILS=$((FAILS + 1)) ;;
  esac
  out "$line"
  rm -rf "$W/store"
}

for round in $(seq $ROUNDS); do
  for prof in $PROFILES; do
    for corpus in $CORPORA; do
      ORD=($CFGS)
      [ $((round % 2)) = 0 ] && [ ${#ORD[@]} = 2 ] && ORD=("${ORD[1]}" "${ORD[0]}")
      for cfg in "${ORD[@]}"; do
        if [ $SECONDS -ge "$MAX_SECS" ]; then STOPPED=1; break 4; fi
        one_row $round $prof $corpus $cfg
      done
    done
  done
done
[ -n "$STOPPED" ] && { out "STOPPED max time"; FAILS=$((FAILS + 1)); }
out "done rows=$N fails=$FAILS load=$(load1)"
[ $FAILS = 0 ]
