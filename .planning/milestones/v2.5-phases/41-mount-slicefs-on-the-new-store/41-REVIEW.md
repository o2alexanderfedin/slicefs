---
phase: 41-mount-slicefs-on-the-new-store
reviewed: 2026-12-07T00:38:02Z
depth: standard
files_reviewed: 39
files_reviewed_list:
  - crates/storage-engine/src/writer.rs
  - crates/storage-engine/src/branch_log.rs
  - crates/storage-engine/src/liveness.rs
  - crates/storage-engine/src/reader.rs
  - crates/storage-engine/src/store.rs
  - crates/storage-engine/src/record.rs
  - crates/storage-engine/src/pack.rs
  - crates/storage-engine/src/collect.rs
  - crates/storage-engine/src/error.rs
  - crates/chunk-store/src/file.rs
  - crates/chunk-store/src/engine.rs
  - crates/storage/src/shared_dir.rs
  - crates/storage/src/shared.rs
  - crates/storage/src/journal.rs
  - crates/storage-s3/src/shared.rs
  - crates/metadata/src/names.rs
  - crates/metadata/src/refs.rs
  - crates/metadata/src/kinds.rs
  - crates/metadata/src/manifest_pages.rs
  - crates/metadata/src/wal/journal.rs
  - crates/slicefs-cli/src/mount.rs
  - crates/slicefs-cli/src/lease.rs
  - crates/slicefs-cli/src/follow.rs
  - crates/slicefs-cli/src/commit_timer.rs
  - crates/slicefs-cli/src/collector.rs
  - crates/slicefs-cli/src/expiry.rs
  - crates/slicefs-cli/src/roots.rs
  - crates/slicefs-cli/src/gc.rs
  - crates/slicefs-cli/src/content.rs
  - crates/slicefs-cli/src/store_spec.rs
  - crates/slicefs-cli/src/ctl.rs
  - crates/slicefs-cli/src/branch_read.rs
  - crates/slicefs-cli/src/mount_target.rs
  - crates/slicefs-cli/src/host.rs
  - crates/slicefs-cli/src/header.rs
  - crates/slicefs-cli/src/scrub.rs
  - crates/slicefs-cli/src/stats.rs
  - crates/slicefs-cli/src/rehash.rs
  - crates/slicefs-cli/src/filesystem.rs
findings:
  critical: 1
  warning: 7
  info: 7
  total: 15
  necessity: 0
status: issues_found
---

# Phase 41: Code Review Report

**Reviewed:** 2026-12-07T00:38:02Z
**Depth:** standard
**Files Reviewed:** 39 (most of them in part, see Coverage)
**Status:** issues_found

## Summary

The review covers the new and changed logic of `git diff a015c6a 1327393 -- crates`.
These parts are reviewed:

- the engine writer, leases, liveness proof, branch log, reader and collector hooks;
- the `FileWriter` block buffer;
- `SharedDir`, `SharedPacks::write_shared` and the S3 pack upload;
- in the CLI: the mount start and stop, the lease renew, follow views, the commit
  timer, expiry, the `root` commands, `gc`, `scrub`/`stats` opens, the rehash
  checks and ref copy (steps 1 and 4b), and the host-local paths (`--local-dir`,
  `ctl/`, `rehash-tmp`, `store.lock`).

The engine core holds up under tracing: the writer pack flight, the
`FileWriter` blocks and cut rule, the lease record encoding and the liveness
digests. The final-commit race of #332 is guarded by the metadata commit lock
(test of `aaa8f4f`).

The main risks are at the joins:

