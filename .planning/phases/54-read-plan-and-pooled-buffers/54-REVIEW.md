---
phase: 54-read-plan-and-pooled-buffers
reviewed: 2026-12-16T04:46:53Z
depth: deep
files_reviewed: 24
files_reviewed_list:
  - crates/chunk-store/src/engine.rs
  - crates/chunk-store/src/file.rs
  - crates/chunk-store/src/lib.rs
  - crates/chunk-store/src/read_out.rs
  - crates/chunk-store/tests/read_plan.rs
  - crates/slicefs-cli/tests/follow_tests.rs
  - crates/slicefs-cli/tests/multi_handle_posix.rs
  - crates/slicefs-cli/tests/read_buffers_tests.rs
  - crates/slicefs/src/content.rs
  - crates/slicefs/src/filesystem.rs
  - crates/slicefs/src/fuse_callbacks.rs
  - crates/slicefs/src/handlers.rs
  - crates/storage-engine/src/fetch.rs
  - crates/storage-engine/src/lib.rs
  - crates/storage-engine/src/reader.rs
  - crates/storage-engine/src/writer.rs
  - crates/storage-engine/tests/read_batch.rs
  - docs/research/io-performance.md
  - scripts/docker-linux-test/run.sh
  - scripts/storage-inventory.sh
  - vendor/fuser/PATCHES.md
  - vendor/fuser/src/ll/mod.rs
  - vendor/fuser/src/ll/reply.rs
  - vendor/fuser/src/reply.rs
findings:
  critical: 0
  warning: 3
  info: 8
  total: 11
  necessity: 0
status: issues_found
---

# Phase 54: Code Review Report

**Reviewed:** 2026-12-16T04:46:53Z
**Depth:** deep
**Files Reviewed:** 24
**Status:** issues_found

## Summary

Scope: slices 3-4 of Phase 54 (`git diff origin/develop...HEAD` without `.planning` and
`research_notes`). The path traced is the FUSE READ callback, then `handle_read_reply`,
`read_handle_reply`, `read_reply`, `read_root_out`, `read_root_with` (per-inode reader,
seed and fork), `content::Reader::read_into`, `FileReader::read_into` (leaf cursor, slot),
`ChunkStore::read_many_into`, `Reader`/`Writer::get_many_into`, `read_located_into`,
`read_pack_into`, `Decode::put`, `pack::check_into`, then `ReadOut::assemble`,
`io_slices` and fuser `ReplyData::data_iov`.

No Critical finding. The checks of the stale-byte risks all hold:
- Every range in a `Fetched` comes from bytes written since the take
  (`PooledBuf::commit(n)` after the pread, `commit(raw)` only after `check_into` passed,
  `extend_from_slice` for copies), and every such range is hash-checked.
- `ReadOut` slices only hold part ranges. Two parts join into one segment only when they
  touch in the same buffer, so gap bytes between objects never go out.
- The slot serves a chunk only when the id and the length match the manifest entry.
- The seed is forked only when its key is the root of the READ. Keys are content
  addresses, so a fork cannot give the bytes of other content.
- The reply is sent synchronously inside `data_iov`, before `out` drops. The FUSE-T
  stream send copies the iovec list and loops over short writes (patch 3, tested).
- `assemble` gives at most `MAX_SEGMENTS` (64) segments. With the header that is 65
  iovecs.
- No new `unsafe`.

The findings are about bounds that the documentation claims but the code does not
enforce, about lock hold time on the writer, and about run.sh portability.

Necessity rubric (`necessity-review.md`) was read. No necessity finding: the guards
reviewed sit on a trust boundary (manifest nodes from a peer, pack bytes) or are real
limits (IOV_MAX).

## Narrative Findings (AI reviewer)

## Warnings

### WR-01: One READ holds the writer `open` lock for the hash and decode of its whole batch

**Fix status:** fixed in 3fdfadc9 (requires human verification: a lock change). Under `open`, `get_many_into` only copies the stored bytes of the found objects into one pooled buffer (`copy_stored`). The hash and the zstd decompress run after the unlock (`check_copied`). A kind 0 object keeps its part in that copy; `decoded_bytes` still counts each object once. Test `writer::tests::the_check_of_open_pack_objects_runs_with_the_open_lock_free`: a hook at each check tries the lock and does a `put`. Before the change, 0 of 5 checks found the lock free. Left as it is: the one pool `take` of the copy buffer still runs under `open` (once for each batch, not once for each object). The copy also keeps the stored bytes of kind 1 objects until the reply drops.

