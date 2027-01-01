#!/bin/bash
# Run SliceFS tests against Linux FUSE inside Docker (works on macOS via OrbStack/Docker Desktop).
# A hung mount dies with the container, so no stuck processes are left on the host.
# Commands run in a private mount namespace (unshare): OrbStack briefly holds
# mounts of brand-new containers, which otherwise keeps the FUSE connection
# alive after unmount and makes the daemon hang on exit. unshare alone is not
# enough for the first ~40 s of a container's life, so on OrbStack smoke/verify wait
# until the container is 45 s old before the first mount (the cargo build counts).
# Other Docker hosts (the GitHub runners) skip the wait: the kernel name
# (uname -r) has no 'orbstack' (#779).
# Usage: scripts/docker-linux-test/run.sh [smoke|test|all|verify|pjdfstest]   (default: all)
#        scripts/docker-linux-test/run.sh roots-smoke   (a tag mount refuses a write; a --commit --temp mount prints its unmount line; a live root commit and root create on a writable mount; by hand, and in CI through all and smoke)
#        scripts/docker-linux-test/run.sh multi-mount   (MULTI-01, MULTI-03, MULTI-04, MULTI-06, MULTI-07, MULTI-08: a later mount of another branch joins the store process of the first mount, one process serves both and each mount shows its own files; GC beside two written roots keeps every file; after a kill -9 of the store process each root replays its own write log; the first mount point unmounts alone and a signal unmounts all mounts; root list shows the mounts and report lists them with no path; by hand, and in CI through all and smoke)
#        scripts/docker-linux-test/run.sh gc-cut   (R7, MULTI-03: slicefs gc in another process with another --local-dir beside two joined roots with an uncommitted durable pack and an uncommitted sibling hit, a read-only and a tag mount; every file reads back, scrub is clean, then GC frees the dropped pack; by hand, and in CI through all and smoke)
#        scripts/docker-linux-test/run.sh tag-cache   (OBJ-05: a tag mount keeps pages, attributes and listings in the kernel, and gc runs beside it; by hand, and in CI through all and smoke)
#        scripts/docker-linux-test/run.sh raw-names   (D-4: a tag mount and a branch mount show raw byte names and a raw symlink target (find, ls, cat, readlink, stat); a new raw name on the branch mount is refused; by hand, and in CI through all and smoke)
#        scripts/docker-linux-test/run.sh tar-view   (OBJ-07: mount --root TAG --tar shows one file whose SHA-256 equals root tar; tar -tf lists it, dd reads at offsets match, a write and a tag with no view are refused; by hand, and in CI through all and smoke)
#        scripts/docker-linux-test/run.sh quick-start   (GUIDE-01: the commands of docs/user/quick-start.md on Linux FUSE, output compared; by hand, and in CI through all and smoke)
#        scripts/docker-linux-test/run.sh fixture-v11   (FMT-01: the format-11 fixture of v2.6.0, each ref mounted read-only from a copy, sha256sum -c and the MANIFEST listing; by hand, and in CI through all and smoke)
#        [INDEXED=1] scripts/docker-linux-test/run.sh old-binaries [store-dir]   (Phase 57 and #719: the release binaries v2.6.0 and v2.7.0 on a copy of a store of this build with a store index in sindex/ (INDEXED=1: also a delta of a commit of this build) and a record in badcopy/; the host downloads each tar with gh and checks it against its line of the release SHA256SUMS first; by hand, not in CI; see old-binaries.sh)
#        scripts/docker-linux-test/run.sh seed-root   (D-4: the seed facts tests as root, with the device test (mknod) and the raw-name case that APFS refuses; by hand)
#        scripts/docker-linux-test/run.sh cli-test <test-file> [test-args ...]   (one test file of slicefs-cli, for example the Linux-only fuse_mount_tests or sigterm_mount_tests; the arguments after the name go to the test binary; by hand)
#        scripts/docker-linux-test/run.sh bigwrite [size-MiB ...]   (#98 memory check; by hand, not in CI)
#        scripts/docker-linux-test/run.sh limits dir|versitygw|verdict   (plan 41-27: the owner limits on the real mount, 10 GiB; LIMITS_GIB, LIMITS_PROFILE, LIMITS_WRITERS, LIMITS_FILES; by hand, not in CI; see limits.sh)
#        scripts/docker-linux-test/run.sh index-bench test|run <free|CAP> OUT NAME -- layouts <bench args>   (IDX-01: the index-bench tests on Linux, or one case of the layouts mode in its own container, free or with a cgroup memory limit and no swap; writes OUT/NAME.json and OUT/NAME.outcome; by hand, not in CI; see index-bench.sh)
#        scripts/docker-linux-test/run.sh s1   (spike S1 control: the probe shows request overlap on Linux; by hand)
#        scripts/docker-linux-test/run.sh s4   (spike S4: FUSE queue depth during random writes and readahead; by hand, not in CI)
#        scripts/docker-linux-test/run.sh s6 [files]   (spike S6: small fsynced files per WAL strategy; by hand, not in CI)
#        scripts/docker-linux-test/run.sh harness <test-name>   (one extended test of the stress harness in release, no mount: s3_store_lock, s5_gate_fairness, s7_budget_baseline (S7_SERIALIZE=0 for the parallel form, S7_FLUSHER=1 for the flusher form, S7_THREADS=n writers, default 4); HARNESS_FEATURES=lock-stats for lock rows; HARNESS_WRITE_BPS=<rate> (for example 40mb; a write limit for the container, needs HARNESS_THROTTLE_DEV=/dev/<name>, the block device of the Docker VM disk) and HARNESS_TMPDIR_VOL=<volume> (a named volume for TMPDIR, so the S7 store is on that volume) are off by default and checked by harness-knobs-selftest.sh; by hand, not in CI)
#        scripts/docker-linux-test/run.sh pool-bench   (POOL-05 bench: 16 clients at 1-16 workers, release; POOL_BENCH_QUICK=1, POOL_BENCH_N, POOL_BENCH_ROUNDS, POOL_BENCH_EXTRA; by hand, not in CI)
#        scripts/docker-linux-test/run.sh coverage   (TSAFE-05: line coverage of the tests and the FUSE smoke; COVERAGE_FLOOR gates the tests number; see coverage.sh)
#        scripts/docker-linux-test/run.sh crash kill|stop   (CRSH-01, CRSH-02: random crash rounds on a live mount; by hand, crash.yml; see crash-host.sh)
#        scripts/docker-linux-test/run.sh crash-inproc [test-args ...]   (VT-04: the in-process crash suite, no mount; SLICEFS_CRASH_SEEDS sets the round count, SLICEFS_CRASH_SEED replays one round; in CI through ci.yml)
#        scripts/docker-linux-test/run.sh soak   (CRSH-03: the long run with unmount and mount and a memory cap; by hand; see crash-host.sh)
#        scripts/docker-linux-test/run.sh chunk-profiles-smoke   (chunk profile benchmark, SMOKE=1, no FUSE; by hand, not in CI)
#        scripts/docker-linux-test/run.sh prolly-bench-smoke   (prolly prototype smoke, SMOKE=1, no FUSE; by hand, not in CI)
#        OUT=<result dir> scripts/docker-linux-test/run.sh prolly-layout   (Phase 25 layout and constants matrix, synthetic rows only, no FUSE; env LAYOUT_SMOKE CONFIGS LAYOUTS SYNTH_NS SYNTH_KS COMMITS SEED ROW_TIMEOUT RESUME; stores on the volume slicefs-prolly-work; by hand, not in CI)
#        OUT=<result dir> [SLICEFS_SRC=<tree>] scripts/docker-linux-test/run.sh cold-read <script> [args ...]   (benchmarks that drop the page cache or use strace, in a privileged container; <script> is a path in the tree of run.sh, not absolute and with no '..'; COLD_READ_TIMEOUT bounds the script, default 3600 s; BENCH_VOL=<volume> mounts that volume at /vol; it drops the page cache of the whole Docker VM, so other containers that run then read cold too; by hand, not in CI)
# SLICEFS_WORKERS (for example 4) passes --workers to the mounts of the scripts.
# SLICEFS_TARGET_VOL names the cargo target volume. The default has a name of its
# own for each source tree. Trees must not share one: cargo compares paths and
# dates, all trees are at /src, so it can run the code of another tree.
# SLICEFS_CACHE_VOL names the volume of the build cache (default slicefs-cache),
# which all trees share; the modes that run through RUN use it. It is off in CI, which keeps the target folder, and in
# mode coverage. SLICEFS_CACHE_VOL= (empty) switches it off. One container at a
# time uses the cache; another one that runs beside it compiles without it.
# SLICEFS_SRC (cold-read only) names the source tree to build (default: the tree
# of run.sh), for example a detached worktree of an older commit.
# SLICEFS_CARGO_VOL names the cargo registry volume (default slicefs-cargo).
# Either one can be an absolute host path in place of a volume name; CI uses
# that to keep the build output and the registry in its cache between runs.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd); REPO=$(cd "$HERE/../.." && pwd)
export SLICEFS_TARGET_VOL=${SLICEFS_TARGET_VOL:-slicefs-target-$(printf %s "${SLICEFS_SRC:-$REPO}" | cksum | cut -d' ' -f1)}
CACHE=()
if [ -z "${CI:-}" ] && [ "${1:-all}" != coverage ] && [ -n "${SLICEFS_CACHE_VOL-slicefs-cache}" ]; then
  # A folder in the volume, because slicecache refuses one that other users can open.
  CACHE=(-v "${SLICEFS_CACHE_VOL-slicefs-cache}":/cache -e SLICECACHE_STORE=/cache/slicecache -e RUSTC_WRAPPER=/opt/slicecache/sccache)
  export CARGO_INCREMENTAL=${CARGO_INCREMENTAL:-0}
