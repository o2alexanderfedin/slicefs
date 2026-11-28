#!/bin/bash
# Copy a SliceFS store into a store of a new format, then compare the two.
#
# The old binary takes a snapshot of OLD_STORE and mounts that snapshot (the
# mount is read-only). The new binary makes NEW_STORE and mounts it. rsync
# copies the tree from the old mount to the new mount. Then the new store is
# unmounted (this commits the copy) and mounted again, and the script compares
# the two trees: entry counts, logical bytes and a manifest of every path.
#
# It runs with bash 3.2 and BSD tools on macOS, and with bash 5 and GNU tools
# on Linux. Run it with --help for the options. The upgrade steps are in
# docs/user/upgrade.md.
set -euo pipefail
export LC_ALL=C

PROG=${0##*/}
usage() {
  cat <<EOF
usage: $PROG --old-bin PATH --new-bin PATH [options] OLD_STORE NEW_STORE
       $PROG --manifest DIR
Copy OLD_STORE into a new store NEW_STORE, then compare the two trees.
  --old-bin PATH   slicefs binary of the release that made OLD_STORE (required)
  --new-bin PATH   slicefs binary of the new release (required)
  --snapshot N     use snapshot N (its version number) of OLD_STORE; do not make one
  --check          only compare OLD_STORE and NEW_STORE: no new store, no copy
  --work DIR       folder for the mount points, manifests and logs; it must be missing
                   or empty (default: a new folder made by mktemp -d in \$TMPDIR or /tmp)
  --rsync PATH     rsync 3.0 or later (default: rsync in PATH)
  --manifest DIR   print the manifest of DIR and exit (no store, no mount)
  -h, --help       print this text and exit 0
Exit status: 0 the trees are equal; 1 a difference; 2 an error.
EOF
}

# ---- output -------------------------------------------------------------
# MODE is run or manifest. In a run, each line goes to stdout and to LOG.
# With --manifest, stdout holds only the manifest and errors go to stderr.
MODE=run; LOG=""; DONE=0
say() {
  printf '%s\n' "$*"
  if [ -n "$LOG" ]; then printf '%s\n' "$*" >>"$LOG"; fi
}
# finish TEXT CODE: print the last line and exit. Mounts are released first,
# so that the result line stays the last line.
finish() {
  cleanup
  DONE=1
  if [ "$MODE" = manifest ]; then printf '%s\n' "$1" >&2; else say "$1"; fi
  exit "$2"
}
die() { finish "result: error: $*" 2; }
usage_error() {
  printf 'usage: %s --old-bin PATH --new-bin PATH [options] OLD_STORE NEW_STORE (see --help)\n' "$PROG" >&2
  printf 'result: error: %s\n' "$*" >&2
  exit 2
}
# fail TOOL PATH: die with the first line of the stderr of TOOL.
fail() {
  local e="" q
  if [ -n "$ERRF" ] && [ -s "$ERRF" ] && IFS= read -r e <"$ERRF"; then :; fi
  printf -v q '%q' "$2"
  die "$1 failed on $q: $e"
}
# show_tail FILE: print the last lines of a log after a failed step.
show_tail() {
  local t
  if t=$(tail -n 5 -- "$1"); then say "$t"; fi
}

# ---- options ------------------------------------------------------------
OLD_BIN=""; NEW_BIN=""; SNAP=""; CHECK=0; WORK=""; RSYNC=rsync; MDIR=""; OLD=""; NEW=""
ARGS=()
need() { [ "$1" -ge 2 ] || usage_error "option $2 needs a value"; }
while [ $# -gt 0 ]; do
  case $1 in
    --old-bin) need $# "$1"; OLD_BIN=$2; shift 2 ;;
    --new-bin) need $# "$1"; NEW_BIN=$2; shift 2 ;;
    --snapshot) need $# "$1"; SNAP=$2; shift 2 ;;
    --check) CHECK=1; shift ;;
    --work) need $# "$1"; WORK=$2; shift 2 ;;
    --rsync) need $# "$1"; RSYNC=$2; shift 2 ;;
    --manifest) need $# "$1"; MDIR=$2; MODE=manifest; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    --) shift; while [ $# -gt 0 ]; do ARGS+=("$1"); shift; done ;;
    -*) usage_error "unknown option: $1" ;;
    *) ARGS+=("$1"); shift ;;
  esac
