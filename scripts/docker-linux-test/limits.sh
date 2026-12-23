#!/bin/bash
# The limits of the owner on the real mount (Phase 41, plan 41-27, INT-07): the peak RSS of the
# daemon while it writes a store through a FUSE mount, and the time to open that store.
# Linux numbers only: the work runs in Docker (OrbStack), never on the macOS host.
#
#   limits.sh dir|versitygw     measure one backend; write target/limits/<name>.result
#   limits.sh verdict           check every limit; exit 0 PASS, 1 a limit failed, 2 an input is missing
#   limits.sh verdict --self-test   run the verdict on built-in inputs; it must be able to fail
#
# Steps of a measurement (in one container; versitygw has a second container for the emulator):
#   1. build the release slicefs (and, for versitygw, with --features s3, and slicefs-store)
#   2. make a store (store create, with LIMITS_PROFILE and LIMITS_HASH when they are set), seed
#      the tag base and clone the branch main, which the mounts use (SLICEFS_BRANCH)
#   3. mount it, write LIMITS_GIB GiB of distinct seeded data as LIMITS_FILES files through the
#      mount, LIMITS_WRITERS files at the same time, check the file count, unmount
#   4. drop the page cache of every file of the store, then time `slicefs mount` from the start of
#      the command to a ready mount point and one read of a file (open_s); the same again with the
#      page cache warm (open_warm_s)
# VmHWM of the daemon is read after the write, during the unmount (the last commit uploads the packs)
# and after the open. The last line is
#   LIMITS backend=<b> profile=<p> writers=<w> store_gib=<g> open_s=<t> write_peak_rss_mib=<m>
#          open_peak_rss_mib=<o> files=<n> open_warm_s=<t> write_s=<s> page_cache=<dropped|kept> hash=<h>
# (one line), or "LIMITS FAILED step=<name>: <reason>" with exit 1. The line goes to
# target/limits/<backend>[-<profile>][-<hash>][-f<files>][-g<gib>].result (a "/" of the profile becomes "-";
# the hash is in the name when it is not blake3-256, the files when not 1000, the GiB when not 10).
#
# Env: LIMITS_GIB      GiB to write (default 10)
#      LIMITS_PROFILE  chunk profile MIN/AVG/MAX with K or M, for example 1M/4M/16M (default: the default profile)
#      LIMITS_HASH     hash of the store: blake3-256 (default) or sha256
#      LIMITS_WRITERS  files written at the same time (default 1)
#      LIMITS_FILES    number of files (default 1000)
#      LIMITS_TRACE    1: print a trace of the daemon memory (VmRSS, RssAnon, RssFile) and its biggest mappings at the peak
#      LIMITS_TIMEOUT  seconds for the whole run (default 3000; also the limit of the write)
#      SLICEFS_TARGET_VOL the cargo target volume (default slicefs-target), SLICEFS_CARGO_VOL the registry volume
#      CARGO_BUILD_JOBS passed to cargo when set
# The script removes the containers, the network and the data volumes that it made, by name.
set -uo pipefail
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd); REPO=$(cd "$HERE/../.." && pwd)
. "$HERE/seed-flow.sh"

# ---- The verdict ---------------------------------------------------------------------------
OPEN_LIMIT_S=10
RSS_LIMIT_MIB=512

# field <line> <name>: the value of name=value in a result line.
field() { tr ' ' '\n' <<<"$1" | sed -n "s/^$2=//p" | head -n 1; }

# below <value> <limit>: true when value < limit (decimals allowed).
below() { awk -v v="$1" -v l="$2" 'BEGIN { exit !(v + 0 < l + 0) }'; }

