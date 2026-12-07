---
phase: 41-mount-slicefs-on-the-new-store
fixed_at: 2026-12-07T01:35:29Z
review_path: .planning/phases/41-mount-slicefs-on-the-new-store/41-REVIEW.md
iteration: 1
findings_in_scope: 8
fixed: 8
skipped: 0
status: all_fixed
---

# Phase 41: Code Review Fix Report

**Fixed at:** 2026-12-07T01:35:29Z
**Source review:** .planning/phases/41-mount-slicefs-on-the-new-store/41-REVIEW.md
**Iteration:** 1
**Branch:** `fix/41-review` (worktree `slicefs-41-fix`, from develop 1327393)

**Summary:**
- Findings in scope: 8 (CR-01, WR-01 to WR-07). The Info findings are not in scope.
- Fixed: 8. One part of WR-02 is deferred, with a plan (below).
- Skipped: 0. Each finding was checked against the code first, and each one is true.

Each fix has a test that fails on the code before the fix and passes after it.
The failure was checked for each test: the source files of the fix were put back
to the state before the fix, and the test was run. The tests use hooks, gates,
channels or a virtual clock. They have no sleeps. Each wait in a test has a limit.

## Fixed Issues

### CR-01: `--local-dir` is not separated by store

**Verified:** true. `DirHome` put `<key>.journal` and `<key>.lock` directly in
`--local-dir`, and for an S3 store `ctl/`, `rehash-tmp/`, `store.lock` and
`scratch/` too. The test reproduced the loss: the open of store B set aside the
journal of store A.
**Root cause:** no host-local path had the identity of the store in it.
**Files modified:** `crates/slicefs-cli/src/store_spec.rs`, `content.rs`,
`branch_read.rs`, `mount.rs`, `rehash.rs`, `header.rs`, `cli.rs`,
`crates/slicefs-cli/Cargo.toml`, `docs/user/refs-overview.md`
**Commits:** b9c65a7, ee0da3c (the check of the machine ID file covers all of `--local-dir` again, not only the folder of the store)
**Applied fix:** `store_spec::store_home_in` gives `--local-dir/store-<digest>`.
The digest is a keyed BLAKE3 digest (`derive_key`) of the place of the store: the
resolved absolute path of a directory (the same before and after the directory
is made, and through `..` or a symlink), or the S3 endpoint, bucket and prefix.
The name has no raw path, URL or id. `journal_dir`, `branch_read`, the check of
the read-only mount, `open_copy_target`, `ref_map`, `ctl/`, `rehash-tmp`,
`store.lock` and the S3 scratch folder all use it. The `local` folder of a
directory store is its own folder, so `--local-dir STORE/local` and no option
name one folder. The `rehash-copy` work-around (`rehash.rs:611-613`) is removed:
a copy is at another place, so it has its own folder.
`remove_rehash_tmp` keeps its place: it removes only the folder of its own store
now, and a writable open of a copy that is not done is refused by the header
check before it.
**Test:** `crates/slicefs-cli/tests/local_dir_tests.rs` (two stores, one
`--local-dir`, one branch name: the second open sets nothing aside, and the
record of the first store replays; the folder does not depend on how the path is
written), and `store_spec::tests::two_stores_in_one_local_dir_share_no_host_file`
(S3: `ctl/`, `rehash-tmp` and `store.lock` differ), and
`local_dir_tests::a_machine_id_file_in_the_local_dir_is_refused`.

### WR-07: `root keep` silently drops the acknowledged journal records of a crashed temp mount

**Verified:** true.
**Root cause:** no path replayed the write log of a temporary branch, and
`run_keep` cloned the last commit.
**Files modified:** `crates/slicefs-cli/src/roots.rs`, `mount_target.rs`
**Commit:** 4934cd9
**Applied fix:** `root keep` reads the write log of the temp branch on this
machine. When it has requests, keep replays them onto the head of the temp
branch and commits them first, with the same recovery as a mount start
(`recover_pending_log`, which now takes the branch). A log that does not replay
stops the keep, and nothing is made. The kept note says that keep takes the
writes of the write log on this machine.
**Test:** `temp_branch_tests::root_keep_keeps_the_write_log_of_a_crashed_temp_mount`.

### WR-05: the `SharedDir` fd cache keeps removed packs and multiplies fds

