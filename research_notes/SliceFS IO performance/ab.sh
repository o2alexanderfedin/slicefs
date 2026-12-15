#!/bin/bash
# ab.sh: pools on (default) vs --pools false. New writes 128k/1M (separate sources), dup 1M, cold read 1M.
set -u
ROUNDS=${ROUNDS:-3}; MIB=256
cd /src && cargo build -q --release -p slicefs-cli 2>&1 | grep -E '^error' -A5 | head; B=/target/release/slicefs
R=/work; M=/tmp/mnt; mkdir -p $R $M; rm -rf $R/*
head -c ${MIB}M /dev/urandom > $R/randA; head -c ${MIB}M /dev/urandom > $R/randB
(tar cf - /usr/lib /usr/share /usr/include 2>/dev/null; cat /usr/bin/* 2>/dev/null) | head -c $((2*MIB))M > $R/t; head -c ${MIB}M $R/t > $R/textA; tail -c ${MIB}M $R/t > $R/textB; rm $R/t
drop() { sync; echo 3 > /proc/sys/vm/drop_caches; }
now() { date +%s.%N; }
cpu() { awk '{print $14+$15}' /proc/$1/stat; }
rate() { awk -v a=$1 -v b=$2 -v m=$MIB 'BEGIN{printf "%.1f", m/(b-a)}'; }
for round in $(seq $ROUNDS); do
  for corpus in rand text; do
    ORD=(on off); [ $((round % 2)) = 0 ] && ORD=(off on)
    for cfg in "${ORD[@]}"; do
      G=(); [ $cfg = off ] && G=(--pools false)
      rm -rf $R/store; $B store create $R/store >/dev/null 2>&1
      $B "${G[@]}" mount --store $R/store $M </dev/null >/tmp/m.log 2>&1 & P=$!
      for i in $(seq 60); do mountpoint -q $M && break; sleep 0.5; done
      mountpoint -q $M || { echo "mount failed $cfg"; tail -3 /tmp/m.log; continue; }
      line="ROW r=$round corpus=$corpus cfg=$cfg"
      step() { drop; local c0 c1 a b; c0=$(cpu $P); a=$(now); dd if=$2 of=$3 bs=$4 conv=fsync status=none; b=$(now); c1=$(cpu $P)
        line="$line $1=$(rate $a $b) cpu_$1=$(awk -v c=$((c1-c0)) -v m=$MIB 'BEGIN{printf "%.1f", c*10/m}')"; }
      step new128k $R/${corpus}A $M/a 128k
      step new1M $R/${corpus}B $M/b 1M
      step dup1M $R/${corpus}A $M/d 1M
      drop; c0=$(cpu $P); a=$(now); dd if=$M/a of=/dev/null bs=1M status=none; b=$(now); c1=$(cpu $P)
      line="$line read1M=$(rate $a $b) cpu_read1M=$(awk -v c=$((c1-c0)) -v m=$MIB 'BEGIN{printf "%.1f", c*10/m}')"
      cmp -s $M/a $R/${corpus}A || line="$line CONTENT_MISMATCH"
      line="$line hwm=$(awk '/^VmHWM/{print int($2/1024)}' /proc/$P/status)"
      timeout 60 $B unmount $M >/dev/null 2>&1 || fusermount -u $M
      for i in $(seq 60); do kill -0 $P 2>/dev/null || break; sleep 0.5; done
      echo "$line $(grep -m1 -o 'pools: .*' /tmp/m.log | tr ' ' '_')"
    done
  done
done
echo done
