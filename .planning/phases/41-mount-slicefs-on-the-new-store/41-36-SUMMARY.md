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

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/refs-overview.md | new | yes | ok |
| README.md | paragraph | yes | ok |
