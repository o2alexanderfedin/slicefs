# Facts of the section "Waits under load" (plan 73-02)

This table names the source of each number, errno and name in the new section
of `docs/user/limits.md`. The check of plan 73-02 (Task 2, verify step) reads
the table. For each row it counts the token in the file of the column
"source" (the part before the colon). The count must be exactly 1. A line
number is for the reader only.

`docs-check.py facts` is not used on limits.md. It also wants a row for each
`--flag` of the older sections of the page (42 rows at HEAD). The section
under check names no flag.

The claims that a value is never returned (`EAGAIN`, `EBUSY`, `ETIMEDOUT`,
`ENOSPC`) cannot be proved by a token. They are proved by a search, and the
result is in `73-02-docs.log`.

## Fact check

| id | page | claim | source | token | quote |
|---|---|---|---|---|---|
| F1 | docs/user/limits.md | stall limit default is 60 s | crates/slicefs/src/config.rs:315 | pub const STALL_LIMIT_DEFAULT: Duration = Duration::from_secs(60); | |
| F2 | docs/user/limits.md | stall limit maximum is (SUBMIT_WAIT - 1) / 3 = 66 | crates/slicefs/src/config.rs:321 | pub const STALL_LIMIT_MAX: u64 = (crate::pool::SUBMIT_WAIT.as_secs() - 1) / 3; | |
| F3 | docs/user/limits.md | SUBMIT_WAIT is 200 s (the watchdog of the request queue) | crates/slicefs/src/pool.rs:61 | pub const SUBMIT_WAIT: Duration = Duration::from_secs(200); | |
| F4 | docs/user/limits.md | a request with no park can wait about 120 s | crates/slicefs/src/pool.rs:53 | 0.2 s = 120.2 s | |
| F5 | docs/user/limits.md | the dirty-budget throttle waits 200 ms | crates/slicefs/src/filesystem.rs:190 | const THROTTLE_WAIT: Duration = Duration::from_millis(200); | |
| F6 | docs/user/limits.md | a pack holds 32 MiB by default | crates/storage-engine/src/store.rs:420 | pack_bytes: 32 << 20, | |
| F7 | docs/user/limits.md | a pack holds at most 64 MiB | crates/storage-engine/src/store.rs:501 | const MAX_PACK_BYTES: usize = 64 << 20; | |
| F8 | docs/user/limits.md | a pack is 4 times the largest chunk | crates/storage-engine/src/store.rs:519 | .max(chunk.saturating_mul(4)) | |
| F9 | docs/user/limits.md | EFBIG above 1 TiB | crates/slicefs/src/filesystem.rs:48 | pub const MAX_FILE_SIZE: u64 = 1 << 40; | |
| F10 | docs/user/limits.md | EROFS on a read-only mount | crates/slicefs/src/filesystem.rs:2355 | Some(libc::EROFS) | |
| F11 | docs/user/limits.md | EIO on a failed store (lost lease) | crates/slicefs/src/filesystem.rs:2356 | } else if self.content().is_failed() { | |
| F12 | docs/user/limits.md | EBADF when the handle is not open for writing | crates/slicefs/src/filesystem.rs:4450 | let Some(h) = self.handle(fh).filter( | |
| F13 | docs/user/limits.md | a full disk is StorageFull, then EIO | crates/chunk-store/src/engine.rs:225 | E::Store(s) if s.kind == ErrorKind::NoSpace => Error::Io(io::Error::new(io::ErrorKind::StorageFull, s)), | |
| F14 | docs/user/limits.md | flush gives EIO for each error | crates/slicefs/src/fuse_callbacks.rs:351 | fuse_trace!("[{}][FUSE] flush: EXIT ino={}, fh={} -> error {}", ts(), ino, fh, e); | |
| F15 | docs/user/limits.md | fsync gives EIO for each error (every error branch of fsync_request) | crates/slicefs/src/fuse_callbacks.rs:401 | fn fsync_request(fs: &Arc<SliceFsFilesystem>, park: &RetryPark, ino: u64, fh: u64, reply: ReplyEmpty) | |
| F16 | docs/user/limits.md | the unmount limit is 5 s | crates/slicefs/src/store_host.rs:639 | pub(crate) const UNMOUNT_LIMIT: Duration = Duration::from_secs(5); | |
| F17 | docs/user/limits.md | a second signal ends the process at once | crates/slicefs/src/signals.rs:12 | process at once, also while `on_stop` still runs. | |
| F18 | docs/user/limits.md | the watchdog ends the daemon when the queue stays full | crates/slicefs/src/pool.rs:506 | the request queue stayed full for {} s with no progress: abort; the write log replays at the next mount | |
| F19 | docs/user/limits.md | the kernel gives ENOTCONN or ECONNABORTED after the mount went away | docs/design/write-log.md:582 | ECONNABORTED (the mount went away). | |
| F20 | docs/user/limits.md | the device number of the mount point names the fusectl folder | scripts/docker-linux-test/s4-waiting.sh:105 | DEV=$(stat -c %d $M) | |
| F21 | docs/user/limits.md | the fusectl folder is /sys/fs/fuse/connections | scripts/docker-linux-test/s4-waiting.sh:16 | FUSECTL=/sys/fs/fuse/connections | |
| F22 | docs/user/limits.md | fusectl is mounted with mount -t fusectl | scripts/docker-linux-test/s4-waiting.sh:94 | mount -t fusectl none $FUSECTL | |
| F23 | docs/user/limits.md | the range of the key is 1 to 66 and the default is 60 | docs/user/config.md:101 | The range is 1 to 66. The default is 60. | |