- The host-local folder (`--local-dir`) has no store identity in it. Two stores
  that share it also share the journal, the lock, `ctl/`, `rehash-tmp` and
  `store.lock`. A crash on one store and then a mount of the other sets aside
  acknowledged (fsync'd) writes. `rehash` already works around this for its own
  journal (`rehash.rs:611-613`), but the cause is not fixed (CR-01).
- The row-2 liveness watch has only one `poll` (2 s) of slack over the renew
  period of a live writer, so a live clone whose renew is slow is evicted (WR-01).
- `scrub` and `stats` read the start head with no hold, and the reader store lock
  is host-local (WR-02).
- A ref of a commit that is not the head is not protected between its check and
  its publish (WR-03).
- Every ref listing keeps the full engine pack list of each ref in RAM, so RAM
  grows as refs × packs (WR-04).
- Bounds on fds and RSS are open in three places: the `SharedDir` fd cache
  (WR-05), the live views of a following mount (WR-06), and the collector thread
  (IN-06, not measured).

Known items, checked and still as described (not repeated):
- stale help and doc text of `root delete`, `root keep`, `root`/`pin`, and of
  `Store::delete_tag`/`delete_branch`;
- the commit gate hold grows with the changed entries;
- the `splice` window of 2 × max (`file.rs:866`).

The necessity rubric was read. No finding was classified as necessity.

**Coverage gaps (not reviewed, or only in part):**
- `metadata/src/rehash/mod.rs`, and the copy, switch and done-tag steps of
  `rehash.rs` (steps 3, 4 and 5);
- `flusher.rs`;
- `metadata/src/store.rs` `finish_commit` (only its #332 interplay was checked);
- the `sys/format` parse and write logic of `header.rs` (only the store-lock
  part was read);
- `unmount.rs`, `stop.rs`, `scrub_walk.rs`, `closure.rs` and
  `storage/src/mem_shared.rs`;
- the S3 store outside `shared.rs`.

Most deletions were not reviewed.

**Owner rules:**

| Rule | Verdict | Findings |
|---|---|---|
| Peak RSS < 512 MiB | At risk | WR-04 (refs × packs), WR-06 (views), IN-06 (collector thread not measured) |
| Memory per file bounded, no whole map in RAM | Mostly holds for files (`FileWriter` ≤ max + 1 MiB). Broken for ref listings | WR-04 |
| Host, boot and file IDs only as keyed per-store digests | Holds for raw ids. A rehash copy shares the store salt with its source | IN-01 (Info: it links a store only to its own copy, and a lease is short-lived) |
| The branch lease is the only writer fence | Holds for one branch. A row-2 takeover can evict a live writer. `ctl/mounted.lock` is a host-local spool guard, not a branch fence, but it blocks a second branch of one store on one host (and blocks other stores, see CR-01) | WR-01, CR-01 |
| Every wait loop bounded | Holds for the new sleep loops (`dead`, `proven_dead`, `try_lock_brief`, `run_rounds`, `store_new`). `Writer::flush` has a condvar wait with no deadline | IN-05 (Info: the backend call bounds it on S3. On a stalled disk, every syscall blocks too) |
| Fix the cause, not the symptom | `rehash` moves its own journal to `--local-dir/rehash-copy` instead of separating host-local files by store | CR-01 |

## Narrative Findings (AI reviewer)

## Critical Issues

### CR-01: `--local-dir` is not separated by store: a second store sets aside the fsync'd writes of the first, and `root commit` goes to the wrong mount

**File:** `crates/storage-engine/src/branch_log.rs:81-105`, `crates/storage-engine/src/branch_log.rs:262-275`; `crates/slicefs-cli/src/content.rs:446-450`, `crates/slicefs-cli/src/content.rs:329-334`, `crates/slicefs-cli/src/content.rs:426`, `crates/slicefs-cli/src/content.rs:497`; `crates/slicefs-cli/src/store_spec.rs:202-229`; `crates/slicefs-cli/src/header.rs:1114-1120`; `crates/slicefs-cli/src/ctl.rs:480-498`, `crates/slicefs-cli/src/ctl.rs:326-331`; `crates/slicefs-cli/src/rehash.rs:611-613`

**Issue:** The host-local files of a store have only the branch key in their
names. They are put directly in the `--local-dir` folder: `<local>/<key>.journal`
and `<local>/<key>.lock`. For an S3 store, `ctl/`, `rehash-tmp/` and `store.lock`
also go directly in `--local-dir` (`ctl_dir_in`, `rehash_tmp_dir_in`,
`lock_file_in`). No part of these paths names the store. The help text of
`--local-dir` ("The directory of this machine that holds the write log") makes
users give one folder for each machine, not one for each store. The default
branch is the host name, so two stores mounted on one host use the same branch
key. `rehash` found this collision for its own journal and works around it
(`rehash.rs:611-613`, "the journal of the source (the same branch name) is in
`--local-dir` itself").

Failure scenario (data loss): S3 stores `s3://a` and `s3://b`, both used with
`--local-dir /var/lib/slicefs` on host `h1`.

1. Mount `s3://a`. Write files and `fsync` them. Then the daemon is killed. The
   records are in `/var/lib/slicefs/h1.journal`, whose note names the writers of `a`.
2. Mount `s3://b` (branch `h1`). `BranchLog::open_with` reads the same journal.
   The `last` writer of `b`'s branch (or `0` for a new branch) is not in the
   writer list of the journal, and `f.records` is true. So `home.set_aside(&key)`
   moves the journal of `a` to `h1.aside-1` (branch_log.rs:267-271). The mount
   prints "another machine wrote the branch since".
3. Mount `s3://a` again. The journal is now the journal of `b`. `a`'s last writer
   is not in it, so nothing of `a` is replayed. The acknowledged writes of step 1
   are only in `h1.aside-1`, and no command reads that folder.

The shared folder causes these failures too:
- `ctl::mode(s3://b)` probes `/var/lib/slicefs/ctl/server.lock`, which a live
  mount of `s3://a` holds. So `slicefs root commit s3://b --snapshot --name x`
  goes to the mount of `a`. `ctl::commit` resolves the ref in its own store
  (ctl.rs:326-331), so it commits and tags in store `a` and reports success.
- `refuse_live_mount` refuses each mount of `b` while `a` is mounted.
- Each writable open of `b` (`open_parsed_with`, `open_branch_timed`) runs
  `remove_rehash_tmp` before it takes a lease (content.rs:426, content.rs:497).
  This deletes the temporary map and sort files of a `slicefs rehash` that runs
  into `a`.
- `refuse_beside_readers(b)` sees the `store.lock` of a read-only mount of `a`.

**Fix:** Make every host-local path specific to the store. Put the files in a
sub-folder that is named by a keyed digest of the store identity: the header
`node` id plus the store URL, so that a rehash copy, which keeps the node id, gets
a folder of its own. Keep the owner rule: put only a per-store digest in the name,
never a raw id.

```rust
// store_spec.rs
pub fn local_home(store: &Path) -> PathBuf {
    let base = home_of(store, crate::host::selected_local());
    base.join(format!("store-{}", store_key(store))) // blake3 derive_key("slicefs local home v1", url || node)
}
```

Use this home for `journal_dir`, `ctl_dir_in`, `rehash_tmp_dir_in` and
`lock_file_in`. Then remove the `rehash-copy` work-around. Call
`remove_rehash_tmp` only after the branch lease is held, as `open_copy_target`
does.

## Warnings

### WR-01: The row-2 watch (`renew + poll`) evicts a live clone whose renew is about 2 s late

**File:** `crates/storage-engine/src/writer.rs:1559-1578`; `crates/slicefs-cli/src/lease.rs:311-330`; `crates/storage-engine/src/writer.rs:1058-1073`, `crates/storage-engine/src/writer.rs:1265-1288`, `crates/storage-engine/src/writer.rs:161-162`

**Issue:** `proven_dead` watches a row-2 lease for `most = renew + poll` (32 s).
Its last look is at about `start + 32 s`. A live writer does not swap its record
every `renew`. `renew_loop` waits `every` and then calls `renew()`, so the time
between two swaps is `renew` plus the duration of the renew call. That call is:
- one `gc_state` read;
- a wait for the `held` mutex. `commit_at`, `make_tag` and `close` hold `held`
  across backend calls (`swap_sure`, `store.create_tag`), contrary to the lock
  doc at writer.rs:161-162 ("A backend call runs with none of them held");
- the `swap_sure` (with retries).

On S3, a delay of more than 2 s is plausible. Then the watch sees no change and
returns `Dead(Restarted)`, and `take_branch` evicts a live writer. Cloned VMs and
containers often have the same `/etc/machine-id` and the same host name, so they
have the same default branch. Row 2 exists for exactly this case. The evicted
writer fails with EIO. When it is mounted again, its acknowledged journal records
are set aside, because the `last` writer of the branch changed.

**Fix:** Do not rest the proof on one poll of slack. Watch for at least
`2 * renew + poll`, or for two renew periods measured from the `seq` of the lease.
Do the backend swap outside the `held` lock, so that a renew cannot queue behind
a commit or a tag publish. For example, take a snapshot of the lease under the
lock, swap with no lock, and then apply the result under the lock. Add a
conformance test in which a live clone renews 3 s late.

### WR-02: `scrub` (steps 1, 3 and 4) and `stats` read the start head with no hold beside the collector, and the reader store lock is host-local

**File:** `crates/slicefs-cli/src/scrub.rs:462`, `crates/slicefs-cli/src/scrub.rs:512`, `crates/slicefs-cli/src/scrub.rs:523-531`, `crates/slicefs-cli/src/scrub.rs:560-578`; `crates/slicefs-cli/src/stats.rs:241-245`; `crates/slicefs-cli/src/content.rs:745-756`; `crates/chunk-store/src/engine.rs:244-245`; `crates/slicefs-cli/src/header.rs:1100-1161`

**Issue:** The verify pass of `scrub` (step 2, `verify_commit`) opens held readers,
which is correct. The other reads go through `store_io_read_only`, which is
`Reader::open_all` with no hold. The engine says that this reader is only "for a
store where no collector runs". These reads are:
- step 1, the reads of the root nodes;
- the `read_commit` of each ref target at line 512;
- step 3, the path pass;
- step 4, a full `load_from_root` of the head that was read at the start, and its
  refcount walk;
- in `stats`, `load_from_root` and `content_stats`.

Neither command takes `header::lock_read_mount`. So `slicefs gc` and the collector
thread of a mount (`--gc-interval`) run beside them.

Scenario: `scrub` reads head H1 at the start. The mount then commits H2, so the
nodes that only H1 has become dead. The default `grace` is 0, so the collector
deletes their pack after the writers answer. On a large store, the verify pass
of step 2 takes longer than that. Step 4 then gets `NotFound`, and `relocate` finds
no `moved` record for a pack with no live data. The result is
`corrupt("pack … is gone")`, then "metadata tree corrupt" and `bad_root[0]`. Scrub
reports `damaged` and exits with 1 on a healthy store. `stats` fails with "failed
to walk metadata".

Also, `try_store_lock` locks `<local>/store.lock` for an S3 store. This lock is
only for this machine, so a collector on another machine never sees a read-only
mount or a `rehash` source here.

**Fix:** Give these reads a hold:
- In step 1 and step 4, use the commit that a held reader returns
  (`Reader::open_branch(.., hold=true)`), not the head that was read at the start.
- In `stats`, use a held front.

As an alternative, take `lock_read_mount` for the length of the walk. For S3,
record readers in the store (a lease with holds), not in a local flock.

### WR-03: A pin, tag or `--commit --temp` fork of a commit that is not the head is not protected between `verify_closure` and the publish

**File:** `crates/metadata/src/names.rs:1059-1082`; `crates/storage-engine/src/writer.rs:436-460`; `crates/storage-engine/src/collect.rs:231-239`, `crates/storage-engine/src/collect.rs:692-700`, `crates/storage-engine/src/collect.rs:312-346`; `docs/design/storage-many-writers.md:356` (B17)

**Issue:** `adopt_commit` holds a reader of the **head** of `from`. The collector
seeds a hold from the held commit's `root` only (`Seeds::add` pushes `c.root`;
`of_leases` adds `f.lease.holds`). Parents are weak links. So the objects that
only an older commit reaches are dead to every round. `Writer::adopted` checks
only that `root` is in the reader index.

Protocol case B17 covers a fork or an adopt whose root is the held commit's root.
It does not cover a different root. Sequence:
1. `verify_closure` reads the older commit's objects. They are still in pack P.
2. The collector reads its roots and leases for the last time (step 8,
   collect.rs:323-336). The pin is not there yet, so P's dead objects stay dead.
   `decide` dooms P.
3. `publish_from` or `open_branch_from` makes the name (its `committing` swap
   comes after the read of step 8).
4. Step 11 deletes P.

The new pin, tag or temp branch names objects that are gone. Its first read is
`Corrupt`, and the user was told that the pin was made. The window lasts from the
step-8 lease read to `delete_doomed` (seconds), and the verify must end before it.

**Fix:** Make the target commit a root before the check. Swap the new commit into
the lease (`committing`) before `verify_closure` runs, for example with an engine
call that publishes after a check by the caller, under the same lease. As an
alternative, run the verify after the name exists and delete the name if the
verify fails.

### WR-04: Each ref listing keeps the full engine pack list of every ref in RAM (refs × packs)

**File:** `crates/metadata/src/names.rs:824-842`, `crates/metadata/src/names.rs:846-871`, `crates/metadata/src/names.rs:464-475`, `crates/metadata/src/names.rs:880-883`; `crates/slicefs-cli/src/expiry.rs:68`; `crates/slicefs-cli/src/mount.rs:1002`; `crates/slicefs-cli/src/ctl.rs:326-328`; `crates/slicefs-cli/src/gc.rs:161`; `crates/slicefs-cli/src/rehash.rs:500-517`

**Issue:** `RefMap::info` stores the whole engine `Commit` in `RefInfo.head`,
including `packs: Vec<PackName>` (32 bytes per pack). A branch commit's `packs`
is `base ∪ hits ∪ own` of its writer, which is about every pack of the branch.
Pins and tags adopt the pack list of their source. `list`, `list_all` and
`resolve` collect every ref with its list. These paths call them:
- the expiry sweep at each mount start (mount.rs:1002) and before each changing
  `root`/`pin` command;
- each online `root commit` in the mount daemon (ctl.rs:326-328, then `resolve`);
- `gc` (`end_dead_leases`);
- `root list`.

For a 1 TB store with 32 MiB packs (about 31 k packs, 1 MiB per ref) and 720
hourly pins with a 30-day TTL, one sweep holds about 720 MiB. This is over the
512 MiB limit, and it breaks the rule "no whole map in RAM". `rehash` already
drops the lists for this reason (rehash.rs:500-517: "a pack list grows with the
store while a run keeps every ref").

**Fix:** Do not keep `packs` in `RefInfo`. Keep `mark`, `number`, `root`, `kind`
and `note` (or a `CommitInfo` without `packs`), and read the full commit only
where an engine call needs it. Also, stream the expiry and `end_dead`
candidates page by page instead of collecting the whole listing.

### WR-05: The `SharedDir` fd cache keeps the disk space of packs that another handle collected, and multiplies open fds

**File:** `crates/storage/src/shared_dir.rs` (`OPEN_PACKS`, `pack_file`, `forget`); `crates/slicefs-cli/src/content.rs:559-566` (`collector_store`), `crates/slicefs-cli/src/content.rs:685-707`; `crates/slicefs-cli/src/store_spec.rs:162-175`; `crates/storage-engine/src/store.rs:240-257`

**Issue:** Each `SharedDir` instance keeps up to 64 open pack files. `forget` runs
only for removes through the same instance. These users each have their own
instance:
- the mount front;
- the collector thread of the mount (`collector_store` → a new `SharedDir`);
- `slicefs gc` (another process);
- each follow view (`store_io_read_held` → `engine_store`).

When the collector removes a pack, the front keeps the unlinked inode open. The
space (up to 64 × 64 MiB = 4 GiB per instance) is not freed until LRU eviction.
On a store with fewer than 64 packs, eviction never comes. So `gc` reports "freed
N bytes", and `df` does not change while the mount runs.

Each table load (`Store::table` → `read_table` → `read`) fills the cache. So each
instance soon holds 64 fds. A mount with a collector and a few follow views gets
near the default macOS soft limit of 256 and fails with `EMFILE`. No code raises
`RLIMIT_NOFILE`.

**Fix:** Share one `SharedDir` (and its cache) for each store path in a process,
as the S3 handles are shared (`s3_backend::HANDLES`). Before a cached fd is used,
check `nlink == 0` (`fstat`), and drop the fd when the pack is unlinked. As an
alternative, use a small cache for opens that only read tables.

### WR-06: A following mount has no limit on live views

**File:** `crates/slicefs-cli/src/follow.rs:25-26`, `crates/slicefs-cli/src/follow.rs:136-147`, `crates/slicefs-cli/src/follow.rs:180-195`

**Issue:** The doc says "The number of live views is the number of commits that
open handles use, plus one". Nothing limits that number. Each view has:
- its own engine store, and a `SharedDir` with up to 64 fds (WR-05);
- a `Reader` index (up to `index_in_ram` entries in RAM, the rest in scratch);
- a `DictMetadataStore`;
- a node cache of up to `--meta-cache-size` (64 MiB by default; it fills on use).

A long-lived process can open files or directories over hours, for example a log
reader, an IDE indexer or a service. It pins one view for each commit it opened
on, and the writer commits every 30 s by default. So the fds and the RSS grow
with the number of pinned views, and the 512 MiB limit does not hold for this
mount.

**Fix:** Give views a limit, for example `MAX_VIEWS`. When the limit is reached,
keep the current view and print a note, or share one node-cache budget across all
views. Share the engine store across views (WR-05).

### WR-07: `root keep` silently drops the acknowledged journal records of a crashed temp mount, and the kept note tells the user to run it

**File:** `crates/slicefs-cli/src/roots.rs:314-327`; `crates/slicefs-cli/src/mount_target.rs:206-213`, `crates/slicefs-cli/src/mount_target.rs:220-222`

**Issue:** The design does not replay the journal of a temp branch
(mount_target.rs:220-222: "No mount opens a temporary branch again, so the write
log of a crash on it is not replayed"). The defect is the silent loss and the
advice:
- After a crash, or after a clean unmount whose final commit failed, `kept_note`
  prints "keep it with: slicefs root keep …".
- Since plan 41-35, `run_keep` ends the dead lease at once (`end_dead`, row 1).
  It then clones the **last commit** and deletes the temp branch.
- The fsync'd records in `<local>/tmp%2f<id>.journal` are lost, and no message
  says so. In the "final commit failed" case, all writes since the last timer
  commit are lost.

**Fix:** In `run_keep`, after the lease is ended, replay the temp journal onto its
head and commit it (`recover_pending` on `temp.engine_name`) before the clone. If
that is not wanted, refuse `keep` while the journal has pending records, or say
how many records are dropped, and change `kept_note` to match.

## Info

### IN-01: A rehash copy keeps the source node id, so its lease digests are salted like the source's (the comment says the opposite)

**File:** `crates/slicefs-cli/src/content.rs:387`; `crates/slicefs-cli/src/rehash.rs:23-24`; `crates/slicefs-cli/src/header.rs:1753`

**Issue:** The comment says "The copy has its own node id, so its leases have a
proof of their own". This is wrong: the copy's header has
`node == rehash-of == source node` (test at header.rs:1753). The digests
`machine`, `kernel` and `kernel_file` of the source and of the copy use the same
salt. The flock keeps row 1 safe. Only a store and its own copy can be linked,
and leases are short-lived, so this is Info. But the owner rule "keyed per-store
digests" is not met for copies.

**Fix:** Salt the liveness digests with a value that is specific to the store and
is not the node id, for example a random `lease-salt` line that is written at
create and at copy. At a minimum, correct the comment.

### IN-02: `branch_read` recognizes a held journal by the error text

**File:** `crates/slicefs-cli/src/branch_read.rs:52`

**Issue:** `Err(e) if e.to_string().contains("in use")` depends on the message of
`FileJournal::open`. If that text changes, a held journal becomes a hard error of
`stats`, `scrub` and `root commit`.

**Fix:** Return a typed `ErrorKind` (for example `Busy`) for a held lock, and
match on the kind.

### IN-03: `end_dead_leases` locks every leased branch (also the branches of other machines), makes lock files for them, and holds the locks through the row-2 watch

**File:** `crates/storage-engine/src/branch_log.rs:338-379`; `crates/slicefs-cli/src/gc.rs:160-169`

**Issue:** `slicefs gc` calls `end_dead` for every branch and temp branch. This
runs `File::create(<local>/<key>.lock)` for each leased branch, so lock files
remain for branches that never had a journal on this host. All the locks stay
held for up to `renew + poll` (32 s) when one lease is row 2. A local mount of
any of those branches in that window fails at once (`try_lock_brief` waits only
200 ms), with the text "held by a live writer".

**Fix:** Lock only the branches whose `judge` can give row 1 or row 2. Make no
lock file when the journal folder of the branch does not exist. Release the
locks of rows 1 and 3 before the watch.

### IN-04: The lease is not renewed during the recovery replay and the start sweep

**File:** `crates/slicefs-cli/src/mount.rs:881-1035`

**Issue:** The writer lease is taken at `open_branch_io_with`. `RenewThread` starts
only after `recover_pending` (the full pending journal: puts, upload, commit),
the expiry sweep (which can watch for `renew + poll`) and `ctl::prepare`. If a
large replay on S3 takes longer than `expire` (15 min), `slicefs gc` on another
machine ends the lease. The recovery commit then fails with `LeaseLost`, and the
next mount repeats the same replay.

**Fix:** Start the renew thread right after the branch is opened, before
`recover_pending`.

### IN-05: `Writer::flush` waits on its condvar with no time limit

**File:** `crates/storage-engine/src/writer.rs:1033-1054`, `crates/storage-engine/src/writer.rs:937`

**Issue:** `flush` uses `wait_slot(fl, None)` and `self.slot.wait(fl)` with no
deadline. Only the time limits of backend calls bound the wait (S3 has
`CALL_LIMIT`; `SharedDir` on a stalled disk has none). A commit and an unmount can
then hang with the head lock held. The wait also does not follow the owner rule
"every wait loop must be bounded". It is Info because a stalled disk blocks
every syscall of the daemon too.

**Fix:** Use `wait_timeout` with a limit (for example a multiple of `slot_wait`) and
return `Busy`, as `store_new` does.

### IN-06: The mount's collector thread is a second engine writer, and the 512 MiB limit was not measured with it

**File:** `crates/storage-engine/src/collect.rs:1017-1020`; `crates/slicefs-cli/src/mount.rs:982`, `crates/slicefs-cli/src/mount.rs:1050-1052`; `.planning/phases/41-mount-slicefs-on-the-new-store/41-LIMITS.md`

**Issue:** `--gc-interval N` starts a collector whose `copy` step puts objects
through its own `Writer`. The copy runs on one thread and uploads on that
thread. So the writer usually holds 2 pack buffers (128 MiB at the 64 MiB packs
of the 1M/4M/16M profile), and 3 after a failed upload. Every row of
`41-LIMITS.md` ran without this thread (peak 327 MiB). The estimated peak with
the thread is about 455-520 MiB, so it is not proven to stay below 512 MiB.

**Fix:** Add a `limits.sh` row with `--gc-interval` and 8 writers at 16 MiB chunks.
If the peak goes above 512 MiB, give the copy writer `seals_in_flight = 1` and a
smaller `pack_bytes`.

### IN-07: `ChunkStore::gc_state` is a constant that only a test calls

**File:** `crates/chunk-store/src/engine.rs:503-509`; `crates/chunk-store/tests/front_parity.rs:386`

**Issue:** `gc_state()` always returns `GcState { active: false, begun: 0 }`.
`front_parity.rs` is its only caller.

**Fix:** Remove `gc_state` and `GcState`, and the assertion in the parity test.

---

_Reviewed: 2026-12-07T00:38:02Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_
