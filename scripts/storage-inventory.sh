#!/bin/bash
# Storage inventory: the checker of QUAL-04 (Phase 43).
#
# QUAL-04: outside the local backend, local scratch and tests, no std::fs
# storage call is left. The script finds every storage call under crates/ and
# benchmarks/, gives each prod hit one class with a reason, and lists the
# call sites of the fault switches of impl MemShared.
#
# Usage: scripts/storage-inventory.sh [--gate | --self-test]
#   (no argument)  print the inventory; exit 1 on an unclassified prod hit
#   --gate         the same, and exit 1 also while a prod hit is store-path
#   --self-test    run the cases of the script on small fixture trees
# The script can run from any directory. It prints repo-relative paths only.
# It needs bash, awk (BSD awk, mawk or gawk; the GitHub runner has gawk, where
# RT is a built-in name), grep, find and sort. It does not need cargo or rg.
#
# Kinds of hits (from the path and the #[cfg(test)] regions):
#   prod   a hit in production code
#   test   a hit in a test file, a #[cfg(test)] region or
#          crates/storage/src/conformance.rs (the conformance feature)
#   bench  a hit under benchmarks/
#
# Classes of prod hits (from the RULES table below; the first rule that
# matches the file, the enclosing fn and the text of a hit wins):
#   local-backend  the storage layer and the directory backend of slicefs
#   host-local     local by contract (D8), or host scratch
#   not-storage    user files, mount points, mutexes, library lookup
#   store-path     a std::fs call on a store path; none is left after plans
#                  43-04 and 43-05, and the rules of this class stay as guards
#   unclassified   no rule matches
# A test hit has the class test, a bench hit the class bench.
#
# Output records, separated by a tab, in this order:
#   hit <kind> <file>:<line> <class> <fn> <text>     (fn is - outside a fn)
#   file <file> <prod> <test> <bench>
#   rule <class> <hits> <reason>                     (one for each rule)
#   observer <name> <mem_shared.rs line>
#   switch <name> <mem_shared.rs line> <file>:<line> <enclosing fn> <test|helper|prod> <via>
#   check <name> found <file>:<line>                 (or: check <name> missing)
#   total prod=<n> test=<n> bench=<n> local-backend=<n> host-local=<n>
#         not-storage=<n> store-path=<n> unclassified=<n> switches=<n> sites=<n>
#
# Exit code: 0 when complete. 1 when a prod hit is unclassified, a pub fn of
# impl MemShared is in neither list (or a listed name is not there), a D8 name
# is missing or awk fails. With --gate, also 1 while a prod hit is store-path.
# 2 on a usage error.

SELF="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"
cd "$(dirname "$0")/.." || exit 2
export LC_ALL=C

TAB=$(printf '\t')

GATE=0
# --fixture is internal: only --self-test sets it. A fixture tree has no
# mem_shared.rs and no D8 names, so it turns those two checks off.
CHECKS=1
MODE=run
for arg in "$@"; do
  case "$arg" in
    --gate) GATE=1 ;;
    --self-test) MODE=self-test ;;
    --fixture) CHECKS=0 ;;
    *)
      echo "usage: storage-inventory.sh [--gate | --self-test]" >&2
      exit 2
      ;;
  esac
done

# The storage call pattern. awk reads it from the environment (not from -v),
# because BSD awk changes the escapes in a -v value. The positional I/O names
# count only as method calls, statfs and statvfs only as libc calls or types,
# and OpenOptions only as OpenOptions::new (a std::fs import matches std::fs
# or fs::), so the struct OpenOptions of storage_engine, the fn names
# compute_statfs and test_write_at and the FUSE callback statfs are no hits.
PATTERN='std::fs|[^a-z_]fs::|File::(open|create|options)|OpenOptions::new|sync_all|sync_data|set_len|FileExt|[.](read_at|write_at|read_exact_at|write_all_at)[(]|fcntl|libc::f?stat(v)?fs|tempfile|TryLockError|try_lock|flock|libc::(open|fsync|fdatasync|rename|unlink|mkdir|fallocate|ftruncate|pwrite|pread)|memmap2|Mmap|[.]exists[(][)]|[.]is_dir[(][)]|BufReader'
export PATTERN

# The fault switches of impl MemShared, the pub fns that change its behavior
# (18 names).
SWITCHES='set_space_left fail_reads fail_reads_after clear_fail_reads_after
  fail_read_once_after take_fail_read_once_after fail_writes fail_next_writes
  fail_write_after fail_next_swaps fail_swap_after hold_writes hold_swaps
  hold_reads hold_with_no_cap fail_removes crash damage'