# verdict <limits dir> <two-machine dir>: print one line per check; exit 0, 1 or 2.
verdict() {
  local ld=$1 td=$2 missing=0 failed=0 first="" f line name backend profile writers gib want_w want_gib
  local remedy lim v tag
  # name | writers wanted ("" = any) | what it is
  local inputs=("dir||" "versitygw||" "dir-1M-4M-16M|8|" "dir-1M-4M-16M-f8|8|" "versitygw-1M-4M-16M-sha256-f8|8|")
  for f in "${inputs[@]}"; do
    name=${f%%|*}; want_w=$(cut -d'|' -f2 <<<"$f")
    if [ ! -s "$ld/$name.result" ]; then echo "LIMITS missing input: $ld/$name.result" >&2; missing=1; continue; fi
    line=$(tail -n 1 "$ld/$name.result")
    case "$line" in "LIMITS backend="*) ;; *) echo "LIMITS bad input: $ld/$name.result: $line" >&2; missing=1; continue ;; esac
    backend=$(field "$line" backend); profile=$(field "$line" profile); writers=$(field "$line" writers); gib=$(field "$line" store_gib)
    want_gib=${LIMITS_WANT_GIB:-10}
    if [ "$gib" != "$want_gib" ] || { [ -n "$want_w" ] && [ "$writers" != "$want_w" ]; }; then
      echo "LIMITS bad input: $ld/$name.result has store_gib=$gib writers=$writers (wanted store_gib=$want_gib${want_w:+ writers=$want_w})" >&2
      missing=1; continue
    fi
    tag="$backend ($profile, $writers writers, $(field "$line" files) files$(h=$(field "$line" hash); [ -z "$h" ] || [ "$h" = blake3-256 ] || echo ", $h"))"
    for lim in open_s write_peak_rss_mib open_peak_rss_mib; do
      v=$(field "$line" "$lim")
      if [ -z "$v" ]; then echo "LIMITS bad input: $ld/$name.result has no $lim" >&2; missing=1; continue; fi
      if [ "$lim" = open_s ]; then
        if below "$v" "$OPEN_LIMIT_S"; then echo "open $tag $v s < $OPEN_LIMIT_S s PASS"
        else echo "open $tag $v s >= $OPEN_LIMIT_S s FAIL"; failed=1
          [ -n "$first" ] || first="open time on $backend ($profile): needs a local index cache"; fi
      else
        if below "$v" "$RSS_LIMIT_MIB"; then echo "${lim%_mib} $tag $v MiB < $RSS_LIMIT_MIB MiB PASS"
        else echo "${lim%_mib} $tag $v MiB >= $RSS_LIMIT_MIB MiB FAIL"; failed=1
          [ -n "$first" ] || first="peak RSS ($lim) on $backend ($profile): needs a memory bound"; fi
      fi
    done
  done
  for name in versitygw-boost rustfs-boost; do
    if [ ! -s "$td/$name.result" ]; then echo "LIMITS missing input: $td/$name.result" >&2; missing=1; continue; fi
    line=$(tail -n 1 "$td/$name.result")
    case "$line" in "TWO ok "*) ;; *) echo "LIMITS bad input: $td/$name.result: $line" >&2; missing=1; continue ;; esac
    for lim in m1_peak_rss_mib m2_peak_rss_mib; do
      v=$(field "$line" "$lim")
      if [ -z "$v" ]; then echo "LIMITS bad input: $td/$name.result has no $lim" >&2; missing=1; continue; fi
      if below "$v" "$RSS_LIMIT_MIB"; then echo "peak RSS boost ${name%-boost} $lim $v MiB < $RSS_LIMIT_MIB MiB PASS"
      else echo "peak RSS boost ${name%-boost} $lim $v MiB >= $RSS_LIMIT_MIB MiB FAIL"; failed=1
        [ -n "$first" ] || first="peak RSS ($lim) on ${name%-boost} (Boost tree): needs a memory bound"; fi
    done
  done
  if [ $missing -ne 0 ]; then echo "LIMITS VERDICT NOT KNOWN: an input is missing or bad"; return 2; fi
  if [ $failed -ne 0 ]; then echo "LIMITS VERDICT FAIL: $first"; return 1; fi
  echo "LIMITS VERDICT PASS"
}

