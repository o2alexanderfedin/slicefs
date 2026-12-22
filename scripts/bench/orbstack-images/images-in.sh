#!/bin/bash
# images-in.sh: container images on SliceFS, inside the test container. Do not
# run it by hand: run-all.sh starts it through
#   OUT=<dir> BENCH_VOL=<volume> scripts/docker-linux-test/run.sh cold-read scripts/bench/orbstack-images/images-in.sh /out [options]
# The cold-read mode is privileged (drop_caches, perf, overlay mounts), builds
# the release binary and waits until the container is 45 s old.
#
# usage: images-in.sh <out dir> [--quick] [--rounds N] [--part all|dedup|import|read|lowerread|readdiag|profile]
# Input on the volume (/vol/src, from run-all.sh): list.txt (key, image, id,
# roles), rootfs/<key>.tar (docker export), save/<key>/ (docker save).
# Output: <out dir>/images-raw.txt, <out dir>/prof/*.folded.
#
# Parts:
#   dedup    each image in list order: its rootfs to a plain dir on the VM disk
#            (/vol/plain/<key>) and into one SliceFS store (/vol/st-rootfs);
#            the store size after each image. Then the layer blobs of each
#            image (unique by digest) into a second store (/vol/st-blobs).
#            One pass: the sizes do not change between runs.
#   import   the images with role i: tar -x of the rootfs, then sync, into a
#            plain dir and into a new SliceFS store, both on the VM disk.
#            Cold: page cache dropped, then the source tar read once (so it
#            comes from the page cache), and a new daemon for SliceFS.
#   read     the images with role r: an overlay mount with the upper dir on the
#            VM disk; the lower dir is the plain dir of dedup, or the image dir
#            in a read-only mount of a tag of /vol/st-rootfs. Read every file
#            (cold, then warm), and start-like commands in a chroot (cold, then
#            warm). Cold: page cache dropped; for SliceFS also a new daemon.
#   readdiag the first image with role r, on three lower dirs: the plain dir, a
#            tag mount of a store with only this image (single), and the tag
#            mount of the store of all images (shared). Three steps, each cold
#            (new mount, page cache dropped) and then warm: stat of every
#            file, open and close of every file, and a read of every file.
#   lowerread  the images with role r: read every file in the lower dir itself
#            (the plain dir, or the tag mount; no overlay), cold, then warm.
#   profile  perf of the SliceFS daemon in one import and one read pass.
# The A/B rows alternate the order in each round (odd: plain first).
# Every wait has a bound. A process is stopped only through its pid.
set -u
usage() { sed -n '2,38p' "$0"; }
OUTD=; QUICK=0; ROUNDS=4; PART=all
while [ $# -gt 0 ]; do
  case "$1" in
    --help|-h) usage; exit 0 ;;
    --quick) QUICK=1 ;;
    --rounds) ROUNDS=${2:?}; shift ;;
    --part) PART=${2:?}; shift ;;
    -*) echo "unknown option $1" >&2; usage >&2; exit 2 ;;
    *) OUTD=$1 ;;
  esac
  shift
done
[ -n "$OUTD" ] || { usage >&2; exit 2; }
B=${B:-/target/release/slicefs}
. "$(dirname "$0")/../lib-linux.sh"
V=/vol; SRC=$V/src; RAW=$OUTD/images-raw.txt
mkdir -p "$OUTD/prof"
O=/mnt/ovl; LO=/mnt/lo
P=; M=

cleanup() {
  local m
  for m in $O/proc $O/dev; do mountpoint -q $m 2>/dev/null && umount $m; done
  mountpoint -q $O 2>/dev/null && umount $O
  for m in /mnt/s $LO; do
    mountpoint -q $m 2>/dev/null && { timeout 30 $B unmount $m >/dev/null 2>&1 || fusermount -u $m 2>/dev/null; }
  done
  [ -n "$P" ] && kill -0 "$P" 2>/dev/null && kill -9 "$P" 2>/dev/null
  P=
}
keys() { awk -F'\t' -v r="$1" '$4 ~ r {print $1}' $SRC/list.txt; }
tarof() { echo "$SRC/rootfs/$1.tar"; }
warm_src() { cat "$1" > /dev/null; }
untar() { tar -xf "$1" -C "$2" --numeric-owner && sync; }
nfiles() { find "$1" -type f | wc -l; }
appb() { du -sb --apparent-size "$1" | cut -f1; }
new_store() { # new_store <dir> <branch>
  rm -rf "$1"; mkdir -p "$1"
  { $B store create "$1/store" && $B root create "$1/store" --name "$2"; } >/tmp/sc.log 2>&1 || { cat /tmp/sc.log; return 1; }
}
# tmo <seconds> <function> [args]: a function of this script under timeout.
tmo() { local t=$1; shift; timeout "$t" bash -c "$(declare -f untar treerd start_run start_cmd walk opens); O=$O; \"\$@\"" _ "$@"; }
mibof() { awk -v b="$1" 'BEGIN{printf "%.1f", b/1048576}'; }

