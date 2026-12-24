# Review of the unsafe code

## What this is

This document is the written review of the `unsafe` code of SliceFS that
Miri does not execute. It covers every crate of the build: metadata,
storage-engine, slicefs, slicefs-cli, the benchmark tools and the vendored
fuser.

Miri runs the lib tests of chunk-store and metadata (Safety job `miri`,
script `scripts/safety/miri.sh`). The Safety workflow is the release gate:
`release.yml` calls it before it makes a `v*` tag. It also runs on a `v*`
tag, each night on `develop`, and when a person starts it by hand. A
developer can run each script locally. Miri cannot run a foreign
function that it does not model, a file-backed `mmap` or a FUSE mount. For
that code, this review gives the safety argument in words.

Other Safety jobs check the same code from other sides: `clippy`
(rows `clippy-linux`, `clippy-macos`), `model`, `tsan`, `deadlock`, `kani`
and `coverage`. The
CI workflow (pushes and PRs to `main` and `develop`) runs the tests on
Linux (job `linux`, in Docker, with a FUSE
smoke test and pjdfstest) and on macOS (job `macos`, `cargo test` and the
FUSE-T build).

## How to read an entry

Each entry has four fields:

- **File and item**: the file and the function or type. Entries name the
  function, not a line number, because line numbers change.
- **What it does**: the operation in one or two sentences.
- **Safety argument**: the invariant that makes the operation sound, and
  why that invariant holds.
- **How it is tested**: a test name and the job that runs it, or why no
  test can reach it.

A **Note** is a weak point that is not a memory-safety bug. A note that
needs a code change is a follow-up. This review changes no code.

## How the counts are kept

The section "Counts" has one line per `.rs` file that has the word
`unsafe` at least once. The number is the count of `unsafe` word tokens in
the file (`grep -ow unsafe`), comments included. The script
`scripts/safety/unsafe-count.sh` counts the tokens again and compares them
with these lines. A file whose count differs, or a file that is on one side
only, fails the script. `scripts/safety/clippy.sh` runs it. Thus the Safety
job `clippy` (in a release or a manual run) fails on Linux and macOS when
the code has an `unsafe` token that this review does not count. Add or change a review entry, then change
the count line.

## chunk-store

chunk-store `src` has no `unsafe`. The file layer of the old store
(the `mmap` and `madvise` of index run files, the hole punch and
`F_FULLFSYNC`) was deleted with that store, and its entries went with it. The Miri gate for this crate runs the lock shim tests
(`sync::tests::`).

## metadata

### store.rs: `getuid` and `getgid` in `DictMetadataStore::new`

- **File and item**: `crates/metadata/src/store.rs`,
  `DictMetadataStore::new`, one line with two `unsafe` blocks.
- **What it does**: reads the real user and group ID of the process for the
  owner of the root inode.
- **Safety argument**: The calls take no argument and touch no memory of
  the caller. POSIX says that they always succeed. The `cfg(not(unix))`
  branch uses `(0, 0)` and has no `unsafe`.
- **How it is tested**: every test that makes a new metadata store, in
  `cargo test` of the CI jobs `linux` and `macos`. Miri does not support
  `getgid`.

## storage

### journal.rs: `pwritev` and `sync_file_range` on Linux

- **File and item**: the file `journal.rs` in `src` of the crate `storage`:
  `write_frame` and `start_writeback`. Each has one `unsafe` block. They are
  for 64-bit Linux only, and Miri does not compile them.
- **What it does**: `write_frame` writes the header and the data of one
  write-log record with one `pwritev` call at the offset of the record.
  `start_writeback` asks the kernel to start the write to disk of the full
  8 MiB parts of the log (`SYNC_FILE_RANGE_WRITE`). It does not wait, and it
  does not make a record durable: only `sync` does that.
- **Safety argument**: For `pwritev`: the two `iovec` values point to the
  header array and the data slice. Both stay valid during the call, and the
  call only reads them. The count is 2, the length of the local array. The
  file descriptor is borrowed from a `File` that stays open during the call.
  The offset is changed to `i64` with a check. A short write or an error
  goes to the portable path, which writes the whole record again at the same
  offsets. For `sync_file_range`: the call gets the descriptor of an open
  `File` and a range that starts at or after 0 and has a length of more
  than 0. It reads no memory of the process. Its result is not used: it is a
  hint only.
- **How it is tested**: the tests of `journal::tests` (for example
  `sparse_and_dense_records_reopen_and_survive_a_cut`,
  `a_cut_at_any_byte_leaves_the_whole_records_before_it` and
  `a_failed_append_leaves_nothing`) run these paths in `cargo test` of the
  CI job `linux` (in Docker). On macOS the portable path runs.

## storage-engine

### liveness.rs: `sysctlbyname` and `gethostuuid` on macOS

- **File and item**: the file `liveness.rs` in `src` of the crate
  `storage-engine`, the module `macos`: `boot` and `machine`. Each has one
  `unsafe` block. They are for macOS only.