# The verdict on built-in inputs: it must pass, fail on an open time, fail on a peak RSS (each with its remedy),
# and stop with 2 on a missing file.
verdict_self_test() {
  local d rc out
  d=$(mktemp -d); trap 'rm -rf "$d"' RETURN
  mkdir -p "$d/l" "$d/t"
  mk() { # mk <dir> <name> <line>
    printf '%s\n' "$3" >"$1/$2.result"; }
  good() {
    mk "$d/l" dir "LIMITS backend=dir profile=default writers=1 store_gib=10 open_s=4.20 write_peak_rss_mib=130 open_peak_rss_mib=27 files=1000"
    mk "$d/l" versitygw "LIMITS backend=versitygw profile=default writers=1 store_gib=10 open_s=5.10 write_peak_rss_mib=200 open_peak_rss_mib=40 files=1000"
    mk "$d/l" dir-1M-4M-16M "LIMITS backend=dir profile=1M/4M/16M writers=8 store_gib=10 open_s=0.30 write_peak_rss_mib=400 open_peak_rss_mib=20 files=1000"
    mk "$d/l" dir-1M-4M-16M-f8 "LIMITS backend=dir profile=1M/4M/16M writers=8 store_gib=10 open_s=0.30 write_peak_rss_mib=480 open_peak_rss_mib=20 files=8"
    mk "$d/l" versitygw-1M-4M-16M-sha256-f8 "LIMITS backend=versitygw profile=1M/4M/16M writers=8 store_gib=10 open_s=0.90 write_peak_rss_mib=470 open_peak_rss_mib=30 files=8 hash=sha256"
    mk "$d/t" versitygw-boost "TWO ok server=versitygw tree=boost hash=x remount_s=0.71 follow_s=1.5 packs_before=2 packs_after=29 m1_peak_rss_mib=149 m2_peak_rss_mib=54"
    mk "$d/t" rustfs-boost "TWO ok server=rustfs tree=boost hash=x remount_s=1.28 follow_s=1.6 packs_before=2 packs_after=28 m1_peak_rss_mib=146 m2_peak_rss_mib=55"
  }
  good
  out=$(verdict "$d/l" "$d/t" 2>&1); rc=$?
  [ $rc -eq 0 ] && [ "$(tail -n 1 <<<"$out")" = "LIMITS VERDICT PASS" ] || { echo "self-test: good inputs gave rc=$rc: $out" >&2; return 1; }
  # an open time of 12 s fails with the cache remedy
  mk "$d/l" versitygw "LIMITS backend=versitygw profile=default writers=1 store_gib=10 open_s=12.00 write_peak_rss_mib=200 open_peak_rss_mib=40 files=1000"
  out=$(verdict "$d/l" "$d/t" 2>&1); rc=$?
  [ $rc -eq 1 ] && grep -q '^LIMITS VERDICT FAIL: open time on versitygw (default): needs a local index cache$' <<<"$out" || { echo "self-test: slow open gave rc=$rc: $out" >&2; return 1; }
  # the limit is strict: exactly 512 MiB fails
  good; mk "$d/l" dir-1M-4M-16M "LIMITS backend=dir profile=1M/4M/16M writers=8 store_gib=10 open_s=0.30 write_peak_rss_mib=512 open_peak_rss_mib=20 files=1000"
  out=$(verdict "$d/l" "$d/t" 2>&1); rc=$?
  [ $rc -eq 1 ] && grep -q 'needs a memory bound$' <<<"$out" || { echo "self-test: 512 MiB gave rc=$rc: $out" >&2; return 1; }
  # a peak RSS of the two-machine run fails too
  good; mk "$d/t" rustfs-boost "TWO ok server=rustfs tree=boost hash=x remount_s=1 follow_s=1 packs_before=2 packs_after=3 m1_peak_rss_mib=700 m2_peak_rss_mib=55"
  out=$(verdict "$d/l" "$d/t" 2>&1); rc=$?
  [ $rc -eq 1 ] && grep -q '^LIMITS VERDICT FAIL: peak RSS (m1_peak_rss_mib) on rustfs (Boost tree): needs a memory bound$' <<<"$out" || { echo "self-test: boost rss gave rc=$rc: $out" >&2; return 1; }
  # a missing file is not a pass
  good; rm "$d/t/rustfs-boost.result"
  out=$(verdict "$d/l" "$d/t" 2>&1); rc=$?
  [ $rc -eq 2 ] || { echo "self-test: a missing file gave rc=$rc: $out" >&2; return 1; }
  # a result with the wrong store size or writer count is not a pass
  good; mk "$d/l" dir "LIMITS backend=dir profile=default writers=1 store_gib=1 open_s=0.10 write_peak_rss_mib=30 open_peak_rss_mib=20 files=1000"
  out=$(verdict "$d/l" "$d/t" 2>&1); rc=$?
  [ $rc -eq 2 ] || { echo "self-test: a 1 GiB result gave rc=$rc: $out" >&2; return 1; }
  good; mk "$d/l" dir-1M-4M-16M "LIMITS backend=dir profile=1M/4M/16M writers=1 store_gib=10 open_s=0.30 write_peak_rss_mib=100 open_peak_rss_mib=20 files=1000"
  out=$(verdict "$d/l" "$d/t" 2>&1); rc=$?
  [ $rc -eq 2 ] || { echo "self-test: a 1 writer 16 MiB result gave rc=$rc: $out" >&2; return 1; }
  # a failed run (its FAILED line) is not a pass
  good; mk "$d/l" versitygw "LIMITS FAILED step=write: no space"
  out=$(verdict "$d/l" "$d/t" 2>&1); rc=$?
  [ $rc -eq 2 ] || { echo "self-test: a FAILED line gave rc=$rc: $out" >&2; return 1; }
  echo "LIMITS self-test ok"
}