fi
[ "${1:-all}" = cold-read ] || docker build -q -t slicefs-fusetest "$HERE" >/dev/null
RUN=(docker run --rm --device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined
  -v "$REPO":/src:ro -v "${SLICEFS_TARGET_VOL:-slicefs-target}":/target -v "${SLICEFS_CARGO_VOL:-slicefs-cargo}":/usr/local/cargo/registry
  -v "$HERE":/dk:ro -e CARGO_TARGET_DIR=/target -e CARGO_INCREMENTAL -e BW_KEEP -e BW_QUIET_REF -e SLICEFS_WORKERS
  -e POOL_BENCH_QUICK -e POOL_BENCH_N -e POOL_BENCH_ROUNDS -e POOL_BENCH_EXTRA -e POOL_BENCH_SNAP -e POOL_BENCH_WORKERS
  -e COVERAGE_FLOOR -e COVERAGE_REPORT_ONLY -e CARGO_BUILD_JOBS -e SLICEFS_CRASH_SEEDS -e SLICEFS_CRASH_SEED -e INDEXED ${CACHE[@]+"${CACHE[@]}"} slicefs-fusetest unshare -m --propagation private)
case "${1:-all}" in
  smoke) "${RUN[@]}" bash -c 'cargo build -q -p slicefs-cli && { case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac; } && /dk/mt-linux.sh /target/debug/slicefs && /dk/dedup-probe.sh /target/debug/slicefs && /dk/roots-smoke.sh /target/debug/slicefs && /dk/multi-mount.sh /target/debug/slicefs && /dk/gc-cut.sh /target/debug/slicefs && /dk/tag-cache.sh /target/debug/slicefs && /dk/raw-names.sh /target/debug/slicefs && /dk/tar-view.sh /target/debug/slicefs && /dk/fixture-v11.sh /target/debug/slicefs && python3 -I /src/scripts/docs-quick-start.py --self-test && timeout -k 30 300 python3 -I /src/scripts/docs-quick-start.py /target/debug/slicefs /src/docs/user/quick-start.md' ;;
  test)  "${RUN[@]}" bash -c 'cargo test -q --workspace && rm -rf /tmp/fuser && cp -r vendor/fuser /tmp/fuser && cd /tmp/fuser && cargo test -q --lib' ;;
  all)   "${RUN[@]}" bash -c 'cargo test -q --workspace && (rm -rf /tmp/fuser && cp -r vendor/fuser /tmp/fuser && cd /tmp/fuser && cargo test -q --lib) && cargo build -q -p slicefs-cli && { case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac; } && /dk/mt-linux.sh /target/debug/slicefs && /dk/dedup-probe.sh /target/debug/slicefs && /dk/roots-smoke.sh /target/debug/slicefs && /dk/multi-mount.sh /target/debug/slicefs && /dk/gc-cut.sh /target/debug/slicefs && /dk/tag-cache.sh /target/debug/slicefs && /dk/raw-names.sh /target/debug/slicefs && /dk/tar-view.sh /target/debug/slicefs && /dk/fixture-v11.sh /target/debug/slicefs && python3 -I /src/scripts/docs-quick-start.py --self-test && timeout -k 30 300 python3 -I /src/scripts/docs-quick-start.py /target/debug/slicefs /src/docs/user/quick-start.md' ;;
  roots-smoke) "${RUN[@]}" bash -c 'cargo build -q -p slicefs-cli && { case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac; } && /dk/roots-smoke.sh /target/debug/slicefs' ;;
  multi-mount) "${RUN[@]}" bash -c 'cargo build -q -p slicefs-cli && { case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac; } && /dk/multi-mount.sh /target/debug/slicefs' ;;
  gc-cut) "${RUN[@]}" bash -c 'cargo build -q -p slicefs-cli && { case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac; } && /dk/gc-cut.sh /target/debug/slicefs' ;;
  tag-cache) "${RUN[@]}" bash -c 'cargo build -q -p slicefs-cli && { case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac; } && /dk/tag-cache.sh /target/debug/slicefs' ;;
  raw-names) "${RUN[@]}" bash -c 'cargo build -q -p slicefs-cli && { case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac; } && /dk/raw-names.sh /target/debug/slicefs' ;;
  tar-view) "${RUN[@]}" bash -c 'cargo build -q -p slicefs-cli && { case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac; } && /dk/tar-view.sh /target/debug/slicefs' ;;
  fixture-v11) "${RUN[@]}" bash -c 'cargo build -q -p slicefs-cli && { case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac; } && /dk/fixture-v11.sh /target/debug/slicefs' ;;
  quick-start) "${RUN[@]}" bash -c 'cargo build -q -p slicefs-cli && python3 -I /src/scripts/docs-quick-start.py --self-test && { case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac; } && timeout -k 30 300 python3 -I /src/scripts/docs-quick-start.py /target/debug/slicefs /src/docs/user/quick-start.md' ;;
  old-binaries)
    # The old-binary probe of the store index (Phase 57) and of the records of
    # bad copies (#719): the release binaries
    # run only in the container, on a store copy in /tmp. The host step needs gh
    # and shasum. Each tar must have exactly one line in the SHA256SUMS of its
    # release and must match it, else this mode exits 1 before any run. The
    # binaries live in target/old-binaries/<tag>/ (not tracked), which is
    # /src/target/old-binaries in the container.
    shift
    case "${1:-}" in /*|*..*) echo "old-binaries: the store dir must be a path in the tree of run.sh, no '..'" >&2; exit 2 ;; esac
    case "$(docker info --format '{{.Architecture}}')" in
      x86_64) ARCH=x86_64 ;; aarch64|arm64) ARCH=aarch64 ;;
      *) echo "old-binaries: unknown architecture of the Docker VM" >&2; exit 1 ;;
    esac
    for TAG in v2.6.0 v2.7.0; do
      D="$REPO/target/old-binaries/$TAG"; TAR="slicefs-$TAG-linux-$ARCH-gnu.tar.gz"
      [ -x "$D/slicefs" ] && continue
      rm -rf "$D"; mkdir -p "$D"
      (cd "$REPO" && gh release download "$TAG" --pattern "$TAR" --pattern SHA256SUMS --dir "$D") || { echo "old-binaries: download of $TAG failed" >&2; exit 1; }
      N=$(grep -c "^[0-9a-f]\{64\}  $TAR\$" "$D/SHA256SUMS" || true)
      [ "$N" = 1 ] || { echo "old-binaries: SHA256SUMS of $TAG has $N lines for $TAR (need 1)" >&2; exit 1; }
      (cd "$D" && grep "^[0-9a-f]\{64\}  $TAR\$" SHA256SUMS | shasum -a 256 -c -) || { echo "old-binaries: $TAR does not match SHA256SUMS" >&2; exit 1; }
      # The tar lists one file ending in /slicefs at depth 1: no guess, and `-O`
      # writes it to a file of ours, so no path of the tar is used.
      MEMBER=$(tar -tzf "$D/$TAR" | grep -E '^[^/]+/slicefs$' || true)
      [ "$(printf '%s\n' "$MEMBER" | grep -c .)" = 1 ] || { echo "old-binaries: $TAR has no single slicefs file" >&2; exit 1; }
      tar -xzf "$D/$TAR" -O "$MEMBER" > "$D/slicefs" && chmod 755 "$D/slicefs" || { echo "old-binaries: extract of $TAR failed" >&2; exit 1; }
      echo "old-binaries: $TAG ok ($TAR matches SHA256SUMS)"
    done
    # The cargo build and the script have their own limits inside the container: a limit on the host would stop only the docker client.
    "${RUN[@]}" bash -c 'timeout 1500 cargo build -q -p slicefs-cli && { case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac; } && timeout 1200 /dk/old-binaries.sh /target/debug/slicefs /src/target/old-binaries "$@"' _ ${1:+"/src/$1"} ;;
  seed-root) "${RUN[@]}" bash -c 'cargo test -q -p slicefs-cli --test seed_facts_tests -- --include-ignored' ;;
  cli-test)
    # One test file of slicefs-cli (for example the Linux-only fuse_mount_tests or
    # sigterm_mount_tests). The name is checked here, before any container runs;
    # the name and the test arguments go in as positional parameters, never into
    # the command string. The tests mount, so build first, then wait as smoke does.
    shift; name=${1:-}
    if [ -z "$name" ] || [[ "$name" == *[!A-Za-z0-9_]* ]]; then
      echo "usage: $0 cli-test <test-file> [test-args ...]   (test-file: letters, digits and _ only)" >&2; exit 2
    fi
    shift; "${RUN[@]}" bash -c 'cargo test -q -p slicefs-cli --test "$1" --no-run && { case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac; } && cargo test -q -p slicefs-cli --test "$1" -- "${@:2}"' _ "$name" ${@+"$@"} ;;
  verify) "${RUN[@]}" bash -c 'cargo build -q -p slicefs-cli && { case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac; } && /dk/verify-phases.sh /target/debug/slicefs' ;;
  coverage) "${RUN[@]}" bash /dk/coverage.sh ;;
  pjdfstest) "${RUN[@]}" bash -c 'cargo build -q --release -p slicefs-cli && { case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac; } && /dk/pjdfstest.sh /target/release/slicefs' ;;
  bigwrite) shift; "${RUN[@]}" bash -c 'cargo build -q --release -p slicefs-cli && { case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac; } && /dk/bigwrite.sh /target/release/slicefs "$@"' _ ${@+"$@"} ;;
  s1) "${RUN[@]}" bash -c 'cargo build -q --release -p slicefs-cli --example s1_probe && { case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac; } && WORK=/tmp/s1 /src/scripts/macos-mount-test/s1-overlap.sh /target/release/examples/s1_probe' ;;
  s4)
    # --privileged only if the fusectl mount fails with SYS_ADMIN alone (see s4-waiting.sh).
    shift; "${RUN[@]}" bash -c 'cargo build -q --release -p slicefs-cli && { case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac; } && /dk/s4-waiting.sh /target/release/slicefs "$@"' _ ${@+"$@"} ;;
  pool-bench) "${RUN[@]}" bash -c 'cargo build -q --release -p slicefs-cli && { case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac; } && /dk/pool-bench.sh /target/release/slicefs' ;;
  s6) shift; "${RUN[@]}" bash -c 'cargo build -q --release -p slicefs-cli && { case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac; } && /dk/s6-smallfsync.sh /target/release/slicefs "$@"' _ ${@+"$@"} ;;
  harness)
    # One extended test of the stress harness (spikes S3, S5, S6, S7), in release.
    # This mode does not mount anything: no FUSE device, no SYS_ADMIN, no unshare.
    # HARNESS_FEATURES (for example lock-stats) is passed to cargo only when set;
    # the STRESS_*, S3_*, S5_*, S6_* and S7_* variables pass through from the host.
    # The recorder is process-global, so run one test per call, nothing else beside it.
    # The throttle knobs are off by default; off means the command of before.
    # Each value is checked before docker runs, and goes in as one array element
    # (the shell does not parse it again). The volume must be a volume name, never a host path.
    shift
    THROTTLE=(); TMPVOL=()
    if [ -n "${HARNESS_WRITE_BPS:-}" ]; then
      [[ "$HARNESS_WRITE_BPS" =~ ^[0-9]+[kKmMgG]?[bB]?$ ]] || { echo "run.sh: HARNESS_WRITE_BPS must be a number with an optional k, m or g (for example 40mb)" >&2; exit 2; }
      [[ "${HARNESS_THROTTLE_DEV:-}" =~ ^/dev/[A-Za-z0-9]+$ ]] || { echo "run.sh: HARNESS_WRITE_BPS needs HARNESS_THROTTLE_DEV=/dev/<name>" >&2; exit 2; }
      THROTTLE=(--device-write-bps "$HARNESS_THROTTLE_DEV:$HARNESS_WRITE_BPS")
    fi
    if [ -n "${HARNESS_TMPDIR_VOL:-}" ]; then
      [[ "$HARNESS_TMPDIR_VOL" =~ ^[A-Za-z0-9][A-Za-z0-9_.-]*$ ]] || { echo "run.sh: HARNESS_TMPDIR_VOL must be a volume name, not a path" >&2; exit 2; }
      TMPVOL=(-v "$HARNESS_TMPDIR_VOL":/s7tmp -e TMPDIR=/s7tmp)
    fi
    docker run --rm ${THROTTLE[@]+"${THROTTLE[@]}"} ${TMPVOL[@]+"${TMPVOL[@]}"} -v "$REPO":/src:ro -v "${SLICEFS_TARGET_VOL:-slicefs-target}":/target -v "${SLICEFS_CARGO_VOL:-slicefs-cargo}":/usr/local/cargo/registry \
      -e CARGO_TARGET_DIR=/target -e CARGO_INCREMENTAL -e HARNESS_FEATURES \
      -e STRESS_SEED -e STRESS_THREADS -e STRESS_SECS -e STRESS_FILE_MIB -e STRESS_SERIALIZE -e STRESS_MODE \
      -e S3_THREADS -e S3_FILE_MIB -e S3_SERIALIZE -e S5_FILES -e S5_SECS -e S5_HOLD_MS \
      -e S6_FILES -e S7_FILE_MIB -e S7_WRITE_MIB -e S7_COMMIT_SECS -e S7_SERIALIZE -e S7_FLUSHER -e S7_THREADS \
      slicefs-fusetest bash -c '
        rustc -V
        cargo test -q --release -p slicefs-cli --features "extended-tests${HARNESS_FEATURES:+,$HARNESS_FEATURES}" --test stress_harness -- --exact --nocapture "$@"' harness ${@+"$@"} ;;
  limits) shift; exec "$HERE/limits.sh" "$@" ;;
  index-bench) shift; exec "$HERE/index-bench.sh" "$@" ;;
  crash) exec "$HERE/crash-host.sh" "$@" ;;
  soak) exec "$HERE/crash-host.sh" "$@" ;;
  # The in-process crash suite: two hosts in one process on a manual clock, so
  # no mount and no wait for the age of the container. The arguments go to the
  # test binary (for example --exact crash_rounds).
  crash-inproc) shift; "${RUN[@]}" bash -c 'cargo test -q -p slicefs-cli --test crash_inproc -- "$@"' _ ${@+"$@"} ;;
  chunk-profiles-smoke)
    # The smoke mode of the chunk profile benchmark (#67, PROF-03). It mounts
    # nothing: no FUSE device, no SYS_ADMIN and no unshare, so it does not use RUN.
    docker run --rm -v "$REPO":/src:ro -v "${SLICEFS_TARGET_VOL:-slicefs-target}":/target -v "${SLICEFS_CARGO_VOL:-slicefs-cargo}":/usr/local/cargo/registry \
      -e CARGO_TARGET_DIR=/target -e CARGO_INCREMENTAL slicefs-fusetest bash -c '
        rustc -V
        timeout 1200 cargo build -q --release --locked -j 1 -p chunk-store --example chunk_profile_bench || exit 1
        echo "# load before: $(cat /proc/loadavg)"
        SMOKE=1 RUNS=1 PROFILES="4/8/32 16/64/256" WORK=/tmp/cp BIN=/target/release/examples/chunk_profile_bench \
          timeout 600 bash /src/scripts/chunk-profiles/bench.sh || exit 1
        echo "# load after: $(cat /proc/loadavg)"
        echo "# edits.csv rows: $(($(wc -l < /tmp/cp/edits.csv) - 1))"
        cat /tmp/cp/machine.txt' ;;
  prolly-bench-smoke)
    # The prolly tests (the golden root on Linux) and the smoke of the prolly
    # benchmark (#19, PROLLY-02). It mounts nothing: no FUSE device, no SYS_ADMIN
    # and no unshare, so it does not use RUN.
    docker run --rm -v "$REPO":/src:ro -v "${SLICEFS_TARGET_VOL:-slicefs-target}":/target -v "${SLICEFS_CARGO_VOL:-slicefs-cargo}":/usr/local/cargo/registry \
      -e CARGO_TARGET_DIR=/target -e CARGO_INCREMENTAL slicefs-fusetest bash -c '
        set -o pipefail
        rustc -V || exit 1
        timeout 2400 cargo test -q --release --locked -j 2 -p prolly || exit 1
        timeout 600 cargo test --release --locked -j 2 -p prolly --lib -- --exact tests::golden_root 2>&1 | grep -E "^test |^test result" || exit 1
        timeout 2400 cargo build -q --release --locked -j 2 -p prolly-bench || exit 1
        echo "# load before: $(cat /proc/loadavg)" || exit 1
        SMOKE=1 RUNS=1 WORK=/tmp/pp BIN=/target/release/prolly-bench timeout 900 bash /src/scripts/prolly-bench/bench.sh || exit 1
        echo "# load after: $(cat /proc/loadavg)" || exit 1
        echo "# checks ok: $(grep -c ok=1 /tmp/pp/shape.txt)" || exit 1
        cat /tmp/pp/machine.txt || exit 1' ;;
  prolly-layout)
    # The layout and constants matrix of Phase 25 (scripts/prolly-bench/layout.sh).
    # It mounts nothing: no FUSE device, no SYS_ADMIN and no unshare, so it does not
    # use RUN. OUT receives the CSV and text files and rows/; the stores live on
    # the disk-backed named volume slicefs-prolly-work (no tmpfs) and stay there
    # only with RESUME=1. The rows are synthetic: no data dir is needed. DATA
    # (a data dir) is mounted read only at /data only when it is set.
    # LAYOUT_SMOKE=1 runs a small matrix.
    [ -n "${OUT:-}" ] || { echo "prolly-layout needs OUT=<result dir>" >&2; exit 2; }
    mkdir -p "$OUT"; OUT=$(cd "$OUT" && pwd)
    DATA_MOUNT=()
    if [ -n "${DATA:-}" ]; then
      [ -d "$DATA" ] || { echo "prolly-layout: DATA is not a directory: $DATA" >&2; exit 2; }
      DATA_MOUNT=(-v "$(cd "$DATA" && pwd)":/data:ro)
    fi
    docker run --rm -v "$REPO":/src:ro -v "${SLICEFS_TARGET_VOL:-slicefs-target}":/target -v "${SLICEFS_CARGO_VOL:-slicefs-cargo}":/usr/local/cargo/registry \
      -v slicefs-prolly-work:/work -v "$OUT":/out ${DATA_MOUNT[@]+"${DATA_MOUNT[@]}"} -e CARGO_TARGET_DIR=/target -e CARGO_INCREMENTAL \
      -e LAYOUT_SMOKE -e CONFIGS -e LAYOUTS -e SYNTH_NS -e KS -e SYNTH_KS -e COMMITS -e SEED -e ROW_TIMEOUT -e RESUME \
      slicefs-fusetest bash -c '
        set -o pipefail
        rustc -V || exit 1
        timeout 2400 cargo build -q --release --locked -j 2 -p prolly-bench || exit 1
        R=/work/run
        # The volume persists between runs: start clean unless the run is resumed.
        [ "${RESUME:-0}" = 1 ] || rm -rf "$R"
        echo "# load before: $(cat /proc/loadavg)"
        rc=0
        WORK=$R BIN=/target/release/prolly-bench bash /src/scripts/prolly-bench/layout.sh || rc=$?
        echo "# load after: $(cat /proc/loadavg)"
        for f in layout.csv shape.csv build.csv checks.txt machine.txt; do [ -f "$R/$f" ] && cp "$R/$f" /out/; done
        [ -d "$R/rows" ] && { rm -rf /out/rows; cp -R "$R/rows" /out/rows; }
        [ "${RESUME:-0}" = 1 ] || rm -rf "$R"
        echo "# layout.sh rc=$rc"
        exit $rc' ;;
  cold-read)
    # Benchmarks of a cold read (plan 54-07 strace-read.sh, plan 55-04). The
    # only privileged mode: `echo 3 > /proc/sys/vm/drop_caches` and `strace -p`
    # need it. RUN and every other mode keep --device /dev/fuse --cap-add SYS_ADMIN.
    # /bench is the tree of run.sh (read-only): the script comes from there.
    # /src is SLICEFS_SRC (read-only, default the tree of run.sh): the code to
    # build. So a "before" worktree of an older commit runs the script of this
    # tree. Give such a tree its own SLICEFS_TARGET_VOL, so that its build output
    # stays apart. The arguments are checked before any docker command.
    shift
    [ -n "${OUT:-}" ] || { echo "cold-read needs OUT=<result dir>" >&2; exit 2; }
    SCRIPT=${1:-}
    # The check is on the host and the run is in /bench: a path out of the
    # tree would check one file and run another.
    case "$SCRIPT" in /*|*..*) echo "cold-read: the script must be a path in the tree, with no '..': $SCRIPT" >&2; exit 2 ;; esac
    { [ -n "$SCRIPT" ] && [ -f "$REPO/$SCRIPT" ]; } || { echo "cold-read: no script $SCRIPT" >&2; exit 2; }
    shift
    if [ -n "${SLICEFS_SRC:-}" ]; then
      [ -d "$SLICEFS_SRC" ] || { echo "cold-read: SLICEFS_SRC is not a directory" >&2; exit 2; }
      SLICEFS_SRC=$(cd "$SLICEFS_SRC" && pwd)
    fi
    mkdir -p "$OUT"; OUT=$(cd "$OUT" && pwd)
    # The host may have no GNU timeout (stock macOS): gtimeout, else no limit
    # on the image build (said once), as scripts/prolly-bench/layout.sh does.
    if command -v timeout > /dev/null; then TMO=timeout
    elif command -v gtimeout > /dev/null; then TMO=gtimeout
    else TMO=; echo "cold-read: no timeout command: the image build runs without a time limit" >&2; fi
    $TMO ${TMO:+900} docker build -q -t slicefs-fusetest "$HERE" >/dev/null
    # The limits are inside the container (Linux has timeout): a limit on the
    # host would stop only the docker client, and the container would go on.
    # COLD_READ_TIMEOUT (seconds, default 3600) bounds the script.
    # BENCH_VOL (optional) names a Docker volume of the caller, mounted at /vol.
    VOLM=()
    if [ -n "${BENCH_VOL:-}" ]; then
      case "$BENCH_VOL" in *[!A-Za-z0-9_.-]*|slicefs-target|slicefs-cargo) echo "cold-read: BENCH_VOL must be a volume name of your own" >&2; exit 2 ;; esac
      VOLM=(-v "$BENCH_VOL":/vol)
    fi
    docker run --rm --privileged -v "${SLICEFS_SRC:-$REPO}":/src:ro -v "$REPO":/bench:ro -v "$OUT":/out ${VOLM[@]+"${VOLM[@]}"} \
      -v "${SLICEFS_TARGET_VOL:-slicefs-target}":/target -v "${SLICEFS_CARGO_VOL:-slicefs-cargo}":/usr/local/cargo/registry \
      -e CARGO_TARGET_DIR=/target -e CARGO_INCREMENTAL -e B -e BUILD -e COMMIT -e MIB -e ROUNDS -e PROFILES -e CORPORA -e CFGS \
      -e COLD_READ_TIMEOUT="${COLD_READ_TIMEOUT:-3600}" \
      slicefs-fusetest unshare -m --propagation private bash -c 'timeout 2400 cargo build -q --release -p slicefs-cli && { case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac; } && timeout "$COLD_READ_TIMEOUT" bash "/bench/$0" "$@"' "$SCRIPT" ${@+"$@"} ;;
  *) echo "usage: $0 [smoke|test|all|verify|pjdfstest] | roots-smoke | multi-mount | gc-cut | raw-names | tar-view | fixture-v11 | old-binaries [store-dir] (by hand; not in CI) | coverage | bigwrite [size-MiB ...] (by hand; not in CI) | limits dir|versitygw|verdict (by hand; not in CI) | index-bench test|run <free|CAP> OUT NAME -- layouts <bench args> (by hand; not in CI) | s1 (by hand) | s4 (by hand; not in CI) | s6 [files] (by hand; not in CI) | pool-bench (by hand; not in CI) | harness <test-name> (by hand; not in CI; HARNESS_FEATURES=lock-stats for lock rows) | prolly-layout (OUT=<dir>; LAYOUT_SMOKE=1 for a small run; by hand; not in CI) | cold-read <script> [args ...] (OUT=<dir>; by hand; not in CI) | crash kill|stop (CRSH-01, CRSH-02: random crash rounds on a live mount; by hand, crash.yml) | soak (CRSH-03: the long run with unmount and mount and a memory cap; by hand) | crash-inproc [test-args ...] (VT-04: the in-process crash suite; in CI through ci.yml) | cli-test <test-file> [test-args ...] (by hand)"; exit 2 ;;
esac