**Verified:** true.
**Root cause:** each user of a store had its own `SharedDir` and its own cache
of 64 open files. Only a remove through the same instance closed a file.
**Files modified:** `crates/storage/src/shared_dir.rs`, `crates/chunk-store/src/engine.rs`,
`crates/slicefs-cli/tests/follow_tests.rs`
**Commit:** 7a8698f
**Applied fix:** `dir_store` takes `SharedDir::shared`: one handle for each store
directory in a process (a broken handle is not given out again). So the mount,
its collector thread and its views share one bounded cache, and a remove through
one of them closes the file for all. For a remove by another process
(`slicefs gc`), the open of a new pack file and each 64th read close the cached
files with a link count of 0. The lost-hold follow test no longer expects a
private open file of a freed pack.
**Test:** `shared_dir::tests::a_pack_that_another_handle_removed_is_closed` and
`a_process_has_one_handle_for_each_store_directory`.

### WR-06: a following mount has no limit on live views

**Verified:** true.
**Root cause:** each open handle kept its view, and nothing limited the views.
**Files modified:** `crates/slicefs-cli/src/follow.rs`
**Commit:** 9c9098e
**Applied fix:** at most `MAX_VIEWS` (4) live views. When the limit is reached
and the current view is in use, a poll opens no reader, keeps the commit that it
shows and says so once. It moves on when a handle of an older commit closes. The
look at the current view and the swap are one step under the lock of the current
view. The open files of all views are bounded by the shared cache of WR-05.
**Test:** `follow_tests::the_live_views_stay_at_most_max_views`.

### WR-04: each ref listing keeps the full pack list of every ref

**Verified:** true.
**Root cause:** `RefMap::info` kept the whole engine `Commit`, with its pack list,
in `RefInfo.head`.
**Files modified:** `crates/metadata/src/names.rs`, `crates/slicefs-cli/src/rehash.rs`
**Commit:** 1491a47
**Applied fix:** `info()` drops the pack list before the ref goes into a listing.
So a listing grows with the refs only, not with refs × packs. No user of
`RefInfo` needs the packs: each engine call opens the ref by its name. `rehash`
no longer drops the lists itself. The listings are not streamed page by page: a
ref without its pack list is small, and the owner rule is about refs × packs.
**Test:** `root_commands_tests::a_ref_listing_keeps_no_pack_list`.

### WR-02: `scrub` and `stats` read the start head with no hold

**Verified:** true. The test reproduced both failures: scrub said `damaged`
("packs go away again and again") on a healthy store, and stats failed with
"failed to reconstruct metadata".
**Root cause:** steps 1, 3 and 4 of scrub and the walk of stats read through
`store_io_read_only`, a reader of every pack with no hold.
**Files modified:** `crates/slicefs-cli/src/scrub.rs`, `stats.rs`, `content.rs`
**Commit:** d4dbf92
**Applied fix:** these reads go through a front that holds the commit that the
ref names now (`content::store_io_read_ref`). The hold is a lease record in the
store, so a collector on any machine (also S3) keeps the commit. A thread renews
the hold while the front lives. The head of the branch is held from the start to
step 4, and step 4 loads that held head. Each ref target is read through its own
held front. A store that this release can only read takes no hold, as before.
**Test:** `scrub_report_tests::scrub_holds_the_head_that_it_reads` and
`stats_holds_the_head_that_it_reads` (a hook commits a new head and runs a
collector round during the command; after the command, a round frees the old
head, so the hold, and nothing else, kept it).
**Deferred part:** see "Deferred: WR-02 (b)" below.

### WR-03: a pin, tag or temp fork of an older commit is not protected

**Verified:** true. The test reproduced it: the pin was made, and its head
commit was then "in no pack".
**Root cause:** no lease named the older commit. The collector seeds only the
root of a held commit, and parents are weak links.
**Files modified:** `crates/metadata/src/names.rs`, `crates/metadata/src/closure.rs`,
`docs/design/storage-many-writers.md` (B17)
**Commit:** 9cd1646
**Status:** fixed: requires human verification (a protocol change)
**Applied fix:** a writer of the new ref pins each object of the closure of the
older commit while it walks it (`closure::keep_closure`). A pin is a hit of the
writer (protocol case A20). Each round keeps the pack of a hit, because the
writer answers the round with it, and a pack that a round already condemned or
doomed gives no hit. Then the writer publishes the tag, or makes the first commit
of the new branch, with the packs of its hits. A commit that is not whole, or
whose packs a round is taking away, is refused, and nothing is made. A long walk
renews the lease. The head of the source keeps the B17 path.
**Test:** `names_tests::a_pin_of_an_older_commit_never_names_what_a_round_deletes`
(a collector round stops at a gate after its last read of roots and leases and
after its doomed list is out, right before its delete; the pin and the tag are
then refused, never made broken).