done
if [ "$MODE" = manifest ]; then
  [ ${#ARGS[@]} -eq 0 ] || usage_error "--manifest takes no store arguments"
else
  [ -n "$OLD_BIN" ] || usage_error "--old-bin is required"
  [ -n "$NEW_BIN" ] || usage_error "--new-bin is required"
  [ ${#ARGS[@]} -eq 2 ] || usage_error "give OLD_STORE and NEW_STORE"
  case $SNAP in ''|*[!0-9]*) [ -z "$SNAP" ] || usage_error "--snapshot needs a version number: $SNAP" ;; esac
fi
GIVEN_SNAP=$SNAP

# ---- mounts and cleanup -------------------------------------------------
# Each side (old, new) has at most one mount that this run started.
OLD_PID=""; NEW_PID=""; ERRF=""; MTMP=""
side_vars() { # side_vars old|new: set S_BIN, S_STORE, S_MNT, S_LOG, S_PID
  case $1 in
    old) S_BIN=$OLD_BIN; S_STORE=$OLD; S_MNT=$WORK/old-mnt; S_LOG=$WORK/old-mount.log; S_PID=$OLD_PID ;;
    new) S_BIN=$NEW_BIN; S_STORE=$NEW; S_MNT=$WORK/new-mnt; S_LOG=$WORK/new-mount.log; S_PID=$NEW_PID ;;
  esac
}
set_pid() { case $1 in old) OLD_PID=$2 ;; new) NEW_PID=$2 ;; esac; }
# cleanup: unmount what this run mounted and did not unmount. A daemon that
# does not end in 60 s is not killed: a kill can lose the last commit.
cleanup() {
  local side i
  for side in new old; do
    side_vars "$side"
    [ -n "$S_PID" ] || continue
    set_pid "$side" ""
    say "note: unmount $S_MNT (the run did not end cleanly)"
    if ! "$S_BIN" unmount -- "$S_MNT" >>"$S_LOG" 2>&1; then say "note: unmount of $S_MNT failed"; fi
    i=0
    while kill -0 "$S_PID" 2>/dev/null && [ "$i" -lt 120 ]; do sleep 0.5; i=$((i + 1)); done
    if kill -0 "$S_PID" 2>/dev/null; then
      say "note: the daemon (pid $S_PID) of $S_MNT still runs; it was not stopped"
    elif ! wait "$S_PID"; then
      say "note: the daemon of $S_MNT ended with an error"
    fi
  done
  if [ -n "$MTMP" ]; then rm -rf -- "$MTMP"; MTMP=""; fi
}
# The EXIT trap calls on_exit.
# shellcheck disable=SC2317
on_exit() {
  local rc=$1
  set +e
  if [ "$DONE" = 0 ]; then
    DONE=1
    cleanup
    if [ "$rc" != 0 ] && [ "$MODE" = run ]; then say "result: error: the script stopped (status $rc)"; fi
    if [ "$rc" != 0 ] && [ "$MODE" = manifest ]; then printf 'result: error: the script stopped (status %s)\n' "$rc" >&2; fi
  fi
  exit "$rc"
}
trap 'on_exit $?' EXIT
trap 'die "stopped by a signal"' INT TERM

