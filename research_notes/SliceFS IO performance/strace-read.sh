#!/bin/bash
# strace-read.sh: the syscalls of the daemon over a cold read of MIB MiB
# (default 256), for random and text data (plan 54-07, io-performance.md 8.2).
# It runs only through the privileged bench mode of run.sh (drop_caches and
# strace -p need it); that mode builds the release binary of SLICEFS_SRC and
# waits until the container is 45 s old, so this script does not wait again:
#   OUT=<dir> scripts/docker-linux-test/run.sh cold-read "research_notes/SliceFS IO performance/strace-read.sh" /out/<file>
# Env: B = the binary (default /target/release/slicefs), MIB (default 256),
# COMMIT = the commit that was built (printed only).
# For each corpus: a new store, mount, copy the file in (conv=fsync), unmount,
# mount again (a new daemon, cold), drop the page cache, attach
# `strace -f -c` to the daemon (all its threads), read the file with dd bs=1M,
# stop strace, unmount. One SYSCALLS line per corpus; other = every syscall
# not named on the line. Everything is appended to the OUT file.
set -u
OUTF=${1:?usage: strace-read.sh <out file>}
B=${B:-/target/release/slicefs}; MIB=${MIB:-256}
R=/work; M=/tmp/mnt

drop() { sync; echo 3 > /proc/sys/vm/drop_caches; }

mount_store() { # $1 = store, extra args = command prefix (for the fallback)
  local st=$1; shift
  "$@" $B mount --store "$st" $M </dev/null >/tmp/m.log 2>&1 & P=$!
  for _ in $(seq 120); do mountpoint -q $M && return 0; kill -0 $P 2>/dev/null || break; sleep 0.5; done
  mountpoint -q $M || { echo "FAIL=mount"; tail -5 /tmp/m.log; return 1; }
}

unmount_store() {
  timeout 60 $B unmount $M >/dev/null 2>&1 || fusermount -u $M 2>/dev/null
  for _ in $(seq 120); do kill -0 $P 2>/dev/null || break; sleep 0.5; done
  kill -0 $P 2>/dev/null && { echo "FAIL=daemon_exit"; return 1; }
  wait $P 2>/dev/null; return 0
}