if [ "${1:-}" = verdict ]; then
  if [ "${2:-}" = --self-test ]; then verdict_self_test; exit $?; fi
  verdict "${LIMITS_DIR:-$REPO/target/limits}" "${TWO_MACHINE_DIR:-$REPO/target/two-machine}"; exit $?
fi

# ---- Inside the container ----------------------------------------------------------------------
# Set by the driver: B (slicefs), STORE_TOOL, BACKEND, RUN_ID, S3_ENDPOINT, LIMITS_* (see above).
MNT=/mnt/sf
MP=
PEAK_KB=0

gfail() { echo "LIMITS FAILED step=$1: $2"; return 1; }

# The chunk profile in KiB for --chunk-profile: 1M/4M/16M becomes 1024/4096/16384.
profile_kib() {
  local out="" p n
  IFS=/ read -r -a parts <<<"$1"
  [ ${#parts[@]} -eq 3 ] || return 1
  for p in "${parts[@]}"; do
    case "$p" in
      *M) n=$(( ${p%M} * 1024 )) ;;
      *K) n=${p%K} ;;
      *) return 1 ;;
    esac
    out="$out${out:+/}$n"
  done
  echo "$out"
}

# trace_start <log>: with LIMITS_TRACE=1, write one line a second about the daemon (VmRSS, RssAnon, RssFile,
# threads), and keep the biggest mappings of the moment of the highest RSS. For a look at the cause of a peak.
TRACER=
trace_start() {
  [ "${LIMITS_TRACE:-0}" = 1 ] || return 0
  (
    top=0; logged=0; last=-5
    while kill -0 "$MP" 2>/dev/null; do
      st=$(cat "/proc/$MP/status" 2>/dev/null) || break
      rss=$(awk '/^VmRSS:/{print int($2/1024)}' <<<"$st")
      hwm=$(awk '/^VmHWM:/{print int($2/1024)}' <<<"$st")
      now=$(date +%s.%N)
      if [ "${hwm:-0}" -ge $((logged + 8)) ] || awk -v n="$now" -v l="$last" 'BEGIN { exit !(n - l >= 5) }'; then
        echo "t=$(awk -v n="$now" 'BEGIN { printf "%.1f", n % 10000 }') rss=$rss hwm=$hwm anon=$(awk '/^RssAnon:/{print int($2/1024)}' <<<"$st") file=$(awk '/^RssFile:/{print int($2/1024)}' <<<"$st") threads=$(awk '/^Threads:/{print $2}' <<<"$st") wr=$(find "$MNT/files" -type f 2>/dev/null | wc -l)" >>"$1"
        logged=$hwm; last=$now
      fi
      if [ "${rss:-0}" -gt "$top" ]; then
        top=$rss
        awk '/^[0-9a-f]+-[0-9a-f]+ /{name=$6; range=$1} /^Rss:/{print $2, range, name}' "/proc/$MP/smaps" 2>/dev/null | sort -rn | head -n 24 >"$1.maps"
      fi
      sleep 0.02
    done
  ) &
  TRACER=$!
}
trace_stop() {
  [ -n "$TRACER" ] || return 0
  kill "$TRACER" 2>/dev/null; wait "$TRACER" 2>/dev/null; TRACER=
  echo "--- trace of $1 (a line at each rise of the peak by 8 MiB, and every 5 s; then the biggest mappings at the highest RSS, KiB)"
  cat "$1" 2>/dev/null; cat "$1.maps" 2>/dev/null
}