# dev_of PATH: set DEV to the device number of PATH.
dev_of() {
  case $OS in
    Linux) DEV=$(stat -c %d -- "$1" 2>"$ERRF") ;;
    Darwin) DEV=$(stat -f %d -- "$1" 2>"$ERRF") ;;
  esac
}
# live DIR: DIR is a mount point (its device differs from that of its parent).
live() {
  local d
  dev_of "$1" || return 1
  d=$DEV
  dev_of "$1/.." || return 1
  [ "$d" != "$DEV" ]
}
# is_mounted old|new: die unless the mount of that side is live and its daemon runs.
is_mounted() {
  local d
  side_vars "$1"
  [ -n "$S_PID" ] || die "the $1 store is not mounted by this run"
  if ! dev_of "$S_MNT"; then fail stat "$S_MNT"; fi
  d=$DEV
  if ! dev_of "$S_MNT/.."; then fail stat "$S_MNT/.."; fi
  [ "$d" != "$DEV" ] || die "$S_MNT is not a live mount"
  kill -0 "$S_PID" 2>/dev/null || die "the daemon (pid $S_PID) of $S_MNT does not run"
}
# mount_store old|new: mount the store of that side and wait until it is live.
mount_store() {
  local side=$1 pid i rc
  side_vars "$side"
  if [ "$side" = old ]; then set -- --store "$S_STORE" --snapshot "$SNAP"; else set -- --store "$S_STORE"; fi
  say "step: mount the $side store at $S_MNT"
  "$S_BIN" mount "$@" -- "$S_MNT" </dev/null >>"$S_LOG" 2>&1 &
  pid=$!
  set_pid "$side" "$pid"
  i=0
  # A store with flat maps loads its maps at mount: wait up to 600 s.
  while [ "$i" -lt 1200 ]; do
    if ! kill -0 "$pid" 2>/dev/null; then
      set_pid "$side" ""
      rc=0; wait "$pid" || rc=$?
      show_tail "$S_LOG"
      die "the $side mount ended before it was ready (status $rc, see $S_LOG)"
    fi
    if live "$S_MNT"; then return 0; fi
    sleep 0.5
    i=$((i + 1))
  done
  die "the $side store was not mounted after 600 s (see $S_LOG)"
}
# unmount_store old|new: unmount, wait for the daemon, check its status.
unmount_store() {
  local side=$1 i rc
  side_vars "$side"
  say "step: unmount the $side store"
  if ! "$S_BIN" unmount -- "$S_MNT" >>"$S_LOG" 2>&1; then
    show_tail "$S_LOG"
    die "unmount of $S_MNT failed (see $S_LOG)"
  fi
  i=0
  while kill -0 "$S_PID" 2>/dev/null; do
    [ "$i" -lt 240 ] || die "the $side daemon (pid $S_PID) still runs 120 s after the unmount"
    sleep 0.5
    i=$((i + 1))
  done
  set_pid "$side" ""
  rc=0; wait "$S_PID" || rc=$?
  if [ "$rc" != 0 ]; then
    show_tail "$S_LOG"
    die "the $side daemon ended with status $rc (see $S_LOG)"
  fi
}

# ---- tool precheck ------------------------------------------------------
OS=$(uname -s) || die "uname failed"
case $OS in
  Linux) TOOLS="stat find readlink getfattr sha256sum" ;;
  *) die "unsupported system $OS" ;;
esac
for t in $TOOLS sort awk comm cmp; do
  command -v "$t" >/dev/null || die "$t is missing"
done

