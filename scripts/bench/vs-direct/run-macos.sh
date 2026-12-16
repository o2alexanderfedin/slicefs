#!/bin/bash
# run-macos.sh: the macOS part of the SliceFS-against-direct-disk benchmark:
# FSKit through FUSE-T on this host, against direct reads and writes on the
# APFS volume of the work dir. bash 3.2 and BSD tools: no timeout, no
# mountpoint. Every wait and every step has a bound; a process is stopped
# only through a pid that this script started; cleanup runs on exit.
#
# usage: scripts/bench/vs-direct/run-macos.sh --data DIR [--quick] [--rounds N]
#                                             [--work DIR] [--raw DIR] [--no-build] [--no-sample]
#   --data DIR    the data sets of the Linux part (rand.bin, text.bin, tree.tar,
#                 sha256.txt), so both platforms use the same bytes; run-all.sh
#                 passes it. Without it, run-linux.sh --part data makes them.
#   --quick       1 round (and the small data of a quick Linux run)
#   --rounds N    rounds of timing rows (default 4: each order runs twice)
#   --work DIR    work dir for stores and mounts (default: a new temp dir)
#   --raw DIR     where the raw files go (default: research_notes/SliceFS vs direct disk/raw,
#                 or raw-quick with --quick)
#   --no-build    use target/release/slicefs as it is
#   --no-sample   no `sample` profile pass
# Definitions: as in linux-in.sh, with one difference. `sudo purge` needs a
# password, so "cold" here means a freshly started daemon (SliceFS) and no
# drop of the OS file cache: the backing bytes (source file, pack files,
# direct file) can come from the file cache, for both sides. With a
# password-free `sudo -n purge`, the script purges before each cold step and
# writes purge=yes.
# CPU: daemon = ps cputime of the slicefs process; fuset = the go-nfsv4 and
# FskitSrvModule processes of this mount plus the delta of fskitd (shared, so
# other FSKit users count too); client = user + sys of the timed command.
# Peak memory: maximum resident set size and peak memory footprint of
# /usr/bin/time -l over each daemon life (write life, read life).
QUICK=0; ROUNDS=4; DATA=; WORK=; RAW=; BUILD=1; SAMPLE=1; T=600
HERE=$(cd "$(dirname "$0")" && pwd -P); REPO=$(cd "$HERE/../../.." && pwd -P)
usage() { sed -n '2,31p' "$0"; }
ORIG_ARGS="$*"
while [ $# -gt 0 ]; do
  case "$1" in
    --help|-h) usage; exit 0 ;;
    --quick) QUICK=1 ;;
    --rounds) ROUNDS=${2:?}; shift ;;
    --data) DATA=${2:?}; shift ;;
    --work) WORK=${2:?}; shift ;;
    --raw) RAW=${2:?}; shift ;;
    --no-build) BUILD=0 ;;
    --no-sample) SAMPLE=0 ;;
    *) echo "unknown option $1" >&2; usage >&2; exit 2 ;;
  esac
  shift
done
[ "$QUICK" = 1 ] && ROUNDS=1
if [ -z "$RAW" ]; then
  RAW="$REPO/research_notes/SliceFS vs direct disk/raw"; [ "$QUICK" = 1 ] && RAW="$RAW-quick"
fi
mkdir -p "$RAW"
OWN=0
if [ -z "$WORK" ]; then WORK=$(cd "$(mktemp -d)" && pwd -P); OWN=1; else mkdir -p "$WORK"; WORK=$(cd "$WORK" && pwd -P); fi
if [ -z "$DATA" ]; then
  DATA=$WORK/ldata
  if [ "$QUICK" = 1 ]; then "$HERE/run-linux.sh" --part data --quick --work "$DATA" --raw "$WORK/lraw" || exit 1
  else "$HERE/run-linux.sh" --part data --work "$DATA" --raw "$WORK/lraw" || exit 1; fi
  DATA=$DATA/data
fi
DATA=$(cd "$DATA" && pwd -P)
B=$REPO/target/release/slicefs
OUTF=$RAW/macos-raw.txt; PROFF=$RAW/macos-prof.txt
: > "$OUTF"; : > "$PROFF"
CODE_COMMIT=${CODE_COMMIT:-e122c6b1}
HEAD_COMMIT=$(git -C "$REPO" rev-parse --short=8 HEAD)
if git -C "$REPO" diff --quiet "$CODE_COMMIT" -- crates vendor Cargo.toml Cargo.lock 2>/dev/null; then
  COMMIT="$CODE_COMMIT (code; tree $HEAD_COMMIT)"
else COMMIT="$HEAD_COMMIT (code differs from $CODE_COMMIT)"; fi

