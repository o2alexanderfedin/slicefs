---
phase: debug-846-847-destroy-busy-finalize
fixed_at: 2026-12-27T08:30:00Z
review_path: .planning/debug/destroy-busy-finalize-REVIEW.md
iteration: 1
findings_in_scope: 11
fixed: 9
skipped: 2
status: all_fixed
audit_acknowledged:
  milestone: v2.10
  at: 2027-01-02
  status: all_fixed
---

# Debug #846 / #847: Code Review Fix Report

**Fixed at:** 2026-12-27
**Source review:** `.planning/debug/destroy-busy-finalize-REVIEW.md` (head `18505aef`, review commits up to `9820b63a`)
**Branch:** `fix/destroy-busy-finalize`, worktree `slicefs-wt-destroy` (no separate fixer worktree: the task named this one)
**Iteration:** 1

**Summary:**
- Findings in scope: 11 (2 critical, 4 warning, 5 info; the owner put the info items in scope "if trivial and safe")
- Fixed: 8 (CR-01, CR-02, WR-01, WR-02, WR-03, WR-04, IN-01, IN-02), plus the doc part of IN-03
- Skipped: 2 (IN-03 code: no change needed; IN-04: not trivially safe). IN-05 was skipped as an owner decision, then fixed in session 3 (#849)
- **Deviation for the owner to accept:** the messages name each file by its inode number and errno, not by its path (CR-01, WR-01, WR-02). SliceFS has no map from an inode to its path (`InodeMeta` has no parent, a cell has no name), and a scan of the directory tree is not bounded (the 1B-file design). The docs tell the user to run `find <mount point> -inum <inode>`; the FUSE `st_ino` is the SliceFS inode (`inode_to_file_attr` sets `ino: INodeNo(meta.ino)`; checked in code for the FUSE path, not by a test on macOS FSKit).
- New issue: #848 "No way to mount a branch whose write log cannot be replayed" (WR-02)
- Comment on #847: the WR-03 data loss in released code (v2.3.0 to v2.9.1)

Red-first evidence: `.planning/debug/destroy-busy-finalize-red.log` (section "Review fixes").
Mutation evidence: `.planning/debug/destroy-busy-finalize-mutations.log` (section "Review fixes").

## Result table

| Finding | Status | Commit | Test (red before the fix) | Mutation (killed) |
|---|---|---|---|---|
| CR-01 no-wal loses the session | fixed: requires human verification (files named by inode, see the deviation) | `8ef86f7d` | e2e `e2e_no_wal_a_busy_destroy_commits_what_is_stored_and_names_the_file` (red: next mount `lookup kept.bin: errno 2`); unit `with_no_write_log_a_failed_finalize_at_destroy_commits_the_rest_and_names_the_file`; integration `a_busy_finalize_at_destroy_with_no_write_log_commits_the_rest`; `temp_branch_tests` no-wal texts | `CR01_no_log_check_undone`: 3 red (unit, e2e, integration) |
| WR-01 failed log append | fixed: requires human verification | `04a7d09a` | e2e `e2e_failed_log_a_busy_destroy_commits_what_is_stored_and_names_the_file` (red: `lookup hole.bin: errno 2`) | `WR01_failed_log_ignored`: e2e red; `M4_no_log_sync_at_failure`: e2e red |
| CR-02 truncate guard `is_err` | fixed | `db5d8493`, `93cdf66b` | unit `a_truncate_whose_inode_read_fails_is_an_error` (red: `skipped: 1`) | `CR02_any_read_error_is_gone`: unit red |
| WR-03 write / setattr arms | fixed | `87c2f26f`, `93cdf66b` | unit `a_write_whose_inode_read_fails_is_an_error`, `a_setattr_whose_inode_read_fails_is_an_error` (red: `skipped: 1`) | `WR03a` (open maps any error to ENOENT), `WR03b` (write arm skips any open error), `WR03c` (change guard `is_err`): each red |
| WR-02 no cause in the errors | fixed (code part; files named by inode); operator path is issue #848 | `2bfd36db` | unit asserts of the exact replay error text with errno (EROFS, EIO) and the short write text; e2e asserts the start line | `WR02a_no_errno_in_replay_error`: 4 red; `WR02b_no_log_stays_line`: e2e red |
| WR-04 e2e kills M6 only on text | fixed | `099104ef` | `a_busy_truncate_in_a_replay_keeps_the_log_and_the_next_start_reads_the_new_content` now checks the bytes first | `M6_truncate_skips_errors`: recovery `Ok`, next start `65536 bytes, new=false`: the test fails on the data |
| IN-01 log synced late | fixed | `592cf1b5` | e2e `e2e_a_busy_destroy_syncs_a_buffered_write_log_before_the_finalize_waits` (red: 0 records in the journal in the finalize wait) | `IN01_no_early_log_sync`: e2e red |
| IN-02 docs disagree with code | fixed | `835dc650` | docs-check pages, index, inbound | n/a (docs) |
| IN-03 retry claim | doc fixed in `8ef86f7d`; code: skipped | `8ef86f7d` | n/a | n/a |
| IN-04 abort paths lose buffered records | skipped | - | - | - |
| IN-05 lease given back after a skipped final commit | fixed in session 3 (#849): the lease stays when the write log stays for the next mount | session 3 | e2e `after_an_unmount_that_left_a_write_log_a_writer_with_another_journal_waits_for_the_lease` (red: the other writer waited 0 s, the log was set aside, `a.bin` not on the branch) | `IN05a`, `IN05b`, `IN05c`: each red |

Test levels (the owner rule asks for unit, integration, regression and e2e for each change before the merge). Session 3 added the open levels:
- CR-02 and WR-03: integration (`store_busy_tests`: a real pack read error of a cold inode, in the window of one replay record) and e2e (`mount::tests`: the full mount start with a backend read error in the record, then a later start reads the data). Mutations CR02, WR03a, WR03b, WR03c and the whole pre-fix code: red at each level, on the data.
- WR-01 and IN-01: unit (`metadata` `sync_for_replay`; `slicefs` destroy with a failed append; destroy with a stub log that records the put count at each sync) and integration (`store_busy_tests`). Mutations WR01 and IN01: red at each level.
- CR-01 has unit, integration and e2e tests; WR-04 is an e2e test; WR-02 has unit and e2e asserts. Each red-first test is also the regression test of its finding.

The earlier mutations M1, M2, M3, M4, M5, M6 and M7 were ported to the final code and run again: all killed (see the mutation log). M0 (whole-fix revert) was not ported; M1 and M3 cover its two parts.

## Fixed Issues

### CR-01: `no-wal`: a failed finalize at unmount loses every change since the last commit

**Files modified:** `crates/metadata/src/wal/mod.rs`, `wal/journal.rs`, `wal/per_op.rs`, `wal/no_wal.rs`, `crates/metadata/src/store.rs`, `crates/slicefs/src/filesystem.rs`, `crates/slicefs/src/mount.rs`, `crates/slicefs/src/patient_wait_tests.rs`, `crates/slicefs-cli/tests/store_busy_tests.rs`, `crates/slicefs-cli/tests/temp_branch_tests.rs`
**Commit:** `8ef86f7d`
**Applied fix:**
- `WalStrategy::records_ops()` (default true; false for `PerOpWal::without_ops` and `NoWal`).
- `DictMetadataStore::sync_for_replay() -> Result<(), NoReplay>`: `NoLog` (no WAL set), `NoRequests` (`no-wal`), and (WR-01) `Failed`.
- `test_destroy`: at the first failed finalize it asks `sync_for_replay`. Usable log: as before (no commit, log synced, return false). No usable log: it goes on with the other files, makes the final commit of all that is stored, and returns false. `final_failure()` keeps the text; `StopReport.failure` carries it to the exit-1 error. A failed final commit of a `no-wal` mount no longer says that the next mount replays a log.
- Messages per mode (examples from the tests): log kept: "the store of open file inode 3 failed at the unmount (errno 5); the mount made no final commit; the next mount replays a write log that the mount left"; `no-wal`: "the store of open files failed at the unmount: inode 4 (errno 5); the bytes of these files that were not stored are lost: the mount keeps no write log of its requests (--wal-strategy no-wal); the final commit keeps all other changes of the mount".
- Pinned: after the next mount, the file whose bytes were not stored reads `errno 5` (the e2e test asserts it; the docs say "a read of such a file can fail with an I/O error").
- The unit test and the integration test of the log path ran with no WAL before. They now use a write log that keeps requests (unit: a real per-op log on the branch; integration: a stub `KeepsRequests`), and each has a no-log twin.
- "Name the file": no reverse map from inode to path exists (no parent in `InodeMeta`, no name in the cell). A scan of the directory tree is not bounded (1B-file design). The messages name the inode and the errno; the docs give `find <mount point> -inum <inode>`.
- Requires human verification: the destroy rule changed (logic).

### WR-01: after a failed write-log append, the destroy dropped both the commit and the buffered records

**Files modified:** `crates/metadata/src/store.rs`, `crates/slicefs/src/patient_wait_tests.rs`
**Commit:** `04a7d09a`
**Applied fix:** `sync_for_replay` returns `NoReplay::Failed` when `flush_wal` fails (an earlier failed append, or this sync). The destroy then takes the no-log path: commit all that is stored, exit 1, name the files, say "the write log is not complete". Test hook `DictMetadataStore::test_fail_next_log_append()` (a field, no global). Requires human verification (logic).

### CR-02: the #847 guard counted any `getattr` error as a gone inode

**Files modified:** `crates/metadata/src/store.rs`, `crates/slicefs/src/oplog.rs`
**Commit:** `db5d8493`
**Applied fix:** the Truncate arm skips only on `MetaError::NotFound`. Test hook `DictMetadataStore::test_fail_inode_reads(ino, n)`: the next `n` reads of the inode fail, then they work (a field, no global; one relaxed load on the read path).

### WR-03: the `Op::Write` and `Op::Setattr` replay arms had the same error-as-gone shape

**Files modified:** `crates/slicefs/src/filesystem.rs` (`open_logged`), `crates/slicefs/src/oplog.rs`
**Commit:** `87c2f26f`
**Applied fix:** `open_logged` maps the `get_inode` error with `meta_error_to_errno` (NotFound is ENOENT, a read error is EIO; this also changes a live FUSE open on a store read error from ENOENT to EIO). The Write arm skips only ENOENT. The Setattr / Setxattr / Removexattr check skips only `NotFound`, else the replay stops. Comment on #847 with the affected versions (v2.3.0, v2.6.0, v2.6.1, v2.7.0, v2.8.0, v2.8.1, v2.8.2, v2.9.0, v2.9.1; checked with `git grep` in the tags; v2.2.0 had no inode read in the open and no setattr check).

### WR-02: a finalize error that never clears blocks every later mount

**Files modified:** `crates/slicefs/src/oplog.rs`, `crates/slicefs/src/mount.rs`
**Commit:** `2bfd36db`
**Applied fix:** each replay error names the record number, the kind, the errno and the record (with the inode): `write log record 0 (truncate) did not replay: errno 5: Truncate { ino: 3 }`. A write shows `len`, not the bytes. The mount-start error adds "the write log stays as it was, and the next mount replays it again". The unmount lines name the inode and the errno (CR-01). No operator command (owner decision): issue #848 asks for one. Names of files: see CR-01 (inode only).

### WR-04: the #847 e2e test did not show the data loss

**Files modified:** `crates/slicefs/src/mount.rs` (test)
**Commit:** `099104ef`
**Applied fix:** the thread that frees the disk is a tracked loop of the `ManualClock`: it checks the slot-wait count at each step, and the clock does not move while it frees the disk and waits (real-time event poll, 60 s bound) for the two held uploads to end. So the release at the end of the replay finds a free slot. The test asserts the bytes first. Under M6 the recovery is `Ok("Replayed 1 request(s) ... (1 skipped)")` and the next start reads 65536 old bytes: red on the data.

### IN-01: the log was synced only after the finalize gave up

**Files modified:** `crates/slicefs/src/filesystem.rs`, `crates/slicefs/src/patient_wait_tests.rs`
**Commit:** `592cf1b5`
**Applied fix:** `test_destroy` calls `flush_wal` once before the first finalize when there is an open cell. It loses nothing (write-out and sync only; the failure path and the commit sync again). One more sync per unmount with open files.

### IN-02: docs facts that do not match the code

**Files modified:** `docs/design/write-log.md`, `docs/user/config.md`, `docs/user/install.md`, `docs/releases/whats-new.md`
**Commit:** `835dc650`
**Applied fix:** per-WAL-strategy table of the unmount on a busy store; any store error (not only the busy error); `--local-dir` of a store at a URL; exit code 1 in `install.md`; replay errors and the NotFound-only rule; #848; the whats-new items for #846 (per WAL strategy) and #847 (store read error, v2.3.0 to v2.9.1). Written in ASD-STE100 (af:writing-plainly). The `--local-dir` hint is in the docs only, not in the message (the file system does not know the store kind).

## Skipped Issues

### IN-03: necessity: keeping the cell dirty "so a later call can try again"

**File:** `crates/slicefs/src/filesystem.rs`
**Reason:** no code change needed (review: "The change does no harm"). The doc comment of `test_destroy` now says that the retry is for an embedder and only on the log path (on the no-log path the content store is closed after the commit).
**Original issue:** no production path calls `test_destroy` twice.

### IN-04: the abort paths of `destroy` lose the buffered records

**File:** `crates/slicefs/src/fuse_callbacks.rs:396-414`
**Reason:** not trivially safe. The abort runs because workers do not drain; a `flush_wal` there can block on the same stuck journal or disk, and then the process hangs in place of the abort. Needs its own bounded design (pre-existing, outside the diff).
**Original issue:** with `flush-on-fsync` or `periodic`, the RAM records are lost at `std::process::abort()`.

### IN-05: after a failed final commit, the writer lease is given back (fixed in session 3, #849)

**File:** `crates/slicefs/src/mount.rs:1746` -> `crates/chunk-store/src/engine.rs:1076-1085`
**Session 1 and 2:** skipped (owner decision).
**Session 3 (owner task 3):** investigated. No damage: every head move comes from a writer that took the branch and set `Branch.last`; the open replays a journal only when `Branch.last` is in its writer list, else it sets the journal aside. Loss: yes. A red e2e test showed it: after a failed final commit (log kept), a mount with another journal folder took the branch after 0 s and committed; the next mount here set the log aside (`b.aside-1`), and `a.bin` was not on the branch. No command puts a set-aside journal back. A start whose replay fails gave the lease back in the same way. Released v2.6.0 to v2.9.1. Issue #849.
**Applied fix:** `ChunkStore::keep_lease_at_drop` (a field; the drop then does not close the writer, as for a lost lease). `test_destroy` keeps the lease on its two log-kept paths; `recover_pending` keeps it when the replay or the commit after it fails. The texts name the lease (`filesystem::LEASE_STAYS`). Docs: `write-log.md`, `config.md`, `install.md`, `machine-id.md`, `whats-new.md`. Tests at each level (unit chunk-store and slicefs, unit `recover_pending`, integration x2, e2e x4); mutations IN05a, IN05b, IN05c red.

## Gates (on the final head, in the worktree `slicefs-wt-destroy`, not in the main checkout)

| Gate | Result |
|---|---|
| `cargo test -p metadata` | exit 0: 323 passed, 0 failed |
| `cargo test -p slicefs --lib` | final head `93cdf66b`, run alone: exit 0, 838 passed, 0 failed. (A first run on `835dc650`, started together with `cargo test -p metadata`, had 1 failure: `e2e_a_request_waits_for_the_gate_behind_a_commit_with_slow_uploads_and_reads_back`, "no event: the helpers ended" at the 10 s real-time limit, before the unmount of the test; 5 of 5 runs alone passed. Recorded on #842, same helpers as row 3 there.) |
| `cargo test -p slicefs` integration targets (11) | exit 0: 65 passed |
| `cargo test -p slicefs-cli` (lib + 84 targets in 12 batches of 7, each < 600 s) | all exit 0: 1160 passed, 0 failed, 14 ignored. Correction (session 3): this run had 85 `test result:` lines for the lib and 84 of the 85 test targets; the folder target `crash_inproc` (55 tests, 1 ignored) did not run, because the batch script listed `tests/*.rs` only. Lib + 85 targets at `89b85759` = 1214 passed, 15 ignored; the 1213 of the first session (`e929583d`, one test less) was right. Session 3 ran all 85 targets on `d5d81d67`: 1134 passed, 15 ignored (lib + targets = 1221) |
| `cargo clippy -p metadata -p slicefs -p slicefs-cli --all-targets -- -D warnings` | exit 0 (and `-p slicefs` again on `93cdf66b`: exit 0) |
| `scripts/storage-inventory.sh --gate` | exit 0 (unclassified=0, store-path=0) |
| `scripts/time-inventory.sh --gate` | exit 0 (unclassified=0, fixed-wait=0, busy-wait=0, unmarked=0) |
| `scripts/fault-ledger.sh --strict` | `LEDGER ok rows=22 kept=20 retired=2 pending=0` |
| `scripts/docs-check.py` pages, index, inbound (4 pages) | ok |
| `SLICEFS_TARGET_VOL=slicefs-target-4026934643 scripts/docker-linux-test/run.sh` (on `835dc650`; `93cdf66b` changes only unit tests) | exit 0 (all): 3671 passed, 0 failed, 33 ignored; the FUSE smokes and the quick-start check ok |

Other changes for the reader: `StopReport` has a new public field `failure: Option<String>`; `SliceFsFilesystem::final_failure()` is new; a live FUSE `open` now gives `EIO`, not `ENOENT`, on a store read error of the inode. Docs search for the old texts (`could not write open file`, `did not replay`, `write log replay failed`, `final commit at the unmount failed`, `exits with code 0`) in `docs/`, `README.md`, the `.facts` files and `scripts/`: no stale hit left.

Store format 11 does not change (no encoder, record or layout code). No new global (`static`, `OnceLock`); the test hooks are fields of `DictMetadataStore`. The new tests use the `ManualClock`; the only real-time waits are a marked event poll (upload ends) and watchdog bounds. No timeout or retry count was raised.

---

_Fixed: 2026-12-27_
_Fixer: Claude (gsd-code-fixer)_
_Iteration: 1_
