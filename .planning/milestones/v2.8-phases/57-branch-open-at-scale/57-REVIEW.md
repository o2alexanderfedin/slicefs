---
phase: 57-branch-open-at-scale
reviewed: 2026-12-19T00:00:00Z
depth: deep
files_reviewed: 24
files_reviewed_list:
  - crates/storage-engine/src/store_index.rs
  - crates/storage-engine/src/collect.rs
  - crates/storage-engine/src/writer.rs
  - crates/storage-engine/src/store.rs
  - crates/storage-engine/src/snapshot.rs
  - crates/storage-engine/src/error.rs
  - crates/storage-engine/src/index.rs
  - crates/storage/src/shared.rs
  - crates/storage/src/shared_dir.rs
  - crates/storage/src/conformance.rs
  - crates/slicefs/src/collector.rs
  - crates/slicefs/src/gc.rs
  - crates/slicefs/src/backend/dir.rs
  - crates/storage-engine/tests/store_index.rs
  - crates/storage-engine/tests/store_index_objects.rs
  - crates/storage-engine/tests/store_index_writer.rs
  - crates/storage-engine/tests/collect_index.rs
  - crates/storage-engine/tests/seal.rs
  - crates/storage-engine/tests/bad_copies_index.rs
  - crates/storage-engine/tests/branch_open_gets.rs
  - crates/storage-engine/tests/big_objects.rs
  - crates/slicefs/tests/store_v11_fixture.rs
  - scripts/docker-linux-test/old-binaries.sh
  - scripts/docker-linux-test/run.sh
findings:
  critical: 0
  warning: 8
  info: 6
  total: 14
  necessity: 0
status: issues_found
---

# Phase 57: Code Review Report

**Reviewed:** 2026-12-19
**Depth:** deep
**Files Reviewed:** 24
**Status:** issues_found

## Summary

