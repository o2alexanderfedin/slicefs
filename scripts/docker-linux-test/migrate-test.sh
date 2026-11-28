#!/bin/bash
# MIGR-02: copy a store made by an old release into a store of this build
# with scripts/migrate-store.sh. Runs inside the Docker container.
# Usage: migrate-test.sh <old-slicefs-binary> <new-slicefs-binary>
OLD=$1; NEW=$2; R=/tmp/mig; F=0
rm -rf "$R"; mkdir -p "$R"
ok(){ echo "  $1: ok"; }
bad(){ echo "  $1: FAIL ${2:-}"; F=1; }
check(){ local n=$1 d=$2; shift 2; if "$@"; then ok "$n"; else bad "$n" "$d"; fi; }
step(){ local n=$1 t=$2; shift 2
  if timeout -s KILL "$t" "$@" >"$R/step.out" 2>&1; then ok "$n"; else bad "$n" "($(head -c 300 "$R/step.out"))"; fi; }
mnt(){ # mnt <binary> <store> <mount point>: mount read-write in the background
  local b=$1 s=$2 m=$3 i; mkdir -p "$m"
  "$b" mount --store "$s" "$m" </dev/null >>"$R/mount.log" 2>&1 & MP=$!
  for i in $(seq 1 60); do
    mountpoint -q "$m" && return 0
    kill -0 "$MP" 2>/dev/null || break
    sleep 0.5
  done
  echo "  NOT MOUNTED: $m (try $i)"; tail -n 5 "$R/mount.log"; F=1; return 1; }
umnt(){ # umnt <binary> <mount point>: unmount and wait for the daemon to exit
  local b=$1 m=$2 i
  timeout -s KILL 30 "$b" unmount "$m" >>"$R/mount.log" 2>&1 || bad "unmount $m"
  for i in $(seq 1 120); do kill -0 "$MP" 2>/dev/null || { wait "$MP" || bad "daemon-status $m"; return; }; sleep 0.5; done
  bad "daemon-exit $m" "(after 60 s)"; return 1; }

V=$("$OLD" --version) || bad "old --version"; echo "old: $V"
V=$("$NEW" --version) || bad "new --version"; echo "new: $V"

# A store of the old format, filled through a mount of the old binary.
mkdir -p "$R/empty"
step old-seed 120 "$OLD" seed "$R/old" "$R/empty"
if mnt "$OLD" "$R/old" "$R/old-mnt"; then
  M=$R/old-mnt
  # The inner shell expands $1 itself, so the single quotes are right.
  # shellcheck disable=SC2016
  step tree 60 bash -c '
    M=$1
    printf "hello\n" >"$M/a.txt" && head -c 70000 /dev/urandom >"$M/b.bin" && : >"$M/empty" &&
    mkdir "$M/dir" && printf "inner\n" >"$M/dir/c.txt" &&
    printf "linked\n" >"$M/h1" && ln "$M/h1" "$M/h2" &&
    ln -s a.txt "$M/sym" && setfattr -n user.k -v v1 "$M/a.txt"' _ "$M"
  umnt "$OLD" "$M"
fi
[ ! -e "$R/old/mount.lock" ] || bad "old mount.lock" "(still there after the unmount)"
FMT=$(head -n 1 "$R/old/FORMAT")
echo "format: $FMT"
case "$FMT" in "slicefs-store 7"*) ok format-7 ;; *) bad format-7 "($FMT)" ;; esac

# run_script <name> <args...>: run migrate-store.sh, print its output, keep
# its exit code in RC and its output file in OUT.
run_script(){ local n=$1; shift; OUT=$R/$n.out
  timeout -s KILL 1200 bash /src/scripts/migrate-store.sh "$@" >"$OUT" 2>&1; RC=$?
  cat "$OUT"; echo "  ($n: exit $RC)"; }
# last_is <name> <line>: the last line of OUT is <line>.
last_is(){ local l; l=$(tail -n 1 "$OUT")
  if [ "$l" = "$2" ]; then ok "$1"; else bad "$1" "(last line: $l)"; fi; }

# The default run: snapshot, read-only mount, seed, copy, commit, compare.
run_script w1 --old-bin "$OLD" --new-bin "$NEW" --work "$R/w1" "$R/old" "$R/new"
check default-exit-0 "($RC)" [ "$RC" = 0 ]
last_is default-equal "result: equal"
SNAPN=$(sed -n 's/^snapshot: \([0-9][0-9]*\) (made by this run)$/\1/p' "$OUT")
check "snapshot-line ($SNAPN)" "" [ -n "$SNAPN" ]
check files-not-empty "" grep -q '^row files: old=[1-9]' "$OUT"
FMT=$(head -n 1 "$R/new/FORMAT")
echo "format: $FMT"
case "$FMT" in "slicefs-store 8"*) ok format-8 ;; *) bad format-8 "($FMT)" ;; esac

# A missing tool: --manifest with no getfattr in PATH exits 2.
mkdir -p "$R/plain" "$R/nogf"; echo a >"$R/plain/a"; echo b >"$R/plain/b"
for f in /usr/bin/* /usr/sbin/*; do
  n=${f##*/}
  [ "$n" = getfattr ] || [ -e "$R/nogf/$n" ] || ln -s "$f" "$R/nogf/$n"
done
PATH=$R/nogf /bin/bash /src/scripts/migrate-store.sh --manifest "$R/plain" >"$R/nogf.out" 2>"$R/nogf.err"; RC=$?
cat "$R/nogf.err"
check no-getfattr-exit-2 "($RC)" [ "$RC" = 2 ]
check no-getfattr-line "" grep -q '^result: error: .*getfattr' "$R/nogf.err"

if [ "$F" = 0 ]; then echo "migrate-test: PASS"; else echo "migrate-test: FAIL"; exit 1; fi
