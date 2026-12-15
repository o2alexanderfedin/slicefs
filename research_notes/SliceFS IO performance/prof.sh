#!/bin/bash
# prof.sh <binary>: direct disk vs SliceFS, one writer, 512 MiB; perf profile of the daemon.
set -u
B=$1; R=/work; M=/tmp/mnt; MIB=${MIB:-512}; OUT=/out
apt-get update -qq >/dev/null 2>&1; apt-get install -y -qq linux-perf >/dev/null 2>&1
mkdir -p $R $M $OUT; rm -rf $R/*
head -c ${MIB}M /dev/urandom > $R/src
drop() { sync; echo 3 > /proc/sys/vm/drop_caches 2>/dev/null; }
t() { local a b; a=$(date +%s.%N); "$@"; b=$(date +%s.%N); awk -v a=$a -v b=$b -v m=$MIB 'BEGIN{printf "%.2fs %.1f MiB/s\n", b-a, m/(b-a)}'; }
echo "nproc $(nproc) load $(cat /proc/loadavg)"
for bs in 128k 1M; do
  drop; echo -n "direct write bs=$bs: "; t dd if=$R/src of=$R/direct bs=$bs conv=fsync status=none
  drop; echo -n "direct read  bs=$bs: "; t dd if=$R/direct of=/dev/null bs=$bs status=none
done
$B store create $R/store >/dev/null 2>&1 || $B store create --store $R/store >/dev/null 2>&1 || { echo store create failed; $B store create --help | head; }
$B mount --store $R/store $M </dev/null >$OUT/mount.log 2>&1 &
P=$!; for i in $(seq 60); do mountpoint -q $M && break; sleep 0.5; done
mountpoint -q $M || { echo mount failed; tail $OUT/mount.log; exit 1; }
for bs in 128k 1M; do
  drop; echo -n "slicefs write bs=$bs: "
  perf record -F 999 -g --call-graph dwarf,16384 -p $P -o $OUT/w-$bs.data 2>/dev/null & PP=$!
  sleep 0.5; t dd if=$R/src of=$M/f-$bs bs=$bs conv=fsync status=none
  kill -INT $PP; wait $PP
  drop; echo -n "slicefs read  bs=$bs: "
  perf record -F 999 -g --call-graph dwarf,16384 -p $P -o $OUT/r-$bs.data 2>/dev/null & PP=$!
  sleep 0.5; t dd if=$M/f-$bs of=/dev/null bs=$bs status=none
  kill -INT $PP; wait $PP
done
# Same file again: the dedup path.
drop; echo -n "slicefs write dup bs=1M: "; t dd if=$R/src of=$M/dup bs=1M conv=fsync status=none
grep -c 'write: ENTRY' $OUT/mount.log | sed 's/^/write requests traced: /'
timeout 60 $B unmount $M >/dev/null 2>&1 || fusermount -u $M
for i in $(seq 60); do kill -0 $P 2>/dev/null || break; sleep 0.5; done
grep -m3 'steps:\|pool:' $OUT/mount.log
for f in $OUT/*.data; do
  perf report -i $f --no-children --sort dso,symbol --stdio 2>/dev/null | grep -v '^#' | grep '%' | head -40 > ${f%.data}.flat.txt
  perf report -i $f --children --sort symbol --stdio -g none 2>/dev/null | grep -v '^#' | grep '%' | head -60 > ${f%.data}.cum.txt
done
echo done
