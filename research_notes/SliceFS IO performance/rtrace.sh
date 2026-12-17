#!/bin/bash
set -u
apt-get update -qq >/dev/null 2>&1; apt-get install -y -qq linux-perf >/dev/null 2>&1
B=/target/release/slicefs; R=/work; M=/tmp/mnt; mkdir -p $R $M /out; rm -rf $R/*
head -c 256M /dev/urandom > $R/src
drop() { sync; echo 3 > /proc/sys/vm/drop_caches; }
$B store create $R/store >/dev/null 2>&1
XP_CTX=1 $B mount --store $R/store $M </dev/null >/tmp/m.log 2>&1 & P=$!
for i in $(seq 60); do mountpoint -q $M && break; sleep 0.5; done
dd if=$R/src of=$M/f bs=1M conv=fsync status=none
echo "read_ahead_kb: $(cat /sys/class/bdi/0:*/read_ahead_kb 2>/dev/null | tr '\n' ' ')"
true
drop
perf record -F 1999 -g --call-graph dwarf,16384 -p $P -o /tmp/r.data 2>/dev/null & PP=$!
sleep 0.5; a=$(date +%s.%N); dd if=$M/f of=/dev/null bs=1M status=none; b=$(date +%s.%N)
kill -INT $PP; wait $PP
awk -v a=$a -v b=$b 'BEGIN{printf "cold read 256 MiB: %.1f MiB/s\n", 256/(b-a)}'
echo "READ requests: $(grep -c 'read: ENTRY' /tmp/m.log)"
echo "READ sizes:"; grep -o 'read: ENTRY.*size=[0-9]*' /tmp/m.log | grep -o 'size=[0-9]*' | sort | uniq -c | sort -rn | head -5
timeout 60 $B unmount $M >/dev/null 2>&1 || fusermount -u $M
for i in $(seq 60); do kill -0 $P 2>/dev/null || break; sleep 0.5; done
grep -o 'max_queue_wait_ms=[0-9]*\|queue_max=[0-9]*' /tmp/m.log | head -3
perf report -i /tmp/r.data --no-children --sort symbol --stdio -g none 2>/dev/null | grep -v '^#' | grep '%' | head -30
echo ===CUM
perf report -i /tmp/r.data --children --sort symbol --stdio -g none 2>/dev/null | grep -v '^#' | grep '%' | grep -E 'slicefs::|storage|chunk_store|blake3|ZSTD|fuser|pread|memcpy|copy' | head -40
