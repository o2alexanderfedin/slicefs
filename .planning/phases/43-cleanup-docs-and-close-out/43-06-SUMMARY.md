---
phase: 43-cleanup-docs-and-close-out
plan: 06
subsystem: docs
status: complete
tags: [qual-05, docs, write-log, af-plain]
requires: [43-05]
provides:
  - "docs/design/write-log.md describes the write log as built: the journal of the branch on this host (slfsjrn1), the Op record, replay, the strategies, fsync, the commit cut, overlays, the crash tests and the RAM bounds"
affects: [43-08]
tech-stack:
  added: []
  patterns: []
key-files:
  created:
    - .planning/phases/43-cleanup-docs-and-close-out/43-06-SUMMARY.md
  modified:
    - docs/design/write-log.md
decisions:
  - "Results of the crash tests: only CI run 48209823886 (format 10, both modes, 50 rounds); the runs of the old format are cut"
  - "The docker run and crash_load check blocks are prose now: pages checks every flag in a fenced block against the slicefs options"
requirements: [QUAL-05]
metrics:
  duration: "about 3 h (estimate; the start time was not recorded)"
  completed: 2026-12-08
actuals:
  tokens: 24000
  tasks: 3
  commits: 5
plan_head_before: f892e935005c5f473a6bb9a9e1bac2b674c3411f
plan_head_after: 5b3c8220
---

# Phase 43 Plan 06: write-log.md matches the code Summary

`docs/design/write-log.md` now describes the write log as built: the journal of each branch on this host (`storage_engine::BranchLog` on `storage::FileJournal`, magic `slfsjrn1`), the one record type that is written (`Op`, 0x10), replay at mount start and by `root commit` and `root keep`, the four strategies, fsync, the commit cut, overlays, the crash tests and the RAM bounds. The page went from 1041 to 744 lines. Every statement with a code item, a number, a file or a flag has a row in the fact table (286 rows). The page went through af:plain in five calls, and the lines changed after a review went through a sixth call.

The `commits` count and `plan_head_after` are measured at the last page commit (`5b3c8220`). The count does not include the commit of this final SUMMARY.

## Cut sections

