#!/bin/bash
# Drop the page cache of the whole Docker VM (Phase 37, BASE-01 cold runs).
# One privileged container with no volume and no bind mount writes 3 to
# /proc/sys/vm/drop_caches. The drop is VM wide, so nothing else may run in
# Docker at the same time (hoststate.sh counts such containers).
# The container is named slicefs-baseline-drop. A stale one is removed by name.
# Prints `drop=ok` and exits 0, or exits 1.
set -u
docker rm -f slicefs-baseline-drop > /dev/null 2>&1 < /dev/null || true
if docker run --rm --privileged --name slicefs-baseline-drop slicefs-fusetest \
     sh -c 'sync; echo 3 > /proc/sys/vm/drop_caches' < /dev/null; then
  echo "drop=ok"
  exit 0
fi
echo "drop=failed" >&2
exit 1