**File:** `crates/storage-engine/src/writer.rs:1134-1139` (with `from_buffer_into` at `:2396`)
**Issue:** Before this phase, `FileReader::read` fetched one chunk per `store.read(&id)`. The
writer `open` lock was held for one chunk at a time. Now `get_many_into` holds
`lock(&self.open)` while `from_buffer_into` runs over the full batch of the READ, for both
open packs. For each object it does a BLAKE3 hash, a zstd decompress for kind 1, a copy,
The pool `take` (and its mutex) runs under `open` too, once for each decode buffer. The batch is the request plus
chunks:
- up to `max_read` for a FUSE READ (128 KiB on Linux, more on FUSE-T);
- up to `READ_INTO_MAX` = 16 MiB for `test_read` and `content::Reader::read_into`.

`put` (`writer.rs:1210`) and `flush` (`writer.rs:1574`) take the same lock, so they wait for
it. A second READ on the write front also takes `open` in `get_many_into`, so it now waits
for the hash and decode work of another READ's whole batch, not of one chunk. This goes
against the rule that a READ never waits for another READ. A read of a file that was just
written (its chunks still in the open pack) also stalls writers for the work of the whole
READ.
**Fix:** Under the lock, copy only the stored bytes of the found objects into one pooled
buffer (a memcpy). Release the lock, then run `check_into` / decompress on the copy.
Another option: limit the work done per lock hold, as the old path did, and take the lock
again for each group of objects.
```rust
// under lock: memcpy stored slices into `raw_buf`, record (i, Loc, range)
// after unlock: for each (i, l, r) => dec.put(store, out, i, &ids[i], l, &raw_buf[r])
```

### WR-02: The per-READ bound "request plus one chunk" is not enforced: `limit` caps one extent, not the batch

**Fix status:** fixed in 9d471b75 and 72543148 (requires human verification: a change of the read logic). `read_gap` is now a budget for the whole batch (`read_located_into` passes it to each `read_pack_into`). A join across a gap that does not fit the rest of the budget starts a new extent. So a batch reads and holds the stored bytes of its objects plus at most `read_gap` (64 KiB), and the decoded bytes of kind 1 objects. This holds with no bad read and no moved pack (see IN-04). The needed chunks are the request plus one chunk when the head chunk is in the slot (sequential READs). They are the request plus up to two chunks on a first, random or forked READ (see IN-01). The doc comments now say this. The comments are in `file.rs`, `content.rs` (two), `reader.rs`, `writer.rs`, `engine.rs` and `store.rs` (`Tuning::read_gap`). Tests: `read_batch::the_gaps_of_a_batch_are_at_most_read_gap_in_all` (every fourth object of a pack; before the fix: 143836 bytes read for 65536 wanted, gap 16 KiB). `read_plan::interleaved_files_read_at_most_the_needed_chunks_plus_read_gap`: three files are written at the same time, so their chunks alternate in one pack. Before the fix, one READ read 312563 bytes; the bound is 229376.

72543148 adds two changes:
- A pooled buffer has the size of its class (at least 192 KiB). One buffer for each of the many small reads would hold more memory than before the fix. So the reads of a round now go one after the other into one extent buffer. Its room is the stored bytes of the round plus the gap budget. A retry reads after the filled bytes. The engine test asserts one buffer.
- The batch budget applies only to the READ path (`get_many_into`). `get_many` (`snap_make`, `build.rs`, `scrub_walk.rs`) still tests each gap alone (`Gaps::Each`), as before. So it does not send more requests to the backend. The engine test asserts one read for `get_many` on the same layout.

The bound is the request plus one chunk only when the head chunk is in the slot. On a cold, random or forked READ it is the request plus two chunks. Each chunk must be read whole to be checked, so this cannot be smaller.

**File:** `crates/storage-engine/src/reader.rs:643-646`, `crates/chunk-store/src/file.rs:543`, `crates/slicefs/src/content.rs:504-506`, `crates/chunk-store/src/file.rs:412-414`
**Issue:** `read_pack_into` joins objects while the next object is at most `read_gap`
(64 KiB, `store.rs:321`) after the current extent end, and the extent is at most `limit`.
The gap bytes are read and kept. Each extent is capped, but the number of extents per
READ is not. So the bytes that one READ reads and holds are not bounded by
`(end - offset) + max chunk`.

Example: with the 4/8/32 KiB profile, a 128 KiB READ needs up to about 34 chunks. Put
them in groups of 3, with gaps of 64 KiB between them (span 140 KiB ≤ limit 160 KiB).
That gives about 11 extents and about 1.5 MiB that is read and held for a reply of
128 KiB (about 12x).