out() { echo "$*"; echo "$*" >> "$OUTF"; }
load1() { sysctl -n vm.loadavg | awk '{print $2}'; }
ticks() { ps -o cputime= -p "$1" 2>/dev/null | awk -F: '{s=0; for (i=1;i<=NF;i++) s=s*60+$i; printf "%d", s*100 + 0.5}'; }
sumticks() { local t=0 p x; for p in "$@"; do x=$(ticks "$p"); t=$((t + ${x:-0})); done; echo $t; }
mounted() { mount | grep -qF -e " on $1 (" -e " on ${1#/private} ("; }
kib() { du -sk "$1" | cut -f1; }

# run <limit-s> <cmd...>: in the background, kill -9 of its own pid after the limit.
run() {
  local lim=$1 s=$SECONDS p; shift
  "$@" & p=$!
  while kill -0 $p 2>/dev/null; do
    if [ $((SECONDS - s)) -ge "$lim" ]; then kill -9 $p 2>/dev/null; wait $p 2>/dev/null; return 124; fi
    sleep 0.1
  done
  wait $p
}
ddw() { dd if="$1" of="$2" bs=1m 2>/dev/null && python3 -c 'import os,sys; f=os.open(sys.argv[1], os.O_RDONLY); os.fsync(f)' "$2"; }
ddo() { dd if="$1" of="$2" bs=1m conv=notrunc 2>/dev/null && python3 -c 'import os,sys; f=os.open(sys.argv[1], os.O_RDONLY); os.fsync(f)' "$2"; }
ddr() { dd if="$1" of=/dev/null bs=1m 2>/dev/null; }
treecp() { cp -R "$1/." "$2/" && sync; }
treerd() { find "$1" -type f -print0 | xargs -0 cat > /dev/null; }
# timed1 <cmd ...>: the time keyword in a child shell; writes "real user sys" to $WORK/t.
timed1() { local TIMEFORMAT='%3R %3U %3S'; { time "$@" >/dev/null 2>"$WORK/timed.err"; } 2> "$WORK/t"; }
timed() {
  run "$T" timed1 "$@" || { cat "$WORK/timed.err" >&2; return 1; }
  set -- $(tail -1 "$WORK/t")
  SEC=$1; CCPU=$(awk -v u="$2" -v s="$3" 'BEGIN{printf "%.3f", u+s}')
}

PURGE=no
sudo -n purge >/dev/null 2>&1 && PURGE=yes
drop() { [ "$PURGE" = yes ] && sudo -n purge >/dev/null 2>&1; return 0; }

DP=; TP=; MNT=; FT=; FSKITD=
cleanup() {
  if [ -n "$MNT" ] && mounted "$MNT"; then run 60 "$B" unmount "$MNT" >/dev/null 2>&1; fi
  [ -n "$DP" ] && kill -9 "$DP" 2>/dev/null
  [ -n "$TP" ] && kill -9 "$TP" 2>/dev/null
  if [ -n "$MNT" ] && mounted "$MNT"; then umount -f "$MNT" 2>/dev/null; fi
  rm -rf "$WORK/s" "$WORK/d" "$WORK/dt" "$WORK/d.snap"
  [ "$OWN" = 1 ] && rm -rf "$WORK"
}
trap cleanup EXIT

# mount_at <name>: a fresh daemon under /usr/bin/time -l; DP = daemon,
# TP = the time process, FT = the FUSE-T processes that the mount started.
mount_at() {
  local before i
  MNT=$WORK/$1; mkdir -p "$MNT"
  before=$(ps -A -o pid= | tr -d ' ' | sort)
  /usr/bin/time -l "$B" --branch bench mount --store "$WORK/s/store" --backend fskit "$MNT" </dev/null >"$WORK/mount.log" 2>"$WORK/mount.err" &
  TP=$!
  for i in $(seq 1 120); do mounted "$MNT" && break; kill -0 $TP 2>/dev/null || break; sleep 0.5; done
  mounted "$MNT" || { tail -5 "$WORK/mount.log" "$WORK/mount.err" >&2; return 1; }
  DP=$(ps -A -o pid=,ppid= | awk -v p=$TP '$2 == p {print $1; exit}')
  FT=$(ps -A -o pid=,comm= | awk '/go-nfsv4|FskitSrvModule/ {print $1}' | sort | comm -13 <(echo "$before") - | tr '\n' ' ')
  FSKITD=$(ps -A -o pid=,comm= | awk '$2 ~ /\/fskitd$/ {print $1; exit}')
  [ -n "$DP" ]
}
# unmount_at: 60 s for the unmount, 60 s for the daemon; sets PEAK (MiB) and PFP (MiB).
unmount_at() {
  local i
  run 60 "$B" unmount "$MNT" >/dev/null 2>&1
  for i in $(seq 1 120); do kill -0 $TP 2>/dev/null || break; sleep 0.5; done
  if kill -0 $TP 2>/dev/null; then kill -9 "$DP" $TP 2>/dev/null; wait $TP 2>/dev/null; umount -f "$MNT" 2>/dev/null; DP=; TP=; return 1; fi
  wait $TP 2>/dev/null
  PEAK=$(awk '/maximum resident set size/{printf "%d", $1 / 1048576}' "$WORK/mount.err")
  PFP=$(awk '/peak memory footprint/{printf "%d", $1 / 1048576}' "$WORK/mount.err")
  DP=; TP=; return 0
}

