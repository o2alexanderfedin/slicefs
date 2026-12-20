#!/bin/bash
# The FSKit check of `slicefs report` on a live mount (Phase 58, RPT-01,
# RPT-02, PD-05): mount a seeded store with --backend fskit, run
# `slicefs report <store>`, and check that it lists the mount (`mounts: 1`,
# `mount.1.recorded: yes`, `mount.1.backend: fskit`, `fuse.library: fuse-t`,
# `fuse.fskit: available`) and has no private data: no value with a `/`, not
# the run folder, not the mount point name, not the seeded file name. Then
# unmount, wait for the daemon to exit, and check `mounts: 0`.
#
# usage: report-check.sh
# env:   SLICEFS   slicefs binary (default: target/release/slicefs)
#        WORK      work dir (default: a new temp dir)
# Each run makes a new run folder rpt-<pid>-<random> with a new mount point
# name in it. Every wait has a bound. The last line is
# `RESULT report-check: PASS` or `RESULT report-check: FAIL`.
B=${SLICEFS:-target/release/slicefs}
. "$(dirname "$0")/../docker-linux-test/seed-flow.sh"
# The mount and the report use the branch main of the seed flow.
export SLICEFS_BRANCH=main
[ -n "$WORK" ] && mkdir -p "$WORK"
BASE=$(cd "${WORK:-$(mktemp -d)}" && pwd -P)
W=$BASE/rpt-$$-$RANDOM$RANDOM
MPN=mnt-$RANDOM$RANDOM
mkdir -p "$W/seed" "$W/$MPN" || { echo "RESULT report-check: FAIL"; exit 1; }
echo "run dir: $W"
echo "private data" > "$W/seed/secret-name-fskit.txt"

fail() { echo "  FAIL: $*"; echo "RESULT report-check: FAIL"; exit 1; }

MP=
cleanup() {
  # Only the daemon that this script started.
  if [ -n "$MP" ] && kill -0 "$MP" 2>/dev/null; then
    "$B" unmount "$W/$MPN" >/dev/null 2>&1
    for i in $(seq 1 20); do kill -0 "$MP" 2>/dev/null || return; sleep 0.5; done
    kill -9 "$MP" 2>/dev/null
  fi
}
trap cleanup EXIT

# limited <secs> <out> <cmd...>: run with a time limit; returns the exit code
# (124 on a time out).
limited() {
  local t=$1 out=$2 s=$(date +%s); shift 2
  "$@" >"$out" 2>&1 & local p=$!
  while kill -0 $p 2>/dev/null; do
    if [ $(( $(date +%s) - s )) -ge "$t" ]; then kill -9 $p 2>/dev/null; wait $p 2>/dev/null; return 124; fi
    sleep 0.2
  done
  wait $p
}

# mount(8) shows the path without the /private prefix.
mounted() { mount | grep -q "${W#/private}/$MPN "; }

# check_private <file>: no value with a `/`, and no private text.
check_private() {
  local f=$1
  grep -E '^[a-z0-9_.]+: .*/' "$f" && fail "a value with a / in the report"
  for c in "$W" "${W#/private}" "$MPN" "secret-name-fskit" "$(basename "$W")"; do
    grep -qF -- "$c" "$f" && fail "the report has the private text $c"
  done
  return 0
}

# need <file> <line>: the report has the line.
need() { grep -qx -- "$2" "$1" || { cat "$1"; fail "no line '$2'"; }; }

limited 120 "$W/seed.log" seed_flow "$B" "$W/store" "$W/seed" base main || { cat "$W/seed.log"; fail "seed"; }

"$B" mount --store "$W/store" --backend fskit "$W/$MPN" </dev/null >"$W/mount.log" 2>&1 &
MP=$!
up=0
for i in $(seq 1 150); do
  mounted && { up=1; break; }
  kill -0 "$MP" 2>/dev/null || break
  sleep 0.2
done
[ $up = 1 ] || { tail -20 "$W/mount.log"; fail "no mount in 30 s"; }
echo "  mounted"

limited 60 "$W/report1.txt" "$B" report "$W/store"; rc=$?
echo "  report with the mount: rc=$rc"
cat "$W/report1.txt"
[ $rc = 0 ] || fail "report rc=$rc"
for l in "mounts: 1" "mounts.scope: locked-only" "mount.1.recorded: yes" "mount.1.backend: fskit" "fuse.library: fuse-t" "fuse.fskit: available"; do
  need "$W/report1.txt" "$l"
done
check_private "$W/report1.txt"

limited 60 "$W/unmount.log" "$B" unmount "$W/$MPN"; rc=$?
echo "  unmount: rc=$rc"
[ $rc = 0 ] || { cat "$W/unmount.log"; fail "unmount rc=$rc"; }
gone=0
for i in $(seq 1 300); do
  kill -0 "$MP" 2>/dev/null || { gone=1; break; }
  sleep 0.2
done
[ $gone = 1 ] || fail "the daemon did not exit in 60 s"
MP=

limited 60 "$W/report2.txt" "$B" report "$W/store"; rc=$?
echo "  report after the unmount: rc=$rc"
[ $rc = 0 ] || { cat "$W/report2.txt"; fail "report rc=$rc"; }
need "$W/report2.txt" "mounts: 0"
check_private "$W/report2.txt"
echo "RESULT report-check: PASS"