Scope: the phase's own changes, `git diff e5b873b7^2..a1d1e222 -- crates scripts`
(the post-merge range, so the develop-only #718/#721/#719 code is excluded), and
the conflict resolution of the merge `e5b873b7` (`git show --cc`). The merge kept
both `Space::Index` and `Space::BadCopy`, both optional folders, the `any` flag
of `State::hit` in `map_hit` and `pin`, and the PLACE record readers. The new
`ID + 5..ID + 9` stored-bytes field is read the same way by the #719 code
(`u32_at(&rec, ID + 5)`). I found no defect in the resolution.

I traced these rules end to end and found them safe:

- **No pack is lost through the index.** `index_round` does not change
  `gc.doomed`. The base leaves out doomed and NOT_SURE places. A hit is used
  only after `load_pack` reads the table, and `State::hit` checks
  `excluded`/`noted` again. A put that dedups through the index uses the same
  hit/save protocol as the lean writer.
- **No non-index object is deleted through a key.** Keys go before objects. An
  object goes only when it reads as role 3 (or role 4 for a manifest), and only
  when `kept.snaps` does not name it. Packs are in another namespace.
- **The floor rule protects the objects before their keys exist.** For a delta
  object, `take_origins` holds the origin until the key is written. For runs,
  the collector's lease protects them.
- **No commit is acknowledged before its large packs are durable.** `prepare`
  calls `flush`. `flush` waits for every pack with `seq < upto`, and a
  background failure becomes an error, not an Ok.
- **Damaged input gives no wrong answer.** A hostile manifest, run, delta,
  filter or key gives a miss or a fallback, never a wrong place.

No BLOCKER. The warnings are about liveness, the advisory index failing user
writes or GC rounds, coverage holes that F1 does not detect, a D12 gap for the
seed writer, and forward-compatibility of the delete rules.

The necessity rubric was read; no finding qualifies (every guard that looked
like one is on store data, which crosses a trust boundary).

## Warnings

### WR-01: A panic in an upload thread leaves its pack `busy` for ever: flush, commit and unmount hang

**File:** `crates/storage-engine/src/writer.rs:2918-2936` (`Core::serve`), `2944-2971` (`Core::upload`), `2112-2124` (`flush`), `369-393` (`Uploads::give`)
**Issue:** `serve` pops the job and calls `self.upload(job, true)`. `busy` goes
back to false, and `failed` is set, only after `write_pack` returns. If
`write_pack` panics (in a backend client, in `st.add`, in an `expect`), the
thread unwinds. The sealed pack stays `busy == true` in `fl.packs`, and nobody
sends a notify on `slot`. Then:

- `flush` loops on `while fl.packs.iter().any(|s| s.seq < upto)`. `claim` skips
  busy packs and `failed` is `None`, so it waits on the condvar with no limit.
  Each later commit hangs, and the final commit at unmount hangs too.
- A put of the owning thread also takes the wait with no limit (`own == true`
  in `store_in`).
- `give` compares `threads.len()` (dead handles stay in the Vec) against
  `large_slots()`, so it may never start a new thread.

The flights code (`Lead::drop`) handles the panic case. The upload code does
not. Before this phase the same panic went to the caller of the put.
**Fix:** Use a drop guard in `serve` around the upload. On unwind it marks the
pack `busy = false, num = None`, sets `fl.failed` (if none), and calls
`slot.notify_all()`. In `give`, use `self.live` (the threads that still live)
for the limit, not `threads.len()`. Add a test with a backend that panics in
`write_shared` on an upload thread, under a watchdog.

### WR-02: `slicefs seed` (the lean tag writer) writes no delta, which breaks D12 for the main #709 workflow

**File:** `crates/storage-engine/src/writer.rs:666-680` (`open_bare`), `700` (`open_lean`); `delta_on` is set only at `657` (`Writer::open`) and `865`/`871` (`open_state`)
**Issue:** D12 and the owner answer of 2026-12-19 say that tag writers write
deltas. `Writer::open` does this. But `slicefs seed` uses
`ChunkStore::open_lean` → `Writer::open_lean` → `open_bare`, and
`core.delta_on` stays false there. Scenario on a store that has a base:

1. `slicefs seed` writes a large tree as a tag.
2. `root clone` makes a branch of the tag.
3. `mount --branch` opens a lazy writer.
4. The first read or pin of a seeded object misses in the index.
   `resolve`/`pin` then run `newer_index`, and then the full `refresh`
   (O(packs)).

This is the #709 cost, until someone runs `slicefs gc`. Each seed also makes
F1 rewrite the whole base at the next round. The 57-11 list of writers with no
delta does not name the seed writer.
**Fix:** In `open_lean`, set `delta_on` when `store.t.store_index &&
store_index::has_manifest(store)?`, as `Writer::open` does. Leave `open_bare`
off for the collector. Add a test: seed (lean) on an indexed store, then a
lazy branch of the tag reads every seeded object with 0 pack LISTs.

### WR-03: An error of the advisory index step fails the whole GC round and skips this round's deletes

**File:** `crates/storage-engine/src/collect.rs:726`, `827-829`
**Issue:** `index_round(...)?` runs after the step-10 swap and before
`delete_doomed()`. These errors abort `run()`:

- a transient LIST in `uncovered` (`store.again(list)?` at ~1006)
- a `snap_write` of a run or filter
- a local scratch error of `RunWriter`/`SnapshotBuilder`
- a `snap_look` I/O error in `drop_merged`

When `run()` aborts, the doomed packs are not deleted in this round. `round()`
returns the error, and `slicefs gc` exits non-zero for a structure that is only
advisory. The same happens on the early-return path (`726`) of a clean store.
With a persistent cause (local scratch full, a backend that refuses one object
size), every round reports failure. Space is still reclaimed, but only through
step 1 of the next round.
**Fix:** Call `delete_doomed()` before `index_round`. This is safe because the
build reads `sorted`, not the packs, and it leaves out `gone` anyway. Then
catch the index errors other than `CollectorBusy`/`Stopped`, count them in
`Collected` (`index_errors`), and report them in the `store index:` line.
Add a test with a failing `snap_write` in the build that checks that the
doomed packs are deleted in the same round.

### WR-04: F1 coverage works per pack over all shards: a lost base run of a sharded base is never rebuilt, and the design page says it is

**File:** `crates/storage-engine/src/collect.rs:992-1001` (`uncovered`), `1026-1055` (`cover`); claim in `docs/design/store-index.md:135`
**Issue:** `uncovered` marks a pack as named if any dictionary of any base run
or delta names it. With `bits > 0`, a pack of many objects has objects in most
shards, so every shard dictionary names it. If the run of shard `s` is gone or
damaged, the other shards still name all those packs, `count_uncovered`
returns 0, and the round prints "up to date".

The design page says: "A base run that is gone names no pack ... Thus such a
run makes GC build." That is only true for one shard or for one-entry packs.

Effect until a D7 trigger (a doomed pack):

- Every lazy writer gets `Probe::Lost`, and then a dead shard.
- Puts of ids in shard `s` store copies (dedup is lost for 1/2^bits of the
  ids).
- The first local miss of a read in that shard runs a full refresh at each
  mount.

All F1 tests (`a_commit_of_an_old_writer_makes_the_next_round_rebuild`,
`a_round_builds_nothing_when_each_pack_is_named`) use one shard.
**Fix:** Make `cover` return whether the object read to its end. In
`index_round`, rebuild when a base run (not a delta) does not read, without
the coverage pass. Then correct the doc sentence. Add a test with `bits >= 2`
and packs of many objects, with one shard run removed.

### WR-05: `DeltaLog::write` publishes a truncated delta and its key after a local read error

**File:** `crates/storage-engine/src/store_index.rs:981-1022`
**Issue:** The `from_fn` iterator stores the sort-file read error in `failed`
and ends the stream. `write_delta(store, origin, entries)?` then writes the
object and the create-once key for the entries read so far. Only after that
does `write` return `Err`. The result is a published, incomplete delta.

F1 checks coverage per pack. A pack whose first ids are in the truncated delta
is in its dictionary, so its later ids are never detected as uncovered. The
hole stays until another D7 trigger. The writer counts it as a delta error, but
the key is there.
**Fix:** Do not write the key when the stream failed. Collect the error inside
`write_delta`, for example with a fallible iterator (`impl Iterator<Item =
Result<...>>`), and return before `swap_sure`. Then the orphan object follows
the floor rule. Add a unit test with an injected `next_rec` error.

### WR-06: Local cache I/O errors of the advisory index fail puts, pins, reads and commits

**File:** `crates/storage-engine/src/store_index.rs:1450`, `1460` (filter disk get/put), `1299`, `1303-1311` (delta scratch); `crates/storage-engine/src/writer.rs:1264` (`map_hit(...)?` in `put_as`)
**Issue:** The filter disk and the delta scratch file are caches, but their
errors go up the stack as `Error::Io`. `is_damage` treats `Io` as no damage.
The chain is:

`FilterDisk::put`/`get` or `TempScratch::create`/`write` → `lookup` →
`index_find` → `map_hit` → `put_as`

Example: the local scratch disk is full. Each put of a lazy writer that
reaches a filter page fails, and `pin` and `commit` fail too. `open_deltas`
keeps `state == None`, so each lookup tries again and fails again. In FUSE
this is EIO on writes of data that has nothing to do with the index. Before
this phase a put needed no local disk before the seal.
**Fix:** Treat cache errors as misses. In `filter_page`, ignore a `get` error
and a `put` error (count them, and drop the slot). In `open_delta`, when the
scratch copy fails, use the ranged reader (`self.ranged(...)`) for that delta
in place of the copy. Add a test with a scratch dir that refuses writes.

### WR-07: `drop_merged` does not keep objects that the surviving or new manifest names (forward-compatibility of this binary)

**File:** `crates/storage-engine/src/collect.rs:1192-1236`
**Issue:** In the no-build path, `old` is every listed manifest except `top`.
After a build, `old` is all listed manifests, and the merged deltas are added.
The objects of these are deleted after a role check only. Nothing removes from
`out` an object that `top` (or the new manifest) also names. Today this
overlap cannot happen, because each object has a unique origin.

But after release, this build is the "old binary" for the planned follow-ups:
#714 (a two-level manifest) and #729 (a delta merge with no full GC). A later
build can keep manifest version 1 and reuse an unchanged shard run in its next
manifest, or make a delta into a base run. This is not a byte-format change,
so the version rule does not stop it. A v2.8 `slicefs gc` would then delete
live runs of the newest base. This is index damage and many full refreshes,
not data loss.
**Fix:** Before the delete loop, make the set of the objects of the manifest
that stays (`top` in the no-build path, the new manifest after a build). Skip
those objects, also when a delta key names them. This costs one `HashSet` of at
most 2 x 2^bits names.

### WR-08: `max + 1` overflows in the paged key lists; with `usize::MAX` a GC round or a branch open can loop for ever

**File:** `crates/storage-engine/src/store_index.rs:869` (`list_deltas`), `crates/storage-engine/src/collect.rs:896` (`keep_index`)
**Issue:** `let want = (max + 1 - keys).min(page)` panics in debug when
`index_keys_max` or `index_keep_keys` is `usize::MAX`, a natural value for "no
cap". Both are public fields of `Tuning` and `CollectOptions`. In release the
sum wraps to 0, so `want == 0`. A backend that returns nothing for limit 0
then never meets `page.len() < want`. `keys` stays 0, and the loop sends LISTs
with no end. A wrap past `keys > 0` gives a very large `want`, which the
`min` then cuts. `check_tuning` refuses only 0.
**Fix:** `let want = max.saturating_sub(keys).saturating_add(1).min(page).max(1);`
(the same in `keep_index`). Or refuse values above a sane limit in
`check_tuning` and in `collect`.

## Info

### IN-01: One upload failure makes every put fail until the next flush, and a stale `failed` can fail a commit whose data is durable

**File:** `crates/storage-engine/src/writer.rs:1255-1259`, `2113-2124`, `2961-2963`
**Issue:** With `background_uploads`, `put_as` gives the copied error to every
put, small objects too, until a flush takes it. With the commit timer that is
up to 30 s of EIO for one non-retryable failure. Before, one put failed.

There is a second problem. A put that already passed the check can claim the
failed pack in `wait_slot` and upload it again with success. `failed` is still
`Some`, so the next `flush` returns the error, and its commit fails, though all
packs are durable. The `Tuning` doc describes this behavior, so it is not a
defect. Consider these changes:

- clear `failed` when the failed pack later uploads with success (keep the seq
  with the error)
- fail only puts of the large class

### IN-02: A stray `m-` key that sorts first turns the index off for all readers, and GC never removes it

**File:** `crates/storage-engine/src/store_index.rs:422-428` (`newest_key`); `crates/storage-engine/src/collect.rs` (`list_index` skips keys that do not parse)
**Issue:** `newest_key` lists 1 key. If that key does not parse (for example
`m-0`, or a key of a later scheme that sorts before the hex keys), every
reader sees `Absent` and does the full refresh. GC sees the real manifests and
reports "up to date". No wrong answer, but the index stays off with no signal.
**Fix:** List a few keys and take the first one that parses. Or have GC count
`m-` keys that do not parse and report them in the `store index:` line.

### IN-03: The first delta open of a handle holds the `deltas` mutex across up to 640 serial GETs; it is not single flight

**File:** `crates/storage-engine/src/store_index.rs:1269-1292`
**Issue:** While one thread copies the listed deltas, every lookup of the
handle (puts, pins and reads of all threads) blocks on the mutex. After a
backend error, each waiter in turn runs all GETs again. It does not get the
first error as the `Flights` waiters do. This is liveness and cost, not
correctness.
**Fix:** Run the open through a `Flights<(), Arc<[Arc<SnapFile>]>>` (one key),
so waiters share the result or the error.

### IN-04: A lazy read of an object whose indexed pack is condemned (still readable) runs a full refresh

**File:** `crates/storage-engine/src/writer.rs:1445-1453` (`load_pack`), `1496-1520` (`resolve`/`via_index`)
**Issue:** `load_pack` applies the dedup rule "excluded and not noted gives no
hit" to reads too. During the grace time of a round (`--grace`), a read of an
object whose index place is in a condemned pack gets `Loaded::No`, then
`newer_index`, then `refresh` (O(packs)), although the pack is still there.
This happens once for each writer, because the refresh ends lazy mode. It is a
cost only.
**Fix:** In `via_index`, for reads, read the table of an excluded pack, add
its entries to the place index, and keep the hit rule for puts and pins only.

### IN-05: `FilterDisk::get` leaks the slot of a page that fails its hash

**File:** `crates/storage-engine/src/store_index.rs:736-748`
**Issue:** The key leaves `slots` and `order`, but its slot number does not go
to a free list, and `used` does not go down. Repeated local corruption shrinks
the usable slots, and at 0 slots each lookup does a GET. RAM and disk stay
bounded.
**Fix:** Keep a `free: Vec<u64>` and use it in `put` before `used < max`.

### IN-06: Test gaps for the risks above

**Files:** `crates/storage-engine/tests/{seal,store_index_writer,collect_index,store_index}.rs`, `scripts/docker-linux-test/old-binaries.sh`
**Issue:** These cases have no test:

- an upload thread that panics (WR-01)
- a lean or seed tag writer on an indexed store (WR-02)
- an index step that fails, with a check that the doomed packs are still
  deleted in that round (WR-03)
- F1 with `bits >= 2` and a lost shard run (WR-04)
- a truncated delta stream (WR-05)
- local scratch write failures during lookups (WR-06)
- a concurrent `refresh` and `load_pack` on a lazy writer (a duplicate
  `st.packs` entry; harmless today)
- `old-binaries.sh` never makes the old collector delete a pack that the index
  names. The old `gc` runs on a store with no garbage, so the row "v2.6.0 or
  v2.7.0 collector, pack delete" of the design page is proven only by the
  engine seam (`an_entry_that_names_a_deleted_pack_stores_a_copy_and_reads_after_the_refresh`),
  not by a real old binary.

**Fix:** Add the tests listed in the findings. For the script, overwrite or
delete a seeded file on `feat-<tag>` with the old binary, run the old `gc`
until it deletes a pack, and then have this build read every branch in lazy
mode.

## Fixes

Applied on 2026-12-19 on `gsd/phase-57-branch-open-at-scale` (from `ef94364f`), in
the main checkout (`workflow.use_worktrees` is false). One commit for each
finding. Each new test failed before its fix; the note says how that was shown.
No accepted byte layout changed.

| Finding | Status | Commit | Test (fails without the fix) |
|---|---|---|---|
| WR-01 | fixed | `b31040c4`, test fix `5f08a551` | `seal.rs::a_panic_in_an_upload_thread_gives_an_error_and_no_hang`. Before: the first flush waited for ever and the watchdog aborted the test. |
| WR-02 | fixed | `a46c4b40` | `store_index_writer.rs::a_lean_tag_writer_writes_its_delta`. Before: `writes_deltas()` was false. |
| WR-03 | fixed | `4df727a6` | `collect_index.rs::a_failed_index_step_does_not_stop_the_deletes_of_the_round`. Before (old order put back): the round gave an error. |
| WR-04 | fixed | `19c08f5c` | `collect_index.rs::a_lost_run_of_a_sharded_base_makes_the_next_round_rebuild` (4 or more shards, packs of many objects). Before: `(Current, 0, 0)`, no build. |
| WR-05 | fixed | `29f14470`, test `27f95d9b` | Unit tests `store_index::tests::a_delta_log_whose_sort_file_fails_writes_no_delta` (a real `DeltaLog` whose spilled sort file is cut after 3 records; with the old stream it wrote a delta) and `a_delta_stream_that_fails_writes_no_object_and_no_key` |
| WR-06 | fixed | `7b2f19bd` | `store_index_writer.rs::local_cache_errors_of_the_index_do_not_fail_puts_and_reads`. Before: the first put failed with `scratch.create`. |
| WR-07 | fixed | `e99098e5` | `collect_index.rs::an_object_that_the_newest_manifest_names_stays`. Without the guard: 2 objects of the newest manifest were deleted. |
| WR-08 | fixed | `0cd62063` | `collect_index.rs::a_key_cap_of_usize_max_does_not_overflow`. Before: an overflow panic. |
| IN-05 | fixed (trivial) | `5d7f8953` | Unit test `store_index::tests::a_damaged_filter_page_frees_its_slot` |
| IN-06 | partly fixed | `2af26eac` and the tests above | The old-binary gap is closed (see below). |
| IN-01 | not fixed | - | Not trivial: a change of the error rules of background uploads (`failed` is cleared only by a flush). Left for a follow-up. |
| IN-02 | not fixed | - | Not trivial: the open is documented as 1 LIST with a limit of 1. A wider list, or a count in the GC line, needs a decision. |
| IN-03 | not fixed | - | Not trivial: the delta open needs a single flight (`Flights`). Cost and liveness only. |
| IN-04 | not fixed | - | Not trivial: a read path of excluded packs. Cost only. |

Notes:

- WR-01: `Core::upload` has a drop guard (`Unwound`). When the write panics, the
  guard frees the pack (`busy = false`, `num = None`), keeps an error in
  `Flight::failed` for an upload thread, and wakes the waiters. The upload
  thread catches the panic and serves the next job, so a queued job always has
  a thread. `Uploads::give` drops the handles of threads that ended. Left
  open: a panic inside `write_shared` leaves the number of that try in
  `State::writing`, so the floor of the writer stays low until the writer
  ends. The collector then keeps more of this writer (safe, a cost only).
- WR-02: `Writer::open_lean` now makes one LIST of the manifest key when
  `Tuning::store_index` is on, as `Writer::open` does. No test counts the
  requests of a seed open (`base_lookup_requests` counts GETs of the base
  only, and passed).
- WR-03: the error goes to `Collected::index_errors`, with
  `IndexBuild::Failed` when the step failed before it chose what to do. The
  round then deletes its doomed packs. The `store index:` line ends with
  `; the index step failed in <n> rounds, the next round tries again`. The
  exit status does not change, as for `index_damaged` (the index is
  advisory). `CollectorBusy`, `Stopped` and `LeaseLost` still stop the round
  at once. The test `an_older_base_that_a_round_left_goes_in_the_next_round`
  now expects an Ok round with 1 index error. `docs/user/roots.md` has the new
  line.
- WR-04: `cover` says if the object read to its end. A base run that does not
  read makes the round build, with no coverage count
  (`Collected::index_lost_runs`). `docs/design/store-index.md` now says so.
- WR-05: the entries are a fallible stream (`write_delta_from`). An error
  returns before `snap_write`, so there is no object and no key.
  `DeltaLog::write` ends in `write_sorted`, so a unit test can cut the sort
  file between the sort and the read.
- WR-06: a filter page that does not read or write on the local disk is a
  cache miss. A delta that does not copy to the scratch file is read by ranges
  (also each later delta of that handle). Each error is counted in
  `StoreIndex::cache_errors`. A commit still needs the scratch folder for its
  pack-list object (this is older than phase 57 and is no cache of the index),
  so the test checks puts, pins and gets, not a commit.
- WR-07: the guard covers both paths. A test can make only the no-build path:
  this build never shares an object between the old objects and a new build.
- Checks after all fixes: `cargo test -p storage-engine` (all suites; the
  store_index unit tests and seal tests again after the last two test
  commits), `cargo test -p storage-s3 --test base_lookup_requests`, `cargo
  test -p slicefs-cli --test tar_view_tests`, `cargo test
  -p chunk-store -p slicefs` (829 passed, 0 failed, 3 ignored), the
  `slicefs-cli` suites `gc_cli_tests`, `gc_clock_tests`, `scrub_report_tests`
  and the six `seed_*_tests` (all passed), `scripts/safety/clippy.sh`
  (`RUST_STABLE=stable`: ok, unsafe count ok), and `docs-check.py pages` for
  the two changed pages. All ran in the main checkout. The Docker coverage
  script was not run (it waits for the #712 fix).
- Old binaries (IN-06): the review asks for an old collector that deletes a
  pack the index names, and for this build to stay correct after it. (An old
  binary cannot be stopped from that delete: it does not read the index.) `old-binaries.sh` with `INDEXED=1` writes
  `doomed.bin` on the branch `idx-doomed` with this build (a second delta
  names its pack). For each release, the old binary removes the file, the old
  `gc` deletes that pack, and this build (a lazy writer whose index names the
  deleted pack) writes the same bytes again and reads them back. The run of
  `INDEXED=1 scripts/docker-linux-test/run.sh old-binaries` passed for v2.6.0
  and v2.7.0: `old-gc-deleted-indexed the old gc deleted 1 of 1 packs that the
  index names` for both. The design page has the lines of the run. The step
  checks the sha256 of the files only. `main` and `feat-<tag>` are read
  through read-only mounts of this build, and `idx-doomed` through a writable
  mount (the lazy writer) and then a read-only mount.
- IN-06, not done: no test for a concurrent `refresh` and `load_pack` on a
  lazy writer (a duplicate `st.packs` entry, harmless today).

---

_Reviewed: 2026-12-19_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: deep_