row() { # set op side units [daemon-ticks fuset-ticks]
  local dcpu=- fcpu=-
  [ -n "${5:-}" ] && dcpu=$(awk -v t="$5" 'BEGIN{printf "%.3f", t/100}')
  [ -n "${6:-}" ] && fcpu=$(awk -v t="$6" 'BEGIN{printf "%.3f", t/100}')
  out "ROW plat=macos r=$RND set=$1 op=$2 side=$3 units=$4 sec=$SEC ccpu=$CCPU dcpu=$dcpu fcpu=$fcpu hwm=- load=$(load1)"
}
# step <set> <op> <units> <cmd ...>: a timed SliceFS step with the CPU of the daemon and of FUSE-T.
step() {
  local s=$1 op=$2 u=$3 d0 d1 f0 f1; shift 3
  d0=$(ticks "$DP"); f0=$(sumticks $FT $FSKITD)
  timed "$@" || return 1
  d1=$(ticks "$DP"); f1=$(sumticks $FT $FSKITD)
  row "$s" "$op" slicefs "$u" $((d1 - d0)) $((f1 - f0))
}

# A new store with the branch "bench", so that `root commit --snapshot` has a ref.
new_store() { run 60 "$B" store create "$WORK/s/store" >/dev/null 2>&1 && run 60 "$B" root create "$WORK/s/store" --name bench >/dev/null 2>&1; }
MIB=; TREE_FILES=; TREE_KIB=
direct_file() {
  local s=$1 src=$WORK/$1.bin
  rm -rf "$WORK/d"; mkdir -p "$WORK/d"
  drop; timed ddw "$src" "$WORK/d/f" || return 1; row "$s" cold_write direct $MIB
  timed ddw "$src" "$WORK/d/f2" || return 1; row "$s" warm_write direct $MIB
  timed ddo "$src" "$WORK/d/f" || return 1; row "$s" overwrite direct $MIB
  out "SPACE plat=macos r=$RND set=$s side=direct state=after_fsync kib=$(kib "$WORK/d") logical_mib=$((2 * MIB))"
  timed bash -c "cp -R '$WORK/d' '$WORK/d.snap' && sync" || return 1; row "$s" snapshot direct $((2 * MIB))
  out "SPACE plat=macos r=$RND set=$s side=direct state=after_snapshot kib=$(( $(kib "$WORK/d") + $(kib "$WORK/d.snap") )) logical_mib=$((4 * MIB))"
  rm -rf "$WORK/d.snap"
  drop; timed ddr "$WORK/d/f" || return 1; row "$s" cold_read direct $MIB
  timed ddr "$WORK/d/f" || return 1; row "$s" warm_read direct $MIB
  rm -rf "$WORK/d"
}
slicefs_file() {
  local s=$1 src=$WORK/$1.bin
  rm -rf "$WORK/s"; mkdir -p "$WORK/s"
  new_store || return 1
  mount_at mw || return 1
  drop; step "$s" cold_write $MIB ddw "$src" "$MNT/f" || return 1
  step "$s" warm_write $MIB ddw "$src" "$MNT/f2" || return 1
  step "$s" overwrite $MIB ddo "$src" "$MNT/f" || return 1
  out "SPACE plat=macos r=$RND set=$s side=slicefs state=after_fsync kib=$(kib "$WORK/s") logical_mib=$((2 * MIB))"
  step "$s" snapshot $((2 * MIB)) "$B" root commit "$WORK/s/store" bench --snapshot --name snap1 || return 1
  unmount_at || return 1
  out "MEM plat=macos r=$RND set=$s life=write maxrss_mib=$PEAK peakfp_mib=$PFP"
  out "SPACE plat=macos r=$RND set=$s side=slicefs state=after_snapshot_unmount kib=$(kib "$WORK/s") logical_mib=$((4 * MIB))"
  mount_at mr || return 1
  drop; step "$s" cold_read $MIB ddr "$MNT/f" || return 1
  step "$s" warm_read $MIB ddr "$MNT/f" || return 1
  { cmp -s "$MNT/f" "$src" && cmp -s "$MNT/f2" "$src"; } || out "CONTENT_MISMATCH set=$s r=$RND"
  unmount_at || return 1
  out "MEM plat=macos r=$RND set=$s life=read maxrss_mib=$PEAK peakfp_mib=$PFP"
  rm -rf "$WORK/s"
}
direct_tree() {
  rm -rf "$WORK/dt"; mkdir -p "$WORK/dt"
  drop; timed treecp "$WORK/tree-src" "$WORK/dt" || return 1; row tree tree_copy direct "$TREE_FILES"
  out "SPACE plat=macos r=$RND set=tree side=direct state=after_sync kib=$(kib "$WORK/dt") apparent_kib=$TREE_KIB"
  drop; timed treerd "$WORK/dt" || return 1; row tree tree_cold_read direct "$TREE_FILES"
  timed treerd "$WORK/dt" || return 1; row tree tree_warm_read direct "$TREE_FILES"
  rm -rf "$WORK/dt"
}
slicefs_tree() {
  rm -rf "$WORK/s"; mkdir -p "$WORK/s"
  new_store || return 1
  mount_at mw || return 1
  mkdir -p "$MNT/t"
  drop; step tree tree_copy "$TREE_FILES" treecp "$WORK/tree-src" "$MNT/t" || return 1
  out "SPACE plat=macos r=$RND set=tree side=slicefs state=after_sync kib=$(kib "$WORK/s")"
  unmount_at || return 1
  out "MEM plat=macos r=$RND set=tree life=write maxrss_mib=$PEAK peakfp_mib=$PFP"
  out "SPACE plat=macos r=$RND set=tree side=slicefs state=after_unmount kib=$(kib "$WORK/s")"
  mount_at mr || return 1
  drop; step tree tree_cold_read "$TREE_FILES" treerd "$MNT/t" || return 1
  step tree tree_warm_read "$TREE_FILES" treerd "$MNT/t" || return 1
  run "$T" diff -r -q "$WORK/tree-src" "$MNT/t" >/dev/null 2>&1 || out "CONTENT_MISMATCH set=tree r=$RND"
  unmount_at || return 1
  out "MEM plat=macos r=$RND set=tree life=read maxrss_mib=$PEAK peakfp_mib=$PFP"
  rm -rf "$WORK/s"
}
pair() {
  if [ $((RND % 2)) = 1 ]; then "$1" ${3:+"$3"} && "$2" ${3:+"$3"}
  else "$2" ${3:+"$3"} && "$1" ${3:+"$3"}; fi
}