A likely case (not verified here): N files written at the same time into one ordinary pack
get interleaved chunks. A cold READ of one of them would then read about N times the
request.

The extent buffers of kind 0 parts stay in the `ReadOut` until the reply is sent, so this
is held memory, not only I/O. Before this phase a file READ read single objects, with no
gap bytes.

Also:
- The head chunk (the READ starts inside it, and it is not in the slot) is fetched too.
  So the useful span is head + request + tail, which can be up to request + 2 chunks.
  `limit` only gives room for one chunk (see IN-01).
- The doc comments are wrong: "holds at most this plus one chunk" (`file.rs:412-413`,
  `content.rs:497-498`), and "never holds more than that plus one chunk"
  (`content.rs:505-506`).
- The test `read_counters_bound_the_copies` (`read_plan.rs:332`) checks
  `extent_bytes <= READ + max` only on a sequential single-writer layout, so it cannot
  catch this.

This stays O(request), so the "never O(file size)" rule holds. But the planned bound
(CONTEXT: "limited to the request plus one chunk") does not.
**Fix:** Pass the gap rule with the limit for READ batches. For example, give
`read_located_into` a `gap` argument and use 0 or `profile.min()` for
`ChunkStore::read_many_into`. Or cap the sum of extent bytes per batch at `limit`, and
read the rest in a second pass. Add a test with two files written interleaved that
asserts `extent_bytes <= READ + 2 * max`. Correct the three doc comments.

### WR-03: run.sh `cold-read` calls a host `timeout` that stock macOS does not have

**Fix status:** fixed in 600eeec3. The script uses `timeout`, else `gtimeout`, else no limit (it says so once), as `layout.sh:78-81` does. The cargo build (2400 s) and the script (`COLD_READ_TIMEOUT`, default 3600 s) now run under `timeout` inside the container. A limit on the host would stop only the docker client. Checked with a stub `docker` and a `PATH` with no `timeout`. The mode itself was not run: it drops the page cache of the shared VM.

**File:** `scripts/docker-linux-test/run.sh:171`
**Issue:** `timeout 900 docker build ...` runs on the host. Every other `timeout` in
run.sh runs inside the Linux container (lines 95-139). macOS has no `timeout` by default.
On a host without GNU coreutils in `PATH` as `timeout`, `set -e` stops the mode with
status 127 before `docker run`. The SUMMARY runs worked because the host used for them
has a `timeout` on `PATH` that links to `gtimeout`. The repo already has a portable pattern:
`scripts/prolly-bench/layout.sh:78-81`.

The `docker run` itself (cargo build plus a 256 MiB read under strace) has no bound. That
is against the owner rule that waits are bounded.
**Fix:**
```bash
if command -v timeout >/dev/null; then TMO=(timeout); elif command -v gtimeout >/dev/null; then TMO=(gtimeout); else TMO=(); echo "cold-read: no timeout command, the build has no time limit" >&2; fi
"${TMO[@]}" 900 docker build -q -t slicefs-fusetest "$HERE" >/dev/null
```
(with `${TMO[@]+"${TMO[@]}"}` under `set -u` on bash 3.2). Bound the `docker run` too,
for example with `timeout` inside the container around `bash "/bench/$0"`.

## Info

### IN-01: `limit` leaves no room for a head chunk that is not in the slot, so the READ splits into two preads

**Fix status:** deferred. After WR-02 the bytes of a READ have a bound for any layout, so this is only a pread count. Under the default 4/8/32 KiB profile the split is rare, and the review shows it does not cause the second `pread64` measured in 54-07. It matters for large-chunk profiles. Fix it with the read work for those profiles, with a measurement.

**File:** `crates/chunk-store/src/file.rs:543`
**Issue:** `limit = (end - offset) + max`. A READ that starts inside a chunk and does not
find it in the slot fetches that whole chunk. This happens on the first READ, on random
access, and on every busy-path fork, because forks start with an empty slot. The
contiguous span is then head + request + tail. When head + tail > max chunk, the join at
`reader.rs:645` stops and the tail is a second pread. With 4/8/32 KiB this is rare. With
large-chunk profiles (chunks up to 16 MiB) it is common. This does not explain the second
`pread64` per READ measured in 54-07: under the default profile the overhang of head and
tail is rarely above 32 KiB, but the measured count is about 2 on every READ, also for
text.
**Fix:** `limit = (end - offset) + 2 * max` when the first piece is a `Part` that starts
before `offset`. Or compute the limit from the actual first and last chunk bounds.

