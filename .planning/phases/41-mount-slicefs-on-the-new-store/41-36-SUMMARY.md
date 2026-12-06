---
phase: 41-mount-slicefs-on-the-new-store
plan: 36
subsystem: docs
tags: [docs, refs, af:plain, INT-05]
status: in-progress
---

# Phase 41 Plan 36: Docs for the ref model

## Fact check

| id | page | claim | source | token |
|---|---|---|---|---|
| 1 | docs/user/refs-overview.md | SliceFS names are engine names; a branch is an engine branch and a tag is an engine tag | crates/metadata/src/names.rs:3 | `A SliceFS branch is an engine branch` |
| 2 | docs/user/refs-overview.md | the space `branch/` has the directory name branch | crates/storage/src/shared.rs:132 | `Space::Branch => "branch"` |
| 3 | docs/user/refs-overview.md | the space `name/` has the directory name name | crates/storage/src/shared.rs:129 | `Space::Name => "name"` |
| 4 | docs/user/refs-overview.md | the space `lease/` has the directory name lease | crates/storage/src/shared.rs:130 | `Space::Lease => "lease"` |
| 5 | docs/user/refs-overview.md | a branch record holds the lease of the writer | crates/storage-engine/src/record.rs:69 | `pub lease: Option<Lease>,` |
| 6 | docs/user/refs-overview.md | a branch record holds the head commit | crates/storage-engine/src/record.rs:70 | `pub head: Option<Commit>,` |
| 7 | docs/user/refs-overview.md | a tag is made once (create-once) | crates/storage-engine/src/store.rs:347 | `pub(crate) fn create_tag` |
| 8 | docs/user/refs-overview.md | a pin is a tag with the name pin/uuid and an end time | crates/metadata/src/names.rs:1043 | `let engine_name = format!("pin/{}", props.id);` |
| 9 | docs/user/refs-overview.md | a temp branch is a branch with the name tmp/uuid and an end time | crates/metadata/src/names.rs:966 | `let engine_name = format!("tmp/{}", props.id);` |
| 10 | docs/user/refs-overview.md | the prefix `sys/` is for the store itself | crates/metadata/src/names.rs:6 | `is for the store itself` |
| 11 | docs/user/refs-overview.md | a user cannot make a name with pin/, tmp/ or sys/ at the start | crates/metadata/src/names.rs:163 | `pub const RESERVED_PREFIXES: [&str; 3]` |
| 12 | docs/user/refs-overview.md | a mount writes the branch of the host name; there is no default branch; `--branch` names another | crates/slicefs-cli/src/cli.rs:48 | `Default: the host name (made a valid branch name)` |
| 13 | docs/user/refs-overview.md | the global option `--branch` | crates/slicefs-cli/src/cli.rs:51 | `pub branch: Option<String>,` |
| 14 | docs/user/refs-overview.md | renew default is 30 seconds | crates/storage-engine/src/store.rs:94 | `renew: Duration::from_secs(30)` |
| 15 | docs/user/refs-overview.md | expire default is 15 minutes | crates/storage-engine/src/store.rs:93 | `expire: Duration::from_secs(15 * 60)` |
| 16 | docs/user/refs-overview.md | poll default is 2 seconds | crates/storage-engine/src/store.rs:95 | `poll: Duration::from_secs(2)` |
| 17 | docs/user/refs-overview.md | a lease that does not change for expire is of a dead process | crates/storage-engine/src/store.rs:61 | `A lease that does not change for this time is of a dead process` |
| 18 | docs/user/refs-overview.md | poll is the time between two looks of somebody who waits | crates/storage-engine/src/store.rs:66 | `The time between two looks of somebody who waits` |
| 19 | docs/user/refs-overview.md | the mount renews the lease every Tuning::renew | crates/slicefs-cli/src/lease.rs:4 | `renews the lease every `Tuning::renew`` |
| 20 | docs/user/refs-overview.md | the mount uses the default times of the engine | crates/slicefs-cli/src/lease.rs:15 | `a mount takes the` |
| 21 | docs/user/refs-overview.md | text of the busy event | crates/slicefs-cli/src/lease.rs:192 | `is held by a live writer; use --branch to mount another branch, or stop that mount` |
| 22 | docs/user/refs-overview.md | text of the wait event | crates/slicefs-cli/src/lease.rs:198 | `waiting up to {} for it to renew (waited {}); if that process is dead, use --force-takeover` |
| 23 | docs/user/refs-overview.md | text of the lost-lease event | crates/slicefs-cli/src/lease.rs:222 | `lost: another writer took it; new writes fail with EIO; unmount this mount` |
| 24 | docs/user/refs-overview.md | after a lost lease reads of committed data go on and writes fail with EIO | crates/slicefs-cli/src/lease.rs:7 | `reads of committed data go on` |
| 25 | docs/user/refs-overview.md | test of the lost lease | crates/slicefs-cli/tests/lease_tests.rs:214 | `fn a_lost_lease_makes_writes_eio_and_keeps_reads` |
| 26 | docs/user/refs-overview.md | `--force-takeover` takes the branch at once, with no wait | crates/slicefs-cli/src/cli.rs:232 | `Take the branch at once, with no wait` |
| 27 | docs/user/refs-overview.md | the old writer loses the data that no commit has; its next commit fails | crates/slicefs-cli/src/cli.rs:235 | `that no commit has; its next commit fails` |
| 28 | docs/user/refs-overview.md | text printed by `--force-takeover` | crates/slicefs-cli/src/lease.rs:208 | `--force-takeover: taking branch {branch} from writer {holder}; that writer loses the data that no commit has` |
| 29 | docs/user/refs-overview.md | the proof is made of keyed BLAKE3 digests | crates/storage-engine/src/liveness.rs:12 | `The digests are keyed BLAKE3 digests` |
| 30 | docs/user/refs-overview.md | the digests are salted with the store id and the branch name | crates/storage-engine/src/liveness.rs:13 | `salted with the id of the store and the name of the` |
| 31 | docs/user/refs-overview.md | nothing raw (machine id, boot id, device, inode) leaves the process | crates/storage-engine/src/liveness.rs:14 | `Nothing raw (machine id, boot id, device, inode) leaves the process` |
| 32 | docs/user/refs-overview.md | test that the store has no raw host ids | crates/slicefs-cli/tests/lease_tests.rs:691 | `fn the_store_has_no_raw_host_ids` |
| 33 | docs/user/refs-overview.md | row 1 of the takeover table: same kernel and same lock file is dead at once (judge) | crates/storage-engine/src/liveness.rs:235 | `Verdict::SameKernel` |
| 34 | docs/user/refs-overview.md | the lease keeps the proof in kernel_file, kernel and machine | crates/storage-engine/src/liveness.rs:234 | `if old.kernel_file == new.kernel_file` |
| 35 | docs/user/refs-overview.md | test: a dead writer of the same kernel and lock is taken at once | crates/storage-engine/tests/takeover.rs:131 | `fn a_dead_writer_of_the_same_kernel_and_lock_is_taken_at_once` |
| 36 | docs/user/refs-overview.md | test: a remount after a kill needs no machine id | crates/slicefs-cli/tests/lease_tests.rs:564 | `fn a_remount_after_a_kill_needs_no_machine_id` |
| 37 | docs/user/refs-overview.md | test: same-host remount after a kill is fast | crates/slicefs-cli/tests/lease_tests.rs:473 | `fn a_same_host_remount_after_a_kill_is_fast` |
| 38 | docs/user/refs-overview.md | a live writer of the same journal home gives BranchBusy at once; the journal lock is DirHome::lock | crates/storage-engine/src/branch_log.rs:96 | `Err(TryLockError::WouldBlock) => Err(Error::BranchBusy)` |
| 39 | docs/user/refs-overview.md | DirHome::lock takes the flock of the lock file of the journal | crates/storage-engine/src/branch_log.rs:47 | `fn lock(&self, key: &str) -> Result<Locked>` |
| 40 | docs/user/refs-overview.md | test: a live writer is busy at once on the same host | crates/storage-engine/tests/takeover.rs:391 | `fn a_live_writer_is_busy_at_once_on_the_same_host` |
| 41 | docs/user/refs-overview.md | test: a busy branch gives the busy message at once | crates/slicefs-cli/tests/lease_tests.rs:287 | `fn a_busy_branch_gives_the_busy_message_at_once` |
| 42 | docs/user/refs-overview.md | the restart case: the same machine and another kernel is Restarted | crates/storage-engine/src/liveness.rs:238 | `Verdict::Restarted` |
| 43 | docs/user/refs-overview.md | proven_dead watches the record for renew plus poll | crates/storage-engine/src/writer.rs:1562 | `let most = store.t.renew + store.t.poll;` |
| 44 | docs/user/refs-overview.md | a record that does not change in the watch is dead | crates/storage-engine/src/writer.rs:1570 | `Some((_, v)) if v == *i.version =>` |
| 45 | docs/user/refs-overview.md | a record that changes in the watch is Live (busy, never a takeover) | crates/storage-engine/src/writer.rs:1574 | `_ => out[n] = Proven::Live,` |
| 46 | docs/user/refs-overview.md | the open returns BranchBusy for a Live lease | crates/storage-engine/src/writer.rs:521 | `Proven::Live => return Err(Error::BranchBusy),` |
| 47 | docs/user/refs-overview.md | test: a restart waits one renew then takes over | crates/storage-engine/tests/takeover.rs:214 | `fn a_restart_waits_one_renew_then_takes_over` |
| 48 | docs/user/refs-overview.md | test: a restart with a configured machine id is taken after one renew | crates/slicefs-cli/tests/lease_tests.rs:580 | `fn a_restart_with_a_configured_machine_id_is_taken_after_one_renew` |
| 49 | docs/user/refs-overview.md | test: a live clone with the same machine id is not evicted | crates/storage-engine/tests/takeover.rs:232 | `fn a_live_clone_with_the_same_machine_id_is_not_evicted` |
| 50 | docs/user/refs-overview.md | a copy of the journal folder has another lock file and gets no row 1 | crates/storage-engine/tests/takeover.rs:491 | `it never counts as the same kernel and file` |
| 51 | docs/user/refs-overview.md | test: a copied journal folder waits for expire | crates/storage-engine/tests/takeover.rs:493 | `fn a_copied_journal_folder_waits_for_expire` |
| 52 | docs/user/refs-overview.md | test: a copied store does not take over at once | crates/slicefs-cli/tests/lease_tests.rs:616 | `fn a_copied_store_does_not_take_over_at_once` |
| 53 | docs/user/refs-overview.md | test: a copied journal of a live writer is busy | crates/storage-engine/tests/takeover.rs:180 | `fn a_copied_journal_of_a_live_writer_is_busy` |
| 54 | docs/user/refs-overview.md | with no proof the open waits for expire in take_branch; no wait if the record changes | crates/storage-engine/src/writer.rs:522 | `No proof: a writer that does not renew for `expire` is dead.` |
| 55 | docs/user/refs-overview.md | test: another machine waits for expire | crates/storage-engine/tests/takeover.rs:170 | `fn another_machine_waits_for_expire` |
| 56 | docs/user/refs-overview.md | test: a missing boot id waits for expire | crates/storage-engine/tests/takeover.rs:157 | `fn a_missing_boot_id_waits_for_expire` |
| 57 | docs/user/refs-overview.md | test: a machine id on one side only waits for expire | crates/storage-engine/tests/takeover.rs:275 | `fn a_machine_id_on_one_side_only_waits_for_expire` |
| 58 | docs/user/refs-overview.md | test: no store id waits for expire | crates/storage-engine/tests/takeover.rs:290 | `fn no_store_id_waits_for_expire` |
| 59 | docs/user/refs-overview.md | test: a stopped writer stays busy, also after expire | crates/slicefs-cli/tests/lease_tests.rs:646 | `fn a_stopped_writer_stays_busy` |
| 60 | docs/user/refs-overview.md | the machine id sources on Linux | crates/storage-engine/src/liveness.rs:58 | `Path::new("/etc/machine-id"), Path::new("/var/lib/dbus/machine-id")` |
| 61 | docs/user/refs-overview.md | the machine id on macOS is the platform UUID | crates/storage-engine/src/liveness.rs:262 | `The IOPlatformUUID, as `gethostuuid` gives it.` |
| 62 | docs/user/refs-overview.md | the global option `--machine-id-file` | crates/slicefs-cli/src/cli.rs:69 | `pub machine_id_file: Option<std::path::PathBuf>,` |
| 63 | docs/user/refs-overview.md | the variable `SLICEFS_MACHINE_ID_FILE` gives the same when the option is not there | crates/slicefs-cli/src/cli.rs:67 | `gives the same when this option is not there` |
| 64 | docs/user/refs-overview.md | the option wins over the variable | crates/slicefs-cli/src/host.rs:68 | `option.map(Path::to_path_buf).or_else` |
| 65 | docs/user/refs-overview.md | the system id wins over the file | crates/slicefs-cli/src/lease.rs:158 | `Ok(if system.has_machine() { system }` |
| 66 | docs/user/refs-overview.md | the file holds 32 hex digits | crates/slicefs-cli/src/lease.rs:157 | `does not hold 32 hex digits` |
| 67 | docs/user/refs-overview.md | the file must be outside the store and the journal folder | crates/slicefs-cli/src/lease.rs:152 | `is inside the store or its journal folder` |
| 68 | docs/user/refs-overview.md | without a machine id on both sides the case is Unknown (wait for expire) | crates/storage-engine/src/liveness.rs:238 | `(Some(a), Some(b)) if a == b && old.kernel != new.kernel` |
| 69 | docs/user/refs-overview.md | the journal lock is a flock; flock over NFS or SMB is not reliable (help of `--local-dir`) | crates/slicefs-cli/src/cli.rs:56 | `flock, and a flock over NFS or SMB is not reliable.` |
| 70 | docs/user/refs-overview.md | the global option `--local-dir` | crates/slicefs-cli/src/cli.rs:59 | `pub local_dir: Option<std::path::PathBuf>,` |
| 71 | docs/user/refs-overview.md | root keep uses end_dead (the same rule as the open) | crates/slicefs-cli/src/roots.rs:321 | `if !refs.end_dead(&[&temp])?[0] {` |
| 72 | docs/user/refs-overview.md | root delete uses end_dead | crates/slicefs-cli/src/roots.rs:347 | `if !refs.end_dead(&[&info])?[0] {` |
| 73 | docs/user/refs-overview.md | the expiry pass uses end_dead | crates/slicefs-cli/src/expiry.rs:90 | `let free = match refs.end_dead(&ended)` |
| 74 | docs/user/refs-overview.md | end_dead takes the journal lock for each branch and ends the dead leases | crates/storage-engine/src/branch_log.rs:320 | `pub fn end_dead_leases` |
| 75 | docs/user/refs-overview.md | the open ends a lease only when proven_dead says Dead | crates/storage-engine/src/writer.rs:1591 | `if !matches!(p, Proven::Dead(_)) {` |
| 76 | docs/user/refs-overview.md | any other lease counts as live; with no journal home a lease counts as live | crates/metadata/src/names.rs:907 | `a lease counts as live: true only when there is none` |
| 77 | docs/user/refs-overview.md | test: root keep takes a killed temp mount | crates/slicefs-cli/tests/temp_branch_tests.rs:562 | `fn root_keep_takes_a_killed_temp_mount` |
| 78 | docs/user/refs-overview.md | test: root delete takes a killed temp mount | crates/slicefs-cli/tests/temp_branch_tests.rs:582 | `fn root_delete_takes_a_killed_temp_mount` |
| 79 | docs/user/refs-overview.md | test: a crashed temp mount is removed by the expiry sweep | crates/slicefs-cli/tests/temp_branch_tests.rs:508 | `fn a_crashed_temp_mount_is_removed_by_the_expiry_sweep` |
| 80 | docs/user/refs-overview.md | root list reads the record; a dead lease shows as a writer | crates/metadata/src/names.rs:894 | `dead writer shows until an open or the collector ends its lease` |
| 81 | docs/user/refs-overview.md | text of the refusal for a lease with no proof | crates/metadata/src/names.rs:707 | `is held by a writer (a mount): unmount it first` |
| 82 | docs/user/refs-overview.md | the collector ends a lease after it did not change for expire | crates/storage-engine/src/store.rs:319 | `or the collector ends it` |
| 83 | docs/user/refs-overview.md | test: a dead writer lease is expired by the collector | crates/slicefs-cli/tests/collector_tests.rs:494 | `fn a_dead_writer_lease_is_expired` |
| 84 | docs/user/refs-overview.md | a reader hold keeps the commit while the reader lives, also when the tag is deleted | crates/storage-engine/src/reader.rs:47 | `the collector keeps the` |
| 85 | docs/user/refs-overview.md | the hold is a lease record in the space Lease | crates/storage-engine/src/reader.rs:100 | `let mut version = swap_sure(values, Space::Lease, &key, None, &lease.to_bytes())?;` |
| 86 | docs/user/refs-overview.md | RefMap holds a commit for each command that reads it | crates/metadata/src/names.rs:933 | `fn hold(&self, info: &RefInfo) -> Result<Reader, RefError>` |
| 87 | docs/user/refs-overview.md | a tag mount renews its hold in a thread | crates/slicefs-cli/src/lease.rs:262 | `pub fn start_hold` |
| 88 | docs/user/refs-overview.md | text of a lost hold | crates/slicefs-cli/src/lease.rs:231 | `the hold on {name} is lost: reads of data that the collector freed fail with an error; unmount this mount` |
| 89 | docs/user/refs-overview.md | a lost hold reads as an I/O error and never as wrong data | crates/chunk-store/tests/front_parity.rs:636 | `fn a_lost_hold_reads_as_io_not_corrupt` |
| 90 | docs/user/refs-overview.md | test: a reader mount renews its hold | crates/slicefs-cli/tests/mount_roots_tests.rs:290 | `fn a_reader_mount_renews_its_hold` |
| 91 | docs/user/refs-overview.md | the journal folder is the folder of `--local-dir`; default local in the store folder | crates/slicefs-cli/src/cli.rs:54 | `Default: `local` in the store directory` |
| 92 | docs/user/refs-overview.md | the journal is a directory named key.journal | crates/storage-engine/src/branch_log.rs:82 | `format!("{}.journal", key_of(branch)?)` |
| 93 | docs/user/refs-overview.md | the lock file is named key.lock | crates/storage-engine/src/branch_log.rs:89 | `File::create(self.dir.join(format!("{key}.lock")))` |
| 94 | docs/user/refs-overview.md | the default `--wal-strategy` is per-op: each request is written to the log at once | crates/slicefs-cli/src/cli.rs:123 | `per-op (default): each completed request is written to the log file` |
| 95 | docs/user/refs-overview.md | fsync or a commit makes a request survive a power loss | crates/slicefs-cli/src/cli.rs:124 | `fsync, fsyncdir or a` |
| 96 | docs/user/refs-overview.md | the global option `--wal-strategy` of mount | crates/slicefs-cli/src/cli.rs:136 | `wal_strategy: Option<String>,` |
| 97 | docs/user/refs-overview.md | a commit records the journal and the position that it covers | crates/storage-engine/src/record.rs:33 | `pub cover: Option<(u128, u64)>,` |
| 98 | docs/user/refs-overview.md | the next mount replays the requests that no commit covers | crates/slicefs-cli/src/mount.rs:293 | `fn recover_pending(` |
| 99 | docs/user/refs-overview.md | a journal that another machine superseded is set aside | crates/storage-engine/src/branch_log.rs:13 | `the journal is set aside, and [`BranchLog::set_aside`] says where.` |
| 100 | docs/user/refs-overview.md | when the disk is lost the branch is at its last commit | crates/storage-engine/src/branch_log.rs:4 | `the branch is at its last commit (D2)` |
| 101 | docs/user/refs-overview.md | a live tag keeps its commit | crates/storage-engine/src/collect.rs:726 | `Some((Tag::Live(c), _)) => Some(c),` |
| 102 | docs/user/refs-overview.md | a pin is a tag, so a pin keeps its commit | crates/metadata/src/names.rs:774 | `(false, n) if n.starts_with("pin/") => Some(RefKind::Pin),` |
| 103 | docs/user/refs-overview.md | a branch keeps its head commit | crates/storage-engine/src/collect.rs:730 | `Some((Some(b), _)) => b.head,` |
| 104 | docs/user/refs-overview.md | a lease keeps the commits it holds | crates/storage-engine/src/collect.rs:697 | `for c in &f.lease.holds {` |
| 105 | docs/user/refs-overview.md | a lease keeps the packs it saves | crates/storage-engine/src/collect.rs:706 | `saved.extend(f.lease.saved.iter().copied());` |
| 106 | docs/user/refs-overview.md | a tag that is being published keeps its commit | crates/storage-engine/src/collect.rs:694 | `if let Some((_, c)) = &f.lease.committing {` |
| 107 | docs/user/refs-overview.md | a writer that makes a branch from an older commit holds it | crates/metadata/src/names.rs:973 | `A hold of `from` keeps the packs of the commit until the new` |
| 108 | docs/user/refs-overview.md | commit parents are weak links; the collector does not follow them | crates/metadata/src/refs.rs:109 | `The parents are weak links: they are not returned,` |
| 109 | docs/user/refs-overview.md | root log prints the text for a parent that the collector removed | crates/slicefs-cli/src/roots.rs:47 | `pub(crate) const GONE_LINE: &str = "older commits were removed by the collector";` |
| 110 | docs/user/refs-overview.md | a tombstone has 24 bytes | crates/storage-engine/src/record.rs:18 | `pub const TOMBSTONE: u64 = 24;` |
| 111 | docs/user/refs-overview.md | a tombstone is skipped as a root (it keeps no data) | crates/storage-engine/src/collect.rs:721 | `if len <= TOMBSTONE {` |
| 112 | docs/user/refs-overview.md | the collector removes a tombstone when the grace time has passed and each writer has ended | crates/storage-engine/src/collect.rs:583 | `if now.saturating_sub(t.since) >= grace && self.all_ended(&t.writers)? {` |
| 113 | docs/user/refs-overview.md | each writer that lived when the collector first saw the tombstone must have ended | crates/storage-engine/src/record.rs:105 | `The writers that lived when a collector first saw it.` |
| 114 | docs/user/refs-overview.md | the time counts on the clock of one collector process; another process starts again | crates/storage-engine/src/collect.rs:558 | `Another process counted: this one starts again` |
| 115 | docs/user/refs-overview.md | the tombstone grace default is 24 hours | crates/storage-engine/src/collect.rs:48 | `tombstone_grace: Duration::from_secs(24 * 60 * 60),` |
| 116 | docs/user/refs-overview.md | the collector handles tombstones of branch names and of tag names | crates/storage-engine/src/collect.rs:536 | `for (n, space) in [(0u8, Space::Name), (1, Space::Branch)] {` |
| 117 | docs/user/refs-overview.md | the option `--name-grace` of gc | crates/slicefs-cli/src/cli.rs:323 | `name_grace: u64,` |
| 118 | docs/user/refs-overview.md | the option `--for` of gc | crates/slicefs-cli/src/cli.rs:326 | `long = "for"` |
| 119 | docs/user/refs-overview.md | the gc default name grace is 24 hours on the clock of this process | crates/slicefs-cli/src/cli.rs:321 | `the clock of this process (default 24 h)` |
| 120 | docs/user/refs-overview.md | the mount thread uses the default collector options | crates/slicefs-cli/src/mount.rs:1051 | `storage_engine::CollectOptions::default()` |
| 121 | docs/user/refs-overview.md | slicefs gc runs rounds until a round does nothing | crates/slicefs-cli/src/collector.rs:79 | `Runs rounds until one does nothing` |
| 122 | docs/user/refs-overview.md | slicefs gc takes no store lock | crates/slicefs-cli/src/cli.rs:308 | `command takes no lock: it is safe beside mounts` |
| 123 | docs/user/refs-overview.md | the mount thread runs a round every `--gc-interval` seconds | crates/slicefs-cli/src/cli.rs:152 | `Run the engine collector in a thread of the mount every SECS` |
| 124 | docs/user/refs-overview.md | the default of `--gc-interval` is 0 (off) | crates/slicefs-cli/src/cli.rs:116 | `default_value_t = 0)]` |
| 125 | docs/user/refs-overview.md | only a mount that writes runs the thread | crates/slicefs-cli/src/cli.rs:154 | `Only a mount that` |
| 126 | docs/user/refs-overview.md | the option `--gc-interval` | crates/slicefs-cli/src/cli.rs:157 | `gc_interval: u64,` |
| 127 | docs/user/refs-overview.md | the hold keeps the commit also when the tag is deleted (reader doc) | crates/storage-engine/src/reader.rs:48 | `also when the tag is deleted` |
| 128 | README.md | a branch is an engine branch and a tag is an engine tag | crates/metadata/src/names.rs:3 | `A SliceFS branch is an engine branch` |
| 129 | README.md | a pin is a tag with an end time (expires) | crates/metadata/src/names.rs:489 | `pub fn expires_at(&self) -> Option<u64>` |
| 130 | README.md | slicefs root and slicefs pin work on branches, tags and pins | crates/slicefs-cli/src/cli.rs:382 | `Branches, tags and pins of a store.` |
| 131 | README.md | slicefs mount --root mounts a branch writable and a tag or a pin read-only | crates/slicefs-cli/src/cli.rs:216 | `a branch mounts writable, a tag or a pin` |
| 132 | README.md | a commit names its tree root | crates/metadata/src/commit.rs:4 | `A commit names its tree root` |
| 133 | README.md | refs and leases decide what the collector keeps | crates/storage-engine/src/collect.rs:697 | `for c in &f.lease.holds {` |
| 134 | docs/design/refs.md | store format 10 | crates/slicefs-cli/src/header.rs:51 | `pub const FORMAT_NUMBER: u32 = 10;` |
| 135 | docs/design/refs.md | code map: names and properties of refs are in crates/metadata/src/names.rs | crates/metadata/src/names.rs:1 | `//! SliceFS refs on engine names.` |
| 136 | docs/design/refs.md | code map: the commit object is in crates/metadata/src/commit.rs | crates/metadata/src/commit.rs:1 | `//! The commit object: one immutable, content-addressed record per commit` |
| 137 | docs/design/refs.md | code map: the records are in crates/storage-engine/src/record.rs | crates/storage-engine/src/record.rs:1 | `//! The small values of the protocol, and their bytes.` |
| 138 | docs/design/refs.md | code map: operations on names are in crates/storage-engine/src/store.rs | crates/storage-engine/src/store.rs:364 | `pub fn delete_tag` |
| 139 | docs/design/refs.md | code map: operations on names are in crates/storage-engine/src/writer.rs | crates/storage-engine/src/writer.rs:387 | `pub fn open_branch_new` |
| 140 | docs/design/refs.md | code map: removal of tombstones is in crates/storage-engine/src/collect.rs | crates/storage-engine/src/collect.rs:526 | `fn tombstones(&mut self)` |
| 141 | docs/design/refs.md | code map: spaces, keys and the Values trait are in crates/storage/src/shared.rs | crates/storage/src/shared.rs:143 | `pub trait Values: Send + Sync {` |
| 142 | docs/design/refs.md | code map: values on a local disk are in crates/storage/src/shared_dir.rs | crates/storage/src/shared_dir.rs:1 | `//! A shared store in a directory of a local disk.` |
| 143 | docs/design/refs.md | code map: values on S3 are in crates/storage-s3/src/lib.rs | crates/storage-s3/src/lib.rs:534 | `fn swap_value(&self, key: &str, expected: Option<&Version>, new: &[u8]) -> Result<Version>` |
| 144 | docs/design/refs.md | code map: values on S3 are in crates/storage-s3/src/shared.rs | crates/storage-s3/src/shared.rs:167 | `impl Values for S3Store {` |
| 145 | docs/design/refs.md | a SliceFS branch is an engine branch and a tag is an engine tag; the engine keeps the names | crates/metadata/src/names.rs:7 | `The engine keeps the names, so a` |
| 146 | docs/design/refs.md | kind_of: a branch in the branch space | crates/metadata/src/names.rs:773 | `(true, _) => Some(RefKind::Branch),` |
| 147 | docs/design/refs.md | kind_of: a name with tmp/ in the branch space is a temp branch | crates/metadata/src/names.rs:772 | `(true, n) if n.starts_with("tmp/") => Some(RefKind::Temp),` |
| 148 | docs/design/refs.md | kind_of: a name with pin/ in the tag space is a pin | crates/metadata/src/names.rs:774 | `(false, n) if n.starts_with("pin/") => Some(RefKind::Pin),` |
| 149 | docs/design/refs.md | kind_of: a tag in the tag space | crates/metadata/src/names.rs:775 | `(false, _) => Some(RefKind::Tag),` |
| 150 | docs/design/refs.md | kind_of: a name with sys/ is no ref | crates/metadata/src/names.rs:771 | `(_, n) if n.starts_with("sys/") => None,` |
| 151 | docs/design/refs.md | the format tag is sys/format | crates/slicefs-cli/src/header.rs:45 | `pub const FORMAT_TAG: &str = "sys/format";` |
| 152 | docs/design/refs.md | the marker of a rehash is sys/rehash-done | crates/slicefs-cli/src/header.rs:49 | `pub const REHASH_DONE_TAG: &str = "sys/rehash-done";` |
| 153 | docs/design/refs.md | a pin has the engine name pin/uuid | crates/metadata/src/names.rs:1043 | `let engine_name = format!("pin/{}", props.id);` |
| 154 | docs/design/refs.md | a temp branch has the engine name tmp/uuid | crates/metadata/src/names.rs:966 | `let engine_name = format!("tmp/{}", props.id);` |
| 155 | docs/design/refs.md | engine_name_of gives the name, else the text of the ID | crates/metadata/src/names.rs:1215 | `props.name.clone().unwrap_or_else(` |
| 156 | docs/design/refs.md | check_user_name refuses the reserved prefixes | crates/metadata/src/names.rs:170 | `if RESERVED_PREFIXES.iter().any(` |
| 157 | docs/design/refs.md | the properties are written once in the note of the commit (Props) | crates/metadata/src/names.rs:11 | `The properties of a ref are written once, when the ref is made, in the` |
| 158 | docs/design/refs.md | a writer copies the note of its head into each new commit | crates/metadata/src/names.rs:14 | `A writer of a branch copies the note of its head` |
| 159 | docs/design/refs.md | note layout: version byte NOTE_VERSION | crates/metadata/src/names.rs:250 | `pub const NOTE_VERSION: u8 = 1;` |
| 160 | docs/design/refs.md | note layout table | crates/metadata/src/names.rs:31 | `(bit 0: name, bit 1: expires, bit 2: parent; other bits must be 0)` |
| 161 | docs/design/refs.md | note layout: integers are little endian | crates/metadata/src/names.rs:24 | `//! Integers are little endian.` |
| 162 | docs/design/refs.md | note layout: at most MAX_PROPS properties | crates/metadata/src/names.rs:244 | `pub const MAX_PROPS: usize = 64;` |
| 163 | docs/design/refs.md | note layout: the property rows | crates/metadata/src/names.rs:37 | `key length (1), key, value length (2), value; keys in ascending order` |
| 164 | docs/design/refs.md | a note whose kind differs from the name is damaged (fallback) | crates/metadata/src/names.rs:836 | `let why = format!("its note says {}, its name says {}", p.kind.name(), kind.name());` |
| 165 | docs/design/refs.md | a damaged ref has the ID of its name or NIL and no other property | crates/metadata/src/names.rs:472 | `A damaged ref is listed, with` |
| 166 | docs/design/refs.md | there are five spaces: name, lease, gc, branch, moved | crates/storage/src/shared.rs:112 | `pub enum Space {` |
| 167 | docs/design/refs.md | the Space directory names | crates/storage/src/shared.rs:133 | `Space::Moved => "moved",` |
| 168 | docs/design/refs.md | a value has a version, and a swap works only with the version that the value has now | crates/storage/src/shared.rs:146 | `/// Writes `new` when the version is `expected` (`None`: there is no value)` |
| 169 | docs/design/refs.md | a tag key is the encoded name | crates/storage-engine/src/store.rs:296 | `match self.get_tag(&key_of(name)?)? {` |
| 170 | docs/design/refs.md | the key of a lease is the ID of a writer | crates/storage-engine/src/writer.rs:417 | `&id.to_string(),` |
| 171 | docs/design/refs.md | a branch writer puts a marker with its branch key in lease/ | crates/storage-engine/src/writer.rs:410 | `branch: Some(key.clone()),` |
| 172 | docs/design/refs.md | the state of the collector has the key state | crates/storage-engine/src/store.rs:17 | `pub const GC_KEY: &str = "state";` |
| 173 | docs/design/refs.md | moved/ is keyed by the encoded pack name | crates/storage-engine/src/store.rs:232 | `match self.get(Space::Moved, &encode(&pack.to_string()))? {` |
| 174 | docs/design/refs.md | a value is at most 16 MiB | crates/storage/src/lib.rs:43 | `pub const MAX_ROOT: usize = 16 << 20;` |
| 175 | docs/design/refs.md | a key is at most 240 bytes | crates/storage/src/shared.rs:139 | `pub const MAX_KEY: usize = 240;` |
| 176 | docs/design/refs.md | encode keeps a-z, 0-9, _ and - | crates/storage/src/shared.rs:181 | `=> out.push(b as char),` |
| 177 | docs/design/refs.md | encode keeps a dot except in the first place | crates/storage/src/shared.rs:182 | `b'.' if i > 0 => out.push('.'),` |
| 178 | docs/design/refs.md | encode writes every other byte as %xx in lower case | crates/storage/src/shared.rs:183 | `_ => out.push_str(&format!("%{b:02x}")),` |
| 179 | docs/design/refs.md | a key never differs only by case; a prefix of the text is a prefix of the key | crates/storage/src/shared.rs:175 | `No two texts have one key, also where the case of` |
| 180 | docs/design/refs.md | example encode of B/x.1 | crates/storage/src/shared.rs:306 | `assert_eq!(encode("B/x.1"), "%42%2fx.1");` |
| 181 | docs/design/refs.md | example: the key of a prefix is a prefix of the key | crates/storage/src/shared.rs:307 | `assert!(encode("ab/cd").starts_with(&encode("ab/")));` |
| 182 | docs/design/refs.md | decode refuses every key that encode does not give | crates/storage/src/shared.rs:205 | `(encode(&text) == key).then_some(text)` |
| 183 | docs/design/refs.md | the unit test named keys | crates/storage/src/shared.rs:300 | `fn keys() {` |
| 184 | docs/design/refs.md | key_of: 1 to 240 bytes after the encoding | crates/storage-engine/src/store.rs:459 | `"a name has 1 to 240 bytes; other characters than a-z 0-9 . _ - count as 3",` |
| 185 | docs/design/refs.md | local layout: folders of values and the version before each value | crates/storage/src/shared_dir.rs:6 | `//! name/ branch/ lease/ gc/ moved/` |
| 186 | docs/design/refs.md | local layout: temp folder | crates/storage/src/shared_dir.rs:8 | `//! temp/                       values that are being written` |
| 187 | docs/design/refs.md | local layout: lock files | crates/storage/src/shared_dir.rs:9 | `//! lock-pack lock-name ...     held by one change at a time` |
| 188 | docs/design/refs.md | the version is 24 bytes before the value | crates/storage/src/shared_dir.rs:40 | `const VERSION: usize = 24;` |
| 189 | docs/design/refs.md | the lock file of a space is lock-space | crates/storage/src/shared_dir.rs:111 | `let f = File::create(self.dir.join(format!("lock-{name}")))?;` |
| 190 | docs/design/refs.md | swap step 1: take the lock of the space | crates/storage/src/shared_dir.rs:208 | `let _lock = self.lock(space.dir()).map_err(io_err(op))?;` |
| 191 | docs/design/refs.md | swap step 2: compare the version; a different version is CasConflict | crates/storage/src/shared_dir.rs:210 | `if now.as_ref() != expected {` |
| 192 | docs/design/refs.md | swap step 3: new random version, temp file temp/space | crates/storage/src/shared_dir.rs:215 | `let temp = self.dir.join("temp").join(space.dir());` |
| 193 | docs/design/refs.md | swap step 3: write the version and the value and sync (fsync) | crates/storage/src/shared_dir.rs:220 | `self.synced(&file)` |
| 194 | docs/design/refs.md | the sync is sync_all (fsync) | crates/storage/src/shared_dir.rs:68 | `Self::with_sync(dir, File::sync_all)` |
| 195 | docs/design/refs.md | swap step 4: rename and sync the folder | crates/storage/src/shared_dir.rs:224 | `fs::rename(&temp, self.value(space, key))` |
| 196 | docs/design/refs.md | a failure after the rename is Ambiguous | crates/storage/src/shared_dir.rs:226 | `StoreError::with(ErrorKind::Ambiguous, op, e)` |
| 197 | docs/design/refs.md | swap_sure reads again after an unclear answer | crates/storage/src/shared.rs:234 | `/// A swap whose result is certain: after an unclear answer it reads, and when` |
| 198 | docs/design/refs.md | a read (get) takes no lock | crates/storage/src/shared_dir.rs:351 | `let file = match File::open(self.value(space, key)) {` |
| 199 | docs/design/refs.md | a list takes the lock so no swap renames a file during the list | crates/storage/src/shared_dir.rs:414 | `// No swap renames a file while the directory is read.` |
| 200 | docs/design/refs.md | remove takes the lock and deletes the file | crates/storage/src/shared_dir.rs:384 | `match fs::remove_file(self.value(space, key)) {` |
| 201 | docs/design/refs.md | remove_if compares the version and deletes only when it is the same | crates/storage/src/shared_dir.rs:396 | `Some((_, v)) if v != *version => Err(StoreError::new(ErrorKind::CasConflict, op)),` |
| 202 | docs/design/refs.md | S3: a value is one object with the key prefix/space/key | crates/storage-s3/src/shared.rs:24 | `format!("{}/{}/{key}", self.prefix, space.dir())` |
| 203 | docs/design/refs.md | S3: the mark is 24 bytes before the value | crates/storage-s3/src/lib.rs:51 | `const MARK: usize = 24;` |
| 204 | docs/design/refs.md | S3: the mark makes the ETag new for each write | crates/storage-s3/src/lib.rs:542 | `An ETag comes from the bytes. The mark makes it new for each write.` |
| 205 | docs/design/refs.md | S3: the version is the ETag | crates/storage-s3/src/lib.rs:554 | `Ok(Version(tag.into_bytes()))` |
| 206 | docs/design/refs.md | S3: create is a PUT with If-None-Match: * | crates/storage-s3/src/lib.rs:548 | `None => put.if_none_match("*"),` |
| 207 | docs/design/refs.md | S3: swap is a PUT with If-Match | crates/storage-s3/src/lib.rs:549 | `Some(tag) => put.if_match(tag),` |
| 208 | docs/design/refs.md | S3: a delete with a version is a DELETE with If-Match | crates/storage-s3/src/shared.rs:202 | `let sent = self.rt.block_on(delete.if_match(&tag).send());` |
| 209 | docs/design/refs.md | S3: the delete is tried again without quotes | crates/storage-s3/src/shared.rs:211 | `tag = tag.trim_matches('"').to_string();` |
| 210 | docs/design/refs.md | S3: Unsupported when the server cannot do a conditional delete | crates/storage-s3/src/shared.rs:220 | `Some(now) if now == *version => ErrorKind::Unsupported,` |
| 211 | docs/design/refs.md | S3: a plain delete has no condition | crates/storage-s3/src/shared.rs:187 | `self.delete("remove", &[self.value(space, key)])` |
| 212 | docs/design/refs.md | S3: a list uses start-after | crates/storage-s3/src/shared.rs:38 | `let list = list.set_start_after(after.map(str::to_string));` |
| 213 | docs/design/refs.md | S3: after an unclear answer the client looks for its own mark | crates/storage-s3/src/lib.rs:558 | `Some((v, version)) if v.starts_with(&mark) => Found::Mine(version),` |
| 214 | docs/design/refs.md | S3: when the old value is still there the client sends again (Found::Free goes on) | crates/storage-s3/src/lib.rs:273 | `Ok(Found::Free) => {}` |
| 215 | docs/design/refs.md | S3: another writer won gives CasConflict | crates/storage-s3/src/lib.rs:268 | `Ok(Found::Other) if taken == ErrorKind::CasConflict => return Err(error(taken)),` |
| 216 | docs/design/refs.md | magic: Tag live | crates/storage-engine/src/record.rs:9 | `const TAG: &[u8; 8] = b"slfstag1";` |
| 217 | docs/design/refs.md | magic: tombstone | crates/storage-engine/src/record.rs:10 | `const DEAD: &[u8; 8] = b"slfsdead";` |
| 218 | docs/design/refs.md | magic: lease | crates/storage-engine/src/record.rs:11 | `const LEASE: &[u8; 8] = b"slfslse2";` |
| 219 | docs/design/refs.md | magic: branch | crates/storage-engine/src/record.rs:12 | `const BRANCH: &[u8; 8] = b"slfsbrn2";` |
| 220 | docs/design/refs.md | magic: gc | crates/storage-engine/src/record.rs:13 | `const GC: &[u8; 8] = b"slfsgc01";` |
| 221 | docs/design/refs.md | magic: moved | crates/storage-engine/src/record.rs:14 | `const MOVED: &[u8; 8] = b"slfsmov1";` |
| 222 | docs/design/refs.md | a record ends with 16 bytes of a BLAKE3 hash | crates/storage-engine/src/pack.rs:57 | `h.copy_from_slice(&blake3::hash(data).as_bytes()[..16]);` |
| 223 | docs/design/refs.md | a reader refuses a wrong magic or a wrong hash | crates/storage-engine/src/record.rs:224 | `if short_hash(body) != *hash {` |
| 224 | docs/design/refs.md | a tombstone has 24 bytes: slfsdead and a 16-byte mark | crates/storage-engine/src/record.rs:355 | `Tag::Dead(mark) => [&DEAD[..], &mark.to_le_bytes()].concat(),` |
| 225 | docs/design/refs.md | TOMBSTONE is 24 bytes | crates/storage-engine/src/record.rs:18 | `pub const TOMBSTONE: u64 = 24;` |
| 226 | docs/design/refs.md | Tag::Live and Tag::Dead are the two Tag values | crates/storage-engine/src/record.rs:350 | `Tag::Live(c) => {` |
| 227 | docs/design/refs.md | a deleted branch uses the same tombstone (Tag::Dead) | crates/storage-engine/src/store.rs:393 | `let dead = Tag::Dead(mark).to_bytes();` |
| 228 | docs/design/refs.md | a list tells a tombstone by its length | crates/storage-engine/src/store.rs:439 | `// A deleted one has the length of a tombstone.` |
| 229 | docs/design/refs.md | Commit field mark | crates/storage-engine/src/record.rs:23 | `/// Random: no two commits have the same.` |
| 230 | docs/design/refs.md | Commit field number | crates/storage-engine/src/record.rs:25 | `/// The count of the commits of a branch, from 1. 1 for a tag.` |
| 231 | docs/design/refs.md | Commit field root | crates/storage-engine/src/record.rs:27 | `pub root: ObjectId,` |
| 232 | docs/design/refs.md | Commit field kind | crates/storage-engine/src/record.rs:28 | `/// How to read the root, for the walk of the collector.` |
| 233 | docs/design/refs.md | Commit field note | crates/storage-engine/src/record.rs:30 | `/// Bytes of the caller.` |
| 234 | docs/design/refs.md | Commit field cover | crates/storage-engine/src/record.rs:32 | `/// The journal of the writer, and the position that the commit covers.` |
| 235 | docs/design/refs.md | Commit field packs | crates/storage-engine/src/record.rs:34 | `/// The packs that have all objects of the commit. A pack that is gone has` |
| 236 | docs/design/refs.md | Branch field last | crates/storage-engine/src/record.rs:66 | `/// The last writer, also when it closed the branch.` |
| 237 | docs/design/refs.md | Branch field lease | crates/storage-engine/src/record.rs:68 | `/// The writer that has the branch now.` |
| 238 | docs/design/refs.md | Branch field marks | crates/storage-engine/src/record.rs:71 | `/// The marks of the last commits.` |
| 239 | docs/design/refs.md | a branch remembers 16 commits (MARKS) | crates/storage-engine/src/record.rs:16 | `pub const MARKS: usize = 16;` |
| 240 | docs/design/refs.md | Lease field seq | crates/storage-engine/src/record.rs:43 | `/// Each swap raises it.` |
| 241 | docs/design/refs.md | Lease field reader | crates/storage-engine/src/record.rs:45 | `/// A reader writes no pack and has no hits.` |
| 242 | docs/design/refs.md | Lease field saw | crates/storage-engine/src/record.rs:47 | `/// The last round of the collector that the owner saw.` |
| 243 | docs/design/refs.md | Lease field floor | crates/storage-engine/src/record.rs:49 | `/// The first own pack that can have unpublished data.` |
| 244 | docs/design/refs.md | Lease field saved | crates/storage-engine/src/record.rs:51 | `/// The condemned packs that must stay.` |
| 245 | docs/design/refs.md | Lease field holds | crates/storage-engine/src/record.rs:53 | `/// The commits that must stay.` |
| 246 | docs/design/refs.md | Lease field committing | crates/storage-engine/src/record.rs:55 | `/// The tag that is being published, and its key.` |
| 247 | docs/design/refs.md | Lease field branch (only a marker) | crates/storage-engine/src/record.rs:57 | `/// Only a marker: the lease is in the record of this branch.` |
| 248 | docs/design/refs.md | Lease field alive | crates/storage-engine/src/record.rs:59 | `/// What an opener of the branch can use to tell that the writer is dead.` |
| 249 | docs/design/refs.md | the proof has up to three digests (flag 1 or 2) | crates/storage-engine/src/record.rs:192 | `// 0: no proof. 1: `kernel_file` and `kernel`. 2: and `machine`.` |
| 250 | docs/design/refs.md | each digest is 32 bytes | crates/storage-engine/src/record.rs:335 | `fn digest(&mut self) -> Result<[u8; 32]> {` |
| 251 | docs/design/refs.md | make a tag: the lease steps (commit in the lease, tag made, lease forgets it) | crates/storage-engine/src/writer.rs:1263 | `/// The lease steps of a tag: the commit is in the lease, then the tag is` |
| 252 | docs/design/refs.md | make a tag: a swap that expects no value | crates/storage-engine/src/store.rs:349 | `match swap_sure(&*self.values, Space::Name, key, None, &new) {` |
| 253 | docs/design/refs.md | another writer finishes the tag of a dead writer (finish_tag) | crates/storage-engine/src/writer.rs:1627 | `/// Finishes the tag that a dead writer started to publish.` |
| 254 | docs/design/refs.md | make a branch: the swap that makes the branch expects no value | crates/storage-engine/src/writer.rs:486 | `match swap_sure(&*store.values, Space::Branch, key, None, &new.to_bytes()) {` |
| 255 | docs/design/refs.md | make a branch: a name with a record, also a deleted one, gives NameTaken | crates/storage-engine/src/writer.rs:383 | `/// Makes a new branch with no commit and its writer. The name must have no` |
| 256 | docs/design/refs.md | commit: only this swap makes the new root visible | crates/storage-engine/src/writer.rs:1340 | `/// Commits to the branch. Only this makes the new root visible, with one` |
| 257 | docs/design/refs.md | delete a tag swaps in a tombstone | crates/storage-engine/src/store.rs:371 | `match swap_sure(&*self.values, Space::Name, &key, Some(&version), &dead) {` |
| 258 | docs/design/refs.md | delete a branch swaps in a tombstone | crates/storage-engine/src/store.rs:394 | `match swap_sure(&*self.values, Space::Branch, &key, Some(&version), &dead) {` |
| 259 | docs/design/refs.md | delete a branch with a lease gives BranchBusy | crates/storage-engine/src/store.rs:389 | `if b.lease.is_some() {` |
| 260 | docs/design/refs.md | the collector removes a tombstone with remove_if on the version that it read | crates/storage-engine/src/collect.rs:584 | `match self.store.values.remove_if(space, &key, &version) {` |
| 261 | docs/design/refs.md | a create in between wins (CasConflict means it was made again) | crates/storage-engine/src/collect.rs:586 | `// It was made again.` |
| 262 | docs/design/refs.md | a tombstone goes only when the grace time and the ended writers say so | crates/storage-engine/src/collect.rs:583 | `if now.saturating_sub(t.since) >= grace && self.all_ended(&t.writers)? {` |
| 263 | docs/design/refs.md | the grace default is 24 hours | crates/storage-engine/src/collect.rs:48 | `tombstone_grace: Duration::from_secs(24 * 60 * 60),` |
| 264 | docs/design/refs.md | the clock of one collector process | crates/storage-engine/src/collect.rs:558 | `Another process counted: this one starts again` |
| 265 | docs/design/refs.md | the root of each engine commit is one slicefs-commit-v1 object | crates/metadata/src/commit.rs:32 | `pub const COMMIT_PREFIX: &[u8; 18] = b"slicefs-commit-v1\0";` |
| 266 | docs/design/refs.md | commit object layout: version 1 byte | crates/metadata/src/commit.rs:35 | `pub const COMMIT_VERSION: u8 = 1;` |
| 267 | docs/design/refs.md | commit object layout table | crates/metadata/src/commit.rs:20 | `message len` |
| 268 | docs/design/refs.md | the tree is 33 bytes | crates/metadata/src/commit.rs:15 | `KEY_BYTES` |
| 269 | docs/design/refs.md | the tree link is strong, the parents are weak | crates/metadata/src/commit.rs:4 | `//! A commit names its tree root (a strong link: GC keeps the tree alive),` |
| 270 | docs/design/refs.md | the collector does not follow parents | crates/metadata/src/refs.rs:109 | `/// The tree of a commit. The parents are weak links: they are not returned,` |
| 271 | docs/design/refs.md | the commit path writes one parent: the head before it | crates/metadata/src/store.rs:1348 | `parents: head.map(` |
| 272 | docs/design/refs.md | limit: name of a ref 255 bytes | crates/metadata/src/names.rs:141 | `pub const MAX_NAME: usize = 255;` |
| 273 | docs/design/refs.md | limit: a note 8192 bytes | crates/metadata/src/names.rs:253 | `pub const MAX_NOTE: usize = 8192;` |
| 274 | docs/design/refs.md | limit: a property key is 64 bytes | crates/metadata/src/names.rs:246 | `pub const MAX_PROP_KEY: usize = 64;` |
| 275 | docs/design/refs.md | limit: a property value is 1024 bytes | crates/metadata/src/names.rs:248 | `pub const MAX_PROP_VALUE: usize = 1024;` |
| 276 | docs/design/refs.md | limit: the end time option `--ttl` is at most 3650 days | crates/metadata/src/names.rs:643 | `pub const MAX_TTL_SECS: u64 = 3650 * 86_400;` |
| 277 | docs/design/refs.md | limit: a commit message is 64 KiB | crates/metadata/src/commit.rs:38 | `pub const MAX_MESSAGE: usize = 64 * 1024;` |
| 278 | docs/design/refs.md | the option `--ttl` of pin add | crates/slicefs-cli/src/cli.rs:628 | `ttl: Option<String>,` |
| 279 | docs/design/refs.md | RefMap::list keeps every ref in one vector | crates/metadata/src/names.rs:848 | `let mut out = Vec::new();` |
| 280 | docs/design/refs.md | RefMap::list pushes each ref into that vector | crates/metadata/src/names.rs:854 | `out.push(info);` |
| 281 | docs/design/registry.md | a pin is the tag pin/uuid | crates/metadata/src/names.rs:1043 | `let engine_name = format!("pin/{}", props.id);` |
| 282 | docs/design/registry.md | a temp branch is the branch tmp/uuid | crates/metadata/src/names.rs:966 | `let engine_name = format!("tmp/{}", props.id);` |
| 283 | docs/design/registry.md | a branch is an engine branch and a tag is an engine tag | crates/metadata/src/names.rs:3 | `A SliceFS branch is an engine branch` |
| 284 | docs/design/registry.md | the registry is gone: refs are engine names now | crates/metadata/src/names.rs:1 | `//! SliceFS refs on engine names.` |

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/refs-overview.md | new | yes | ok |
| docs/design/refs.md | new | yes | ok |
| docs/design/registry.md | stub | yes | ok |
| README.md | paragraph | yes | ok |