# hwm_note: keep the largest VmHWM (KiB) of the daemon.
hwm_note() {
  local kb
  kb=$(awk '/^VmHWM:/{print $2}' "/proc/$MP/status" 2>/dev/null) || true
  [ -n "$kb" ] && [ "$kb" -gt "$PEAK_KB" ] && PEAK_KB=$kb
  return 0
}

# gen <seed> <bytes>: repeatable data that does not compress.
gen() { head -c "$2" <(openssl enc -aes-256-ctr -pass "pass:$1" -pbkdf2 -nosalt </dev/zero 2>/dev/null); }

# mount_ready <log> [args]: start the daemon, wait for the mount point. MOUNT_MS is the time from the start.
mount_ready() {
  local log=$1 i t0; shift
  mkdir -p "$MNT"
  PEAK_KB=0
  t0=$(date +%s%N)
  "$B" "${G[@]}" mount --store "$STORE" --gc-interval 0 "$@" "$MNT" </dev/null >"$log" 2>&1 &
  MP=$!
  for i in $(seq 1 6000); do
    if mountpoint -q "$MNT"; then MOUNT_T0=$t0; return 0; fi
    kill -0 "$MP" 2>/dev/null || break
    sleep 0.01
  done
  gfail mount "no mount point ($*): $(tail -n 5 "$log" | tr '\n' ' ')"
}

# unmount_wait: unmount, wait for the daemon (it commits first), read VmHWM on each look.
unmount_wait() {
  local i
  hwm_note
  if ! timeout -s KILL 60 "$B" "${G[@]}" unmount "$MNT" >/dev/null 2>&1; then
    fusermount -u "$MNT" 2>/dev/null || { gfail unmount "unmount of $MNT failed"; return 1; }
  fi
  for i in $(seq 1 1800); do kill -0 "$MP" 2>/dev/null || break; hwm_note; sleep 0.5; done
  if kill -0 "$MP" 2>/dev/null; then kill -9 "$MP" 2>/dev/null || true; gfail unmount "the daemon did not exit in 15 min"; return 1; fi
  wait "$MP" || { MP=; gfail unmount "the daemon ended with an error status"; return 1; }
  MP=
  for i in $(seq 1 60); do mountpoint -q "$MNT" || return 0; sleep 0.5; done
  gfail unmount "the mount point stays"
}

guest_cleanup() {
  if [ -n "$MP" ]; then kill -9 "$MP" 2>/dev/null || true; fi
  umount -l "$MNT" 2>/dev/null || true
}

# One file of the write: write-one <index>.
write_one() {
  local i=$1 d
  d="$MNT/files/d$((i / 100))"
  mkdir -p "$d"
  gen "limits-$i" "$FILE_BYTES" | dd of="$d/f$i.bin" bs=1M iflag=fullblock status=none
}

# drop_cache: advise the kernel to drop the cached pages of every file under the given folders.
drop_cache() {
  local dir
  sync
  for dir in "$@"; do
    [ -d "$dir" ] || continue
    find "$dir" -type f -exec dd if={} iflag=nocache count=0 status=none \; 2>/dev/null
  done
}

# cached_kib <folders>: pages of those files still in the page cache, in KiB (fincore).
cached_kib() {
  local dir total=0 n
  for dir in "$@"; do
    [ -d "$dir" ] || continue
    n=$(find "$dir" -type f -print0 | xargs -0 -r fincore -b -n -o RES 2>/dev/null | awk '{s += $1} END {print int(s / 1024)}')
    total=$((total + ${n:-0}))
  done
  echo "$total"
}

