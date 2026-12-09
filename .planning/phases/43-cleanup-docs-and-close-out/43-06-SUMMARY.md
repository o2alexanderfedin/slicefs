---
phase: 43-cleanup-docs-and-close-out
plan: 06
status: in-progress
---

# Phase 43 Plan 06: write-log.md matches the code Summary

## Fact check

Each row is a statement of `docs/design/write-log.md` and the line of the code at the execution base that shows it.

| id | page | claim | source | token |
|---|---|---|---|---|
| 1 | docs/design/write-log.md | The write log is the journal of the branch on this host (`storage_engine::BranchLog`) | `crates/storage-engine/src/branch_log.rs:161` | pub struct BranchLog |
| 2 | docs/design/write-log.md | The journal folder of the host: `--local-dir`, default local/ in the store directory | `crates/slicefs-cli/src/cli.rs:92` | the branch). Default: `local` in the store directory |
| 3 | docs/design/write-log.md | The journal of a branch is the directory <key>.journal | `crates/storage-engine/src/branch_log.rs:82` | "{}.journal", key_of(branch)? |
| 4 | docs/design/write-log.md | The key is the encoded name of the branch (key_of) | `crates/storage-engine/src/store.rs:486` | pub(crate) fn key_of |
| 5 | docs/design/write-log.md | The lock of the journal is a flock of <key>.lock | `crates/storage-engine/src/branch_log.rs:89` | format!("{key}.lock") |
| 6 | docs/design/write-log.md | A writable mount writes `--branch` NAME, or else the branch of the host | `crates/slicefs/src/mount.rs:100` | Some(b) => Ok(b.to_owned()), |
| 7 | docs/design/write-log.md | The mount opens the branch with its lease and journal (open_branch_io_with) | `crates/slicefs/src/mount.rs:927` | let opened_branch = open_branch_io_with( |
| 8 | docs/design/write-log.md | A live writer of the same branch: BranchBusy | `crates/storage-engine/src/branch_log.rs:96` | Err(TryLockError::WouldBlock) => Err(Error::BranchBusy) |
| 9 | docs/design/write-log.md | The note keeps at most 16 writers (WRITERS) | `crates/storage-engine/src/branch_log.rs:36` | const WRITERS: usize = 16; |
| 10 | docs/design/write-log.md | Another machine had the branch: the journal is set aside | `crates/storage-engine/src/branch_log.rs:270` | aside = Some(PathBuf::from(home.set_aside(&key)?)); |
| 11 | docs/design/write-log.md | The old journal is <key>.aside-<n> | `crates/storage-engine/src/branch_log.rs:482` | format!("{key}.aside-{n}") |
| 12 | docs/design/write-log.md | The mount prints where the old journal is (set_aside_message) | `crates/slicefs/src/mount.rs:240` | pub fn set_aside_message |
| 13 | docs/design/write-log.md | The engine commit keeps the id of the journal and the cut position | `crates/storage-engine/src/branch_log.rs:446` | w.commit_at(root, kind, note, Some((self.id, upto.0))) |
| 14 | docs/design/write-log.md | A replay starts after the covered position | `crates/storage-engine/src/branch_log.rs:294` | Some((of, lsn)) if of == id => Lsn(lsn), |
| 15 | docs/design/write-log.md | The journal is one append file (`storage::FileJournal`) | `crates/storage/src/journal.rs:46` | pub struct FileJournal |
| 16 | docs/design/write-log.md | The file is named journal | `crates/storage/src/journal.rs:146` | let path = dir.join("journal"); |
| 17 | docs/design/write-log.md | The magic is slfsjrn1 | `crates/storage/src/journal.rs:24` | const MAGIC: &[u8; 8] = b"slfsjrn1"; |
| 18 | docs/design/write-log.md | The start is 20 bytes: magic, floor, CRC | `crates/storage/src/journal.rs:26` | const START: u64 = 20; |
| 19 | docs/design/write-log.md | The CRC of the start covers the magic and the floor | `crates/storage/src/journal.rs:57` | let c = crc32c::crc32c(&b[..16]); |
| 20 | docs/design/write-log.md | The head of a record is 16 bytes: CRC, length, position | `crates/storage/src/journal.rs:28` | const HEAD: usize = 16; |
| 21 | docs/design/write-log.md | The record CRC covers the length, the position and the data | `crates/storage/src/journal.rs:66` | crc32c::crc32c_append(crc32c::crc32c(&b[4..]), data) |
| 22 | docs/design/write-log.md | A record has at most 16 MiB (MAX_RECORD) | `crates/storage/src/journal.rs:30` | const MAX_RECORD: usize = 16 << 20; |
| 23 | docs/design/write-log.md | An open cuts the file at the first wrong record | `crates/storage/src/journal.rs:166` | file.set_len(end).map_err(io_err(op))?; |
| 24 | docs/design/write-log.md | An open then syncs the file | `crates/storage/src/journal.rs:168` | // What a reader sees now must not go away later. |
| 25 | docs/design/write-log.md | A failed write cuts the part of the record | `crates/storage/src/journal.rs:211` | s.broken = s.file.set_len(s.end).is_err(); |
| 26 | docs/design/write-log.md | After a failed sync each change fails until the next open | `crates/storage/src/journal.rs:225` | s.broken = done.is_err(); |
| 27 | docs/design/write-log.md | drop_before copies the rest to journal.new and renames it | `crates/storage/src/journal.rs:97` | let temp = dir.join("journal.new"); |
| 28 | docs/design/write-log.md | The branch log byte NOTE is 0 | `crates/storage-engine/src/branch_log.rs:32` | const NOTE: u8 = 0; |
| 29 | docs/design/write-log.md | The branch log byte RECORD is 1 | `crates/storage-engine/src/branch_log.rs:34` | const RECORD: u8 = 1; |
| 30 | docs/design/write-log.md | A commit writes the note again before it drops records | `crates/storage-engine/src/branch_log.rs:450` | if self.keep_note().is_ok() { |
| 31 | docs/design/write-log.md | A write log record is a type byte, then the payload | `crates/metadata/src/wal/mod.rs:85` | out.push(kind); |
| 32 | docs/design/write-log.md | The one type is 0x10, an Op | `crates/metadata/src/wal/mod.rs:66` | const REC_OP: u8 = 0x10; |
| 33 | docs/design/write-log.md | A replay refuses every other type and an empty record | `crates/metadata/src/wal/mod.rs:104` | Some((t, _)) => Err(bad(format!("a journal record of the type 0x{t:02x}"))), |
| 34 | docs/design/write-log.md | The payload is a Record of `crates/slicefs/src/oplog.rs` with the time | `crates/slicefs/src/oplog.rs:52` | pub struct Record { |
| 35 | docs/design/write-log.md | The requests of an Op | `crates/slicefs/src/oplog.rs:21` | pub enum Op { |
| 36 | docs/design/write-log.md | truncate is open with O_TRUNC | `crates/slicefs/src/oplog.rs:42` | /// `open` with `O_TRUNC` on a writable handle. |
| 37 | docs/design/write-log.md | The release of a write handle is logged | `crates/slicefs/src/oplog.rs:45` | Release { ino: u64 }, |
| 38 | docs/design/write-log.md | The flush or fsync of a write handle is logged | `crates/slicefs/src/oplog.rs:47` | Flush { ino: u64 }, |
| 39 | docs/design/write-log.md | A create keeps its inode number | `crates/slicefs/src/oplog.rs:22` | flags: i32, ino: u64 } |
| 40 | docs/design/write-log.md | read_branch_state counts the Op records that no commit covers | `crates/slicefs/src/mount.rs:87` | Record::Op(_) => pending += 1, |
| 41 | docs/design/write-log.md | `mount::recover_pending` runs when the journal has requests | `crates/slicefs/src/mount.rs:963` | let recovered = recover_pending(store_path, &io, &log, &state, &opts)?; |
| 42 | docs/design/write-log.md | The replay re-runs the records (`oplog::replay_log`) | `crates/slicefs/src/oplog.rs:220` | pub fn replay_log( |
| 43 | docs/design/write-log.md | The replay streams the journal | `crates/slicefs/src/oplog.rs:217` | /// It streams the journal: each record is applied before the next is read, |
| 44 | docs/design/write-log.md | A create takes the inode number that it logged | `crates/slicefs/src/oplog.rs:303` | // A create takes the inode number it logged |
| 45 | docs/design/write-log.md | The clock is frozen at the logged time | `crates/slicefs/src/oplog.rs:300` | let _clock = Clock::freeze_at(rec.time); |
| 46 | docs/design/write-log.md | The recovery always commits, also when nothing applied | `crates/slicefs/src/mount.rs:291` | commits when it runs, also when the replay applied nothing |
| 47 | docs/design/write-log.md | The recovery syncs the log after the commit | `crates/slicefs/src/mount.rs:326` | let synced = meta.flush_wal(); |
| 48 | docs/design/write-log.md | The mount prints the Replayed line on stdout, then reads the branch again | `crates/slicefs/src/mount.rs:964` | println!("{}", recovered.line); |
| 49 | docs/design/write-log.md | The Replayed line | `crates/slicefs/src/mount_target.rs:73` | format!("Replayed {} request(s) from the write log |
| 50 | docs/design/write-log.md | A record that does not apply names its place | `crates/slicefs/src/oplog.rs:301` | format!("write log record {i} ({what}) did not replay |
| 51 | docs/design/write-log.md | After an error the journal stays for the next start | `crates/slicefs/src/mount.rs:296` | journal as it was, for the next start. |
| 52 | docs/design/write-log.md | A read-only store with a pending log refuses the mount | `crates/slicefs/src/mount.rs:404` | return Err(header::msg_log_pending(store_path, pending, flag).into()); |
| 53 | docs/design/write-log.md | root commit recovers the branch of the host (recover_pending_log) | `crates/slicefs/src/roots.rs:620` | crate::mount_target::recover_pending_log(app, store, &host, &opts) |
| 54 | docs/design/write-log.md | root keep recovers a temporary branch | `crates/slicefs/src/roots.rs:352` | crate::mount_target::recover_pending_log(app, store, &temp.engine_name, &opts) |
| 55 | docs/design/write-log.md | The recovery opens the branch with its lease: BranchBusy | `crates/slicefs/src/mount_target.rs:81` | a mount on this or |
| 56 | docs/design/write-log.md | The settings of a mount with no options: per-op | `crates/slicefs/src/roots.rs:613` | wal_config: crate::mount::parse_wal_config(None), |
| 57 | docs/design/write-log.md | The default zstd level and dirty limits | `crates/slicefs/src/roots.rs:615` | zstd_level: content::DEFAULT_ZSTD_LEVEL, |
| 58 | docs/design/write-log.md | The message only when the command commits the branch of the host | `crates/slicefs/src/roots.rs:618` | message: if mine { message } else { None }, |
| 59 | docs/design/write-log.md | root commit prints the Replayed line on stderr | `crates/slicefs/src/roots.rs:621` | eprintln!("{}", recovered.line); |
| 60 | docs/design/write-log.md | root keep prints the Replayed line on stderr | `crates/slicefs/src/roots.rs:355` | eprintln!("{}", recovered.line); |
| 61 | docs/design/write-log.md | The stdout can be JSON, so stderr | `crates/slicefs/src/mount_target.rs:64` | `root commit` on stderr (its stdout can be JSON) |
| 62 | docs/design/write-log.md | mount `--commit` hash `--temp` makes a temporary branch from the ref with the commit | `crates/slicefs/src/mount_target.rs:162` | let from = find_holder(&refs, &commit)? |
| 63 | docs/design/write-log.md | The end time is 24 h after the start (TEMP_TTL_SECS) | `crates/slicefs/src/mount_target.rs:106` | pub(crate) const TEMP_TTL_SECS: u64 = 86_400; |
| 64 | docs/design/write-log.md | `Started::stop` drops the file system, then calls finish_temp | `crates/slicefs/src/mount.rs:1197` | let temp = temp_end.map( |
| 65 | docs/design/write-log.md | final_commit_ok: the final commit of the shutdown worked | `crates/slicefs/src/filesystem.rs:3790` | pub fn final_commit_ok(&self) -> bool |
| 66 | docs/design/write-log.md | finish_temp keeps the branch if the final commit failed | `crates/slicefs/src/mount_target.rs:243` | return Err("the final commit failed".to_owned()); |
| 67 | docs/design/write-log.md | finish_temp deletes the branch and gives `TempEnd::Removed` | `crates/slicefs/src/mount_target.rs:252` | Ok(TempEnd::Removed { id: temp.id, commit }) |
| 68 | docs/design/write-log.md | The line temp branch <id> removed; final commit <hash> | `crates/slicefs/src/mount.rs:772` | format!("temp branch {id} removed; final commit {}" |
| 69 | docs/design/write-log.md | One JSON line with `--json` | `crates/slicefs-cli/src/cli.rs:82` | pub json: bool, |
| 70 | docs/design/write-log.md | Else the branch stays (`TempEnd::Kept`) with a note on stderr | `crates/slicefs/src/mount_target.rs:232` | eprintln!("{}", kept_note(store, temp, &why)); |
| 71 | docs/design/write-log.md | root keep replays the log of the temporary branch and keeps it | `crates/slicefs/src/mount_target.rs:221` | opens a temporary branch again: `root keep` on this machine replays the |
| 72 | docs/design/write-log.md | The expiry pass removes the temporary branch when it ends | `crates/slicefs/src/mount_target.rs:223` | expiry pass removes the branch when it ends |
| 73 | docs/design/write-log.md | Test of the clean unmount | `crates/slicefs-cli/tests/temp_branch_tests.rs:208` | fn a_clean_unmount_deletes_the_temp_branch_and_prints_its_line |
| 74 | docs/design/write-log.md | Test of a mount with no shutdown | `crates/slicefs-cli/tests/temp_branch_tests.rs:320` | fn a_temp_mount_that_did_not_shut_down_keeps_its_branch |
| 75 | docs/design/write-log.md | Test of the sweep | `crates/slicefs-cli/tests/temp_branch_tests.rs:340` | fn a_temp_mount_that_stopped_with_no_shutdown_is_removed_by_the_sweep |
| 76 | docs/design/write-log.md | Test of root keep after a crash | `crates/slicefs-cli/tests/temp_branch_tests.rs:393` | fn root_keep_keeps_the_write_log_of_a_crashed_temp_mount |
| 77 | docs/design/write-log.md | `--wal-strategy` has four values | `crates/slicefs-cli/src/cli.rs:39` | pub const WAL_STRATEGIES: [&str; 4] = ["per-op", "flush-on-fsync", "periodic", "no-wal"]; |
| 78 | docs/design/write-log.md | per-op is the default | `crates/slicefs/src/mount.rs:519` | match strategy.unwrap_or("per-op") { |
| 79 | docs/design/write-log.md | per-op writes each request record at once with no disk sync | `crates/metadata/src/wal/per_op.rs:54` | // Op records: into the journal at once, with no disk sync, so a crash |
| 80 | docs/design/write-log.md | BUFFER_CAP_BYTES is 4 MiB | `crates/metadata/src/wal/mod.rs:63` | pub const BUFFER_CAP_BYTES: usize = 4 * 1024 * 1024; |
| 81 | docs/design/write-log.md | Past the cap the records go into the journal with no sync | `crates/metadata/src/wal/buffered.rs:39` | if self.core.held_bytes() <= BUFFER_CAP_BYTES { |
| 82 | docs/design/write-log.md | A file can come back as a correct first part | `crates/metadata/src/wal/buffered.rs:7` | the file of a large write can come back as a correct first part of its |
| 83 | docs/design/write-log.md | periodic: the timer thread slicefs-wal-sync | `crates/metadata/src/wal/periodic.rs:51` | .name("slicefs-wal-sync".into()) |
| 84 | docs/design/write-log.md | periodic: every 5 s | `crates/slicefs/src/mount.rs:521` | "periodic" => WalConfig::Periodic { interval_secs: 5 }, |
| 85 | docs/design/write-log.md | Drop and shutdown stop the timer thread | `crates/metadata/src/wal/periodic.rs:42` | /// A zero `interval` starts no thread. Drop and `shutdown` stop the thread. |
| 86 | docs/design/write-log.md | no-wal: `PerOpWal::without_ops` drops each Op record | `crates/metadata/src/wal/mod.rs:297` | WalConfig::NoWal => Ok(Box::new(PerOpWal::without_ops(log))), |
| 87 | docs/design/write-log.md | An Op record is not queued under no-wal | `crates/metadata/src/wal/journal.rs:87` | if self.drop_ops && matches!(entry, WalEntry::Op { .. }) { |
| 88 | docs/design/write-log.md | A request logs in two steps: append, then write_out | `crates/metadata/src/wal/mod.rs:182` | /// A request logs in two steps (LOCK-04): `append` under the locks of its |
| 89 | docs/design/write-log.md | No BranchLog call while a lock of the rank `Rank::Store` is held | `crates/metadata/src/wal/journal.rs:122` | assert_none_at_least(Rank::Store); |
| 90 | docs/design/write-log.md | fsync writes the manifest, then syncs the log (handle_fsync) | `crates/slicefs/src/handlers.rs:258` | pub fn handle_fsync( |
| 91 | docs/design/write-log.md | fsyncdir syncs the write log | `crates/slicefs/src/handlers.rs:275` | pub fn handle_fsyncdir( |
| 92 | docs/design/write-log.md | The sync writes the held records, then syncs the journal | `crates/metadata/src/wal/journal.rs:157` | /// Writes the held records, then syncs the journal. No lock of the log is |
| 93 | docs/design/write-log.md | The journal sync is sync_data | `crates/storage/src/journal.rs:222` | let done = s.file.sync_data(); |
| 94 | docs/design/write-log.md | After a failed write or sync, fsync fails until the next commit | `crates/metadata/src/wal/journal.rs:59` | the next cut (a commit puts them into its head), fsync fails and new |
| 95 | docs/design/write-log.md | fsync then fails with EIO | `crates/slicefs/src/handlers.rs:267` | Err(_) => EmptyResult::Error(libc::EIO), |
| 96 | docs/design/write-log.md | A journal whose sync failed stays broken until the next open | `crates/metadata/src/wal/journal.rs:60` | records are not kept. A journal that failed to sync stays broken, and |
| 97 | docs/design/write-log.md | A commit has two halves (commit_cut) | `crates/slicefs/src/filesystem.rs:4097` | pub fn commit_cut(&self) -> Result<ObjectKey, MetaError> { |
| 98 | docs/design/write-log.md | Under the exclusive gate the streamed part goes into the manifests | `crates/slicefs/src/filesystem.rs:4141` | // Streamed prefixes go into the manifests (cheap: an ended clone). |
| 99 | docs/design/write-log.md | begin_commit_with cuts the log first | `crates/metadata/src/store.rs:1209` | // The log first: if it cannot cut, nothing has changed. |
| 100 | docs/design/write-log.md | begin_commit_with takes the metadata state | `crates/metadata/src/store.rs:1189` | pub fn begin_commit_with(&self, message: Option<String>) |
| 101 | docs/design/write-log.md | The cut is the position of the last record | `crates/metadata/src/wal/journal.rs:188` | Ok(WalCut { last: w.last, old_failed }) |
| 102 | docs/design/write-log.md | The RAM-only bytes are logged again after the cut | `crates/slicefs/src/filesystem.rs:4195` | // These records go into the new generation of the log, after the cut |
| 103 | docs/design/write-log.md | A relog Write record has at most 1 MiB (RELOG_PIECE) | `crates/slicefs/src/filesystem.rs:126` | const RELOG_PIECE: u64 = 1 << 20; |
| 104 | docs/design/write-log.md | Then the objects are synced | `crates/metadata/src/store.rs:1386` | cs.sync().map_err( |
| 105 | docs/design/write-log.md | commit_head syncs the journal first | `crates/metadata/src/wal/journal.rs:199` | // The records after the cut are durable before the commit stops the |
| 106 | docs/design/write-log.md | commit_head commits the head with `ChunkStore::commit_branch`, kind K_COMMIT | `crates/metadata/src/wal/journal.rs:203` | cs.commit_branch(&self.log, head, crate::kinds::K_COMMIT, note, cut.last) |
| 107 | docs/design/write-log.md | The kind K_COMMIT | `crates/metadata/src/kinds.rs:36` | pub const K_COMMIT: u8 = 2; |
| 108 | docs/design/write-log.md | `BranchLog::commit` drops the covered records | `crates/storage-engine/src/branch_log.rs:451` | let _ = self.journal.drop_before(upto); |
| 109 | docs/design/write-log.md | A crash before the head commit leaves the old head and the log | `crates/metadata/src/store.rs:1396` | // ordering): a crash before it leaves the last head plus the log. |
| 110 | docs/design/write-log.md | The commit-cut line | `crates/slicefs/src/filesystem.rs:2261` | format!("[commit-cut] finish_ms={finish_ms} commit={} parent={parent}" |
| 111 | docs/design/write-log.md | The line goes to stderr | `crates/slicefs/src/filesystem.rs:4121` | eprintln!("[t={}]{}", crate::util::epoch(), commit_cut_line( |
| 112 | docs/design/write-log.md | `--commit-interval` default 30 s | `crates/slicefs/src/commit_timer.rs:39` | pub const DEFAULT_COMMIT_INTERVAL_SECS: u64 = 30; |
| 113 | docs/design/write-log.md | The unmount makes a final commit | `crates/slicefs/src/filesystem.rs:3778` | let ok = self.test_destroy(); |
| 114 | docs/design/write-log.md | The switch to an overlay (to_overlay) | `crates/slicefs/src/filesystem.rs:2581` | fn to_overlay(&self, g: &mut CellGuard<'_>) -> Result<bool, i32> { |
| 115 | docs/design/write-log.md | A write that does not fit in the reorder window switches | `crates/slicefs/src/filesystem.rs:3507` | if fresh && offset > next && !overlaps_pending && pending_bytes + data.len() <= REORDER_WINDOW { |
| 116 | docs/design/write-log.md | REORDER_WINDOW is 64 MiB | `crates/slicefs/src/filesystem.rs:56` | pub const REORDER_WINDOW: usize = 64 << 20; |
| 117 | docs/design/write-log.md | A size change that is not a pure extension switches | `crates/slicefs/src/filesystem.rs:4615` | // A stream that is not purely extended: stream its pending |
| 118 | docs/design/write-log.md | The base goes into the manifest at once | `crates/slicefs/src/filesystem.rs:2568` | /// unlocked if `unlocked`) ends the clone as the base (no zero padding), |
| 119 | docs/design/write-log.md | Reads merge base and extents; a truncate changes only sizes and extents | `crates/slicefs/src/overlay.rs:5` | //! extents. Reads merge the two. A truncate or an extend changes only the |
| 120 | docs/design/write-log.md | An extent grows by at most 1/8 (GROW_DIV) | `crates/slicefs/src/overlay.rs:25` | pub const GROW_DIV: usize = 8; |
| 121 | docs/design/write-log.md | DIRTY_LIMIT is 32 MiB | `crates/slicefs/src/filesystem.rs:146` | pub const DIRTY_LIMIT: usize = 32 << 20; |
| 122 | docs/design/write-log.md | The option `--dirty-limit` | `crates/slicefs/src/filesystem.rs:249` | ("--dirty-limit", self.limit) |
| 123 | docs/design/write-log.md | REBASE_STEP is 1 MiB, or the cost of the write | `crates/slicefs/src/filesystem.rs:151` | pub const REBASE_STEP: usize = 1 << 20; |
| 124 | docs/design/write-log.md | The flusher steps quiet files in the budget | `crates/slicefs/src/filesystem.rs:159` | /// half of it the flusher (`crate::flusher`) steps quiet files; a writer |
| 125 | docs/design/write-log.md | DIRTY_BUDGET is 64 MiB | `crates/slicefs/src/filesystem.rs:166` | pub const DIRTY_BUDGET: usize = 64 << 20; |
| 126 | docs/design/write-log.md | The option `--dirty-budget` | `crates/slicefs/src/filesystem.rs:249` | ("--dirty-budget", self.budget) |
| 127 | docs/design/write-log.md | A release stores the rest in steps of at most 8 MiB (FINAL_STEP) | `crates/slicefs/src/filesystem.rs:156` | pub const FINAL_STEP: usize = 8 << 20; |
| 128 | docs/design/write-log.md | The test hook test_last_rebase_bytes | `crates/slicefs/src/filesystem.rs:1479` | pub fn test_last_rebase_bytes(&self) -> u64 { |
| 129 | docs/design/write-log.md | The relog of an overlay: Setattr to visible, size, then extents | `crates/slicefs/src/filesystem.rs:4221` | if visible < base_len { |
| 130 | docs/design/write-log.md | No rebase at fsync and commit (test) | `crates/slicefs-cli/tests/fsync_tests.rs:202` | fn commit_and_fsync_do_not_rebase_an_open_overlay |
| 131 | docs/design/write-log.md | The collector (`--gc-interval`) has its own store and no lock | `crates/slicefs/src/mount.rs:1094` | // The collector thread (`--gc-interval`): own engine store, no lock of |
| 132 | docs/design/write-log.md | The unit tests of the journal file in `crates/storage/src/journal.rs` | `crates/storage/src/journal.rs:290` | fn a_cut_at_any_byte_leaves_the_whole_records_before_it |
| 133 | docs/design/write-log.md | Replay test | `crates/slicefs-cli/tests/write_log_replay_tests.rs:85` | fn files_written_and_fsynced_survive_a_crash |
| 134 | docs/design/write-log.md | Replay test | `crates/slicefs-cli/tests/write_log_replay_tests.rs:98` | fn directories_renames_links_and_unlinks_replay |
| 135 | docs/design/write-log.md | Replay test | `crates/slicefs-cli/tests/write_log_replay_tests.rs:365` | fn a_torn_last_record_does_not_stop_the_mount |
| 136 | docs/design/write-log.md | Replay test | `crates/slicefs-cli/tests/write_log_replay_tests.rs:1084` | fn a_crash_between_the_cut_and_the_root_replays |
| 137 | docs/design/write-log.md | Replay test | `crates/slicefs-cli/tests/write_log_replay_tests.rs:345` | fn a_rename_with_no_sync_after_it_is_lost_with_a_buffered_log |
| 138 | docs/design/write-log.md | fsync test | `crates/slicefs-cli/tests/fsync_tests.rs:105` | fn test_fsync_crash_durability |
| 139 | docs/design/write-log.md | `overlay::tests`: a Vec model | `crates/slicefs/src/overlay.rs:427` | fn overlay_reads_match_a_vec_model |
| 140 | docs/design/write-log.md | `overlay::tests`: capacity | `crates/slicefs/src/overlay.rs:512` | fn a_growing_extent_does_not_double_its_capacity |
| 141 | docs/design/write-log.md | Lib test | `crates/slicefs/src/filesystem.rs:7483` | fn an_overlay_rebases_when_it_crosses_the_dirty_limit |
| 142 | docs/design/write-log.md | Lib test | `crates/slicefs/src/filesystem.rs:7567` | fn a_commit_relogs_an_overlay_in_pieces_of_at_most_1_mib |
| 143 | docs/design/write-log.md | Lib test | `crates/slicefs/src/filesystem.rs:7527` | fn a_switch_that_moves_pending_writes_over_the_limit_rebases_at_once |
| 144 | docs/design/write-log.md | Memory test, 16 MiB and 48 MiB files | `crates/slicefs-cli/tests/memory_bound_tests.rs:271` | for size in [16 * MIB, 48 * MIB] { |
| 145 | docs/design/write-log.md | Write path test | `crates/slicefs-cli/tests/write_path_tests.rs:464` | fn a_rebase_rechunks_only_near_the_change |
| 146 | docs/design/write-log.md | Write path test | `crates/slicefs-cli/tests/write_path_tests.rs:479` | fn a_small_change_adds_only_the_changed_chunks |
| 147 | docs/design/write-log.md | Write path test | `crates/slicefs-cli/tests/write_path_tests.rs:522` | fn an_extend_without_a_handle_rechunks_little |
| 148 | docs/design/write-log.md | Overlay replay test | `crates/slicefs-cli/tests/write_log_replay_tests.rs:498` | fn a_commit_relogs_only_the_bytes_changed_since_the_last_rebase |
| 149 | docs/design/write-log.md | Overlay replay test | `crates/slicefs-cli/tests/write_log_replay_tests.rs:644` | fn an_overlay_replays_after_a_crash_with_each_log_mode |
| 150 | docs/design/write-log.md | Overlay replay test | `crates/slicefs-cli/tests/write_log_replay_tests.rs:665` | fn an_overlay_with_more_than_64_mib_of_relog_replays |
| 151 | docs/design/write-log.md | By hand: `scripts/docker-linux-test/run.sh` bigwrite, default sizes 1024 4096 | `scripts/docker-linux-test/bigwrite.sh:8` | SIZES=(1024 4096) |
| 152 | docs/design/write-log.md | run.sh verify checks no switch to an overlay | `scripts/docker-linux-test/verify-phases.sh:369` | ok no-switch-to-overlay |

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