# All threads of $1 have a tracer (bounded: 20 s).
attached() {
  local t
  for _ in $(seq 80); do
    t=1
    for s in /proc/$1/task/*/status; do
      awk '/^TracerPid:/{exit ($2 == 0)}' "$s" 2>/dev/null || { t=0; break; }
    done
    [ $t = 1 ] && return 0
    sleep 0.25
  done
  return 1
}

# calls of one syscall in a strace -c table (0 if absent).
calls() { awk -v n="$2" '$NF == n && $4 ~ /^[0-9]+$/ {print $4; f=1} END {if (!f) print 0}' "$1"; }
# the sum of the calls of every syscall row (the total line is not used).
total() { awk '$4 ~ /^[0-9]+$/ && $NF != "total" && $NF != "syscall" {s += $4} END {print s + 0}' "$1"; }

per() { awk -v c="$1" -v m="$MIB" 'BEGIN {printf "%.1f", c / m}'; }

report() { # $1 = corpus, $2 = strace table, $3 = note
  local t p w r f o
  echo "--- strace -f -c, corpus=$1 ($3)"
  cat "$2"
  t=$(total "$2"); p=$(calls "$2" pread64); w=$(calls "$2" writev); r=$(calls "$2" read); f=$(calls "$2" futex)
  o=$((t - p - w - r - f))
  echo "SYSCALLS corpus=$1 mib=$MIB total=$t per_MiB=$(per $t) pread64_per_MiB=$(per $p) writev_per_MiB=$(per $w) read_per_MiB=$(per $r) futex_per_MiB=$(per $f) other_per_MiB=$(per $o)"
}

# Subtract table $2 from table $1 (calls per syscall, floor 0), in strace -c column order.
subtract() {
  awk 'NR == FNR { if ($4 ~ /^[0-9]+$/ && $NF != "total") base[$NF] = $4; next }
       $4 ~ /^[0-9]+$/ && $NF != "total" && $NF != "syscall" { c = $4 - base[$NF]; if (c < 0) c = 0;
         printf "%6s %11s %11s %9d %9s %s\n", "-", "-", "-", c, "", $NF }' "$2" "$1"
}

one_corpus() { # $1 = corpus name, $2 = source file
  local c=$1 src=$2 want got SP
  rm -rf $R/store; $B store create $R/store >/dev/null 2>&1 || { echo "FAIL=store_create"; return 1; }
  mount_store $R/store || return 1
  dd if="$src" of=$M/f bs=1M conv=fsync status=none || { echo "FAIL=write"; unmount_store; return 1; }
  unmount_store || return 1
  want=$(sha256sum < "$src" | cut -d' ' -f1)

  mount_store $R/store || return 1
  drop || { echo "FAIL=drop_caches"; unmount_store; return 1; }
  strace -f -c -o /tmp/st.$c -p $P 2>/tmp/st.err & SP=$!
  attached $P || { echo "FAIL=strace_attach"; cat /tmp/st.err; kill -INT $SP; unmount_store; return 1; }
  got=$(dd if=$M/f bs=1M status=none | sha256sum | cut -d' ' -f1)
  kill -INT $SP
  for _ in $(seq 120); do kill -0 $SP 2>/dev/null || break; sleep 0.25; done
  kill -0 $SP 2>/dev/null && { echo "FAIL=strace_stop"; kill -KILL $SP; }
  wait $SP 2>/dev/null
  unmount_store || return 1
  [ "$got" = "$want" ] && echo "content $c: ok" || echo "content $c: MISMATCH"

  if [ "$(calls /tmp/st.$c pread64)" = 0 ]; then
    # The attach missed the worker threads: trace a whole mount-read-unmount
    # cycle from the start, and subtract a mount-unmount cycle with no read.
    echo "pread64=0 after attach: fallback, whole cycle under strace minus a cycle with no read"
    drop; mount_store $R/store strace -f -c -o /tmp/stf.$c || return 1
    drop; dd if=$M/f of=/dev/null bs=1M status=none; unmount_store || return 1
    mount_store $R/store strace -f -c -o /tmp/st0.$c || return 1
    unmount_store || return 1
    subtract /tmp/stf.$c /tmp/st0.$c > /tmp/st.$c
    report $c /tmp/st.$c "fallback: whole cycle minus a cycle with no read"
  else
    report $c /tmp/st.$c "attached to the running daemon, all threads"
  fi
}

main() {
  echo "== strace-read.sh commit=${COMMIT:-unknown} mib=$MIB kernel=$(uname -r) nproc=$(nproc)"
  apt-get update -qq >/dev/null 2>&1; apt-get install -y -qq strace >/dev/null 2>&1
  command -v strace >/dev/null || { echo "FAIL=strace_install"; return 1; }
  echo "$(strace -V | head -1)"
  [ -x "$B" ] || { echo "FAIL=no_binary $B"; return 1; }
  echo 3 > /proc/sys/vm/drop_caches 2>/dev/null || { echo "FAIL=drop_caches"; return 1; }
  mkdir -p $R $M; rm -rf $R/*
  head -c ${MIB}M /dev/urandom > $R/rand
  (tar cf - /usr/lib /usr/share /usr/include 2>/dev/null; cat /usr/bin/* 2>/dev/null) | head -c ${MIB}M > $R/text
  echo "load before: $(cat /proc/loadavg)"
  local rc=0
  for c in rand text; do one_corpus $c $R/$c || rc=1; done
  echo "load after: $(cat /proc/loadavg)"
  rm -rf $R/*
  return $rc
}

main 2>&1 | tee -a "$OUTF"
exit "${PIPESTATUS[0]}"