# sample pass: `sample` of the daemon over each op (one run, after the timing rows).
SAMPLE_SECS=5
sampled() { # name units unit cmd...
  local name=$1 u=$2 un=$3; shift 3
  ( sample "$DP" "$SAMPLE_SECS" 1 -mayDie -file "$WORK/sample.$name.txt" >/dev/null 2>&1 ) & local sp=$!
  sleep 1
  run "$T" "$@" >/dev/null 2>&1
  run 60 wait_pid $sp
  echo "--- sample name=$name units=$u unit=$un" >> "$PROFF"
  awk '/^Call graph:/{f=1} /^Total number in stack/{f=0} f' "$WORK/sample.$name.txt" >> "$PROFF"
}
wait_pid() { while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; }
sample_pass() {
  local s src
  for s in rand text; do
    src=$WORK/$s.bin
    rm -rf "$WORK/s"; mkdir -p "$WORK/s"; new_store || return 1
    mount_at mw || return 1
    sampled "cold_write.$s" $MIB MiB ddw "$src" "$MNT/f"
    sampled "warm_write.$s" $MIB MiB ddw "$src" "$MNT/f2"
    unmount_at || return 1
    mount_at mr || return 1
    sampled "cold_read.$s" $MIB MiB ddr "$MNT/f"
    sampled "warm_read.$s" $MIB MiB ddr "$MNT/f"
    unmount_at || return 1
  done
  rm -rf "$WORK/s"; mkdir -p "$WORK/s"; new_store || return 1
  mount_at mw || return 1; mkdir -p "$MNT/t"
  sampled tree_copy "$TREE_FILES" file treecp "$WORK/tree-src" "$MNT/t"
  unmount_at || return 1
  mount_at mr || return 1
  sampled tree_cold_read "$TREE_FILES" file treerd "$MNT/t"
  unmount_at || return 1
  rm -rf "$WORK/s"
}