# ---- manifest -----------------------------------------------------------
# manifest DIR OUTFILE: write the manifest of DIR to OUTFILE (12 fields per
# path, joined by TAB, sorted). Every tool call has its status checked.
manifest() {
  local dir=$1 out=$2 back=$PWD p st rawm uid gid size mtime ino nlink maj min
  local mode t perm sz nl ig tq xf hh pq v
  local list=$out.find raw=$out.raw sorted=$out.sorted
  ERRF=$out.err
  cd -- "$dir" || die "cannot enter $dir"
  if ! find . -print0 >"$list" 2>"$ERRF"; then fail find "$dir"; fi
  exec 3>"$raw"
  while IFS= read -r -d '' p; do
    st=$(stat -c '%f %u %g %s %Y %i %h %t %T' -- "$p" 2>"$ERRF") || fail stat "$p"
    read -r rawm uid gid size mtime ino nlink maj min <<<"$st"
    mode=$((16#$rawm))
    case $((mode & 61440)) in
      32768) t=f ;; 16384) t=d ;; 40960) t=l ;; 4096) t=p ;; 49152) t=s ;; 8192) t=c ;; 24576) t=b ;;
      *) die "unknown file type (mode $rawm) of $p" ;;
    esac
    printf -v perm '%04o' $((mode & 4095))
    case $t in
      f|l) sz=$size ;;
      c|b) sz="$((16#$maj)),$((16#$min))" ;;
      *) sz=- ;;
    esac
    if [ "$t" = d ]; then nl=-; ig=-; else nl=$nlink; if [ "$nlink" -gt 1 ]; then ig=$ino; else ig=-; fi; fi
    tq=-
    if [ "$t" = l ]; then
      v=$(readlink -- "$p" 2>"$ERRF") || fail readlink "$p"
      printf -v tq '%q' "$v"
    fi
    v=$(getfattr -h -d -m - -e hex --absolute-names -- "$p" 2>"$ERRF") || fail getfattr "$p"
    if [ -z "$v" ]; then xf=-; else xattr_field "$p" "$v"; fi
    hh=-
    if [ "$t" = f ]; then
      v=$(sha256sum 2>"$ERRF" <"$p") || fail sha256sum "$p"
      hh=${v%% *}
    fi
    printf -v pq '%q' "$p"
    printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t-\t%s\t%s\t%s\t%s\n' \
      "$pq" "$t" "$perm" "$uid" "$gid" "$sz" "$mtime" "$nl" "$tq" "$xf" "$hh" "$ig" >&3
  done <"$list"
  exec 3>&-
  if ! sort "$raw" >"$sorted" 2>"$ERRF"; then fail sort "$dir"; fi
  # Field 9: the first path (in sort order) of each inode with more than one link.
  if ! awk -F '\t' -v OFS='\t' '{ if ($13 != "-") { if (!($13 in g)) g[$13] = $1; $9 = g[$13] }
      print $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12 }' "$sorted" >"$out" 2>"$ERRF"; then
    fail awk "$dir"
  fi
  rm -f -- "$list" "$raw" "$sorted" "$ERRF"
  cd -- "$back" || die "cannot enter $back"
}
# xattr_field PATH LISTING: set xf from the getfattr listing of PATH: the
# sorted names, then ":" and the SHA-256 of the sorted lines name=hex.
xattr_field() {
  local p=$1 l n v names="" lines="" sn h q
  while IFS= read -r l; do
    case $l in ''|'#'*) continue ;; esac
    case $l in
      *=*) n=${l%%=*}; v=${l#*=}; v=${v#0x} ;;
      *) n=$l; v="" ;;
    esac
    names+="$n"$'\n'
    lines+="$n=$v"$'\n'
  done <<<"$2"
  sn=$(printf '%s' "$names" | sort 2>"$ERRF") || fail sort "$p"
  h=$(printf '%s' "$lines" | sort 2>"$ERRF" | sha256sum 2>>"$ERRF") || fail "sort or sha256sum" "$p"
  xf=""
  while IFS= read -r n; do
    printf -v q '%q' "$n"
    if [ -n "$xf" ]; then xf+=","; fi
    xf+=$q
  done <<<"$sn"
  xf+=":${h%% *}"
}

if [ "$MODE" = manifest ]; then
  [ -d "$MDIR" ] || die "not a folder: $MDIR"
  MDIR=$(cd -- "$MDIR" && pwd -P) || die "cannot enter $MDIR"
  MTMP=$(mktemp -d "${TMPDIR:-/tmp}/migrate-manifest.XXXXXX") || die "mktemp failed"
  manifest "$MDIR" "$MTMP/m"
  cat -- "$MTMP/m" || die "cat failed"
  rm -rf -- "$MTMP"; MTMP=""
  DONE=1
  exit 0
fi

# ---- prechecks (nothing is written before they all pass) ----------------
OLD=${ARGS[0]}; NEW=${ARGS[1]}
OLD_VER=$("$OLD_BIN" --version 2>&1) || die "the old binary does not run: $OLD_BIN"
NEW_VER=$("$NEW_BIN" --version 2>&1) || die "the new binary does not run: $NEW_BIN"
RSYNC_VER=$("$RSYNC" --version 2>&1) || die "rsync does not run: $RSYNC (rsync 3.0 or later is needed)"
RSYNC_VER=${RSYNC_VER%%$'\n'*}
case $RSYNC_VER in
  *"version "[3-9].*|*"version "[1-9][0-9]*) ;;
  *) die "rsync 3.0 or later is needed (the rsync of macOS is not enough): $RSYNC: $RSYNC_VER" ;;