# row <part> <img> <op> <side> <files> <bytes> [daemon ticks] [hwm]
row() {
  local dcpu=-
  [ -n "${7:-}" ] && dcpu=$(awk -v t="$7" 'BEGIN{printf "%.3f", t/100}')
  echo "ROW r=$RND part=$1 img=$2 op=$3 side=$4 files=$5 mib=$(mibof "$6") sec=$SEC ccpu=$CCPU dcpu=$dcpu hwm=${8:--} load=$(load1)"
}

info() {
  echo "== images-in.sh commit=${COMMIT:-unknown} part=$PART rounds=$ROUNDS quick=$QUICK date=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "HOST nproc=$(nproc) kernel=$(uname -r) mem_kib=$(awk '/MemTotal/{print $2}' /proc/meminfo) load=$(cat /proc/loadavg)"
  echo "HOST slicefs=$($B --version 2>/dev/null | head -1) store_profile=default(4/8/32) compression=default"
  local d
  for d in /work $V; do
    mkdir -p $d
    echo "FS dir=$d type=$(stat -f -c %T $d) mount=$(findmnt -n -o SOURCE,FSTYPE,OPTIONS --target $d | head -1 | tr ' ' ',') size=$(df -h $d | tail -1 | awk '{print $2}')"
  done
  echo "TOOLS $(tar --version | head -1); $(uname -m)"
}

