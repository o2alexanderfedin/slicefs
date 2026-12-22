# lib-linux.sh: shell helpers of the Linux benchmarks that run in the test
# container (scripts/bench/vs-direct/linux-in.sh and
# scripts/bench/orbstack-images/images-in.sh). Source it; it runs nothing.
# Needs: B (the slicefs binary). The helpers that start a daemon keep its pid
# in P and its mount point in M. Every wait has a bound. A process is stopped
# only through the pid that the script started.

drop() { sync; echo 3 > /proc/sys/vm/drop_caches; }
ticks() { awk '{print $14+$15}' /proc/$1/stat; }
load1() { cut -d' ' -f1 /proc/loadavg; }
hwm() { awk '/^VmHWM/{print int($2/1024)}' /proc/$1/status 2>/dev/null || echo -; }
reset_hwm() { echo 5 > /proc/$1/clear_refs 2>/dev/null; }
kib() { du -sk "$1" | cut -f1; }

# mount_with <mnt> <slicefs args ...>: start "$B <args>" in the background
# (the args end with the mount point), pid in P; wait at most 60 s for the mount.
mount_with() {
  M=$1; shift; mkdir -p "$M"
  $B "$@" </dev/null >/tmp/mount.log 2>&1 & P=$!
  for _ in $(seq 120); do mountpoint -q "$M" && return 0; kill -0 $P 2>/dev/null || break; sleep 0.5; done
  mountpoint -q "$M" || { tail -3 /tmp/mount.log; return 1; }
}
# unmount_at: unmount M, wait at most 60 s for P; else kill -9 P. Sets USEC.
unmount_at() {
  local t
  t=$( { TIMEFORMAT='%3R'; time { timeout 60 $B unmount "$M" >/dev/null 2>&1 || fusermount -u "$M" 2>/dev/null; }; } 2>&1 )
  for _ in $(seq 120); do kill -0 $P 2>/dev/null || break; sleep 0.5; done
  USEC=$t
  if kill -0 $P 2>/dev/null; then kill -9 $P 2>/dev/null; wait $P 2>/dev/null; P=; return 1; fi
  wait $P 2>/dev/null; P=; return 0
}

# timed <cmd ...>: run under the time keyword; sets SEC and CCPU (client
# user + sys seconds, children included).
timed() {
  local t
  t=$( { TIMEFORMAT='%3R %3U %3S'; time "$@" >/dev/null 2>/tmp/timed.err; } 2>&1 ) || { cat /tmp/timed.err; return 1; }
  set -- $t
  SEC=$1; CCPU=$(awk -v u=$2 -v s=$3 'BEGIN{printf "%.3f", u+s}')
}

# Tracers, attached to the daemon P. trace_on <strace|perf> <name>; trace_off.
SP=
trace_on() {
  case $1 in
    strace) strace -f -c -w -o "/tmp/st.$2" -p "$P" 2>/tmp/st.err & SP=$! ;;
    perf) perf record -q -F 499 --call-graph dwarf,16384 -p "$P" -o "/tmp/pf.$2" 2>/tmp/pf.err & SP=$! ;;
  esac
  sleep 2
}
trace_off() {
  kill -INT $SP 2>/dev/null
  for _ in $(seq 240); do kill -0 $SP 2>/dev/null || break; sleep 0.25; done
  kill -0 $SP 2>/dev/null && kill -9 $SP 2>/dev/null
  wait $SP 2>/dev/null; SP=
}
# fold: perf stacks to "root;...;leaf count" lines.
fold() {
  perf script -i "$1" -F ip,sym --no-inline 2>/dev/null | awk '
    /^[^ \t]/ || /^$/ { if (n) { s=f[n]; for (i=n-1;i>=1;i--) s=s";"f[i]; c[s]++ } n=0; next }
    { sub(/^[ \t]+[0-9a-f]+ /, ""); sub(/\+0x[0-9a-f]+$/, ""); if ($0 == "") $0="[unknown]"; f[++n]=$0 }
    END { if (n) { s=f[n]; for (i=n-1;i>=1;i--) s=s";"f[i]; c[s]++ } for (k in c) print k, c[k] }'
}