| Section | Why |
|---|---|
| The banner of the old plan and the Status lines | History; git has it |
| Segment records (format 9) | Segments, `RootUpdate`, `Cut`, the ref records and their payloads are gone; the journal frame replaces them |
| The owner of the log | No owner record, no switch record, no rescue ref: a mount writes its own branch with a lease |
| The order of a mount start | The store lock, `mount.lock`, the switch and the sweep steps are gone. One paragraph in "Model" and "Replay" says how a mount opens its branch now |
| Write-behind (#170) | `segment::writer`, `BEHIND_START`, `BEHIND_CAP`, `KEEP_LIMIT` and `unpaced` are gone; the paragraph on `WRITE_WAIT` too (no such constant; `wait_for` is test code only) |
| Open points from review | Planning text of a removed design |
| Implementation plan (part 1) | Planning text of a removed design |
| Results of 2026-11-29 to 2026-12-02 | Runs on store format 9 and older; the log folders named there moved. Replaced by CI run 48209823886 |

## Stale facts fixed (not a cut)

- Release, flush and truncate are logged (`Op::Release`, `Op::Flush`, `Op::Truncate`); the old page said that release is not logged.
- fsync: no group sync and no flusher of the log exist; the sync is `sync_data`. The `F_FULLFSYNC` note is cut (no code for it).
- `slicefs-wal-sync` is the timer thread of `periodic`, not a background sync.
- `TempEnd` has only `Removed` and `Kept`; `finish_temp` deletes the temporary branch (no switch record). The test names changed.
- The collector of a mount runs with its own store and no lock of the file system; `gc_start` and the online GC roots of an overlay base are gone.
- Crash tests: the sight classes are only `commit` and `snapshot` (only `root commit` uses the `ctl/` spool); the mounted branch is the branch of the host, not `main`; the run checks format 10 with `slicefs stats` (no `FORMAT` file); the test mounts run no collector; the remount takes the branch with no force option; the nightly run exists (schedule on `main`).

## Run facts (not in the fact table: no file line)

From `gh run view 48209823886 --log` (crash.yml, workflow_dispatch, head `7ddf1be4`, an ancestor of `origin/develop`):

- kill: `crash-test mode=kill base_seed=faccddc9d7330089 rounds=50`, `env ... cpus=4 workers=2(default)`, `format: 10`, `live rounds=31 of 50 ops=commit=15,snapshot=16`, `RESULT crash-kill: PASS rounds=50 time=2184s`.
- stop: `crash-test mode=stop base_seed=228bd4803ad28f9e rounds=50`, `format: 10`, `RESULT crash-stop: PASS rounds=50 time=4424s`.

## Checks

At the last page commit (`5b3c8220`):

```
$ python3 -I scripts/docs-check.py pages docs/design/write-log.md
pages: ok
$ python3 -I scripts/docs-check.py facts .planning/phases/43-cleanup-docs-and-close-out/43-06-SUMMARY.md docs/design/write-log.md
docs/design/write-log.md: 286 fact rows
facts: ok
$ python3 -I scripts/docs-check.py same-facts DRAFT docs/design/write-log.md
same-facts: ok
$ python3 -I scripts/docs-check.py inbound docs/design/write-log.md
inbound: ok
$ python3 -I scripts/docs-check.py stale docs/design/write-log.md
docs/design/write-log.md: 745 lines of text stale or later terms: 0
```

The draft for `same-facts` is the page before the af:plain pass, in the scratch folder (not committed). The heading "Crash tests" stays, so `docs/user/limits.md` still links to `write-log.md#crash-tests`. No Rust file changed.

## Deviations from Plan

1. **[User rule] No merge, no rerun, no worktree removal.** Plan rule 7 and Task 3 say to merge after green CI and to remove the worktree. The user forbade the merge; the PR stays open for the owner.
2. **[User rule] No STATE.md, ROADMAP.md or REQUIREMENTS.md update.**
3. **[Rule 3] The branch name.** The user ordered the branch `docs/43-06-write-log`, so the `agent-*` allow-list of the executor does not apply.
4. **[Rule 1] Fenced blocks with flags.** `pages` checks each flag in a fenced block against the slicefs options, so the `docker run` block and the `crash_load check` block of "How to re-run one round" failed. They are prose now (the same steps, no flags of other programs).
5. **[Rule 1] Facts fixed after review.** A review of the draft found statements that the checks cannot see: the journal folder with `--local-dir` (a folder of the store in DIR), the overlay switch (a write far after the end is a sparse write; a write before the end or over a waiting write switches), the lease proof of a copy, the `/proc` read of the daemon check, the pick of the read-only mount by the round seed, and the RAM and sync bullets of `no-wal` and `periodic`. Each one now has a row (rows 274 to 286).
6. **af:plain section sizes.** The calls were lines 1-121, 126-316 (about 190 lines, more than the 150 of rule 3), the crash tests to the check rule, a round to the re-run of one round, and the rest. A sixth call took the lines changed after the review.
7. **[Rule 3] Scratch files.** The shared scratch folder had a file of another session with the same name (`tail.md`), and one assembly picked it up. The page was built again from `origin/develop` in a folder of its own (`w43-06/`) before the first commit; no wrong text was committed.

## Known Stubs

None.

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
| 153 | docs/design/write-log.md | The load and check tool `crates/slicefs-cli/examples/crash_load/` | `crates/slicefs-cli/examples/crash_load/load.rs:1` | //! The load: a seeded generator of operations that are valid in the model, |
| 154 | docs/design/write-log.md | The driver in the container `scripts/docker-linux-test/crash.sh` | `scripts/docker-linux-test/crash.sh:2` | # The in-container driver of the crash tests |
| 155 | docs/design/write-log.md | The driver on the host `scripts/docker-linux-test/crash-host.sh` sets the seed | `scripts/docker-linux-test/crash-host.sh:4` | # It sets the seed and the code hash, and runs scripts/docker-linux-test/crash.sh |
| 156 | docs/design/write-log.md | run.sh crash and soak start crash-host.sh | `scripts/docker-linux-test/run.sh:69` | crash) exec "$HERE/crash-host.sh" "$@" ;; |
| 157 | docs/design/write-log.md | crash.yml has the CI jobs | `.github/workflows/crash.yml:1` | name: Crash tests |
| 158 | docs/design/write-log.md | CRASH_PROCS default 4 | `scripts/docker-linux-test/crash.sh:56` | P=${CRASH_PROCS:-4} |
| 159 | docs/design/write-log.md | Each process changes only its folder p<I> | `scripts/docker-linux-test/crash.sh:277` | $T run --root $W/mnt/p$i --proc $i |
| 160 | docs/design/write-log.md | The operations of the load | `crates/slicefs-cli/examples/crash_load/load.rs:37` | const WEIGHTS: [(Kind, u64); 10] = [ |
| 161 | docs/design/write-log.md | After 20 operations with no fsync, an fsync | `crates/slicefs-cli/examples/crash_load/load.rs:14` | pub const SYNC_EVERY: u32 = 20; |
| 162 | docs/design/write-log.md | Write sizes 1 byte to 4 MiB | `crates/slicefs-cli/examples/crash_load/load.rs:102` | /// A write length: 60 % 1 B to 8 KiB, 30 % to 256 KiB, 10 % to 4 MiB. |
| 163 | docs/design/write-log.md | A file grows to at most 8 MiB | `crates/slicefs-cli/examples/crash_load/load.rs:20` | pub const MAX_FILE: u64 = 8 << 20; |
| 164 | docs/design/write-log.md | 30 % of the writes use a shared tag | `crates/slicefs-cli/examples/crash_load/load.rs:113` | if self.rng.below(100) < 30 { pool_tag(self.rng.below(POOL)) } else { self.rng.next() } |
| 165 | docs/design/write-log.md | 16 shared tags | `crates/slicefs-cli/examples/crash_load/content.rs:11` | pub const POOL: u64 = 16; |
| 166 | docs/design/write-log.md | The journal records S, D, F, E | `crates/slicefs-cli/examples/crash_load/journal.rs:5` | //! - `S <k> <op>`: synced before operation k starts (k = 1, 2, 3, ...) |
| 167 | docs/design/write-log.md | E is the last record | `crates/slicefs-cli/examples/crash_load/journal.rs:8` | //! - `E <k> <errno>`: synced when operation k failed; it is the last record |
| 168 | docs/design/write-log.md | CRASH_RATE_KIB default 1024 | `scripts/docker-linux-test/crash.sh:57` | RATE=${CRASH_RATE_KIB:-1024} |
| 169 | docs/design/write-log.md | The rate limit starts with 8 MiB | `crates/slicefs-cli/examples/crash_load/load.rs:245` | let cap = 8.0 * 1024.0 * 1024.0; |
| 170 | docs/design/write-log.md | The ref actor runs in the kill and stop modes, not the soak | `scripts/docker-linux-test/crash.sh:284` | if [ $RM != soak ]; then |
| 171 | docs/design/write-log.md | The commands of the actor: root create, clone with `--kind` tag, delete, commit with `--snapshot` `--name`, pin add `--ref`, pin rm | `crates/slicefs-cli/examples/crash_load/refs.rs:5` | //! clone` (a branch or `--kind tag`), `root delete`, `root commit -m` (half of |
| 172 | docs/design/write-log.md | The mounted branch is the branch of the host | `crates/slicefs-cli/examples/crash_load/refs.rs:8` | //! writes (`--main`; the name of the host). A ref command is one swap of the |
| 173 | docs/design/write-log.md | Only root commit goes through the ctl/ spool | `crates/slicefs-cli/examples/crash_load/refs.rs:10` | //! through the `ctl/` spool of the mount. The actor makes no `root set`, |
| 174 | docs/design/write-log.md | Seven classes with the same weight among the allowed ones | `crates/slicefs-cli/examples/crash_load/refs.rs:620` | ["create", "clone", "delete", "commit", "snapshot", "pin-add", "pin-rm"] |
| 175 | docs/design/write-log.md | The clone source: the branch, t0 or a ref of the actor | `crates/slicefs-cli/examples/crash_load/refs.rs:636` | 1 => "t0".to_string(), |
| 176 | docs/design/write-log.md | At most 16 refs of its own | `crates/slicefs-cli/examples/crash_load/refs.rs:43` | pub const BOUND: usize = 16; |
| 177 | docs/design/write-log.md | At the bound only delete and pin rm | `crates/slicefs-cli/examples/crash_load/refs.rs:609` | /// actor, pin rm a pin of the actor; at the bound only delete and pin rm |
| 178 | docs/design/write-log.md | The names r<R>-<k> and c<R>-<k> | `crates/slicefs-cli/examples/crash_load/refs.rs:26` | //! of the actor are `r<R>-<k>` (round R, command k), and `c<R>-<k>` for the |
| 179 | docs/design/write-log.md | The journal of the actor S, D, E | `crates/slicefs-cli/examples/crash_load/refs.rs:15` | //! - `S <k> <op> <args>`: before command k ([`RefOp::text`]) |
| 180 | docs/design/write-log.md | The model refs.model | `crates/slicefs-cli/examples/crash_load/refs.rs:24` | //! The model of the actor (`refs.model`) has one line `<ref id> <name> |
| 181 | docs/design/write-log.md | The freeze: SIGSTOP of the process group (freeze_actor) | `scripts/docker-linux-test/crash.sh:193` | kill -STOP -- -$RP 2>/dev/null |
| 182 | docs/design/write-log.md | The wait for T or Z in /proc stat, at most 2 s | `scripts/docker-linux-test/crash.sh:189` | # Returns 1 when a process of the group did not stop within 2 s. Only shell |
| 183 | docs/design/write-log.md | A group that does not stop: HANG step=refs-freeze | `scripts/docker-linux-test/crash.sh:314` | [ -f $W/freeze-failed ] && { RES=HANG; WHY=refs-freeze; return; } |
| 184 | docs/design/write-log.md | The actor must end with status 137 | `scripts/docker-linux-test/crash.sh:331` | refs actor ended before the kill, status $c |
| 185 | docs/design/write-log.md | The daemon check: status 3 when the daemon is gone | `crates/slicefs-cli/examples/crash_load/refs.rs:819` | return Ok(3); |
| 186 | docs/design/write-log.md | Status 3 after a Gone text, else 1 | `crates/slicefs-cli/examples/crash_load/refs.rs:533` | GONE_TEXTS.iter().any( |
| 187 | docs/design/write-log.md | The kill on sight: half of the rounds | `crates/slicefs-cli/examples/crash_load/main.rs:203` | if splitmix(seed ^ 0x6B69_6C6C_6B69_6E64) & 1 == 0 { "time" } else { "sight" } |
| 188 | docs/design/write-log.md | watch polls ctl/ every 200 microseconds | `crates/slicefs-cli/examples/crash_load/refs.rs:703` | std::thread::sleep(Duration::from_micros(200)); |
| 189 | docs/design/write-log.md | The sight classes are commit and snapshot | `crates/slicefs-cli/examples/crash_load/refs.rs:53` | pub const CLASSES: [&str; 2] = ["commit", "snapshot"]; |
| 190 | docs/design/write-log.md | The class depends only on the base seed and the round | `crates/slicefs-cli/examples/crash_load/main.rs:208` | /// ([`refs::want_of`]). It depends only on the base seed and the round, so |
| 191 | docs/design/write-log.md | At the limit of 20 s the kill is a time kill (sight-limit) | `scripts/docker-linux-test/crash.sh:309` | KM=sight-limit; log "NOTE round $R: no live $WANT request within 20 s |
| 192 | docs/design/write-log.md | live=yes when the copy has a ctl/*.running file | `scripts/docker-linux-test/crash.sh:366` | if compgen -G "$W/crashed/ctl/*.running" >/dev/null; then |
| 193 | docs/design/write-log.md | The run rule: 10 or more rounds with no live=yes fails | `scripts/docker-linux-test/crash.sh:522` | if [ -z "$ONLY" ] && [ "$N" -ge 10 ] && [ "$nl" -eq 0 ]; then |
| 194 | docs/design/write-log.md | The live rounds line and the NOTE class lines | `scripts/docker-linux-test/crash.sh:517` | log "live rounds=$nl of $N ops=${ops:--}" |
| 195 | docs/design/write-log.md | The check rule: lo <= k <= hi | `crates/slicefs-cli/examples/crash_load/check.rs:2` | //! the model after some operation k with lo <= k <= hi. |
| 196 | docs/design/write-log.md | The first part of a write (partial) | `crates/slicefs-cli/examples/crash_load/check.rs:270` | out.partial = Some((cut, *len)); |
| 197 | docs/design/write-log.md | Equal: paths, types, sizes and bytes | `crates/slicefs-cli/examples/crash_load/model.rs:334` | File { size: u64, hash: [u8; 32] }, |
| 198 | docs/design/write-log.md | An E record only with ENOTCONN or ECONNABORTED | `crates/slicefs-cli/examples/crash_load/check.rs:231` | && errno != ECONNABORTED |
| 199 | docs/design/write-log.md | The clean check needs a D record for hi | `crates/slicefs-cli/examples/crash_load/check.rs:209` | out.reason = format!("operation {hi} has no D record"); |
| 200 | docs/design/write-log.md | A cut last record counts as absent: NOTE p<I> | `crates/slicefs-cli/examples/crash_load/journal.rs:89` | Some(format!("NOTE p{}: the last journal record has no line end |
| 201 | docs/design/write-log.md | A clean check refuses a cut record (exit 2) | `crates/slicefs-cli/examples/crash_load/check.rs:188` | /// that the round started from. An `Err` is an input error (exit 2). |
| 202 | docs/design/write-log.md | The refs rules of refs-check | `crates/slicefs-cli/examples/crash_load/refs.rs:467` | /// The oracle of the refs after a crash (CONTEXT [Oracle] 1 to 5): |
| 203 | docs/design/write-log.md | The commit rule: the chain in the crashed copy and the links of mount.log | `crates/slicefs-cli/examples/crash_load/refs.rs:474` | /// - each commit with a `D` passes [`commit_rule`] on `chain`, the chain of |
| 204 | docs/design/write-log.md | The commit is lost when the walk meets the target before the command | `crates/slicefs-cli/examples/crash_load/refs.rs:451` | if x == before { |
| 205 | docs/design/write-log.md | The two Gone texts | `crates/slicefs-cli/examples/crash_load/refs.rs:47` | pub const GONE_TEXTS: [&str; 2] = ["ended before it answered request", "are gone with no answer"]; |
| 206 | docs/design/write-log.md | root log of every listed ref and the tag t0 | `crates/slicefs-cli/examples/crash_load/refs.rs:884` | /// chain of main in the crashed copy with the links of the mount log), then `root log` of every listed ref |
| 207 | docs/design/write-log.md | Scrub exits 0 with Status : clean | `scripts/docker-linux-test/crash.sh:438` | elif [ $c -eq 0 ] && grep -q 'Status *: clean' $W/scrub.out; then SCRUB=clean |
| 208 | docs/design/write-log.md | The read-only mount of a tag or pin (ro=) | `scripts/docker-linux-test/crash.sh:417` | # root lists (ro=ok); with no tag or pin of the actor, ro=-. |
| 209 | docs/design/write-log.md | No ref with an actor name that the actor did not make | `crates/slicefs-cli/examples/crash_load/refs.rs:482` | /// - no ref of the actor is there that the actor did not make: each listed |
| 210 | docs/design/write-log.md | The actor pauses 200 to 1000 ms | `crates/slicefs-cli/examples/crash_load/refs.rs:850` | std::thread::sleep(Duration::from_millis(rng.range(200, 1000))); |
| 211 | docs/design/write-log.md | A copy crashed and a scratch copy crashed-check | `scripts/docker-linux-test/crash.sh:363` | cp -a $W/crashed $W/crashed-check |
| 212 | docs/design/write-log.md | The remount takes the branch at once with no force | `scripts/docker-linux-test/crash.sh:373` | # volume), so the remount takes the branch at once with no force. |
| 213 | docs/design/write-log.md | The mount root holds only p0 to p<P-1> | `scripts/docker-linux-test/crash.sh:378` | want=$(for ((i = 0; i < P; i++)); do echo p$i; done |
| 214 | docs/design/write-log.md | The offline gc only in a round that passed so far | `scripts/docker-linux-test/crash.sh:442` | # The GC changes the store: only on a round that passed so far, so that |
| 215 | docs/design/write-log.md | The kill time 3 to 75 s | `crates/slicefs-cli/examples/crash_load/main.rs:197` | (seed, 3000 + splitmix(seed) % (max - 3000 + 1)) |
| 216 | docs/design/write-log.md | CRASH_KILL_MAX_MS sets the top, default 75000 | `scripts/docker-linux-test/crash.sh:58` | KMAX=${CRASH_KILL_MAX_MS:-75000} |
| 217 | docs/design/write-log.md | The test mounts give no `--gc-interval` | `scripts/docker-linux-test/crash.sh:148` | $B mount --store $W/store "$@" $dir |
| 218 | docs/design/write-log.md | The stop mode: docker kill of the container | `scripts/docker-linux-test/crash-host.sh:11` | #   `LOAD STARTED`, this script waits kill_after_ms and stops the whole |
| 219 | docs/design/write-log.md | The wait of 45 s before the first mount | `scripts/docker-linux-test/crash.sh:140` | local w=$((45 - SECONDS)); |
| 220 | docs/design/write-log.md | Each step limit is 60 s | `scripts/docker-linux-test/crash.sh:75` | LIM_MOUNT=60     # a mount of the store |
| 221 | docs/design/write-log.md | Soak stop and unmount 120 s | `scripts/docker-linux-test/crash.sh:84` | LIM_LOAD_STOP=120    # soak: all load processes exit after the stop file |
| 222 | docs/design/write-log.md | The host waits at most 600 s for the load start | `scripts/docker-linux-test/crash-host.sh:182` | if [ $i -ge 600 ]; then |
| 223 | docs/design/write-log.md | VOID: no fsync reply | `scripts/docker-linux-test/crash.sh:354` | case ",$FSY," in *,0,*) void="a process had no fsync reply |
| 224 | docs/design/write-log.md | VOID: fewer than 10 operations | `scripts/docker-linux-test/crash.sh:356` | void="only $tot operations in all (ops=$OPS)" |
| 225 | docs/design/write-log.md | VOID in the soak: no operation in a cycle | `scripts/docker-linux-test/crash.sh:642` | void="a process made no operation in the cycle (ops=$OPS)" |
| 226 | docs/design/write-log.md | The run stops at the first round that is not PASS | `scripts/docker-linux-test/crash.sh:501` | log "RESULT crash-$RM: FAIL round=$R reason=${RES}: $WHY" |
| 227 | docs/design/write-log.md | SOAK_SECS default 7200 | `scripts/docker-linux-test/crash.sh:64` | SS=${SOAK_SECS:-7200} |
| 228 | docs/design/write-log.md | CRASH_CAP_MIB default 512 | `scripts/docker-linux-test/crash.sh:66` | CAP=${CRASH_CAP_MIB:-512} |
| 229 | docs/design/write-log.md | The VmHWM is read until the daemon exits | `scripts/docker-linux-test/crash.sh:615` | # The sampler: VmHWM only grows, and it runs until the daemon exits, so the |
| 230 | docs/design/write-log.md | A cycle above the cap fails | `scripts/docker-linux-test/crash.sh:676` | WHY="vmhwm $HWM MiB > cap $CAP MiB" |
| 231 | docs/design/write-log.md | More than 10 % rise: a NOTE line | `scripts/docker-linux-test/crash.sh:733` | [ $((b * 10)) -gt $((a * 11)) ] && log "NOTE vmhwm rose from |
| 232 | docs/design/write-log.md | The soak refuses CRASH_ONLY and CRASH_PLANT | `scripts/docker-linux-test/crash.sh:108` | bad "the soak has no rounds: CRASH_ONLY is not used" |
| 233 | docs/design/write-log.md | One run at a time: refuse a running slicefs-crash- container | `scripts/docker-linux-test/crash-host.sh:65` | a crash or soak container runs already |
| 234 | docs/design/write-log.md | The settings of crash-host.sh | `scripts/docker-linux-test/crash-host.sh:15` | # Env: CRASH_SEED (16 hex digits; default random), CRASH_ROUNDS (default 50), |
| 235 | docs/design/write-log.md | CRASH_OUT default target/crash-out | `scripts/docker-linux-test/crash-host.sh:58` | CRASH_OUT=${CRASH_OUT:-$REPO/target/crash-out} |
| 236 | docs/design/write-log.md | CRASH_WORK_VOL default slicefs-crash-work | `scripts/docker-linux-test/crash-host.sh:77` | -v "${CRASH_WORK_VOL:-slicefs-crash-work}":/work |
| 237 | docs/design/write-log.md | SLICEFS_TARGET_VOL and SLICEFS_CARGO_VOL | `scripts/docker-linux-test/crash-host.sh:76` | -v "${SLICEFS_TARGET_VOL:-slicefs-target}":/target -v "${SLICEFS_CARGO_VOL:-slicefs-cargo}" |
| 238 | docs/design/write-log.md | The host sets CRASH_REV, CRASH_CODE, CRASH_DIRTY | `scripts/docker-linux-test/crash-host.sh:60` | export CRASH_SEED CRASH_REV CRASH_CODE CRASH_DIRTY CRASH_OUT |
| 239 | docs/design/write-log.md | CRASH_KEEP and the cargo variables go to the container | `scripts/docker-linux-test/crash-host.sh:80` | -e CRASH_KILL_MAX_MS -e CRASH_PLANT -e CRASH_REV -e CRASH_CODE -e CRASH_DIRTY -e CRASH_KEEP |
| 240 | docs/design/write-log.md | The build in two cargo calls | `scripts/docker-linux-test/crash.sh:128` | # --- The build: the daemon and the tool in two calls, so that the features of |
| 241 | docs/design/write-log.md | All containers have the same host name | `scripts/docker-linux-test/crash-host.sh:75` | DOPT=(--init --hostname slicefs-crash |
| 242 | docs/design/write-log.md | Exit status 0, 1, 2 | `scripts/docker-linux-test/crash-host.sh:23` | # Exit status: 0 PASS; 1 FAIL, HANG or VOID; 2 a setup error. |
| 243 | docs/design/write-log.md | CRASH_ONLY runs round R alone on a fresh store | `scripts/docker-linux-test/crash.sh:112` | # CRASH_ONLY=R runs only round R, on a fresh store. |
| 244 | docs/design/write-log.md | The NOTE of a CRASH_ONLY run | `scripts/docker-linux-test/crash.sh:248` | log "NOTE round $ONLY alone: a fresh store and empty models |
| 245 | docs/design/write-log.md | The kept crashed store failed-r<R>/store-crashed | `scripts/docker-linux-test/crash.sh:463` | [ -d $W/crashed ] && cp -a $W/crashed $F/store-crashed |
| 246 | docs/design/write-log.md | Mount the copy with `--force-takeover` | `crates/slicefs-cli/src/cli.rs:286` | force_takeover: bool, |
| 247 | docs/design/write-log.md | The run log names | `scripts/docker-linux-test/crash.sh:125` | if [ $RM = soak ]; then cp $LOG /out/soak-$SEED.log; else cp $LOG /out/crash-$RM-$SEED.log; fi |
| 248 | docs/design/write-log.md | The kept files of a round | `scripts/docker-linux-test/crash.sh:469` | cp $W/refs.journal $W/refs.model $W/refs.out $W/refs-check.out $W/t0.target $W/ro.out $F/ 2>/dev/null |
| 249 | docs/design/write-log.md | containers/r<R>.log | `scripts/docker-linux-test/crash-host.sh:127` | CDIR=$CRASH_OUT/containers |
| 250 | docs/design/write-log.md | The header line | `scripts/docker-linux-test/crash.sh:244` | log "crash-test mode=$RM base_seed=$SEED rounds=$N |
| 251 | docs/design/write-log.md | The env and format lines | `scripts/docker-linux-test/crash.sh:247` | log "format: $FMT" |
| 252 | docs/design/write-log.md | The run stops when the format is not 10 | `scripts/docker-linux-test/crash.sh:223` | case "$FMT" in 10) ;; *) echo "format: $FMT" >>$LOG; die "the store is not of format 10: $FMT" ;; esac |
| 253 | docs/design/write-log.md | The round line | `scripts/docker-linux-test/crash.sh:478` | L="round $R/$N seed=$RSEED kill_after_ms=$KILL" |
| 254 | docs/design/write-log.md | The refs-check pass line | `crates/slicefs-cli/examples/crash_load/refs.rs:933` | "refs-check: pass d={} s={} inflight={} refs={} linked={}", |
| 255 | docs/design/write-log.md | The soak steps line | `scripts/docker-linux-test/crash.sh:700` | S="steps cycle=$C" |
| 256 | docs/design/write-log.md | The vmhwm line | `scripts/docker-linux-test/crash.sh:731` | log "vmhwm cycles=$HV first=$a last=$b max=$HMAX cap=$CAP" |
| 257 | docs/design/write-log.md | The RESULT line | `scripts/docker-linux-test/crash.sh:527` | log "RESULT crash-$RM: PASS rounds=$N time= |
| 258 | docs/design/write-log.md | CI uploads CRASH_OUT | `.github/workflows/crash.yml:125` | name: Upload the output |
| 259 | docs/design/write-log.md | Results: the CI run on 7ddf1be4 is of crash.yml with this header | `.github/workflows/crash.yml:33` | options: [both, kill, stop, soak] |
| 260 | docs/design/write-log.md | Push to main or ci/ | `.github/workflows/crash.yml:45` | branches: [main, "ci/**"] |
| 261 | docs/design/write-log.md | No path filter | `.github/workflows/crash.yml:12` | #   There is no path filter: a push that only creates a ci/ branch also |
| 262 | docs/design/write-log.md | ci/soak/ runs only the soak | `.github/workflows/crash.yml:14` | # - on a push to a branch named ci/soak/<anything>: only the soak, 2 hours, |
| 263 | docs/design/write-log.md | Each night 02:17 UTC on develop | `.github/workflows/crash.yml:47` | - cron: "17 2 * * *"   # each night, 02:17 UTC, on develop |
| 264 | docs/design/write-log.md | The schedule copy on main checks out develop | `.github/workflows/crash.yml:84` | github.event_name == 'schedule' && 'develop' |
| 265 | docs/design/write-log.md | By hand: mode, rounds 1 to 50, seed, soak hours 1 to 5 | `.github/workflows/crash.yml:42` | description: "Hours of the soak (1 to 5)" |
| 266 | docs/design/write-log.md | Not on PRs | `.github/workflows/crash.yml:22` | # The soak runs only by hand or from a ci/soak/ branch. Not on PRs: each |
| 267 | docs/design/write-log.md | The CI jobs build before the test | `.github/workflows/crash.yml:100` | - name: Build the daemon and the crash tool (release) |
| 268 | docs/design/write-log.md | per-op: a record stays in RAM from append to write_out | `crates/metadata/src/wal/journal.rs:23` | /// Records appended and not yet written, in LSN order. |
| 269 | docs/design/write-log.md | drop_before copies in pieces of 64 KiB (WINDOW) | `crates/storage/src/journal.rs:32` | const WINDOW: u64 = 64 << 10; |
| 270 | docs/design/write-log.md | The replay holds one record at a time | `crates/metadata/src/wal/mod.rs:110` | /// holds one record at a time. `f` may call the log (the replay of a request |
| 271 | docs/design/write-log.md | The mount counts the pending requests | `crates/slicefs/src/mount.rs:73` | /// With `log`, the requests that no commit covers are counted: they are |
| 272 | docs/design/write-log.md | verify-phases.sh: the control rename is lost in flush-on-fsync | `scripts/docker-linux-test/verify-phases.sh:177` | ok control-rename-without-sync-lost |
| 273 | docs/design/write-log.md | per-op keeps the rename | `scripts/docker-linux-test/verify-phases.sh:162` | # Control (#98): per-op writes each request into the log file at once, so a |
| 274 | docs/design/write-log.md | With no `--local-dir` the journal folder is local/ in the store directory | `crates/slicefs/src/app.rs:142` | Location::Dir(dir) => dir.join("local"), |
| 275 | docs/design/write-log.md | With `--local-dir` DIR the journal folder is a folder of the store in DIR | `crates/slicefs/src/app.rs:157` | Some(local) => location::store_home_in(at, &self.home_key(at), local), |
| 276 | docs/design/write-log.md | DIR itself when DIR is the local/ of the store directory, else a folder of the store in DIR | `crates/slicefs/src/location.rs:116` | _ => local.join(digest_name(key)), |
| 277 | docs/design/write-log.md | One DIR can hold the folders of many stores | `crates/slicefs-cli/src/cli.rs:96` | /// One directory can serve many stores: each store gets a folder of its |
| 278 | docs/design/write-log.md | A write more than 64 MiB after the end streams the gap as zeros | `crates/slicefs/src/filesystem.rs:3471` | // A jump past the reorder window is a sparse write, not |
| 279 | docs/design/write-log.md | A write to a file with stored content when the stream is empty switches | `crates/slicefs/src/filesystem.rs:3453` | let fresh = if next > 0 |
| 280 | docs/design/write-log.md | A write over a write that waits switches | `crates/slicefs/src/filesystem.rs:3466` | let overlaps_pending = pending.range(..end).next_back() |
| 281 | docs/design/write-log.md | The lease proves a writer dead only with the boot id, the device and the inode of its lock file | `crates/storage-engine/src/branch_log.rs:8` | //!   knows that no live process of this kernel uses that file. With the boot id, |
| 282 | docs/design/write-log.md | `--force-takeover` takes the branch with no wait | `crates/storage-engine/src/branch_log.rs:144` | /// Takes the branch with no wait. The old writer gets `LeaseLost`, and |
| 283 | docs/design/write-log.md | The daemon check reads /proc/<pid>/stat | `crates/slicefs-cli/examples/crash_load/refs.rs:718` | match std::fs::read_to_string(format!("/proc/{pid}/stat")) { |
| 284 | docs/design/write-log.md | The read-only mount picks one tag or pin by the round seed | `scripts/docker-linux-test/crash.sh:422` | id=${ros[$((16#${RSEED:0:8} % ${#ros[@]}))]} |
| 285 | docs/design/write-log.md | no-wal keeps no request record | `crates/metadata/src/wal/journal.rs:88` | return Lsn(0); |
| 286 | docs/design/write-log.md | periodic also syncs on its timer | `crates/metadata/src/wal/periodic.rs:54` | if let Err(e) = log.flush_and_sync() { |

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/design/write-log.md | rewritten | yes | ok |

## Self-Check: PASSED

- `docs/design/write-log.md` and this SUMMARY exist.
- Commits `eff26a42`, `1cea4fab`, `7bccfd3b` and `5b3c8220` are ancestors of HEAD.
- `summary`, `facts`, `pages`, `same-facts` and `inbound` exit 0.