### WR-01: the row-2 watch evicts a live clone whose renew is about 2 s late

**Verified:** true. Both causes were reproduced.
**Root cause:** (1) `make_tag` and `finish_pending` held `held` across the tag call
(`store.create_tag`), so a renewal waited behind it. (2) The renew loop waited
`renew` after a renewal ended, so the time between two record changes was
`renew` plus the calls of a renewal. One poll (2 s) of slack was all the watch had.
**Files modified:** `crates/storage-engine/src/writer.rs`, `crates/storage-engine/src/store.rs`,
`crates/slicefs-cli/src/lease.rs`, `docs/design/storage-many-writers.md` (B20)
**Commit:** baa666c
**Status:** fixed: requires human verification (a protocol change)
**Applied fix:** the tag call runs with no `held`. A new `tag` lock serializes the
tag publishes of one writer (the lease has one `committing` slot). The lease
record is read again (`sync`) before the swap that ends the tag, so a renewal
between them never gives a false `LeaseLost`. `held` is held only across the calls
on the lease record itself. The renew loop starts a renewal
`Tuning::renew_every` (half of `renew`) after the last one ended. So the record
changes in each watch while a renewal takes less than `renew / 2 + poll`. The
watch itself is not longer.
**Test:** `takeover::virtual_time::a_renewal_does_not_wait_behind_a_tag_call` (a
gate holds the tag call; a renewal swaps the record meanwhile) and
`a_live_clone_whose_renewals_land_late_is_not_evicted` (virtual clock; the renewal
calls take 3 s).

## Deferred: WR-02 (b), readers that cannot write a lease

`refuse_beside_readers` and `store_lock_held` use the store lock. For an S3 store
that lock is the file `store.lock` in `--local-dir` (now the folder of the store,
CR-01), so a collector on another machine does not see these readers:

- a read-only mount of a store that this release can only read (an unknown
  `ro_compat` flag). It writes nothing, by the rule of the flag, so it takes no
  hold;
- the source of `slicefs rehash`, which reads by commit key.

The fix needs a decision about the format, so it is not in this change:

1. Rehash source: take a hold of each live ref of the source (one lease with the
   holds, renewed by a thread) for the whole run, and read the commits through
   held readers. This is a change in `rehash.rs` only, and it does not need the
   store lock any more on S3.
2. Read-only mount of a newer store: decide whether a lease record with holds is
   a write that the `ro_compat` rule allows. The lease space is engine data, not
   the metadata format that the flag protects. If the owner says yes, open the
   view with `hold = true` (as WR-02 (a) does for a store that can be written).
   If no, the mount must refuse an S3 store with an unknown `ro_compat` flag
   unless no collector can run (a gc lock in the store, which is a one-way door
   of the format).

## Verification

The gates ran in the worktree `/Users/alexanderfedin/projects/slicefs-41-fix` at
ee0da3c (the main checkout was not used):

- `cargo test --workspace` on the host: 137 test binaries, 2267 passed, 0 failed,
  29 ignored.
- `cargo +1.100.0 clippy --locked --workspace --all-targets -- -D warnings -D clippy::allow_attributes_without_reason`
  (the CI pin of `scripts/safety/clippy.sh`): clean.
- `cargo +1.100.0 clippy --locked -p slicefs-cli --features s3 --all-targets -- -D warnings`: clean.
- The default host toolchain (nightly 2026-02-11) gives 3 clippy errors in files
  that this change does not touch (`benchmarks/prolly-bench/src/whole.rs`,
  `crates/slicefs-cli/tests/multi_handle_posix.rs`). They are on develop too.
- Docker (`scripts/docker-linux-test/run.sh all`, target volume
  `slicefs-target-41fix`): 138 test binaries, 2381 passed, 0 failed, 29 ignored,
  and the FUSE smoke, dedup probe and roots smoke all ok.

---

_Fixed: 2026-12-07T01:35:29Z_
_Fixer: Claude (gsd-code-fixer)_
_Iteration: 1_