### IN-02: A busy-path fork copies its tail chunk into a slot that is then dropped

**Fix status:** fixed in b7542fa1. A fork does not fill its slot (`FileReader::fills_slot` is false on a fork). The seed is a fork too, and it is only forked again. `fork_keeps_the_nodes_warm` checks that `slot_bytes` is 0 for the fork and above 0 for the reader on the same READ. A busy READ with no matching seed still opens a reader that fills its slot. That case is rare (the seed has another key).

**File:** `crates/chunk-store/src/file.rs:557-564`, `crates/slicefs/src/filesystem.rs:3340-3346`
**Issue:** A fork has an empty slot. When its READ ends inside a chunk, `read_into` copies
that whole chunk (up to max chunk, 16 MiB with large profiles) into the slot of the fork.
The fork is dropped right after the READ. This is a wasted allocation and copy for each
concurrent READ. It also adds to `slot_bytes`, so it distorts the copy counters used in
io-performance.md 8.2.
**Fix:** Add a flag (or a `read_into` variant) that does not fill the slot for a
throw-away fork. Or have the busy path return the fork's slot to the seed.

### IN-03: The seed store can go back to an older seed (a performance issue only)

**Fix status:** deferred. This is a performance issue only: the key check keeps the bytes right. The cost is a cold open of a busy READ until the next free READ. Fix it if a measurement shows such opens (`test_cold_reader_opens`).

**File:** `crates/slicefs/src/filesystem.rs:3356-3358`
**Issue:** The seed is stored after `drop(r)`. READ A forks S1 (key R1) and drops the
guard. READ B takes the reader, reopens it on R2, and stores S2. Then A stores S1. Now
the seed has R1 while the reader has R2, so busy READs of R2 make a cold open until the
next free READ. The bytes stay correct because of the key check.
**Fix:** Store the seed only if its key equals the key of the current reader. Or keep a
generation counter next to the seed.

### IN-04: Superseded buffers stay in `Fetching` after a retry or a gone pack

**Fix status:** test added in ffee5ec7 (`read_batch::a_pack_that_moves_between_two_reads_of_one_batch`, reader and writer, `Poison` pool). A backend wrapper calls `move_pack` after the first read of the batch. After 72543148 a retry reads after the filled bytes of the one extent buffer of the round, not into a new buffer. The drop of superseded bytes is deferred. That memory has a bound (`LOOKS` rounds, 3 tries) and occurs only on a bad read or a moved pack. The WR-02 bound says that it is for the path with no faults.

**File:** `crates/storage-engine/src/reader.rs:546-575`, `:656-688`
**Issue:** A pack can become NotFound after an earlier extent of the same pack already
set parts. Then all ids of that pack go to the next round, and the earlier extent and
decode buffers stay in `out.bufs` with no part pointing at them. Over `LOOKS` = 8 rounds
and 3 tries per extent, one READ can hold several superseded copies. The memory is
bounded, but it is not counted in any bound. No test covers "a pack goes away between
two extents of one pack" on the `_into` path with `Poison`. The existing relocate tests
go through the `get_many` wrapper.
**Fix:** Before a re-read, drop the parts (and buffers that no part uses) of ids that go
back to `todo`. Add a test with a backend that removes the pack after the first extent
read.

### IN-05: `Fetched::bufs()` is public and gives unchecked bytes of other objects

**Fix status:** fixed in 180c45dd (doc). `bufs()` is now `#[doc(hidden)]`. Its doc says: slice only ranges of parts, and never send a buffer as a whole. It stays `pub` because `ReadOut` (another crate) slices joined parts out of it. A `slice(b, range)` that asserts "inside one part" would fail on segments that join touching parts.

**File:** `crates/storage-engine/src/fetch.rs:57-61`
**Issue:** `bufs()` returns each `PooledBuf`, and `Deref` shows all filled bytes of an
extent. These include gap bytes of objects that were not asked for and not checked
(chunks of other files). The doc warns about this, but the API lets any caller of
`storage_engine` send them out. Only `ReadOut` needs access by index.
**Fix:** Make `bufs()` `#[doc(hidden)]` or `pub(crate)`, and give `ReadOut` a
`slice(b, range)` accessor that asserts the range is inside some part.

### IN-06: `get_many` callers now hold all extent buffers and the `Vec` copies at the same time

**Fix status:** deferred. The callers (`snap_make`, `build.rs`, `scrub_walk.rs`) are not on the READ path. Their batches are bounded (`BATCH` = 32, `read_bytes`), and WR-02 keeps their gap rule as before (each gap at most `read_gap`). The peak is about 2x a bounded batch, not O(file size). The change of `into_vecs`, and the `peak` accounting of snap_make, are work for those callers.