# The other pub fns of impl MemShared: they read state or build the value
# (7 names).
OBSERVERS='new fired pack_bytes pack_count held_writes held_swaps held_reads'

MEMSHARED=crates/storage/src/mem_shared.rs

# Names that D8 lists as local by contract. Each must be found in crates/*/src.
D8_NAMES=('gc-tmp' 'rehash-tmp' '"ctl"' 'gc.request' 'gc.running'
  'gc.result' 'gc.active' 'FORMAT' 'TryLockError' 'struct Flock' 'extsort')

# The classes of prod hits. One rule on each line:
#   <file ERE> @ <fn ERE> @ <text ERE> @ <class> @ <reason>
# The file and fn EREs match the whole name; * matches any fn or any text.
# The text ERE matches a part of the source line. The first rule that matches
# wins, so a rule for some lines of a fn comes before the rule for that fn.
# No rule may match all hits of a file that has store-path hits: a new call
# in such a file must come out unclassified.
read -r -d '' RULES <<'RULES_END'
crates/storage/src/[^/]*[.]rs@*@*@local-backend@the storage layer: directory, journal, scratch and memory backends
crates/slicefs/src/backend[.]rs|crates/slicefs/src/backend/dir[.]rs@*@*@local-backend@the directory backend of slicefs
crates/slicefs/src/location[.]rs@place_of@*@local-backend@the home key of a directory store
crates/slicefs/src/ctl[.]rs@*@*@host-local@the ctl/ spool of the host (D8)
crates/slicefs/src/header[.]rs@-@struct Flock@host-local@the store.lock file lock of the host (D8)
crates/slicefs/src/header[.]rs@try_store_lock|lock_file|lock_file_in|lock_file_in_for_test|lock_result@*@host-local@the store.lock file lock of the host (D8)
crates/storage-engine/src/tasks[.]rs@memory_limit@std::fs::read_to_string[(]path[)]@host-local@read the host cgroup memory limits for optional task admission
crates/storage-s3/src/windows[.]rs@read@stream[.]try_lock[(][)]@not-storage@nonblocking Rust mutex for an in-memory pack cursor
crates/storage-engine/src/liveness[.]rs@*@*@host-local@the liveness files of the host
crates/storage-engine/src/branch_log[.]rs@*@*@host-local@the branch journal in the host home
crates/object-core/src/extsort[.]rs@*@*@host-local@the run files of the external sort, host scratch (D8)
crates/slicefs/src/spill_map[.]rs@*@*@host-local@the run files of a spill map, host scratch
crates/slicefs/src/tar/tree[.]rs@-|flush|read@*@host-local@the path log of the hard links of a tar walk, host scratch
crates/slicefs/src/seed[.]rs@store_view@*@host-local@the scratch folder of the tar walk of a seed view (removed at the end), host scratch
crates/slicefs/src/seed[.]rs@repeat@*@host-local@the private scratch folder of the kept nodes of a seed repeat (new for each run, mode 0700, removed at the end), host scratch
crates/slicefs/src/roots[.]rs@tar_of_commit@tempfile::Builder::new[(][)][.]prefix[(]@host-local@the scratch folder of the tar walk of root tar (removed at the end), host scratch
crates/storage-engine/src/snapshot[.]rs@*@*@host-local@the spool file and scratch files of a snapshot object build, host scratch
crates/storage-engine/src/snap_make[.]rs@make_keeping@*@host-local@the spool file of the snapshot object of a commit, host scratch, read back and sent to the backend
crates/storage-engine/src/pack_list[.]rs@*@*@host-local@the index entries of a pack-list build, host scratch, read back into the index object
crates/storage-engine/src/reader[.]rs@open@SnapFile::open@not-storage@the open of the snapshot object of a reader (SnapFile): a backend read, no std::fs call
crates/storage-engine/src/dedup[.]rs@open@SnapFile::open_with@not-storage@the open of a base snapshot object of a lean writer (SnapFile, D-9): a backend read, no std::fs call
crates/storage-s3/src/shared[.]rs|crates/storage-engine/src/conformance/sim[.]rs@snap_write|upload_snap|send_parts@std::fs::File@host-local@the spool file of a snapshot object that a backend stores, host scratch
crates/storage-s3/src/shared[.]rs@send_part@from: &std::fs::File@host-local@the same host scratch snapshot spool passed to a multipart worker
crates/storage-s3/src/shared[.]rs@send_parts@self[.]multipart_parallel[.]try_lock[(][)]@not-storage@the in-memory mutex limiting extra multipart concurrency on one S3 handle
crates/storage-engine/src/store_index[.]rs@write@*@host-local@the spool file of a store index filter object, host scratch, sent to the backend (#709)
crates/storage-engine/src/store_index[.]rs@compact_deltas@SnapFile::open_with@not-storage@the delta-only index maintenance opens a snapshot through the storage backend (#729)
crates/storage-engine/src/conformance/counting[.]rs@*@*@host-local@a counting backend wrapper of the conformance feature (tests only); it passes the spool file of a snapshot object to the backend it wraps
crates/metadata/src/rehash/map[.]rs@*@*@host-local@the rehash map, host scratch
crates/chunk-store/src/engine[.]rs@prepare@create_dir_all[(]&store[.]scratch[)]@host-local@the scratch dir of the chunk store
crates/chunk-store/src/engine[.]rs@drop@remove_dir_all[(]dir[)]@host-local@the scratch dir of the chunk store
crates/chunk-store/src/hash_only[.]rs@*@*@host-local@the kept objects of a hash-only front (host scratch, removed on drop)
crates/slicefs/src/open[.]rs@remove_rehash_tmp@*@host-local@the rehash temp dir in the journal folder (D8)
crates/slicefs/src/rehash[.]rs@remove_tmp@*@host-local@the rehash temp dir in the journal folder (D8)
crates/slicefs/src/rehash[.]rs@dry_run@tempfile::Builder::new[(][)][.]prefix[(]@host-local@the temp dir of a dry run, host scratch
crates/slicefs/src/backend/s3[.]rs@connect@create_dir_all[(]home[)]@host-local@the local home of an S3 store
crates/slicefs/src/branch_read[.]rs@*@dir[.]is_dir[(][)]@host-local@the journal dir of a read-only branch
crates/slicefs/src/mount[.]rs@open_read_only_branch@dir[.]is_dir[(][)]@host-local@the journal dir of a read-only branch
crates/slicefs/src/seed[.]rs@-@use std::os::unix::fs::@not-storage@the source tree of a seed (user files)
crates/slicefs/src/seed[.]rs@run_seed_opts@source_dir|source_meta@not-storage@the source tree of a seed (user files)
crates/slicefs/src/seed[.]rs@-@source_meta: &'a std::fs::Metadata@not-storage@the source tree of a seed (user files)
crates/slicefs/src/seed[.]rs@run|list|entry|link_key|store_file|file_inode_meta|dir_inode_meta|dir_mtime|set_dir_mtime|special_inode_meta@*@not-storage@the source tree of a seed (user files)
crates/storage-engine/src/build[.]rs@*@*@not-storage@import from and export to a user directory
crates/slicefs-cli/src/config_file[.]rs@*@*@not-storage@the config file of the user
crates/slicefs-cli/src/cmd/offline[.]rs@run@File::open[(]&input[)]|BufReader::with_capacity[(]IMPORT_READ_BUF@not-storage@the input tar file of import (a user file)
crates/slicefs/src/roots[.]rs@tar|write|-@File::create[(]self[.]path[)]|remove_file[(]path[)]|file: Option<std::fs::File>@not-storage@the output file of root tar (a user file)
crates/slicefs/src/tar/mount[.]rs@read@self[.]read_at[(]@not-storage@the FUSE read of the .tar file of a --tar mount: TarViewFs::read_at reads the view through the chunk store, no std::fs call
crates/storage-cli/src/main[.]rs@*@*@not-storage@the user files of the storage CLI
crates/slicefs/src/content[.]rs@*@/dev/urandom@not-storage@a read of /dev/urandom
crates/storage-s3/src/lib[.]rs@*@/dev/urandom@not-storage@a read of /dev/urandom
crates/storage-s3/src/lib[.]rs@http_client@std::fs::read[(]path[)]@not-storage@the CA file of the user
crates/storage-s3/src/lib[.]rs@-@use std::fs::File;@not-storage@the import for the /dev/urandom read
crates/slicefs/src/unmount[.]rs@*@canonicalize[(]mountpoint[)]@not-storage@the path of a mount point
crates/slicefs/src/unmount[.]rs@table_points|in_mount_table@*@not-storage@the parent of a mount point and the mount table of the kernel
crates/slicefs/src/unmount[.]rs@zombie@/proc/@not-storage@the state of a process in /proc/<pid>/stat (CR-01 of the Phase 60 review)
crates/slicefs/src/unmount[.]rs@open_files@/proc/|read_link@not-storage@the open files of a daemon in /proc/<pid>/fd (E3 of Phase 61: the lock of one mount)
crates/slicefs/src/unmount[.]rs@argv_of@/proc/@not-storage@the argv of a FUSE-T server in /proc/<pid>/cmdline (R5 of Phase 61: the server of one mount point)
crates/slicefs/src/fuset_watch[.]rs@*@*@not-storage@the mount table and the path of a mount point
crates/slicefs/src/mount[.]rs@prepare_mountpoint|run_joined|run_mount|count_read_only_alone|session_point@mountpoint@not-storage@the mount point dir
crates/slicefs/src/store_host[.]rs@check_mountpoint@canonicalize[(]mountpoint[)]@not-storage@the mount point of a mount request (it must be canonical)
crates/slicefs/src/store_host[.]rs@own_mnt_ns@/proc/self/ns/mnt@not-storage@the mount namespace of this process
crates/slicefs/src/fuset_backend[.]rs@*@*@not-storage@the lookup of the FUSE-T library
crates/slicefs/src/report[.]rs@os_release_text|fuse_device_present@*@not-storage@the OS release file and the FUSE device of this machine (slicefs report)
crates/slicefs-cli/build[.]rs@git_commit@*@not-storage@the git files of the checkout that the build script watches (rerun-if-changed)
crates/slicefs/src/signals[.]rs@*@libc::fcntl@not-storage@fd flags
crates/chunk-store/src/sync[.]rs|crates/chunk-store/src/lock_stats[.]rs@*@try_lock|TryLockError@not-storage@a std::sync mutex
crates/metadata/src/store[.]rs@*@apply_lock[.]try_lock@not-storage@a std::sync mutex
crates/slicefs/src/filesystem[.]rs@*@shared[.](reader[.])?try_lock@not-storage@a std::sync mutex
crates/slicefs/src/filesystem[.]rs@test_readers_unlocked@readers[.]try_lock@not-storage@a std::sync mutex (the readers map, a test probe)
crates/slicefs/src/filesystem[.]rs@setattr_size_logged@ns[.]try_lock@not-storage@a namespace stripe lock (std::sync mutex)
crates/slicefs/src/filesystem[.]rs@new_entry@ns[.]try_lock@not-storage@a namespace stripe lock (std::sync mutex)
crates/slicefs/src/filesystem[.]rs@lock_cell@state[.]try_lock@not-storage@the lock of a file cell (a shim mutex)
crates/slicefs/src/filesystem[.]rs@try_lock_cell@try_lock@not-storage@the lock of a file cell (a shim mutex), tried with no wait
crates/slicefs/src/filesystem[.]rs@with_inode_locked@try_lock_cell@not-storage@the lock of a file cell (a shim mutex), only tried under a stripe (WR-01 of Phase 72)
crates/slicefs/src/locks[.]rs@try_lock@try_lock@not-storage@a namespace stripe lock (std::sync mutex)
crates/slicefs/src/filesystem[.]rs@hold_shared_until@TryLockError@not-storage@a std::sync lock of the commit gate (a bounded wait)
crates/slicefs/src/filesystem[.]rs@try_shared@TryLockError@not-storage@a std::sync lock of the commit gate (one ask of the gate wait, #839)
crates/slicefs/src/header[.]rs@refuse_format_file|has_engine_dirs|has_data|only_engine_leftovers|install_new@*@store-path@the store dir checks and create of header.rs (43-05)
crates/slicefs/src/content[.]rs@require_store@*@store-path@the store dir probes of require_store (43-05)
crates/slicefs/src/content[.]rs@fs_space@*@store-path@the free space of the store dir (43-04)
crates/slicefs/src/seed[.]rs@run_seed_full@create_dir_all[(]store_path[)]@store-path@the create of the store dir of a seed (43-05)
crates/slicefs/src/seed[.]rs@has_refs@*@store-path@the ref probe of a seed (43-05, 49-07)
crates/slicefs/src/rehash[.]rs@classify_dst@*@store-path@the empty-target check of rehash (43-05)
crates/slicefs/src/rehash[.]rs@rehash_report_with@canonicalize|create_dir_all[(]dst[)]|sync_all@store-path@the target store dir of rehash (43-05)
crates/slicefs/src/mount[.]rs|crates/slicefs/src/stats[.]rs|crates/slicefs/src/scrub[.]rs@*@dictionary[.]bin@store-path@a probe of the pre-v2 format (43-04)
crates/slicefs/src/filesystem[.]rs@dir_space@*@store-path@the free space of the store dir (43-04)
RULES_END

# The cases of --self-test. Each case writes fixtures into a fresh tree that
# holds a copy of this script, runs the copy and checks the exit codes and
# the classes.
self_test() {
  local t fails=0 out rc rcg
  t=$(mktemp -d "${TMPDIR:-/tmp}/storage-inv-self.XXXXXX") || exit 2
  trap 'rm -rf "$t"' EXIT
  # fixture <file> <content>: one fixture file in a fresh tree.
  fresh() {
    rm -rf "$t/tree"
    mkdir -p "$t/tree/scripts"
    cp "$SELF" "$t/tree/scripts/storage-inventory.sh"
  }
  fixture() {
    mkdir -p "$t/tree/$(dirname "$1")"
    printf '%s\n' "$2" > "$t/tree/$1"
  }
  # run_case <name> <want default rc> <want gate rc> <want hit class>
  # The stderr of both runs goes to files; a failed case prints them.
  run_case() {
    out=$(bash "$t/tree/scripts/storage-inventory.sh" --fixture 2> "$t/err")
    rc=$?
    bash "$t/tree/scripts/storage-inventory.sh" --fixture --gate > /dev/null 2> "$t/err-gate"
    rcg=$?
    local cls
    cls=$(printf '%s\n' "$out" | awk -F"$TAB" '$1 == "hit" { print $4 }' | sort -u | tr '\n' ' ')
    if [ "$rc" = "$2" ] && [ "$rcg" = "$3" ] && [ "$cls" = "$4 " ]; then
      echo "ok    $1"
    else
      echo "FAIL  $1: default=$rc (want $2) gate=$rcg (want $3) classes=[$cls] (want [$4 ])"
      sed 's/^/      stderr: /' "$t/err"
      sed 's/^/      stderr (--gate): /' "$t/err-gate"
      fails=$((fails + 1))
    fi
  }

  fresh
  fixture crates/storage/src/local.rs 'pub fn open(p: &Path) -> File {
    std::fs::File::open(p).unwrap()
}'
  run_case "a classed prod hit passes both modes" 0 0 local-backend

  fresh
  fixture crates/other/src/lib.rs 'pub fn probe(p: &Path) -> bool {
    std::fs::metadata(p).is_ok()
}'
  run_case "an unclassified prod hit fails both modes" 1 1 unclassified

  fresh
  fixture crates/slicefs/src/filesystem.rs 'fn dir_space(path: &Path) -> u64 {
    let mut sv: libc::statvfs = unsafe { std::mem::zeroed() };
    0
}'
  run_case "a store-path hit passes the default mode and fails the gate" 0 1 store-path

  fresh
  fixture crates/other/src/lib.rs 'pub fn add(a: u32) -> u32 {
    a + 1
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_a_file() {
        let _ = std::fs::read("x");
    }
}'
  run_case "a hit in a cfg(test) mod is test and passes both modes" 0 0 test

  fresh
  fixture crates/slicefs/src/header.rs 'fn install_new(store: &Path) {
    if store.is_absolute() {
        std::fs::create_dir_all(store).unwrap();
    }
}

pub(crate) struct Flock(pub(crate) std::fs::File);'
  run_case "the fn of a line ends with the fn (a struct after a fn is not in it)" 0 1 "host-local store-path"

  fresh
  fixture crates/slicefs/src/header.rs 'fn lock_file_in(home: &Path) -> File {
    std::fs::File::open(home).unwrap()
}

pub(crate) fn other(p: &Path) -> bool {
    std::fs::metadata(p).is_ok()
}'
  run_case "a new fn in a file with rules is unclassified" 1 1 "host-local unclassified"

  fresh
  fixture crates/storage-s3/src/shared.rs 'fn send_part(from: &std::fs::File) {
    let _ = from;
}
fn send_parts(&self) {
    let permit = self.multipart_parallel.try_lock().ok();
}'
  run_case "multipart worker spool and admission mutex are classified" 0 0 "host-local not-storage"

  fresh
  fixture crates/storage-s3/src/shared.rs 'fn send_part(from: &std::fs::File) {
    let _ = from;
    std::fs::read("unexpected-store-path").unwrap();
}
fn send_parts(&self) {
    let permit = self.multipart_parallel.try_lock().ok();
    self.other.try_lock().unwrap();
}'
  run_case "multipart rules do not classify other filesystem calls or locks" 1 1 "host-local not-storage unclassified"

  if [ "$fails" -gt 0 ]; then
    echo "INVENTORY self-test FAILED: $fails case(s)"
    exit 1
  fi
  echo "INVENTORY self-test ok"
  exit 0
}