- **What it does**: `boot` reads the text of `kern.bootsessionuuid`. This id
  is new at each boot. `machine` reads the platform UUID (universally unique
  id) of the machine. Both give input to the liveness proof of a lease
  (issue #313). The code changes each value into digests. It does not store
  or print the raw value.
- **Safety argument**: For `sysctlbyname`: the name is a C string literal
  that ends with NUL. The output buffer is a local array of 64 bytes. `len`
  is a valid place that holds the size of the buffer. Thus the call writes
  at most 64 bytes. The code reads only the first `len` bytes that the call
  set. It passes no new value (a null pointer and size 0). For
  `gethostuuid`: the buffer is a local array of 16 bytes. This is the size
  that the call writes. The `timespec` is a local value that stays valid
  during the call. If the call fails, it gives no id.
- **How it is tested**: `liveness::tests::the_system_has_a_boot_id` and
  `liveness::macos::tests::macos_has_a_machine_id` run in `cargo test` of the
  CI (continuous integration) job `macos`. The second test compares the value
  with the value that `ioreg` prints. Miri (a checker for memory errors in
  Rust code) does not run this crate.

## slicefs

The daemon code is in the crate `slicefs`. The crate `slicefs-cli` is a thin
binary and has no `unsafe` in `src`.

### alloc_tune.rs: `mallopt` in `tune_at_start`

- **File and item**: `crates/slicefs/src/alloc_tune.rs`,
  `tune_at_start`, `cfg(all(target_os = "linux", target_env = "gnu"))`.
  This is Linux-only code.
- **What it does**: sets the glibc mmap threshold to 128 KiB.
- **Safety argument**: `mallopt` takes two integers. glibc owns the
  allocator state and locks it. The result is checked (`1` is success).
- **How it is tested**: `alloc_tune_tests::tune_at_start_fixes_the_mmap_threshold`
  in the CI job `linux`.

### alloc_tune.rs: `mallinfo2` in `stats`

- **File and item**: `alloc_tune.rs`, `stats`, the glibc block. This is
  Linux-only code.
- **What it does**: reads the glibc allocator numbers.
- **Safety argument**: `mallinfo2` takes no pointer and returns a struct by
  value.
- **How it is tested**: `alloc_tune_tests::stats_show_a_live_heap` in the CI
  job `linux`.

### alloc_tune.rs: `zeroed` and `malloc_zone_statistics` in `stats`

- **File and item**: `alloc_tune.rs`, `stats`, the macOS block (two
  `unsafe` blocks).
- **What it does**: reads the numbers of all malloc zones into a
  `malloc_statistics_t`.
- **Safety argument**: All-zero is a valid value of this C struct (plain
  integers). A null zone means all zones. `&mut s` is a valid out pointer
  for the call.
- **How it is tested**: `alloc_tune_tests::stats_show_a_live_heap` in the CI
  job `macos`.
- **Note**: the `SAFETY` comment is above the `zeroed` line, not above the
  call. A comment-only follow-up.

### alloc_tune.rs: `zeroed` and `proc_pid_rusage` in `footprint`

- **File and item**: `alloc_tune.rs`, `footprint`, `cfg(target_os =
  "macos")` (two `unsafe` blocks). This is macOS-only code.
- **What it does**: reads the physical footprint of the process and its
  peak into a `rusage_info_v4`.
- **Safety argument**: All-zero is a valid value of this C struct (plain
  integers). The call gets the pid of this process, the flavor
  `RUSAGE_INFO_V4` and a pointer to a `rusage_info_v4`. The flavor and the
  struct type agree, so the kernel writes no more bytes than the struct
  has. The result is checked (`0` is success).
- **How it is tested**: `big_alloc_tests::the_memory_of_big_chunks_goes_back_to_the_system`
  in `cargo test` of the CI job `macos`.

### alloc_tune.rs: `MapBig`, the macOS global allocator

- **File and item**: `alloc_tune.rs`, module `map_big`,
  `cfg(target_os = "macos")`: `map` (one `mmap`), `unmap` (an `unsafe fn`
  and one `munmap`), the `unsafe impl GlobalAlloc for MapBig` with
  `alloc`, `alloc_zeroed`, `dealloc` and `realloc`, and one `unsafe` block
  in the unit test. 17 tokens. This is macOS-only code. Only the `slicefs`
  binary and the test binary `big_alloc_tests` set it as the global
  allocator.
- **What it does**: a block of at least `MAP_THRESHOLD` bytes (1152 KiB
  plus 1) with an alignment of at most 4 KiB gets its own anonymous
  mapping. Its free is an `munmap`. All other blocks go to `System`. A
  `realloc` that has a mapped block on one side or on the two sides makes
  a new block, copies the bytes and frees the old block.
- **Safety argument**:
  - Which path: the function `mapped(layout)` selects the path. `dealloc`
    and `realloc` get the layout of the alloc (`GlobalAlloc` contract), so
    the free always uses the same path as the alloc.
  - Alignment: `mmap` gives a page-aligned address. A page is at least
    4 KiB (16 KiB on Apple silicon). A layout with an alignment above
    4 KiB goes to `System`, also when it is big.
  - Size: `map` and `unmap` use the same `layout.size()`. The kernel rounds
    the length up to a page in the two calls, so `munmap` removes all of
    the mapping.
  - `alloc_zeroed`: a new anonymous mapping (`MAP_ANON`) has only zero
    bytes.
  - Failure: `MAP_FAILED` becomes a null pointer, which tells the caller
    that the alloc failed. The counters do not change.
  - `realloc`: the new layout has the old alignment and `new_size`. The
    `GlobalAlloc` contract makes this a valid layout. The new block is
    live and is not the old block, so `copy_nonoverlapping` is correct. It
    copies `min(old size, new size)` bytes. Then `dealloc` frees the old
    block with the old layout, so the correct path frees it. When the new
    alloc fails, the old block stays live and `realloc` returns null.
  - No unwind and no allocation in the allocator: the paths use only
    atomics and libc calls. An `munmap` that fails means a bad pointer or
    size. Then `unmap` calls `std::process::abort`. Before 2026-12-17 it
    used a `debug_assert_eq!`. That panic could unwind out of `dealloc`
    (not permitted for a global allocator), and its message allocates.
- **How it is tested**: `alloc_tune::map_big::tests::big_blocks_are_mapped_and_counted`
  calls `MapBig` directly. It checks the system path, the zero bytes of a
  mapping, the counters, a `realloc` from small to mapped, from mapped to
  a larger and a smaller mapped block (first and last byte kept) and back
  to small, and the system path for an alignment of 8 KiB.
  `big_alloc_tests` runs the chunk store with `MapBig` as the global
  allocator. These run in `cargo test` of the CI job `macos`. No test can
  make `munmap` fail.

### ctl.rs: `geteuid` in `euid`

- **File and item**: `crates/slicefs/src/ctl.rs`, `euid`.
- **What it does**: reads the effective user ID of the process. A mount
  start compares it with the owner of `<store>/ctl` and refuses a folder of
  another user (review WR-03 of Phase 35).
- **Safety argument**: `geteuid` takes no argument and touches no memory of
  the caller. POSIX says that it always succeeds.
- **How it is tested**: every test that starts a server on a `ctl/` that is
  there already, for example
  `ctl::tests::a_symlink_server_lock_is_removed_and_not_followed`, in
  `cargo test` of the CI jobs `linux` and `macos`.

### host.rs: `gethostname` in `host_name`

- **File and item**: `crates/slicefs/src/host.rs`, `host_name`.
- **What it does**: reads the host name of the machine. A writable mount
  writes the branch with that name, made a valid branch name by
  `branch_of`.
- **Safety argument**: the call gets a pointer to a buffer of 256 bytes that
  this function owns and the length of it. `gethostname` writes at most that
  many bytes and, when the name is as long as the buffer, may leave out the
  ending NUL. The code searches the buffer for the NUL and takes the whole
  buffer when there is none, so it reads no byte that the call did not write.
- **How it is tested**: `host::tests::this_host_has_a_branch_name_or_a_clear_error`
  and every test that seeds or mounts a store (the branch of the host), in
  `cargo test` of the CI jobs `linux` and `macos`.

### fuset_watch.rs: `getfsstat` in `mount_table`

- **File and item**: `crates/slicefs/src/fuset_watch.rs`,
  `mount_table`. `is_mounted`, the unmount watcher and the signal stop
  read the mount table through it. The module is
  `cfg(target_os = "macos")`.
- **What it does**: reads the kernel mount table. For each mount, it gets
  the mount point and the file system id (`f_fsid`).
- **Safety argument**: The first call has a null buffer. It returns only
  the count. The buffer is a `Vec` of `n + 8` zeroed `statfs` (all-zero is
  valid for this C struct). The size given to the kernel is the size of
  that `Vec` in bytes. Thus, the kernel writes at most that many entries.
  The code cuts the `Vec` to the count that the second call returns.
  `f_mntonname` is a fixed array that the kernel ends with a NUL. Thus,
  `CStr::from_ptr` stays inside the array. `fsid_t` is two `i32` values.
  Thus, the `transmute` to `[i32; 2]` has the same size and layout.
- **How it is tested**: `fuset_watch::tests::the_root_is_mounted_and_a_plain_directory_is_not`
  in the CI job `macos`.

### fuset_watch.rs: `sysctlbyname` in `mount_ids`

- **File and item**: `crates/slicefs/src/fuset_watch.rs`, `mount_ids`.
  The watcher and the signal stop use it.
- **What it does**: reads the kernel list of mounts (the sysctl
  `vfs.generic.vfsidlist`). It gets the file system id of each mount. A
  mount stays in this list while an unmount of it runs. This is also true
  when `getfsstat` does not show the mount.
- **Safety argument**: The first call has a null buffer. It writes only
  the size of the list into `len`. The buffer is a `Vec` of `[i32; 2]`. It
  has room for 16 more entries than that size. The second call gets the
  size of that `Vec` in bytes. Thus, the kernel writes at most that many
  bytes. The kernel sets `len` to the number of bytes that it wrote. The
  code cuts the `Vec` to that count.
- **How it is tested**: `fuset_watch::tests::the_kernel_list_of_mounts_has_the_id_of_the_root`
  in the CI job `macos`.

### fuset_watch.rs: the `kill` of `spawn_unmount_watcher`

- **File and item**: `fuset_watch.rs`, `spawn_unmount_watcher`.
- **What it does**: ends the `go-nfsv4` children of this process after the
  mount is gone. It calls `unmount::signal_pid` (below), so this file has no
  `unsafe` block for it (#196).

### signals.rs: `errno` and `write` in the handler `on_signal`

- **File and item**: `crates/slicefs/src/signals.rs`, `on_signal` and
  `errno_ptr` (`__errno_location` on Linux, `__error` on macOS).
- **What it does**: saves `errno`, writes the signal number as one byte to
  the pipe, and restores `errno` (#197).
- **Safety argument**: The handler does only async-signal-safe things: an
  atomic load of the fd, the `errno` address call, two plain reads and
  writes of `errno`, and `write(2)`. It does not allocate, lock or print.
  The byte is on the handler stack and lives for the call. The fd is `-1`
  (not used) until `install` stores it.
- **How it is tested**: `signal_tests::a_signal_calls_the_stop_callback_and_ignored_signals_stay_ignored`
  and `signals::tests::the_handler_restores_errno` (a closed fd makes the
  write fail; `errno` reads back as before) in the CI jobs `linux` and
  `macos`.
- **Note**: the pipe is blocking. A full pipe (64 KiB of signal bytes that
  the thread did not read) would block the handler; it would not fail.

### signals.rs: `cloexec_pipe`

- **File and item**: `signals.rs`, `cloexec_pipe` (used by `install`).
- **What it does**: opens the pipe with both ends close-on-exec (#198).
  Linux: `pipe2(O_CLOEXEC)`, one call. macOS (no `pipe2`): `pipe`, then
  `fcntl(F_SETFD, FD_CLOEXEC)` on each end at once; a failed `fcntl` closes
  both ends and returns the error.
- **Safety argument**: `fds` is an array of two `c_int`, the room that the
  calls need. Each result is checked. The `fcntl` and `close` calls get fds
  that the `pipe` call just opened.
- **How it is tested**: `signals::tests::both_pipe_ends_are_close_on_exec`
  reads `F_GETFD` of both ends, in the CI jobs `linux` and `macos`.
- **Note**: on macOS a child that another thread starts between `pipe` and
  `fcntl` can still get the fds. macOS has no `pipe2`.

### signals.rs: the `sigaction` block in `install`

- **File and item**: `signals.rs`, `install`, one `unsafe` block per signal.
- **What it does**: reads the old action. If the signal is not ignored, it
  sets `on_signal` with `SA_RESTART` and an empty mask.
- **Safety argument**: All-zero is a valid `sigaction`. The pointers are
  to locals that live for each call. `SA_SIGINFO` is not set, so
  `sa_sigaction` holds a plain one-argument handler, which is the type of
  `on_signal` (`extern "C" fn(c_int)`). Every result is checked. A signal
  that was ignored at start stays ignored.
- **How it is tested**: the signal test above (it checks both a handled and
  an ignored signal).

### signals.rs: `read` in the signal thread

- **File and item**: `signals.rs`, `install`, the thread loop.
- **What it does**: reads one byte from the pipe.
- **Safety argument**: The buffer is one local byte and the length is 1.
  `EINTR` is retried; end of file or an error ends the thread.
- **How it is tested**: the signal test above.

### unmount.rs: `kill` in `signal_pid`

- **File and item**: `crates/slicefs/src/unmount.rs`, `signal_pid`
  (used by `kill_processes_at_mountpoint` for SIGTERM and SIGKILL, and by
  `fuset_watch.rs`).
- **What it does**: sends a signal to one process.
- **Safety argument**: `kill` takes two integers and touches no memory. The
  pid must pass `is_single_other_pid`: more than 1 and not our own pid
  (#196). So a pid of 0 (the process group), -1 (every process of the
  user) or 1 (init) gets nothing. `fuse_t_servers_of` also drops such pids.
- **How it is tested**: `unmount::tests::fuse_t_servers_of_skips_pids_that_are_not_one_other_process`,
  `only_the_server_of_the_mount_point_is_selected` and the two
  `test_kill_processes_at_mountpoint_*` tests, in the CI jobs `linux` and
  `macos`.

### unmount.rs: `kill`, `proc_pidinfo` and `waitid` in `runs`

- **File and item**: `crates/slicefs/src/unmount.rs`, `runs` and the macOS
  `zombie` (three `unsafe` blocks), and the test
  `runs_tells_live_zombie_and_gone_from_the_kernel` (one `unsafe` block).
  `wait_exit` of `unmount` calls `runs` (CR-01 of the Phase 60 review).
- **What it does**: `runs` sends signal 0 to one process. Signal 0 sends
  nothing. It only checks that the process is there. On macOS, `zombie`
  reads the state of the process with `proc_pidinfo(PROC_PIDTBSDINFO)`.
  The test uses `waitid(WNOWAIT)` to wait until a child has exited. The
  test does not reap the child.
- **Safety argument**: `kill` takes two integers and touches no memory.
  For a pid of 0 or less, `runs` gives false before the call. Thus it never
  names a process group. `proc_pidinfo` gets a zeroed `proc_bsdinfo`
  buffer and its size. The kernel writes at most that many bytes.
  `assume_init` runs only when the call filled the whole struct. A zeroed
  `proc_bsdinfo` (plain integers and byte arrays) is also valid.
  `waitid` gets a zeroed `siginfo_t` buffer, and fills it.
- **How it is tested**: `unmount::tests::runs_tells_live_zombie_and_gone_from_the_kernel`
  (a live process, a zombie, a reaped child), in the CI jobs `linux` and
  `macos`.

### unmount.rs: `unmount` in the macOS `force_call_within`

- **File and item**: `crates/slicefs/src/unmount.rs`, the macOS function
  `force_call_within` (one `unsafe` block). `force_after_limit` in
  `mount.rs` calls it. This is the step that comes after the unmount limit
  of a signal stop (#786).
- **What it does**: it calls `unmount(2)` with the flag `MNT_FORCE` for one
  mount point. The call runs on a separate thread. The caller waits for the
  result only for the time that is left in the step.
- **Safety argument**: the path is a `CString` that the thread owns. The
  path ends with a NUL byte and stays valid until the call returns. The
  flags are one integer. The call reads the path. It does not write to the
  memory of the process. If the path contains a NUL byte, the function
  gives false and does not make the call.
- **How it is tested**: the test
  `unmount::tests::the_forced_unmount_call_fails_with_no_time_or_no_mount`
  in the CI job `macos` (cases: no time left, a folder that is not a mount
  point, a path that does not exist). Also the busy mount of the FSKit
  check `scripts/macos-mount-test/multi-mount.sh signal-limit` in the
  workflow `macos-mounts.yml`.

### unmount.rs: `sysctl` in the macOS `argv_of`

- **File and item**: `crates/slicefs/src/unmount.rs`, the macOS `argv_of`
  (two `unsafe` blocks). `fuse_t_servers_of` calls it.
  `kill_processes_at_mountpoint` and `own_servers` of `fuset_watch.rs`
  also use it.
- **What it does**: The first call reads `KERN_ARGMAX` into one `c_int`.
  This value is the largest size of the arguments of a process. The second
  call reads the `KERN_PROCARGS2` buffer of one process into a buffer of
  that size. This buffer holds argc, the exec path, the argv strings and
  then the environment. The safe function `procargs2_argv` then gets the
  argv strings. The watcher of a root uses the last argument (the mount
  point) to find the FUSE-T server of its own mount point (R5, review
  IN-01). A suffix of the `ps` command line is not sufficient: with a space
  in a mount point, the watcher can find the server of a different root.
- **Safety argument**: Each call gets a pointer to a buffer and the size of
  that buffer. The kernel writes a maximum of that number of bytes. Then it
  sets the size to the number of bytes that it wrote. The first buffer is
  one local `c_int` with its size. The second buffer is a `Vec<u8>` of
  `KERN_ARGMAX` bytes. If that value is 0 or less, the function gives
  `None` before the allocation. After the call, the function cuts the `Vec`
  to the size that the kernel wrote. Thus the parser reads only bytes that
  the kernel wrote. The calls set no value (a null pointer and 0). The
  parser is safe code. It checks each index. A buffer of a different form
  gives `None` and never a panic.
- **How it is tested**: `unmount::tests::the_procargs2_parser_gives_argv_or_none`
  (good and bad buffers, and each prefix of a good buffer),
  `the_argv_of_a_child_reads_back_with_a_spaced_last_argument` (a real
  child process with the last argument `x y`) and
  `a_mount_point_with_a_space_chooses_only_its_own_server`, in the CI job
  `macos`. On Linux, the same test reads `/proc/<pid>/cmdline`.

### backend/dir.rs: `statvfs` in `space`

- **File and item**: `crates/slicefs/src/backend/dir.rs`, `space` (two
  `unsafe` blocks). `compute_statfs` in `filesystem.rs` calls `space` for a
  store in a directory.
- **What it does**: reads the block numbers of the file system under the
  store for the FUSE `statfs` reply.
- **Safety argument**: All-zero is a valid `statvfs`. The path is a
  `CString` that lives for the call. `&mut sv` is a valid out buffer. The
  struct is read only when the call returns 0.
- **How it is tested**: `backend::dir::tests::a_directory_gives_the_space_of_its_disk`,
  `backend::dir::tests::a_missing_or_bad_path_gives_none`,
  `test_statfs_with_store_path`, `test_statfs_no_store_path` and
  `test_statfs_invalid_path_cstring` in the CI jobs `linux` and `macos`.

### backend/dir.rs: `statfs` in `space`

- **File and item**: `crates/slicefs/src/backend/dir.rs`, `space`, the
  fallback after `statvfs` (two `unsafe` blocks).
- **What it does**: reads `statfs(2)` when `statvfs` fails or reports no
  blocks (for example exFAT on macOS).
- **Safety argument**: as for `statvfs`. The `statfs` struct of `libc` has
  the layout of the target (the Linux and macOS structs differ; the code
  reads only fields that both have).
- **How it is tested**: no test reaches the fallback. It needs a file system
  that reports 0 blocks through `statvfs`.

## Test code

The `unsafe` in test code is listed here with one line per file.

- `crates/metadata/tests/xattr_memory_tests.rs`: a counting `GlobalAlloc` that passes each call to `System`.
- `crates/metadata/tests/commit_bench.rs`: `clock_gettime(CLOCK_THREAD_CPUTIME_ID)`
  in `thread_cpu_ms`, for the ignored PMAP-07 benchmark. It writes one
  `timespec` that is valid for the whole call, with a constant clock id, and
  the test asserts that the return value is 0. The benchmark is run by hand
  (`scripts/prolly-bench/pmap07.sh`), not by CI.
- `crates/slicefs-cli/tests/dirty_budget_tests.rs`: the same counting
  allocator.
- `crates/slicefs-cli/tests/fuse_mount_tests.rs` (Linux only): libc calls
  on the live test mount with valid C strings, buffers of the given length
  and open fds (`setxattr`, `getxattr`, `listxattr`, `removexattr`,
  `truncate`, `fallocate`, `fcntl` locks, `mkfifo`, `renameat2`, `statvfs`,
  `access`, `sysconf`), zeroed `flock` and `statvfs` out structs, and one
  `set_var` of the trace switch while the test holds the mount mutex.
- `crates/slicefs-cli/tests/memory_bound_tests.rs`: the same counting
  allocator.
- `crates/slicefs-cli/tests/replay_memory_tests.rs`: the same counting
  allocator.
- `crates/slicefs-cli/tests/signal_tests.rs`: `signal(SIGHUP, SIG_IGN)`,
  two `raise` calls, and a zeroed `sigaction` with a `sigaction` call that
  reads the action of SIGHUP.
- `crates/slicefs-cli/tests/stress_harness.rs`: a zeroed `rusage` and
  `getrusage`.
- `crates/slicefs-cli/tests/read_slot_tests.rs`: `&*fs` in
  `LockProbe::give`, on the pointer `PROBED`. The test
  `no_buffer_is_freed_under_the_readers_lock` sets the pointer to a file
  system on its stack. A drop guard declared after that file system sets
  the pointer to null again. The guard drops before the file system, also
  when an assert panics. Before 2026-12-17 a panic in the read loop left
  the pointer set while the file system dropped.
- `crates/slicefs-cli/tests/no_take_out.rs`: the word in a parser of
  function headers and its test strings; no `unsafe` code.
- `crates/slicefs-cli/tests/reply_after_locks.rs`: the word in the same
  kind of parser; no `unsafe` code.

## vendor/fuser

`vendor/fuser` is outside the workspace, so clippy does not check it
(decision D-11). This review covers it.

**What SliceFS compiles.** `slicefs` and `slicefs-cli` use `fuser` with no features
(`default = []`). `vendor/fuser/build.rs` sets the cfg `fuser_mount_impl`:

- Linux (no `libfuse` feature): `pure-rust`. `src/mnt/mod.rs` then compiles
  `mnt/fuse_pure.rs`.
- macOS (no `macos-no-mount` feature): a pkg-config probe of `fuse` (the
  libfuse2 library of FUSE-T), then `libfuse2`. `src/mnt/mod.rs` then
  compiles `mnt/fuse2.rs` and `mnt/fuse2_sys.rs`.
- `libfuse3` is set only for other targets or with a `libfuse` feature.
  Thus SliceFS compiles `mnt/fuse3.rs` and `mnt/fuse3_sys.rs` on no target.

**How it is tested.** The CI job `linux` runs the vendored fuser lib tests
(`scripts/docker-linux-test/run.sh all` runs the lib tests of a copy of
`vendor/fuser`), the Linux FUSE smoke test and pjdfstest. These run as
root in Docker, so the mount is the direct `mount(2)` path, not the
`fusermount` path. The CI job `macos` builds and links the libfuse2 path
but does not mount. The FUSE-T mount runs only in the by-hand runs.

**Code that SliceFS does not use.** The passthrough items (`BackingId`,
`wrap_backing`, `open_backing`) and `clone_fd` are compiled, but SliceFS
calls none of them: it makes no `BackingId` and does not set `clone_fd`.

### channel.rs: `Channel::clone_fd`

- **File and item**: `vendor/fuser/src/channel.rs`, `Channel::clone_fd`, the
  `FUSE_DEV_IOC_CLONE` block.
- **Compiled for SliceFS**: Linux yes (`cfg(target_os = "linux")`), macOS
  no.
- **What it does**: opens a new `/dev/fuse` fd and attaches it to the
  session of this channel.
- **Safety argument**: The ioctl gets an fd that `DevFuse::open` just
  opened and a pointer to a local `u32` that lives for the call. The `nix`
  ioctl macro checks the result.
- **How it is tested**: not reached. Only the session option `clone_fd`
  calls it, and SliceFS does not set it.

### channel.rs: `ChannelSender::wrap_backing`

- **File and item**: `channel.rs`, `unsafe fn ChannelSender::wrap_backing`
  and the block in it.
- **Compiled for SliceFS**: Linux yes, macOS yes.
- **What it does**: makes a `BackingId` from a raw backing ID. There is no
  system call.
- **Safety argument**: The function passes its contract (the ID is open,
  belongs to this session and is not closed while the `BackingId` lives)
  to `BackingId::wrap_raw`. Its callers are the `wrap_backing` functions of
  `reply.rs`, which have the same contract.
- **How it is tested**: not reached. SliceFS calls no `wrap_backing`.

### reply.rs: `ReplySender::wrap_backing`

- **File and item**: `vendor/fuser/src/reply.rs`, `unsafe fn
  ReplySender::wrap_backing` and the block in it.
- **Compiled for SliceFS**: Linux yes, macOS yes.
- **What it does**: passes the call to `ChannelSender::wrap_backing`.
- **Safety argument**: the same contract, passed on unchanged.
- **How it is tested**: not reached.

### reply.rs: `ReplyOpen::wrap_backing`

- **File and item**: `reply.rs`, `pub unsafe fn ReplyOpen::wrap_backing`
  and the block in it.
- **Compiled for SliceFS**: Linux yes, macOS yes.
- **What it does**: the public entry for a file system that makes a
  `BackingId` from a raw ID.
- **Safety argument**: the `# Safety` doc of the function states the
  contract; the caller must keep it. SliceFS does not call it.
- **How it is tested**: not reached.

### reply.rs: `ReplyCreate::wrap_backing`

- **File and item**: `reply.rs`, `pub unsafe fn ReplyCreate::wrap_backing`
  and the block in it.
- **Compiled for SliceFS**: Linux yes, macOS yes.
- **What it does**: as `ReplyOpen::wrap_backing`.
- **Safety argument**: as `ReplyOpen::wrap_backing`.
- **How it is tested**: not reached.

### passthrough.rs: `BackingId::create_raw`

- **File and item**: `vendor/fuser/src/passthrough.rs`,
  `BackingId::create_raw`, the `FUSE_DEV_IOC_BACKING_OPEN` call.
- **Compiled for SliceFS**: Linux yes, macOS yes (on macOS it returns an
  error before the call).
- **What it does**: registers an open file as a backing file of the
  session and returns its ID.
- **Safety argument**: Both fds are borrowed for the call. The argument is
  a local `fuse_backing_map` that lives for the call. The `nix` ioctl macro
  checks the result.
- **How it is tested**: not reached. Only `open_backing` calls it.

### passthrough.rs: `BackingId::wrap_raw`

- **File and item**: `passthrough.rs`, `unsafe fn BackingId::wrap_raw`.
- **Compiled for SliceFS**: Linux yes, macOS yes.
- **What it does**: stores the ID and a weak reference to the channel.
  There is no operation that needs `unsafe` in it.
- **Safety argument**: The `unsafe` marks the contract: `Drop` closes the
  ID, so the ID must be open and owned by this value.
- **How it is tested**: not reached.

### passthrough.rs: `Drop for BackingId`

- **File and item**: `passthrough.rs`, `Drop for BackingId`, the
  `FUSE_DEV_IOC_BACKING_CLOSE` call.
- **Compiled for SliceFS**: Linux yes, macOS yes.
- **What it does**: closes the backing ID when the value is dropped.
- **Safety argument**: The call runs only if the channel still exists (the
  weak reference upgrades), so the fd is open. The argument points to a
  field of `self`, which lives for the call. An error is logged.
- **How it is tested**: not reached. SliceFS makes no `BackingId`.

### forget_one.rs: `ForgetOne::slice_from_inner`

- **File and item**: `vendor/fuser/src/forget_one.rs`,
  `ForgetOne::slice_from_inner` (`transmute`).
- **Compiled for SliceFS**: Linux yes, macOS yes.
- **What it does**: shows the `fuse_forget_one` array of a `BATCH_FORGET`
  request as `&[ForgetOne]`.
- **Safety argument**: `ForgetOne` is `repr(transparent)` over
  `fuse_forget_one`, so both have the same size and alignment. The
  `transmute` of `&[A]` to `&[B]` keeps the length and the lifetime. The
  input slice comes from `ArgumentIterator::fetch_slice`, which uses
  `zerocopy` and checks the size and the alignment.
- **How it is tested**: it runs for each `BATCH_FORGET` that the kernel
  sends. The Linux FUSE smoke test and pjdfstest of the CI job `linux` can
  reach it; no test checks that they do.

### mnt/fuse_pure.rs: `File::from_raw_fd` in `receive_fusermount_message`

- **File and item**: `vendor/fuser/src/mnt/fuse_pure.rs`,
  `receive_fusermount_message`.
- **Compiled for SliceFS**: Linux yes, macOS no.
- **What it does**: takes ownership of the `/dev/fuse` fd that
  `fusermount` sends over a socket (`SCM_RIGHTS`).
- **Safety argument**: An fd received with `SCM_RIGHTS` is new in this
  process, and no other value owns it. A negative fd is refused.
- **How it is tested**: reached only when the direct mount fails (a user
  that is not root: `fuse_mount_sys` returns `None` only on `EPERM`). The
  CI Docker image has no `USER` line and the scripts do not change the
  user, so CI mounts as root and no CI job reaches it.
- **Note**: only the first fd of the message is taken. An extra fd would
  stay open (a leak, not memory damage). `fusermount` sends one.

### mnt/fuse_pure.rs: `clear_cloexec_in_pre_exec`

- **File and item**: `fuse_pure.rs`, `unsafe fn clear_cloexec_in_pre_exec`
  and the `pre_exec` block in it.
- **Compiled for SliceFS**: Linux yes, macOS no.
- **What it does**: in the child, after `fork` and before `exec`, it clears
  `FD_CLOEXEC` on one fd, so that `fusermount` gets that fd.
- **Safety argument**: The `pre_exec` closure runs in the child of a
  `fork`, where only async-signal-safe calls are allowed. It calls only
  `fcntl`, and it does not allocate (a `nix` error becomes an `io::Error`
  from the raw OS code). The `unsafe fn` contract is that the fd stays open
  until the command is spawned; both callers keep it.
- **How it is tested**: reached only on the `fusermount` path (see above).

### mnt/fuse_pure.rs: the call in `fuse_mount_fusermount`

- **File and item**: `fuse_pure.rs`, `fuse_mount_fusermount`.
- **Compiled for SliceFS**: Linux yes, macOS no.
- **What it does**: lets the `fusermount` child keep its end of the socket
  pair.
- **Safety argument**: `child_socket` is dropped only after `spawn`, so
  the fd is open when the child runs the closure.
- **How it is tested**: reached only on the `fusermount` path.

### mnt/fuse_pure.rs: the call in `fuse_mount_mount_fusefs`

- **File and item**: `fuse_pure.rs`, `fuse_mount_mount_fusefs`.
- **Compiled for SliceFS**: Linux yes, macOS no.
- **What it does**: lets `mount_fusefs` keep the `/dev/fuse` fd.
- **Safety argument**: `fuse_device` lives until `output()` returns, so
  the fd is open when the child runs the closure.
- **How it is tested**: not reached on Linux. It runs only when the found
  helper is `mount_fusefs` (the BSDs).

### mnt/fuse2.rs: `fuse_mount_compat25` in `MountImpl::new`

- **File and item**: `vendor/fuser/src/mnt/fuse2.rs`, `MountImpl::new`, the
  `fuse_mount_compat25` call.
- **Compiled for SliceFS**: Linux no, macOS yes (the FUSE-T path).
- **What it does**: asks libfuse2 to mount and returns the session fd.
- **Safety argument**: The mount point is a `CString` that lives for the
  call. The argument list comes from `with_fuse_args`, which keeps its
  strings alive for the closure. A negative result is an error.
- **How it is tested**: the CI job `macos` builds and links it. It runs in
  the by-hand FUSE-T runs only.

### mnt/fuse2.rs: `File::from_raw_fd` in `MountImpl::new`

- **File and item**: `fuse2.rs`, `MountImpl::new`.
- **Compiled for SliceFS**: Linux no, macOS yes.
- **What it does**: takes ownership of the fd that `fuse_mount_compat25`
  returned.
- **Safety argument**: In the libfuse2 API the caller owns the returned fd
  and closes it. The fd is checked (`fd >= 0`) before the call.
- **How it is tested**: as above.

### mnt/fuse2_sys.rs: the `unsafe extern "C"` block

- **File and item**: `vendor/fuser/src/mnt/fuse2_sys.rs`, the block with
  `fuse_mount_compat25`.
- **Compiled for SliceFS**: Linux no (the module is compiled for the
  vendored tests, but this block is `cfg(fuser_mount_impl = "libfuse2")`),
  macOS yes.
- **What it does**: declares the libfuse2 functions.
- **Safety argument**: The declarations must match the C functions. The
  `_compat25` names exist since libfuse 2.6, and `build.rs` asks pkg-config
  for at least 2.6.0. `fuse_args` is `repr(C)` with the C fields.
- **How it is tested**: the CI job `macos` links them against the FUSE-T
  library. A wrong signature is not visible at link time; the by-hand
  FUSE-T runs call it.

### Not compiled for SliceFS

- `mnt/fuse3.rs`, 7 tokens (`fuse_session_new`, `fuse_session_mount`,
  `fuse_session_fd`, `BorrowedFd::borrow_raw`, the Linux unmount block of
  `umount_impl`, the `fuse_session_destroy` block of `Drop for MountImpl`,
  `unsafe impl Send for MountImpl`): not compiled (`libfuse3` only).
- `mnt/fuse3_sys.rs`, the `unsafe extern "C"` block: not compiled
  (`libfuse3` only).
- `mnt/mod.rs`, the `CStr::from_ptr` of two tests of `with_fuse_args`
  (`fuse_args`, `fuse_args_escaping`): test code; it runs in the vendored
  lib tests of the CI job `linux`.
- `session.rs`, 3 tokens in Linux-only mount tests (the `renameat2`
  syscall of `rename_names_an_owner_only_for_a_whiteout`, the zeroed
  `libc::statx` and the `statx` call of `statx_reports_btime`): test code;
  it runs in the vendored lib tests of the CI job `linux`.
- `examples/passthrough_fork.rs` (`wrap_backing`, `fork`,
  `OwnedFd::from_raw_fd`) and `examples/simple.rs` (3 tokens): fuser
  examples. SliceFS does not build them.

## Benchmark tools

These tools run by hand only. They are not part of the daemon.

- `benchmarks/chunk-bench/src/main.rs`: a zeroed `rusage` and `getrusage`.
- `benchmarks/index-bench/src/main.rs`: a counting `GlobalAlloc` that passes each call to `System`.
- `benchmarks/index-bench/src/mapped.rs`: a read-only map of the run files that the bench itself wrote. It uses `mmap`, `madvise` (random access), `munmap`, `mincore` (resident bytes) and `sysconf` (page size). It makes one slice from the map. The map has the same length as the file. Nothing changes the file after the build. The map is removed in its `drop`, before the files are removed. The bench is run by hand.
- `benchmarks/prolly-bench/src/main.rs`: a zeroed `rusage` and `getrusage` in one helper (`rusage`).

## Follow-ups

None of these is a memory-safety bug. This review changes no code.

The review of 2026-12-17 (plan 55-07 code) changed code in two places.
They are not bugs in a release build: 1. `MapBig::unmap` aborts on a
failed `munmap` and does not panic; 2. a drop guard clears `PROBED` in
`read_slot_tests.rs`.

All done after the review: 1. the `pid > 1` guard (#196); 2. `errno` saved
and restored in `on_signal` (#197); 3. the close-on-exec pipe (#198); 4. the
`SAFETY` comments of `compute_statfs` and `alloc_tune.rs` and the lint reason
of `lock_free_io.rs` (#199).

## Counts

Taken with `grep -ow unsafe` per `.rs` file under `crates`, `benchmarks`
and `vendor/fuser`, sorted by path. `scripts/safety/unsafe-count.sh`
compares these lines with the code.

- count: benchmarks/chunk-bench/src/main.rs 2
- count: benchmarks/index-bench/src/main.rs 9
- count: benchmarks/index-bench/src/mapped.rs 7
- count: benchmarks/prolly-bench/src/main.rs 2
- count: crates/metadata/src/store.rs 2
- count: crates/metadata/tests/commit_bench.rs 1
- count: crates/metadata/tests/xattr_memory_tests.rs 9
- count: crates/slicefs-cli/tests/dirty_budget_tests.rs 9
- count: crates/slicefs-cli/tests/fuse_mount_tests.rs 13
- count: crates/slicefs-cli/tests/memory_bound_tests.rs 9
- count: crates/slicefs-cli/tests/no_take_out.rs 3
- count: crates/slicefs-cli/tests/read_slot_tests.rs 1
- count: crates/slicefs-cli/tests/replay_memory_tests.rs 9
- count: crates/slicefs-cli/tests/reply_after_locks.rs 2
- count: crates/slicefs-cli/tests/signal_tests.rs 5
- count: crates/slicefs-cli/tests/stress_harness.rs 2
- count: crates/slicefs/src/alloc_tune.rs 23
- count: crates/slicefs/src/backend/dir.rs 4
- count: crates/slicefs/src/ctl.rs 1
- count: crates/slicefs/src/fuset_watch.rs 2
- count: crates/slicefs/src/host.rs 1
- count: crates/slicefs/src/signals.rs 16
- count: crates/slicefs/src/unmount.rs 8
- count: crates/storage-engine/src/liveness.rs 2
- count: crates/storage/src/journal.rs 2
- count: vendor/fuser/examples/passthrough_fork.rs 3
- count: vendor/fuser/examples/simple.rs 3
- count: vendor/fuser/src/channel.rs 3
- count: vendor/fuser/src/forget_one.rs 1
- count: vendor/fuser/src/mnt/fuse2.rs 2
- count: vendor/fuser/src/mnt/fuse2_sys.rs 1
- count: vendor/fuser/src/mnt/fuse3.rs 7
- count: vendor/fuser/src/mnt/fuse3_sys.rs 1
- count: vendor/fuser/src/mnt/fuse_pure.rs 5
- count: vendor/fuser/src/mnt/mod.rs 2
- count: vendor/fuser/src/passthrough.rs 3
- count: vendor/fuser/src/reply.rs 6
- count: vendor/fuser/src/session.rs 3