guest() {
  trap guest_cleanup EXIT
  local gib=${LIMITS_GIB:-10} files=${LIMITS_FILES:-1000} writers=${LIMITS_WRITERS:-1} prof=${LIMITS_PROFILE:-default}
  local hash=${LIMITS_HASH:-blake3-256}
  local seedargs=() i t0 wr_s write_kb open_s open_warm_s open_kb cached cache_state=kept want n kib
  G=()
  case "$BACKEND" in
    dir) STORE=/data/store; STORE_DIRS=(/data) ;;
    versitygw)
      STORE="s3://limits/$RUN_ID"
      G=(--s3-endpoint "$S3_ENDPOINT" --s3-path-style --s3-allow-http --local-dir /local)
      STORE_DIRS=(/s3data /local)
      for i in $(seq 1 60); do curl -s -o /dev/null --max-time 2 "$S3_ENDPOINT/" && break; sleep 1; done
      curl -s -o /dev/null --max-time 2 "$S3_ENDPOINT/" || { gfail setup "the emulator is not reached"; return 1; }
      "$STORE_TOOL" --store "$STORE" --endpoint "$S3_ENDPOINT" --path-style --allow-http make-bucket >/tmp/make-bucket.log 2>&1 \
        || { gfail setup "make-bucket: $(tail -n 3 /tmp/make-bucket.log | head -c 300 | tr '\n' ' ')"; return 1; }
      ;;
    *) gfail setup "unknown backend $BACKEND"; return 1 ;;
  esac
  if [ "$prof" != default ]; then
    kib=$(profile_kib "$prof") || { gfail setup "bad LIMITS_PROFILE $prof"; return 1; }
    seedargs=(--chunk-profile "$kib")
  fi
  [ "$hash" = blake3-256 ] || seedargs+=(--hash "$hash")
  FILE_BYTES=$(( gib * 1073741824 / files ))
  export FILE_BYTES MNT B
  rm -rf /tmp/seed; mkdir -p /tmp/seed; echo seed-file >/tmp/seed/seed.txt
  # The chunk profile and the hash are store settings: they go to store create.
  sl() { "$B" "${G[@]}" "$@"; }
  export SLICEFS_BRANCH=main
  seed_flow sl "$STORE" /tmp/seed base main ${seedargs[@]+"${seedargs[@]}"} >/tmp/seed.log 2>&1 || { gfail seed "$(tail -n 3 /tmp/seed.log | tr '\n' ' ')"; return 1; }

  # The write.
  mount_ready /tmp/write-mount.log || return 1
  rm -f /tmp/trace.log /tmp/trace.log.maps; trace_start /tmp/trace.log
  mkdir -p "$MNT/files"
  t0=$SECONDS
  export -f gen write_one
  if ! seq 0 $((files - 1)) | timeout -s KILL "${LIMITS_TIMEOUT:-3000}" xargs -P "$writers" -I{} bash -c 'write_one {}'; then
    hwm_note; gfail write "a write failed or timed out; VmHWM $((PEAK_KB / 1024)) MiB; $(tail -n 3 /tmp/write-mount.log | tr '\n' ' ')"; return 1
  fi
  wr_s=$((SECONDS - t0))
  n=$(find "$MNT/files" -type f | wc -l)
  [ "$n" -eq "$files" ] || { gfail write "$n files on the mount, wanted $files"; return 1; }
  hwm_note
  unmount_wait || return 1
  trace_stop /tmp/trace.log
  write_kb=$PEAK_KB

  # The open, cold: no cached page of the store.
  drop_cache "${STORE_DIRS[@]}"
  cached=$(cached_kib "${STORE_DIRS[@]}")
  if [ "$cached" -lt 65536 ]; then cache_state=dropped; fi
  mount_ready /tmp/open-mount.log || return 1
  head -c 4096 "$MNT/files/d0/f0.bin" >/dev/null || { gfail open "read of the first file"; return 1; }
  open_s=$(awk -v a="$MOUNT_T0" -v b="$(date +%s%N)" 'BEGIN { printf "%.2f", (b - a) / 1e9 }')
  hwm_note; open_kb=$PEAK_KB
  want=$(gen limits-0 "$FILE_BYTES" | sha256sum | cut -d' ' -f1)
  [ "$(sha256sum <"$MNT/files/d0/f0.bin" | cut -d' ' -f1)" = "$want" ] || { gfail open "file 0 reads back wrong"; return 1; }
  want=$(gen "limits-$((files - 1))" "$FILE_BYTES" | sha256sum | cut -d' ' -f1)
  [ "$(sha256sum <"$MNT/files/d$(((files - 1) / 100))/f$((files - 1)).bin" | cut -d' ' -f1)" = "$want" ] || { gfail open "the last file reads back wrong"; return 1; }
  unmount_wait || return 1

  # The open, warm: the pages of the last open are cached.
  mount_ready /tmp/warm-mount.log || return 1
  head -c 4096 "$MNT/files/d0/f0.bin" >/dev/null || { gfail open "read of the first file (warm)"; return 1; }
  open_warm_s=$(awk -v a="$MOUNT_T0" -v b="$(date +%s%N)" 'BEGIN { printf "%.2f", (b - a) / 1e9 }')
  unmount_wait || return 1

  echo "LIMITS backend=$BACKEND profile=$([ "$prof" = default ] && echo default || echo "$prof") writers=$writers store_gib=$gib open_s=$open_s write_peak_rss_mib=$((write_kb / 1024)) open_peak_rss_mib=$((open_kb / 1024)) files=$files open_warm_s=$open_warm_s write_s=$wr_s page_cache=$cache_state hash=$hash"
}