if [ "$MODE" = self-test ]; then
  self_test
fi

SCR=$(mktemp -d "${TMPDIR:-/tmp}/storage-inv.XXXXXX") || exit 2
trap 'rm -rf "$SCR"' EXIT
RC=0
printf '%s\n' "$RULES" > "$SCR/rules"

# One awk program for each file. It finds the test regions and the enclosing
# fn of each line, prints the raw hits and the call sites of the switches.
# A test region is the item after a #[cfg(test)] or #[cfg(all(test, ...))]
# line (a "mod name {" block, or a single line item). cfg(any(test, ...)) and
# cfg(not(test)) are not test-only. The enclosing fn ends when the brace depth
# comes back to the depth of its fn line, so a line after a fn has no fn name
# (or the name of the outer fn).
read -r -d '' AWKPROG <<'AWK_END'
function strip(s) {
  sub(/[ \t]\/\/.*$/, "", s)
  gsub(/"([^"\\]|\\.)*"/, "\"\"", s)
  gsub(/'[^'\\]'/, "''", s)
  gsub(/'\\.'/, "''", s)
  return s
}
# The test fns of the same file that call the helper hn (one level).
function resolve(hn, hl,   re, j, mj, tn, v) {
  re = "(^|[^A-Za-z0-9_])" hn "[ \t]*[(]"
  v = ""
  for (j = 1; j <= NR; j++) {
    if (j == hl || L[j] ~ /^[ \t]*\/\//) continue
    mj = L[j]
    sub(/[ \t]\/\/.*$/, "", mj)
    if (mj ~ re && FL[j] > 0 && FL[j] != hl && ISTEST[FL[j]]) {
      tn = FN[j]
      if (index("," v ",", "," tn ",") == 0) v = (v == "" ? tn : v "," tn)
    }
  }
  return (v == "" ? "unresolved" : v)
}
{ L[NR] = $0 }
END {
  pat = ENVIRON["PATTERN"]
  nn = split(names, NM, " ")
  depth = 0; armed = 0; intest = 0; tstart = 0; sawopen = 0
  lasttest = 0; sp = 0
  for (i = 1; i <= NR; i++) {
    line = L[i]
    cmt = (line ~ /^[ \t]*\/\//)
    s = strip(line)
    if (!cmt && s ~ /^[ \t]*#\[/) {
      if (s ~ /#\[cfg\((all\()?test[,)]/ && !intest) armed = 1
      if (s ~ /#\[([a-z_]+::)*test(\(.*\))?\]/) lasttest = i
    } else if (!cmt && armed && s !~ /^[ \t]*$/) {
      armed = 0; intest = 1; tstart = depth; sawopen = 0
    }
    TI[i] = intest
    if (!cmt && match(s, /(^|[^A-Za-z0-9_])fn[ \t]+[A-Za-z_][A-Za-z0-9_]*/)) {
      piece = substr(s, RSTART, RLENGTH)
      sub(/^.*fn[ \t]+/, "", piece)
      sp++; SN[sp] = piece; SD[sp] = depth; SO[sp] = 0; SL[sp] = i
      ISTEST[i] = (lasttest > 0 && i - lasttest <= 3)
    }
    FN[i] = (sp > 0 ? SN[sp] : "-"); FL[i] = (sp > 0 ? SL[sp] : 0)
    if (!cmt) {
      t = s
      o = gsub(/[{]/, "{", t)
      c = gsub(/[}]/, "}", t)
      depth += o - c
      if (sp > 0 && !SO[sp] && o > 0) SO[sp] = 1
      while (sp > 0 && SO[sp] && depth <= SD[sp]) sp--
      if (sp > 0 && !SO[sp] && s ~ /;[ \t]*$/) sp--
      if (intest) {
        if (o > 0) sawopen = 1
        if (sawopen && depth <= tstart) intest = 0
        else if (!sawopen && s ~ /;[ \t]*$/) intest = 0
      }
    }
  }
  if (depth != 0) {
    printf "storage-inventory: unbalanced braces in %s (depth %d at the end)\n", f, depth > "/dev/stderr"
    bad = 1
  }
  for (i = 1; i <= NR; i++) {
    line = L[i]
    if (line ~ /^[ \t]*\/\//) continue
    m = line
    sub(/[ \t]\/\/.*$/, "", m)
    if (m ~ pat) {
      k = kind
      if (TI[i] && kind == "prod") k = "test"
      x = line
      gsub(/\t/, " ", x)
      sub(/^ +/, "", x)
      printf "raw\t%s\t%s:%d\t%s\t%s\n", k, f, i, FN[i], x
    }
  }
  for (i = 1; i <= NR; i++) {
    if (L[i] ~ /^[ \t]*\/\//) continue
    m = L[i]
    sub(/[ \t]\/\/.*$/, "", m)
    for (k = 1; k <= nn; k++) {
      if (index(m, "." NM[k] "(") > 0) {
        if (FL[i] > 0 && ISTEST[FL[i]]) sk = "test"
        else if (TI[i] || kind == "test" || kind == "bench") sk = "helper"
        else sk = "prod"
        via = "-"
        if (sk == "helper" && FL[i] > 0) {
          if (!(FL[i] in VIA)) VIA[FL[i]] = resolve(FN[i], FL[i])
          via = VIA[FL[i]]
        }
        printf "site\t%s\t%s:%d\t%s\t%s\t%s\n", NM[k], f, i, FN[i], sk, via
      }
    }
  }
  if (bad) exit 1
}
AWK_END

# The classes. The rules file comes first; then the raw hits. Each prod hit
# gets the class of the first rule that matches. The output is the hit
# records, the file records and the rule records, in that order, then one
# line "counts <class>=<n> ..." for the total.
read -r -d '' CLASSPROG <<'CLASS_END'
FNR == NR {
  if ($0 == "") next
  n = split($0, P, "@")
  if (n != 5) {
    printf "storage-inventory: bad rule (%d fields): %s\n", n, $0 > "/dev/stderr"
    bad = 1
    next
  }
  nr++
  RFILE[nr] = "^(" P[1] ")$"; RFN[nr] = P[2]; RTEXT[nr] = P[3]; RCLS[nr] = P[4]; RWHY[nr] = P[5]
  if (RFN[nr] != "*") RFN[nr] = "^(" RFN[nr] ")$"
  RHITS[nr] = 0
  next
}
$1 == "raw" {
  kind = $2; loc = $3; fn = $4; text = $5
  file = loc; sub(/:[0-9]+$/, "", file)
  if (kind == "test") cls = "test"
  else if (kind == "bench") cls = "bench"
  else {
    cls = "unclassified"
    for (r = 1; r <= nr; r++) {
      if (file !~ RFILE[r]) continue
      if (RFN[r] != "*" && fn !~ RFN[r]) continue
      if (RTEXT[r] != "*" && text !~ RTEXT[r]) continue
      cls = RCLS[r]; RHITS[r]++
      break
    }
  }
  printf "hit\t%s\t%s\t%s\t%s\t%s\n", kind, loc, cls, fn, text
  CNT[kind]++
  if (kind == "prod") CNT[cls]++
  if (!(file in FK)) { FK[file] = 1; FO[++nf] = file }
  FC[file, kind]++
}
END {
  for (i = 1; i <= nf; i++)
    printf "file\t%s\t%d\t%d\t%d\n", FO[i], FC[FO[i], "prod"], FC[FO[i], "test"], FC[FO[i], "bench"]
  for (r = 1; r <= nr; r++) printf "rule\t%s\t%d\t%s\n", RCLS[r], RHITS[r], RWHY[r]
  printf "counts\tprod=%d\ttest=%d\tbench=%d\tlocal-backend=%d\thost-local=%d\tnot-storage=%d\tstore-path=%d\tunclassified=%d\n",
    CNT["prod"], CNT["test"], CNT["bench"], CNT["local-backend"], CNT["host-local"],
    CNT["not-storage"], CNT["store-path"], CNT["unclassified"]
  if (bad) exit 1
}
CLASS_END

ROOTS=
for d in crates benchmarks; do
  [ -d "$d" ] && ROOTS="$ROOTS $d"
done
if [ -z "$ROOTS" ]; then
  echo "storage-inventory: no crates/ or benchmarks/ dir" >&2
  exit 1
fi
# shellcheck disable=SC2086
find $ROOTS \( -name target -o -name node_modules \) -prune -o -name '*.rs' -print \
  | sort > "$SCR/files"

: > "$SCR/all"
while IFS= read -r f; do
  case "$f" in
    benchmarks/*) kind=bench ;;
    */tests/* | */examples/* | */benches/* | *_tests.rs) kind=test ;;
    crates/storage/src/conformance.rs) kind=test ;;
    *) kind=prod ;;
  esac
  awk -v f="$f" -v kind="$kind" -v names="$(echo $SWITCHES)" \
    "$AWKPROG" "$f" >> "$SCR/all" || RC=1
done < "$SCR/files"

awk -F"$TAB" '$1 == "raw"' "$SCR/all" > "$SCR/raw"
awk -F"$TAB" "$CLASSPROG" "$SCR/rules" "$SCR/raw" > "$SCR/classed" || RC=1
grep -v '^counts' "$SCR/classed"
COUNTS=$(awk -F"$TAB" '$1 == "counts"' "$SCR/classed" | cut -f2-)

NUNCL=$(awk -F"$TAB" '$1 == "hit" && $2 == "prod" && $4 == "unclassified"' "$SCR/classed" | wc -l | tr -d ' ')
NSTORE=$(awk -F"$TAB" '$1 == "hit" && $2 == "prod" && $4 == "store-path"' "$SCR/classed" | wc -l | tr -d ' ')

NSW=0
NSITES=0
if [ "$CHECKS" = 1 ]; then
  # The pub fns of impl MemShared, with their lines. Each one must be a switch
  # or an observer. A new pub fn in neither list is an error, so that a new
  # switch cannot escape the inventory.
  awk '
    /^impl MemShared \{/ { on = 1; next }
    on && /^\}/ { on = 0 }
    on && /^    pub fn [a-z_0-9]+/ { n = $3; sub(/[(<].*$/, "", n); print n "\t" NR }
  ' "$MEMSHARED" > "$SCR/mem" 2> /dev/null
  if [ ! -s "$SCR/mem" ]; then
    echo "storage-inventory: no pub fn found in impl MemShared of $MEMSHARED" >&2
    RC=1
  fi
  while IFS="$TAB" read -r name ln; do
    case " $(echo $SWITCHES $OBSERVERS) " in
      *" $name "*) ;;
      *)
        echo "storage-inventory: new MemShared pub fn not in a list: $name" >&2
        RC=1
        ;;
    esac
  done < "$SCR/mem"
  for name in $SWITCHES $OBSERVERS; do
    if ! awk -F"$TAB" -v n="$name" '$1 == n { f = 1 } END { exit !f }' "$SCR/mem"; then
      echo "storage-inventory: listed name not in impl MemShared: $name" >&2
      RC=1
    fi
  done

  # The line of a MemShared pub fn in mem_shared.rs.
  memline() {
    awk -F"$TAB" -v n="$1" '$1 == n { print $2; exit }' "$SCR/mem"
  }

  for name in $(printf '%s\n' $OBSERVERS | sort); do
    printf 'observer\t%s\t%s\n' "$name" "$(memline "$name")"
  done

  for name in $(printf '%s\n' $SWITCHES | sort); do
    NSW=$((NSW + 1))
    dl=$(memline "$name")
    n=$(awk -F"$TAB" -v n="$name" '$1 == "site" && $2 == n' "$SCR/all" | wc -l | tr -d ' ')
    if [ "$n" -eq 0 ]; then
      printf 'switch\t%s\t%s\t-\t-\tnone\t-\n' "$name" "$dl"
    else
      NSITES=$((NSITES + n))
      awk -F"$TAB" -v n="$name" -v dl="$dl" -v t="$TAB" \
        '$1 == "site" && $2 == n { print "switch" t n t dl t $3 t $4 t $5 t $6 }' "$SCR/all"
    fi
  done

  # D8 cross-check: each name must be found in crates/*/src. The first hit in
  # sorted order is printed. A hit in a comment does not count, and a name
  # that starts or ends with a letter, digit or _ must not touch another such
  # character (so FORMAT does not match FORMAT_VERSION).
  CODE_HIT='{
    t = $0; sub(/^[^:]*:[^:]*:/, "", t)
    if (t ~ /^[ \t]*\/\//) next
    sub(/[ \t]\/\/.*$/, "", t)
    n = ENVIRON["D8_NAME"]; len = length(n); st = 1
    while ((p = index(substr(t, st), n)) > 0) {
      at = st + p - 1
      b = (at > 1) ? substr(t, at - 1, 1) : ""
      a = substr(t, at + len, 1)
      if (!(b ~ /[A-Za-z0-9_]/ && n ~ /^[A-Za-z0-9_]/) && !(a ~ /[A-Za-z0-9_]/ && n ~ /[A-Za-z0-9_]$/)) { print; next }
      st = at + 1
    }
  }'
  for name in "${D8_NAMES[@]}"; do
    hit=$(grep -rnF --include='*.rs' -- "$name" crates/*/src 2> /dev/null \
      | sort -t: -k1,1 -k2,2n | D8_NAME="$name" awk "$CODE_HIT" | sed -n 1p | cut -d: -f1,2)
    if [ -n "$hit" ]; then
      printf 'check\t%s\tfound\t%s\n' "$name" "$hit"
    else
      printf 'check\t%s\tmissing\n' "$name"
      RC=1
    fi
  done
fi

printf 'total\t%s\tswitches=%d\tsites=%d\n' "$COUNTS" "$NSW" "$NSITES"

if [ "$NUNCL" -gt 0 ]; then
  echo "storage-inventory: $NUNCL prod hit(s) unclassified" >&2
  RC=1
fi
if [ "$GATE" = 1 ] && [ "$NSTORE" -gt 0 ]; then
  echo "storage-inventory: gate: $NSTORE prod hit(s) store-path" >&2
  RC=1
fi

exit "$RC"