main() {
  if [ "$BUILD" = 1 ]; then
    command -v cargo >/dev/null || PATH="$HOME/.cargo/bin:$PATH"
    (cd "$REPO" && run 2400 cargo build -q --release -p slicefs-cli) || { echo "FAIL=build"; return 1; }
  fi
  [ -x "$B" ] || { echo "FAIL=no_binary"; return 1; }
  (cd "$DATA" && grep -v '^params' sha256.txt | shasum -a 256 -c --quiet) || { echo "FAIL=data_sha"; return 1; }
  MIB=$(awk '/^params/{sub("mib=","",$2); print $2}' "$DATA/sha256.txt")
  cp "$DATA/rand.bin" "$DATA/text.bin" "$WORK/" && rm -rf "$WORK/tree-src" && mkdir -p "$WORK/tree-src" && tar -xf "$DATA/tree.tar" -C "$WORK/tree-src" || return 1
  TREE_FILES=$(find "$WORK/tree-src" -type f | wc -l | tr -d ' ')
  TREE_KIB=$(find "$WORK/tree-src" -type f -exec stat -f %z {} + | awk '{s+=$1} END{printf "%d", s/1024}')
  out "== run-macos.sh date=$(date -u +%Y-%m-%dT%H:%M:%SZ) rounds=$ROUNDS mib=$MIB quick=$QUICK"
  out "COMMIT $COMMIT"
  out "CMD scripts/bench/vs-direct/run-macos.sh $ORIG_ARGS"
  out "HOST plat=macos os=$(sw_vers -productVersion) kernel=$(uname -r) cpus=$(sysctl -n hw.ncpu) cpu=$(sysctl -n machdep.cpu.brand_string | tr ' ' '_') mem_mib=$(( $(sysctl -n hw.memsize) / 1048576 )) load=$(load1)"
  out "HOST plat=macos fuset=$(pkgutil --pkgs | grep -E '^org\.fuse-t\.' | tr '\n' ' ') backend=fskit purge=$PURGE workfs=$(diskutil info "$(df "$WORK" | tail -1 | awk '{print $1}')" 2>/dev/null | awk -F: '/File System Personality/{gsub(/^ +/,"",$2); print $2}' | tr ' ' '_')"
  out "HOST plat=macos store_profile=default(4/8/32) compression=default pools=default"
  sed 's/^/DATA /' "$DATA/sha256.txt" >> "$OUTF"
  out "DATA tree files=$TREE_FILES apparent_kib=$TREE_KIB"
  local fails=0 s
  for RND in $(seq "$ROUNDS"); do
    for s in rand text; do
      pair direct_file slicefs_file "$s" || { out "FAIL row r=$RND set=$s"; fails=$((fails + 1)); cleanup_mount; }
    done
    pair direct_tree slicefs_tree || { out "FAIL row r=$RND set=tree"; fails=$((fails + 1)); cleanup_mount; }
  done
  out "done timing fails=$fails load=$(load1)"
  if [ "$SAMPLE" = 1 ]; then
    echo "== sample pass date=$(date -u +%Y-%m-%dT%H:%M:%SZ) load=$(load1) commit=$COMMIT" >> "$PROFF"
    sample_pass || { echo "FAIL sample pass" >> "$PROFF"; cleanup_mount; }
  fi
  [ $fails = 0 ]
}
cleanup_mount() {
  if [ -n "$MNT" ] && mounted "$MNT"; then run 60 "$B" unmount "$MNT" >/dev/null 2>&1; fi
  [ -n "$TP" ] && { kill -9 "$DP" "$TP" 2>/dev/null; wait "$TP" 2>/dev/null; }
  if [ -n "$MNT" ] && mounted "$MNT"; then umount -f "$MNT" 2>/dev/null; fi
  DP=; TP=
}

# The host load every 30 s, bounded by the run (information only).
( i=0; while [ $i -lt 1000 ]; do echo "LOAD host $(date -u +%H:%M:%S) $(sysctl -n vm.loadavg)" >> "$WORK/load.txt"; sleep 30; i=$((i + 1)); done ) &
LOADP=$!
main; rc=$?
{ kill $LOADP; wait $LOADP; } 2>/dev/null
cat "$WORK/load.txt" >> "$OUTF" 2>/dev/null
# No host path in the raw files.
sed -i '' -e "s#$WORK#<work>#g" -e "s#$DATA#<data>#g" -e "s#$REPO#<repo>#g" -e "s#$HOME#~#g" "$OUTF" "$PROFF" 2>/dev/null
echo "raw output: $RAW (rc=$rc)"
exit $rc