case "${1:-}" in guest) shift; guest "$@"; exit $? ;; write-one) shift; write_one "$@"; exit $? ;; esac

# ---- On the host --------------------------------------------------------------------------------
BACKEND=${1:-}
case "$BACKEND" in dir|versitygw) ;; *) sed -n '2,8p' "${BASH_SOURCE[0]}" >&2; exit 2 ;; esac
GIB=${LIMITS_GIB:-10}; FILES=${LIMITS_FILES:-1000}; WRITERS=${LIMITS_WRITERS:-1}; PROF=${LIMITS_PROFILE:-default}
case "$GIB$FILES$WRITERS" in *[!0-9]*|"") echo "LIMITS_GIB, LIMITS_FILES and LIMITS_WRITERS must be whole numbers" >&2; exit 2 ;; esac
NAME=$BACKEND
[ "$PROF" = default ] || NAME=$NAME-$(tr '/' '-' <<<"$PROF")
HASH=${LIMITS_HASH:-blake3-256}
case "$HASH" in blake3-256|sha256) ;; *) echo "LIMITS_HASH must be blake3-256 or sha256" >&2; exit 2 ;; esac
[ "$HASH" = blake3-256 ] || NAME=$NAME-$HASH
[ "$FILES" = 1000 ] || NAME=$NAME-f$FILES
[ "$GIB" = 10 ] || NAME=$NAME-g$GIB
RESULT_DIR=$REPO/target/limits
RESULT=$RESULT_DIR/$NAME.result
RUN=limits$(date +%s)$$
C=slicefs-limits-$RUN; S=slicefs-limits-s3-$RUN; NET=slicefs-limits-net-$RUN; DV=slicefs-limits-data-$RUN; SV=slicefs-limits-s3data-$RUN
FINAL=
OUT=$(mktemp)

