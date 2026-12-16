#!/bin/bash
# The format-11 fixture of v2.6.0 read through the Linux kernel by this build
# (Phase 52, FMT-01), inside the container only.
# Usage: fixture-v11.sh <slicefs-binary>
# The fixture is crates/slicefs/tests/fixtures/store-v11/ (FIXTURE_V11_DIR sets
# another dir). Its README and MAKE.md give the rule: each later release reads
# this store, and nobody makes it again.
# 1. The store dirs of the fixture are copied to a temp dir (an open writes into
#    the store, and /src is read-only), the empty dirs that git drops are made,
#    and `sha256sum -c` of the copy against SHA256SUMS must pass.
# 2. For each `ref` line of MANIFEST, the copy is mounted read-only: a tag with
#    --root NAME, a branch with --read-only --branch NAME. Then:
#    a. `sha256sum -c` over each regular file of the block `entries NAME`;
#    b. the full listing of the mount (paths, sha256, sizes, modes, symlinks,
#       dirs) equals the block, byte for byte;
#    c. a write of a new file is refused;
#    d. unmount, and the daemon exits in 10 s.
# Each failed check prints a line that ends in ": FAIL" and names the ref; the
# exit code is then 1. SLICEFS_WORKERS (for example 4) adds --workers.
B=$1; R=/tmp/fixture-v11; FX=${FIXTURE_V11_DIR:-/src/crates/slicefs/tests/fixtures/store-v11}
L=/dk/fixture-list.py; F=0; MP=
# On each exit (also after a failed step), stop a daemon that still runs and
# remove its mount.
trap '[ -n "$MP" ] && kill -9 $MP 2>/dev/null; umount -l $R/mnt 2>/dev/null' EXIT
step(){ local n=$1 t=$2; shift 2
  if timeout -s KILL $t "$@" >/dev/null 2>&1; then echo "  $n: ok"; else echo "  $n: FAIL"; F=1; fi; }

echo "== fixture-v11: $FX"
# The lister's own checks first: MANIFEST is the contract, and the Rust test
# store_v11_fixture.rs must encode paths the same way.
if python3 -I $L selftest >/dev/null; then echo "  lister: ok"; else echo "  lister: FAIL"; F=1; fi
rm -rf $R; mkdir -p $R/store $R/mnt
for d in pack snap name branch gc lease moved; do
  [ -d "$FX/$d" ] && cp -R "$FX/$d" $R/store/
done
for d in pack snap name lease gc branch moved temp; do mkdir -p $R/store/$d; done
if (cd $R/store && sha256sum -c --strict --quiet "$FX/SHA256SUMS"); then echo "  sums: ok"; else echo "  sums: FAIL"; F=1; fi

# A mapfile, not `while read` in a pipeline: F must not be set in a subshell.
mapfile -t REFS < <(python3 -I $L refs "$FX/MANIFEST")
[ ${#REFS[@]} -gt 0 ] || { echo "  refs: FAIL"; exit 1; }
W=(); [ -n "${SLICEFS_WORKERS:-}" ] && W=(--workers "$SLICEFS_WORKERS")

for line in "${REFS[@]}"; do
  read -r NAME KIND _ <<< "$line"
  case $KIND in
    tag) O=(--root "$NAME") ;;
    branch) O=(--read-only --branch "$NAME") ;;
    *) echo "  $NAME kind $KIND: FAIL"; F=1; continue ;;
  esac
  $B mount --store $R/store "${O[@]}" "${W[@]}" $R/mnt </dev/null >>$R/mount.log 2>&1 &
  MP=$!
  # Each mountpoint is bounded: a hung daemon blocks its stat (exit 137).
  for i in $(seq 1 20); do
    timeout -s KILL 10 mountpoint -q $R/mnt; MS=$?
    [ $MS -eq 0 ] || [ $MS -eq 137 ] && break; sleep 0.5
  done
  if [ $MS -ne 0 ]; then
    echo "  $NAME mount: FAIL"; [ $MS -eq 137 ] && echo "    mountpoint hung 10 s"
    tail -5 $R/mount.log | sed 's/^/    /'; F=1
    # A slow daemon must not mount late on the mount point of the next ref.
    kill -9 $MP 2>/dev/null; umount -l $R/mnt 2>/dev/null; MP=; continue
  fi

  # a. sha256sum -c over the regular files of the block.
  python3 -I $L section "$FX/MANIFEST" "$NAME" > $R/$NAME.want
  python3 -I $L sums "$FX/MANIFEST" "$NAME" > $R/$NAME.sums
  # NREG: the regular files of the block, counted by awk on MANIFEST itself,
  # not by the lister, so a sums file with lines lost or added fails.
  NREG=$(awk -F'  ' -v n="$NAME" '$0 == "entries " n {b=1; next} $0 == "" {b=0}
    b && $4 ~ /^100/ {c++} END {print c+0}' "$FX/MANIFEST"); NSUM=$(wc -l < $R/$NAME.sums)
  if [ "$NSUM" -gt 0 ] && [ "$NSUM" -eq "$NREG" ] &&
     timeout -s KILL 60 bash -c 'cd "$1" && sha256sum -c --strict --quiet "$2"' _ $R/mnt $R/$NAME.sums; then
    echo "  $NAME sha256sum: ok"
  else echo "  $NAME sha256sum: FAIL"; echo "    $NSUM sums lines, $NREG regular files"; F=1; fi

  # b. The full listing of the mount equals the block.
  if timeout -s KILL 60 python3 -I $L list $R/mnt > $R/$NAME.got && [ -s $R/$NAME.want ] &&
     cmp -s $R/$NAME.want $R/$NAME.got; then
    echo "  $NAME listing: ok"
  else echo "  $NAME listing: FAIL"; diff $R/$NAME.want $R/$NAME.got | head -10 | sed 's/^/    /'; F=1; fi

  # c. A write is refused. Exit 137 is a write that hung until the kill.
  P=$R/mnt/fixture-v11-probe
  timeout -s KILL 10 sh -c "echo x > $P" 2>/dev/null; RC=$?
  if [ $RC -ne 0 ] && [ $RC -ne 137 ] && ! timeout -s KILL 10 test -e $P; then
    echo "  $NAME read-only: ok"
  else echo "  $NAME read-only: FAIL"; echo "    write exit $RC"; F=1; fi

  # d. Unmount; the daemon must exit in 10 s.
  step "$NAME unmount" 15 $B unmount $R/mnt
  for i in $(seq 20); do kill -0 $MP 2>/dev/null || break; sleep .5; done
  if kill -0 $MP 2>/dev/null; then echo "  $NAME daemon-exit: FAIL"; F=1; kill -9 $MP; fi
  umount -l $R/mnt 2>/dev/null
  MP=
done
exit $F
