#!/bin/bash
# The host launcher of the Linux Boost run (Phase 37, BASE-01). It mounts SliceFS
# only inside a named Docker container, never on the host.
#
# usage: boost-docker.sh fetch <version>      put Boost into the data volume; print boost_tar_sha256=<hex>
#        boost-docker.sh run <version>...     run boost.sh in a FUSE container; copy the result files to BOOST_OUT
# env:   BOOST_VOL       the data volume (default slicefs-boost-data); read only in `run`
#        BOOST_WORK_VOL  the work volume for the store (default slicefs-boost-work)
#        BOOST_OUT       the host dir for the result files (required for `run`)
#        BOOST_NAME      the container name of `run` (default slicefs-baseline-boost-<pid>)
#        BOOST_BIN       the slicefs binary in the container (default: build slicefs-cli in
#                        release and use /target/release/slicefs)
#        BOOST_SKIP_TAR, BOOST_SKIP_TREE   1 leaves out that part of the run
#        BOOST_SYNC_SHIM   1 counts the syncs of the daemon (scripts/baseline/syncshim.c)
#        STEP_TIMEOUT    seconds for one step (default 3600)
#        SLICEFS_TARGET_VOL (default slicefs-target), SLICEFS_CARGO_VOL (default slicefs-cargo)
# The exit status of `run` is the exit status of boost.sh.
# Bash 3.2 compatible (the host is macOS).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd); REPO=$(cd "$HERE/../.." && pwd)
IMG=slicefs-fusetest
BOOST_VOL=${BOOST_VOL:-slicefs-boost-data}
BOOST_WORK_VOL=${BOOST_WORK_VOL:-slicefs-boost-work}
BOOST_NAME=${BOOST_NAME:-slicefs-baseline-boost-$$}
MODE=${1:-}; [ $# -gt 0 ] && shift
[ $# -gt 0 ] || { echo "usage: $0 fetch <version> | run <version>..." >&2; exit 2; }
docker build -q -t "$IMG" "$HERE" >/dev/null

case "$MODE" in
  fetch)
    # A stale container of an earlier fetch goes first, by its name.
    name=slicefs-baseline-boost-fetch
    docker rm -f "$name" >/dev/null 2>&1 || true
    docker run --rm --name "$name" -v "$BOOST_VOL":/data -v "$REPO/scripts/macos-mount-test":/mm:ro "$IMG" \
      bash -c 'bash /mm/fetch-boost.sh /data "$1" && echo "boost_tar_sha256=$(sha256sum /data/boost_$1.tar | cut -d" " -f1)"' _ "$1" </dev/null
    ;;
  run)
    : "${BOOST_OUT:?BOOST_OUT is required for run}"
    mkdir -p "$BOOST_OUT"; BOOST_OUT=$(cd "$BOOST_OUT" && pwd)
    skip_tar=; [ "${BOOST_SKIP_TAR:-0}" = 1 ] && skip_tar=1
    skip_tree=; [ "${BOOST_SKIP_TREE:-0}" = 1 ] && skip_tree=1
    shim=; [ "${BOOST_SYNC_SHIM:-0}" = 1 ] && shim=1
    # These are the options of RUN in run.sh, plus the data volume (read only), the
    # work volume and the result folder; change both together.
    DOPT=(--device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined
      -v "$REPO":/src:ro -v "${SLICEFS_TARGET_VOL:-slicefs-target}":/target -v "${SLICEFS_CARGO_VOL:-slicefs-cargo}":/usr/local/cargo/registry
      -v "$HERE":/dk:ro -v "$BOOST_VOL":/data:ro -v "$BOOST_WORK_VOL":/work -v "$BOOST_OUT":/out
      -e CARGO_TARGET_DIR=/target -e CARGO_INCREMENTAL -e CARGO_BUILD_JOBS)
    # The syncshim source is mounted only when the shim is on.
    [ -z "$shim" ] || DOPT=(${DOPT[@]+"${DOPT[@]}"} -v "$REPO/scripts/baseline":/p37:ro)
    docker rm -f "$BOOST_NAME" >/dev/null 2>&1 || true
    # A stop of this script kills the container, by its name.
    trap 'docker kill "$BOOST_NAME" >/dev/null 2>&1 || true; exit 143' INT TERM
    # The first mount waits until the container is 45 s old (see run.sh). The sync
    # shim goes only to the daemon: boost.sh reads SYNC_SHIM.
    INNER='
      bin=$1; shift
      if [ "$bin" = BUILD ]; then
        cargo build -q --release --locked -p slicefs-cli || exit 1
        bin=/target/release/slicefs
      fi
      if [ "${BOOST_SYNC_SHIM:-}" = 1 ]; then
        gcc -O2 -shared -fPIC -o /tmp/syncshim.so /p37/syncshim.c -ldl || exit 1
        export SYNC_SHIM=/tmp/syncshim.so
      fi
      { case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac; }
      echo "# load before: $(cat /proc/loadavg)"
      BOOST_DIR=/data WORK=/work /dk/boost.sh "$bin" "$@"; rc=$?
      echo "# load after: $(cat /proc/loadavg)"
      for f in perf.csv dedup.csv metrics.txt top.log mount.log mount.err syncs.log; do
        if [ -f /work/bt-linux/$f ] && ! cp /work/bt-linux/$f /out/; then echo "copy of $f to /out failed"; [ $rc -ne 0 ] || rc=3; fi
      done
      exit $rc'
    rc=0
    docker run --rm --name "$BOOST_NAME" ${DOPT[@]+"${DOPT[@]}"} \
      -e "SKIP_TAR=$skip_tar" -e "SKIP_TREE=$skip_tree" -e "STEP_TIMEOUT=${STEP_TIMEOUT:-3600}" -e "BOOST_SYNC_SHIM=$shim" \
      "$IMG" unshare -m --propagation private bash -c "$INNER" _ "${BOOST_BIN:-BUILD}" "$@" </dev/null &
    wait $! || rc=$?
    exit $rc
    ;;
  *) echo "usage: $0 fetch <version> | run <version>..." >&2; exit 2 ;;
esac