# ---- dedup -----------------------------------------------------------------
dedup() {
  echo "== dedup date=$(date -u +%Y-%m-%dT%H:%M:%SZ) load=$(load1)"
  RND=1
  timeout 3600 python3 -I "$(dirname "$0")/imgstats.py" $SRC/list.txt $SRC/rootfs $SRC/save || echo "FAIL imgstats"
  rm -rf $V/plain; mkdir -p $V/plain
  new_store $V/st-rootfs imgs || { echo "FAIL dedup store_create"; return 1; }
  local k t c0 c1 h f fp
  for k in $(keys .); do
    t=$(tarof $k)
    [ -f "$t" ] || { echo "FAIL dedup key=$k no_tar"; continue; }
    mkdir -p $V/plain/$k
    drop; warm_src "$t"
    if ! timed timeout 1800 bash -c "tar -xf $t -C $V/plain/$k --numeric-owner && sync"; then
      echo "FAIL dedup key=$k side=plain tar: $(head -c 300 /tmp/timed.err | tr '\n' ' ')"; continue
    fi
    fp=$(nfiles $V/plain/$k)
    echo "DEDUP key=$k side=plain files=$fp apparent=$(appb $V/plain/$k) sec=$SEC ccpu=$CCPU dcpu=- hwm=- unmount_sec=- kib=$(kib $V/plain/$k)"
    mount_with /mnt/s --branch imgs mount --store $V/st-rootfs/store /mnt/s || { echo "FAIL dedup key=$k mount"; return 1; }
    mkdir -p /mnt/s/$k
    drop; warm_src "$t"; reset_hwm $P; c0=$(ticks $P)
    if ! timed timeout 1800 bash -c "tar -xf $t -C /mnt/s/$k --numeric-owner && sync"; then
      echo "FAIL dedup key=$k side=slicefs tar: $(head -c 300 /tmp/timed.err | tr '\n' ' ')"; SEC=-; CCPU=-
    fi
    c1=$(ticks $P); h=$(hwm $P)
    f=$(nfiles /mnt/s/$k)
    [ "$f" = "$fp" ] || echo "FAIL dedup key=$k files: plain=$fp slicefs=$f"
    if keys '[rc]' | grep -qx "$k"; then
      if diff -rq --no-dereference $V/plain/$k /mnt/s/$k > /tmp/diff.out 2>&1; then echo "CHECK key=$k live_mount content=same"
      else
        echo "FAIL dedup key=$k on the live mount, content differs in $(grep -c differ /tmp/diff.out) files: $(head -c 300 /tmp/diff.out | tr '\n' ' ')"
        f1=$(awk '/differ$/{print $4; exit}' /tmp/diff.out)
        [ -n "$f1" ] && echo "CHECKDETAIL key=$k file=${f1#/mnt/s/} size_plain=$(stat -c %s $V/plain/${f1#/mnt/s/}) size_slicefs=$(stat -c %s $f1) cmp=$(cmp $V/plain/${f1#/mnt/s/} $f1 2>&1 | head -1 | tr ' ' _)"
      fi
    fi
    unmount_at || { echo "FAIL dedup key=$k unmount"; return 1; }
    local us=$USEC
    if keys '[rc]' | grep -qx "$k"; then
      mount_with /mnt/s --branch imgs mount --store $V/st-rootfs/store /mnt/s || { echo "FAIL dedup key=$k mount"; return 1; }
      if diff -rq --no-dereference $V/plain/$k /mnt/s/$k > /tmp/diff.out 2>&1; then echo "CHECK key=$k after_new_mount content=same"
      else echo "FAIL dedup key=$k after a new mount, content differs in $(grep -c differ /tmp/diff.out) files: $(head -c 200 /tmp/diff.out | tr '\n' ' ')"; fi
      unmount_at || { echo "FAIL dedup key=$k unmount"; return 1; }
    fi
    USEC=$us
    echo "DEDUP key=$k side=slicefs files=$f apparent=- sec=$SEC ccpu=$CCPU dcpu=$(awk -v t=$((c1 - c0)) 'BEGIN{printf "%.3f", t/100}') hwm=$h unmount_sec=$USEC kib=$(kib $V/st-rootfs)"
  done
  $B root clone $V/st-rootfs/store imgs --kind tag --name imgs-tag > /tmp/tag.log 2>&1 || { echo "FAIL dedup tag: $(tail -2 /tmp/tag.log)"; return 1; }
  echo "SPACE store=rootfs state=after_tag kib=$(kib $V/st-rootfs)"
  # The layer blobs as Docker stores them, each digest once.
  new_store $V/st-blobs blobs || { echo "FAIL dedup blob_store_create"; return 1; }
  local nb nbytes b
  for k in $(keys .); do
    [ -d $SRC/save/$k/blobs ] || { echo "FAIL blobs key=$k no_save"; continue; }
    mount_with /mnt/s --branch blobs mount --store $V/st-blobs/store /mnt/s || { echo "FAIL blobs key=$k mount"; return 1; }
    nb=0; nbytes=0
    for b in $SRC/save/$k/blobs/sha256/*; do
      [ -e "/mnt/s/$(basename $b)" ] && continue
      nb=$((nb + 1)); nbytes=$((nbytes + $(stat -c %s $b)))
      echo "$b"
    done > /tmp/newblobs
    drop; xargs -a /tmp/newblobs cat > /dev/null 2>&1
    if [ -s /tmp/newblobs ]; then
      timed timeout 1800 bash -c "xargs -a /tmp/newblobs cp -t /mnt/s && sync" || echo "FAIL blobs key=$k cp: $(head -c 300 /tmp/timed.err)"
    else SEC=0; fi
    unmount_at || { echo "FAIL blobs key=$k unmount"; return 1; }
    echo "BLOBSTORE key=$k new_blobs=$nb new_bytes=$nbytes sec=$SEC kib=$(kib $V/st-blobs)"
  done
  echo "done dedup load=$(load1)"
}

# ---- import (A/B rounds) ------------------------------------------------------
imp_plain() { # <key>
  local k=$1 t; t=$(tarof $1)
  rm -rf $V/imp-a; mkdir -p $V/imp-a
  drop; warm_src "$t"
  timed tmo 1800 untar "$t" $V/imp-a || { echo "FAIL import key=$k side=plain: $(head -c 300 /tmp/timed.err)"; return 1; }
  row import $k import plain "$(nfiles $V/imp-a)" "$(appb $V/imp-a)"
  echo "SPACE r=$RND part=import img=$k side=plain kib=$(kib $V/imp-a)"
  rm -rf $V/imp-a
}
imp_slicefs() {
  local k=$1 t c0 c1 h; t=$(tarof $1)
  new_store $V/imp-s imp || return 1
  mount_with /mnt/s --branch imp mount --store $V/imp-s/store /mnt/s || return 1
  drop; warm_src "$t"; reset_hwm $P; c0=$(ticks $P)
  timed tmo 1800 untar "$t" /mnt/s || { echo "FAIL import key=$k side=slicefs: $(head -c 300 /tmp/timed.err)"; unmount_at; return 1; }
  c1=$(ticks $P); h=$(hwm $P)
  row import $k import slicefs "$(nfiles /mnt/s)" "$(appb /mnt/s)" $((c1 - c0)) "$h"
  echo "SPACE r=$RND part=import img=$k side=slicefs state=after_sync kib=$(kib $V/imp-s)"
  unmount_at || { echo "FAIL import unmount"; return 1; }
  echo "UNMOUNT r=$RND part=import img=$k sec=$USEC"
  echo "SPACE r=$RND part=import img=$k side=slicefs state=after_unmount kib=$(kib $V/imp-s)"
  rm -rf $V/imp-s
}

# ---- read path (A/B rounds) -----------------------------------------------------
start_cmd() { # the start-like commands of an image
  case $1 in
    python-*) echo 'true; ls -lR /etc > /dev/null; python3 -c pass' ;;
    node-*) echo 'true; ls -lR /etc > /dev/null; node -e 0' ;;
    *) echo 'true; ls -lR /etc > /dev/null' ;;
  esac
}
ovl_up() { # <lower>
  rm -rf $V/ovl; mkdir -p $V/ovl/u $V/ovl/w $O
  mount -t overlay overlay -o "lowerdir=$1,upperdir=$V/ovl/u,workdir=$V/ovl/w" $O
}
ovl_down() { umount $O; rm -rf $V/ovl; }
treerd() { find "$1" -xdev -type f -print0 | xargs -0 cat > /dev/null; }
start_run() { # <key>
  local c; c=$(start_cmd "$1")
  env -i PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin HOME=/root chroot $O /bin/sh -c "$c"
}
lower_on() { # <side> <key>: sets LOWER
  if [ "$1" = plain ]; then LOWER=$V/plain/$2; return 0; fi
  mount_with $LO mount --store $V/st-rootfs/store --root imgs-tag $LO || return 1
  LOWER=$LO/$2
}
lower_off() { [ "$1" = plain ] || unmount_at; }
dt() { [ "$1" = plain ] && { DT=; HW=; return; }; DT=$(( $(ticks $P) - C0 )); HW=$(hwm $P); }
d0() { [ "$1" = plain ] && return; reset_hwm $P; C0=$(ticks $P); }

read_side() { # <side> <key>
  local s=$1 k=$2 n b
  lower_on $s $k || { echo "FAIL read mount"; return 1; }
  ovl_up "$LOWER" || { echo "FAIL read overlay side=$s"; lower_off $s; return 1; }
  n=$(nfiles $V/plain/$k); b=$(appb $V/plain/$k)
  drop; d0 $s
  if timed tmo 1800 treerd $O; then dt $s; row read $k read_all_cold $s "$n" "$b" "$DT" "$HW"
  else echo "FAIL read_all cold side=$s img=$k: $(head -c 300 /tmp/timed.err | tr '\n' ' ')"; fi
  d0 $s
  if timed tmo 1800 treerd $O; then dt $s; row read $k read_all_warm $s "$n" "$b" "$DT" "$HW"
  else echo "FAIL read_all warm side=$s img=$k: $(head -c 300 /tmp/timed.err | tr '\n' ' ')"; fi
  ovl_down; lower_off $s || { echo "FAIL read unmount"; return 1; }
  lower_on $s $k || { echo "FAIL read mount"; return 1; }
  ovl_up "$LOWER" || { echo "FAIL read overlay side=$s"; lower_off $s; return 1; }
  mount -t proc proc $O/proc; mount --bind /dev $O/dev
  drop; d0 $s
  if timed tmo 600 start_run $k; then dt $s; row read $k start_cold $s 1 0 "$DT" "$HW"
  else echo "FAIL start cold side=$s img=$k: $(head -c 300 /tmp/timed.err | tr '\n' ' ')"; fi
  d0 $s
  if timed tmo 600 start_run $k; then dt $s; row read $k start_warm $s 1 0 "$DT" "$HW"
  else echo "FAIL start warm side=$s img=$k: $(head -c 300 /tmp/timed.err | tr '\n' ' ')"; fi
  umount $O/proc $O/dev
  ovl_down; lower_off $s || { echo "FAIL read unmount"; return 1; }
}

lower_side() { # <side> <key>: read every file in the lower dir itself (no overlay)
  local s=$1 k=$2 n b
  lower_on $s $k || { echo "FAIL lowerread mount"; return 1; }
  n=$(nfiles $V/plain/$k); b=$(appb $V/plain/$k)
  drop; d0 $s
  if timed tmo 1800 treerd $LOWER; then dt $s; row lowerread $k lower_cold $s "$n" "$b" "$DT" "$HW"
  else echo "FAIL lowerread cold side=$s img=$k: $(head -c 300 /tmp/timed.err | tr '\n' ' ')"; fi
  d0 $s
  if timed tmo 1800 treerd $LOWER; then dt $s; row lowerread $k lower_warm $s "$n" "$b" "$DT" "$HW"
  else echo "FAIL lowerread warm side=$s img=$k: $(head -c 300 /tmp/timed.err | tr '\n' ' ')"; fi
  lower_off $s || { echo "FAIL lowerread unmount"; return 1; }
}

# ---- readdiag: where the read time of a tag mount goes ----------------------------
walk() { find "$1" -xdev -type f -print0 | xargs -0 stat > /dev/null; }
opens() { find "$1" -xdev -type f -print0 | python3 -I -c '
import os, sys
for p in sys.stdin.buffer.read().split(b"\0"):
    if p:
        os.close(os.open(p, os.O_RDONLY))'; }
diag_store() { # a store with only the first image of role r, and its tag
  local k t; k=$(keys r | head -1); t=$(tarof $k)
  if [ -f $V/st-one/done ]; then return 0; fi
  new_store $V/st-one one || return 1
  mount_with /mnt/s --branch one mount --store $V/st-one/store /mnt/s || return 1
  mkdir -p /mnt/s/$k; untar "$t" /mnt/s/$k; unmount_at || return 1
  $B root clone $V/st-one/store one --kind tag --name one-tag > /tmp/tag.log 2>&1 || { tail -2 /tmp/tag.log; return 1; }
  echo "SPACE part=readdiag store=one img=$k kib=$(kib $V/st-one)"; touch $V/st-one/done
}
diag_side() { # <side: plain|single|shared> <key>
  local s=$1 k=$2 op n
  n=$(nfiles $V/plain/$k)
  for op in walk opens treerd; do
    case $s in
      plain) LOWER=$V/plain/$k ;;
      single) mount_with $LO mount --store $V/st-one/store --root one-tag $LO || return 1; LOWER=$LO/$k ;;
      shared) mount_with $LO mount --store $V/st-rootfs/store --root imgs-tag $LO || return 1; LOWER=$LO/$k ;;
    esac
    drop; d0 $s
    if timed tmo 1800 $op $LOWER; then dt $s; row readdiag $k ${op}_cold $s "$n" 0 "$DT" "$HW"
    else echo "FAIL readdiag $op cold side=$s: $(head -c 200 /tmp/timed.err | tr '\n' ' ')"; fi
    d0 $s
    if timed tmo 1800 $op $LOWER; then dt $s; row readdiag $k ${op}_warm $s "$n" 0 "$DT" "$HW"
    else echo "FAIL readdiag $op warm side=$s: $(head -c 200 /tmp/timed.err | tr '\n' ' ')"; fi
    [ $s = plain ] || unmount_at || { echo "FAIL readdiag unmount"; return 1; }
  done
}
readdiag() {
  echo "== readdiag rounds=$ROUNDS date=$(date -u +%Y-%m-%dT%H:%M:%SZ) load=$(load1)"
  diag_store || { echo "FAIL readdiag store"; return 1; }
  local k; k=$(keys r | head -1)
  for RND in $(seq "$ROUNDS"); do
    if [ $((RND % 2)) = 1 ]; then diag_side plain $k; diag_side single $k; diag_side shared $k
    else diag_side shared $k; diag_side single $k; diag_side plain $k; fi || { echo "FAIL readdiag r=$RND"; cleanup; }
  done
  echo "done readdiag load=$(load1)"
}

rounds() { # <part> <role> <fa> <fb>
  local k fails=0
  echo "== $1 rounds=$ROUNDS date=$(date -u +%Y-%m-%dT%H:%M:%SZ) load=$(load1)"
  for RND in $(seq "$ROUNDS"); do
    for k in $(keys "$2"); do
      if [ $((RND % 2)) = 1 ]; then $3 $k && $4 $k; else $4 $k && $3 $k; fi \
        || { echo "FAIL $1 r=$RND key=$k"; fails=$((fails + 1)); cleanup; }
    done
  done
  echo "done $1 fails=$fails load=$(load1)"
}

# ---- profile ----------------------------------------------------------------------
profile() {
  echo "== profile date=$(date -u +%Y-%m-%dT%H:%M:%SZ) load=$(load1)"
  timeout 300 apt-get update -qq >/tmp/apt.log 2>&1
  timeout 600 apt-get install -y -qq linux-perf >>/tmp/apt.log 2>&1
  command -v perf >/dev/null || { echo "FAIL=perf_install"; return 1; }
  echo "TOOLS $(perf version 2>&1 | head -1)"
  local k t name
  k=$(keys i | tail -1); t=$(tarof $k); RND=0
  new_store $V/imp-s imp || return 1
  mount_with /mnt/s --branch imp mount --store $V/imp-s/store /mnt/s || return 1
  stat /mnt/s >/dev/null
  drop; warm_src "$t"; trace_on perf import; untar "$t" /mnt/s; trace_off; report import "$(nfiles /mnt/s)"
  unmount_at; rm -rf $V/imp-s
  k=$(keys r | head -1)
  lower_on slicefs $k || return 1; ovl_up "$LOWER" || return 1
  drop; trace_on perf read_all_cold; treerd $O; trace_off; report read_all_cold "$(nfiles $O)"
  ovl_down; lower_off slicefs
  lower_on slicefs $k || return 1; ovl_up "$LOWER" || return 1
  mount -t proc proc $O/proc; mount --bind /dev $O/dev
  drop; trace_on perf start_cold; start_run $k; trace_off; report start_cold 1
  umount $O/proc $O/dev; ovl_down; lower_off slicefs
  echo "done profile load=$(load1)"
}
report() { # <name> <units>
  fold "/tmp/pf.$1" > "$OUTD/prof/$1.folded"
  echo "PROF name=$1 units=$2 samples=$(awk '{s+=$NF} END{print s+0}' "$OUTD/prof/$1.folded")"
  rm -f "/tmp/pf.$1"
}

main() {
  trap cleanup EXIT
  [ -x "$B" ] || { echo "FAIL=no_binary"; return 1; }
  echo 3 > /proc/sys/vm/drop_caches 2>/dev/null || { echo "FAIL=drop_caches"; return 1; }
  [ -f $SRC/list.txt ] || { echo "FAIL=no_list"; return 1; }
  info
  if [ "$QUICK" = 1 ]; then
    # Quick: every image of the list also has the roles i and r.
    awk -F'\t' 'BEGIN{OFS="\t"} {$4=$4 "ir"; print}' $SRC/list.txt > /tmp/list.q
    keys() { awk -F'\t' -v r="$1" '$4 ~ r {print $1}' /tmp/list.q; }
  fi
  case $PART in
    dedup) dedup ;;
    import) rounds import i imp_plain imp_slicefs ;;
    read) rounds read r "read_side plain" "read_side slicefs" ;;
    lowerread) rounds lowerread r "lower_side plain" "lower_side slicefs" ;;
    readdiag) readdiag ;;
    profile) profile ;;
    all) dedup && { rounds import i imp_plain imp_slicefs; rounds read r "read_side plain" "read_side slicefs"; rounds lowerread r "lower_side plain" "lower_side slicefs"; readdiag; profile; } ;;
    *) echo "unknown part $PART"; return 2 ;;
  esac
}
main 2>&1 | tee -a "$RAW"