esac
# resolve PATH: set RES to the physical path of PATH; a missing PATH needs
# an existing parent folder.
resolve() {
  local p=$1 base parent
  while [ "${#p}" -gt 1 ] && [ "${p%/}" != "$p" ]; do p=${p%/}; done
  if [ -d "$p" ]; then
    RES=$(cd -- "$p" && pwd -P) || die "cannot enter $p"
    return 0
  fi
  if [ -e "$p" ] || [ -L "$p" ]; then die "not a folder: $p"; fi
  case $p in */*) parent=${p%/*}; base=${p##*/} ;; *) parent=.; base=$p ;; esac
  [ -n "$parent" ] || parent=/
  [ -d "$parent" ] || die "the parent folder of $p does not exist"
  RES=$(cd -- "$parent" && pwd -P) || die "cannot enter $parent"
  RES=${RES%/}/$base
}
# inside A B: A is B or a path below B.
inside() { case "$1/" in "$2"/*) return 0 ;; esac; return 1; }
# empty_dir DIR: DIR has no entries.
empty_dir() {
  local x
  for x in "$1"/* "$1"/.*; do
    case ${x##*/} in .|..) continue ;; esac
    if [ -e "$x" ] || [ -L "$x" ]; then return 1; fi
  done
  return 0
}
[ -d "$OLD" ] || die "OLD_STORE is not a folder: $OLD"
[ -f "$OLD/FORMAT" ] || die "OLD_STORE has no FORMAT file: $OLD"
resolve "$OLD"; OLD=$RES
resolve "$NEW"; NEW=$RES
if inside "$OLD" "$NEW" || inside "$NEW" "$OLD"; then
  die "OLD_STORE and NEW_STORE are the same folder or one is inside the other"
fi
if [ "$CHECK" = 1 ]; then
  [ -f "$NEW/FORMAT" ] || die "NEW_STORE is not a store (no FORMAT file): $NEW"
elif [ -d "$NEW" ]; then
  empty_dir "$NEW" || die "NEW_STORE is not empty: $NEW"
fi
if [ -n "$WORK" ]; then
  resolve "$WORK"; WORK=$RES
  if [ -d "$WORK" ]; then empty_dir "$WORK" || die "the --work folder is not empty: $WORK"; fi
  if inside "$WORK" "$OLD"; then die "the --work folder is inside OLD_STORE: $WORK"; fi
  if inside "$WORK" "$NEW"; then die "the --work folder is inside NEW_STORE: $WORK"; fi
  mkdir -p -- "$WORK" || die "cannot make $WORK"
else
  WORK=$(mktemp -d "${TMPDIR:-/tmp}/migrate-store.XXXXXX") || die "mktemp failed"
  WORK=$(cd -- "$WORK" && pwd -P) || die "cannot enter $WORK"
fi

# ---- the run ------------------------------------------------------------
LOG=$WORK/migrate.log
: >"$LOG"
ERRF=$WORK/tool.err
say "work: $WORK"
say "step: prechecks passed (system $OS)"
say "step: old binary: $OLD_BIN: $OLD_VER"
say "step: new binary: $NEW_BIN: $NEW_VER"
say "step: rsync: $RSYNC: $RSYNC_VER"
mkdir -p -- "$WORK/old-mnt" "$WORK/new-mnt" "$WORK/empty" || die "cannot make the folders in $WORK"

# logical_bytes BIN STORE: set LB to logical_bytes of `BIN --json stats STORE`.
logical_bytes() {
  local js l n=0
  js=$("$1" --json stats -- "$2" 2>>"$LOG") || die "stats of $2 failed (see $LOG)"
  while IFS= read -r l; do
    case $l in
      '  "logical_bytes": '*,) LB=${l#  \"logical_bytes\": }; LB=${LB%,}; n=$((n + 1)) ;;
    esac
  done <<<"$js"
  [ "$n" = 1 ] || die "stats of $2 have $n logical_bytes lines, not 1"
  case $LB in ''|*[!0-9]*) die "stats of $2 have a bad logical_bytes value: $LB" ;; esac
}

if [ -z "$SNAP" ]; then
  say "step: make a snapshot of the old store"
  TS=$(date -u +%Y%m%dT%H%M%SZ) || die "date failed"
  if ! "$OLD_BIN" snapshot create --name "migrate-$TS" -- "$OLD" </dev/null >"$WORK/snapshot.log" 2>&1; then
    show_tail "$WORK/snapshot.log"
    die "snapshot create failed (see $WORK/snapshot.log)"
  fi
  while IFS= read -r l; do
    case $l in "Snapshot "*" created"*) SNAP=${l#Snapshot }; SNAP=${SNAP%% *} ;; esac
  done <"$WORK/snapshot.log"
  case $SNAP in ''|*[!0-9]*) die "no snapshot number in $WORK/snapshot.log" ;; esac
  say "snapshot: $SNAP (made by this run)"