**File:** `crates/storage-engine/src/reader.rs` (`get_many`), `crates/storage-engine/src/writer.rs` (`get_many`, `get`)
**Issue:** `get_many` is now `get_many_into(...).map(Fetched::into_vecs)`. All extent
buffers (with gap bytes) and decode buffers stay alive until `into_vecs` has copied every
object. Before, each extent was dropped after its objects were copied out.

The callers are:
- `snap_make` (`GetMany`, `BATCH` = 32);
- `build.rs:388`;
- `scrub_walk.rs:280`.

For these callers the peak is now about 2x the batch plus the gap bytes, and the `peak`
accounting in snap_make counts only the `Vec`s. Also, `Writer::get` of an object in the
open pack now copies twice (into the decode buffer, then `to_vec`). Before, it copied
once.
**Fix:** Have `into_vecs` consume buffers in order and drop each buffer after its last
part. Or keep a direct `Vec` path for single-id `get`.

### IN-07: run.sh `cold-read` checks one script path but runs another one when the path has `..`

**Fix status:** fixed in a6b0e76f. A script path that is absolute or has `..` is refused before any docker command. The usage line says that the mode drops the page cache of the whole Docker VM. Checked: `/etc/hosts`, `../…` and `scripts/../…` are refused, and a path in the tree goes on.

**File:** `scripts/docker-linux-test/run.sh:163-164`, `:172-175`
**Issue:** The check is `[ -f "$REPO/$SCRIPT" ]` on the host, but the container runs
`/bench/$SCRIPT`. A `SCRIPT` with `..` passes the check on a host file outside the tree,
and the container then runs a different path (`/bench/../x` is `/x` in the container).
This is a mode the owner runs by hand, so the risk is low. But the comment says
"<script> is a path in the tree of run.sh", and the code does not enforce it. Also,
`--privileged` with `echo 3 > /proc/sys/vm/drop_caches` drops the page cache of the
shared OrbStack VM. Other containers that run at the same time (other worktrees) are
affected.
**Fix:** Reject paths that are absolute or that contain `..`:
`case "$SCRIPT" in /*|*..*) echo "cold-read: script must be a path in the tree" >&2; exit 2;; esac`.
Add a note in the usage text that the mode drops the VM page cache.

### IN-08: The busy path takes a blocking lock on the seed

**Fix status:** deferred. The hold times are short and do no I/O, and there is no deadlock risk (the review says so). A `try_lock` with a cold open as a fallback would add cold opens. Change the doc and the drop order with the next change of `read_root_with`.

**File:** `crates/slicefs/src/filesystem.rs:3341`, `:3358`
**Issue:** "A READ never waits for another" holds for the reader lock (`try_lock`), but
not for the seed lock. A busy READ does `shared.seed.lock()`. The holder is a READ that
forks the seed (it clones up to 16 node `Arc`s and the path) or a READ that stores a
seed. The store also drops the old seed under the lock, and that can free the last
`Arc<Node>`s. These hold times are short and do no I/O, so this is not a deadlock risk.
But the rule as written in `InodeReader`'s doc ("it never waits") is not exact.
**Fix:** Take the old seed out with `std::mem::replace` and drop it after the guard.
Change the doc to "never waits for I/O of another READ", or use `try_lock` on the seed
with a cold open as fallback.

## Fix verification

The runs used the checkout of `feature/54-read-plan-r1` in `slicefs-wt/54`, with no extra worktree, at 72543148:
- `cargo test -p storage-engine -p chunk-store`: all pass.
- `cargo test -p slicefs --test store_v11_fixture`: 4 passed.
- `cargo test -p slicefs --lib`: 563 passed.
- `cargo test -p slicefs-cli --test read_buffers_tests` (Poison pool, files read in turn): 3 passed.
- `cargo +1.100.0 clippy --locked -p storage-engine -p chunk-store -p slicefs --all-targets -- -D warnings -D clippy::allow_attributes_without_reason`: clean.
- `scripts/time-inventory.sh --gate`, `scripts/storage-inventory.sh --self-test`, `scripts/storage-inventory.sh --gate`, `scripts/fault-ledger.sh --strict`: all exit 0.
- `SLICEFS_TARGET_VOL=slicefs-target-54 scripts/docker-linux-test/run.sh smoke`: exit 0.

---

_Reviewed: 2026-12-16T04:46:53Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: deep_
