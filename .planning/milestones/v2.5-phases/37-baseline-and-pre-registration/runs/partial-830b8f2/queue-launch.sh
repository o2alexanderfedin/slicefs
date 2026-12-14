#!/usr/bin/env bash
# Plan 37-08 Task 2: the queue of the other ten cells, one after the other.
# Start again after a break: finished runs are skipped by run-all.sh.
cd "$(git -C "$(dirname "$0")" rev-parse --show-toplevel)" || exit 1
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"
R=.planning/phases/37-baseline-and-pre-registration/runs
echo "queue pid=$$ started $(date -u +%FT%TZ)"
for c in chunk-linux index1m-macos index1m-linux index10m-macos index10m-linux crash-linux boost-linux tests-linux coverage-linux tests-macos; do
  e=$(sed -n "s/^cell=$c .*est_s=\([0-9]*\)\$/\1/p" $R/queue.txt)
  T=$((2*e+3600))
  S=$(date -u +%FT%TZ)
  OUT=$R SRC=../slicefs-p37-src HOST_WORK=../slicefs-p37-work BOOST_DIR=../slicefs-p37-boost C0_FILE=$R/c0.txt TIMEOUTS_FILE=$R/timeouts.txt BOOST_WORKLOAD_FILE=$R/boost-workload.txt timeout $T bash ../slicefs-p37-src/scripts/baseline/run-all.sh --only $c --accept-loaded </dev/null
  rc=$?
  echo "cell=$c start=$S end=$(date -u +%FT%TZ) rc=$rc" >> $R/queue.log
done
echo "queue done $(date -u +%FT%TZ)"