cleanup() {
  local rc=$?
  docker rm -f -v "$C" "$S" </dev/null >/dev/null 2>&1 || true
  docker network rm "$NET" </dev/null >/dev/null 2>&1 || true
  docker volume rm "$DV" "$SV" </dev/null >/dev/null 2>&1 || true
  [ -n "$FINAL" ] || FINAL="LIMITS FAILED step=driver: the script ended with status $rc"
  mkdir -p "$RESULT_DIR"; printf '%s\n' "$FINAL" >"$RESULT"
  rm -f "$OUT"
  [ $rc -eq 0 ] || echo "$FINAL"
  exit $rc
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP
rm -f "$RESULT"

docker build -q -t slicefs-fusetest "$HERE" >/dev/null </dev/null || { echo "image build failed" >&2; exit 1; }
docker volume create "${SLICEFS_TARGET_VOL:-slicefs-target}" >/dev/null </dev/null
docker volume create "${SLICEFS_CARGO_VOL:-slicefs-cargo}" >/dev/null </dev/null

MOUNTS=(-v "$REPO":/src:ro -v "${SLICEFS_TARGET_VOL:-slicefs-target}":/target -v "${SLICEFS_CARGO_VOL:-slicefs-cargo}":/usr/local/cargo/registry -v "$HERE":/dk:ro)
ENVS=(-e CARGO_TARGET_DIR=/target -e BACKEND="$BACKEND" -e RUN_ID="$RUN" -e LIMITS_GIB="$GIB" -e LIMITS_FILES="$FILES" -e LIMITS_WRITERS="$WRITERS"
  -e LIMITS_PROFILE="$PROF" -e LIMITS_HASH="$HASH" -e LIMITS_TRACE="${LIMITS_TRACE:-0}" -e LIMITS_TIMEOUT="${LIMITS_TIMEOUT:-3000}" -e CARGO_BUILD_JOBS)
JOBS=""; [ -n "${CARGO_BUILD_JOBS:-}" ] && JOBS="-j $CARGO_BUILD_JOBS"
NETARGS=(); SERVER_ENV=()
if [ "$BACKEND" = versitygw ]; then
  IMAGE=$(sed -n 's/^versitygw_image=//p' "$REPO/scripts/storage-s3/emulator.sh")
  [ -n "$IMAGE" ] || { echo "no VersityGW image pin in emulator.sh" >&2; exit 1; }
  docker network create "$NET" </dev/null >/dev/null || exit 1
  docker volume create "$SV" </dev/null >/dev/null
  docker run -d --name "$S" --hostname s3v --network "$NET" -v "$SV":/data \
    -e ROOT_ACCESS_KEY=storage-access-key -e ROOT_SECRET_KEY=storage-secret-key \
    "$IMAGE" --port :7070 posix /data </dev/null >/dev/null || { echo "the emulator did not start" >&2; exit 1; }
  NETARGS=(--network "$NET" -v "$SV":/s3data:ro)
  SERVER_ENV=(-e S3_ENDPOINT=http://s3v:7070 -e AWS_ACCESS_KEY_ID=storage-access-key -e AWS_SECRET_ACCESS_KEY=storage-secret-key
    -e AWS_REGION=us-east-1 -e AWS_EC2_METADATA_DISABLED=true)
  BUILD="cargo build -q --locked --release -p slicefs-cli -p storage-cli --features slicefs-cli/s3 $JOBS"
else
  docker volume create "$DV" </dev/null >/dev/null
  NETARGS=(-v "$DV":/data)
  BUILD="cargo build -q --locked --release -p slicefs-cli $JOBS"
fi

# One container: build, wait until it is 45 s old (see run.sh), measure. The mounts live in a private namespace.
docker run --rm --name "$C" --device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined \
  "${MOUNTS[@]}" "${ENVS[@]}" "${NETARGS[@]}" ${SERVER_ENV[@]+"${SERVER_ENV[@]}"} -w /src slicefs-fusetest \
  unshare -m --propagation private bash -c "$BUILD || exit 1
    case \$(uname -r) in *orbstack*) w=\$((45 - SECONDS)); [ \$w -le 0 ] || sleep \$w;; esac
    export B=/target/release/slicefs STORE_TOOL=/target/release/slicefs-store
    exec /dk/limits.sh guest" </dev/null 2>&1 | tee "$OUT"
rc=${PIPESTATUS[0]}
FINAL=$(grep -E '^LIMITS (backend=|FAILED)' "$OUT" | tail -n 1)
[ $rc -eq 0 ] && case "$FINAL" in "LIMITS backend="*) echo "$FINAL"; exit 0 ;; esac
[ -n "$FINAL" ] || FINAL="LIMITS FAILED step=guest: the container ended with status $rc"
exit 1