else
  say "snapshot: $SNAP (given with --snapshot)"
fi

say "step: read the stats of the old store"
logical_bytes "$OLD_BIN" "$OLD"; OLD_LB=$LB
mount_store old

if [ "$CHECK" = 0 ]; then
  say "step: make the new store"
  if ! "$NEW_BIN" seed -- "$NEW" "$WORK/empty" </dev/null >"$WORK/seed.log" 2>&1; then
    show_tail "$WORK/seed.log"
    die "seed of the new store failed (see $WORK/seed.log)"
  fi
  mount_store new
  is_mounted old
  is_mounted new
  say "step: copy with rsync -aHAX --numeric-ids"
  if ! "$RSYNC" -aHAX --numeric-ids -- "$WORK/old-mnt/" "$WORK/new-mnt/" </dev/null >"$WORK/rsync.log" 2>&1; then
    show_tail "$WORK/rsync.log"
    die "rsync failed (see $WORK/rsync.log)"
  fi
  # This unmount commits the copy. The compare reads a second mount.
  unmount_store new
fi
mount_store new

# compare: compare the two mounted trees and the logical bytes, print the
# rows and the result, and exit 0 (equal), 1 (a difference) or 2 (an error).
compare() {
  local om=$WORK/old.manifest nm=$WORK/new.manifest c diff=0 k rc lines
  local of od ol oo ofl nf nd nl no nfl
  say "step: manifest of the old tree"
  is_mounted old
  manifest "$WORK/old-mnt" "$om"
  is_mounted old
  say "step: manifest of the new tree"
  is_mounted new
  manifest "$WORK/new-mnt" "$nm"
  is_mounted new
  ERRF=$WORK/tool.err
  unmount_store new
  unmount_store old
  say "step: read the stats of the new store"
  logical_bytes "$NEW_BIN" "$NEW"; NEW_LB=$LB

  c=$(awk -F '\t' '{ n[$2]++ } END { printf "%d %d %d %d %d\n", n["f"], n["d"], n["l"], NR - n["f"] - n["d"] - n["l"], NR }' "$om" 2>"$ERRF") || fail awk "$om"
  read -r of od ol oo ofl <<<"$c"
  c=$(awk -F '\t' '{ n[$2]++ } END { printf "%d %d %d %d %d\n", n["f"], n["d"], n["l"], NR - n["f"] - n["d"] - n["l"], NR }' "$nm" 2>"$ERRF") || fail awk "$nm"
  read -r nf nd nl no nfl <<<"$c"
  row() { # row NAME OLD NEW
    if [ "$2" = "$3" ]; then say "row $1: old=$2 new=$3 equal"; else say "row $1: old=$2 new=$3 DIFFERENT"; diff=1; fi
  }
  row files "$of" "$nf"
  row directories "$od" "$nd"
  row symlinks "$ol" "$nl"
  row other "$oo" "$no"
  if [ -n "$GIVEN_SNAP" ]; then
    say "row logical bytes: not compared (--snapshot: stats of the old store show its live tree)"
  else
    row "logical bytes" "$OLD_LB" "$NEW_LB"
  fi
  rc=0; cmp -s "$om" "$nm" || rc=$?
  case $rc in
    0) say "row manifest: old=$ofl new=$nfl equal" ;;
    1)
      diff=1
      if ! comm -3 "$om" "$nm" 2>"$ERRF" | awk '{ if (substr($0, 1, 1) == "\t") print "new: " substr($0, 2); else print "old: " $0 }' >"$WORK/manifest.diff"; then
        fail "comm or awk" "$WORK/manifest.diff"
      fi
      k=$(awk 'END { print NR }' "$WORK/manifest.diff" 2>"$ERRF") || fail awk "$WORK/manifest.diff"
      say "row manifest: old=$ofl new=$nfl DIFFERENT ($k lines differ, see $WORK/manifest.diff)"
      lines=$(head -n 20 -- "$WORK/manifest.diff" 2>"$ERRF") || fail head "$WORK/manifest.diff"
      say "$lines"
      ;;
    *) fail cmp "$om" ;;
  esac
  if [ "$diff" = 0 ]; then finish "result: equal" 0; else finish "result: DIFFERENT" 1; fi
}
compare
