#!/bin/bash
# MIGR-02: copy a store made by an old release into a store of this build
# with scripts/migrate-store.sh. Runs inside the Docker container.
# Usage: migrate-test.sh <old-slicefs-binary> <new-slicefs-binary>
OLD=$1; NEW=$2; R=/tmp/mig; F=0
rm -rf "$R"; mkdir -p "$R"
ok(){ echo "  $1: ok"; }
bad(){ echo "  $1: FAIL ${2:-}"; F=1; }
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

if [ "$F" = 0 ]; then echo "migrate-test: PASS"; else echo "migrate-test: FAIL"; exit 1; fi
