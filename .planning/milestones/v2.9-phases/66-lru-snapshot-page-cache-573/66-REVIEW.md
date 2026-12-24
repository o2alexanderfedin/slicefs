---
phase: 66-lru-snapshot-page-cache-573
reviewed: 2026-12-23T04:30:00Z
depth: standard
files_reviewed: 2
files_reviewed_list:
  - crates/storage-engine/src/snap_file.rs
  - crates/storage-engine/tests/dedup.rs
findings:
  critical: 0
  warning: 2
  info: 4
  total: 6
  necessity: 1
status: resolved
---

# Phase 66: Code Review Report

**Reviewed:** 2026-12-23T04:30:00Z
**Depth:** standard
**Files Reviewed:** 2
**Status:** issues_found

## Summary

Scope: `git diff origin/develop...HEAD -- crates`. This covers `PageCache` in `snap_file.rs` and the read-count tests in `tests/dedup.rs`.

The LRU slab list is correct. I traced each path and found no defect:

- **unlink and push_back:** they handle head, tail and a single-slot list. `get` does not move a slot that is already the tail.
- **Free slots:** `remove` frees the slot. `insert` reuses it. A re-put of a kept offset calls `remove(off)` before the eviction loop, so it gets its old slot back.
- **Byte count:** `remove` takes the old length off on a replace and on an evict. `insert` adds the new length once.
- **Page longer than the limit:** `put` returns before it takes the lock, so nothing is evicted.
- **Eviction loop:** it ends, because `page.len() <= max` and `head == NIL` means `bytes == 0`.
- **Bounded memory:** `fetch_new` (`snapshot.rs:1134-1136`) rejects `stored == 0` and `stored > raw`, so every kept page has at least 1 byte. Eviction runs before insert, so `slots.len()` is at most the number of pages that fit in `max` at one time (D-05).
- **Lock scope:** `SnapshotReader::fetch` (`snapshot.rs:1121-1129`) takes the lock in `get`, releases it, calls `fetch_new` with no lock held, and then takes the lock again in `put`. No backend read runs under the lock.

The tests are deterministic. They use a fixed xorshift seed and one thread, and they have no sleeps; the watchdog follows the existing pattern. I ran these tests and all pass:

- the 5 `snap_file` unit tests;
- the `dedup` test binary (10 tests);
- the `snapshot` test binary (12 tests, which include the existing `with_cache` users).

The mixed-lookup run gave the same numbers as the commit message: 638 re-reads of the dictionary page, and `too_soon = 0`.

The findings are about test strength and small quality items. None is a functional defect.

The necessity rubric (`necessity-review.md`) was read and applied. The project has no `CLAUDE.md` and no `.claude/skills/`.

## Narrative Findings (AI reviewer)

## Warnings

### WR-01: No test checks the slot bound or the free-slot reuse

**File:** `crates/storage-engine/src/snap_file.rs:140` (code), `crates/storage-engine/src/snap_file.rs:304-319` (test)
**Issue:** Phase 66 claims memory stays bounded at `max` bytes plus O(pages) bookkeeping (D-05). No test checks the bookkeeping part. Every assertion reads only `c.bytes()`. Suppose a change removes `self.free.push(i)` at line 140, or makes `insert` push a new slot instead of popping a free one. Then `slots` grows by one entry on every put, for the life of the open snapshot. All 5 unit tests and both dedup tests still pass, because the bytes stay within the limit. Also, no test checks the list itself: that a walk from head to tail visits `map.len()` slots and that `prev` and `next` agree.
**Fix:** The unit tests are in the same module, so they can lock the cache and read its fields. Add these checks to `the_cache_keeps_its_byte_limit`:
```rust
let k = c.lock();
// Pages have at least 1 byte; here the shortest page in the loop has 1 byte.
assert!(k.slots.len() <= 25, "{} slots", k.slots.len());
assert_eq!(k.slots.len(), k.map.len() + k.free.len());
let (mut n, mut i, mut prev) = (0, k.head, super::NIL);
while i != super::NIL {
    assert_eq!(k.slots[i].prev, prev);
    (prev, i, n) = (i, k.slots[i].next, n + 1);
}
assert_eq!((n, prev), (k.map.len(), k.tail));
```

### WR-02: Impossible-state guard: `Kept::remove` skips the byte update when a mapped slot has no page

**File:** `crates/storage-engine/src/snap_file.rs:137-139`
**Category:** necessity
**Issue:** `if let Some(page) = self.slots[i].page.take()` guards a state that cannot occur. A slot gets into `map` only through `insert` (lines 117-132), and `insert` always stores `page: Some(page)`. `page.take()` runs only here, after `map.remove(&off)`, so no mapped slot is ever `None`. The guard has a cost: if a later edit breaks the invariant, the code silently skips the `bytes` update and still pushes the slot to `free`. Then `bytes` drifts above the real total, and the cache keeps evicting too early. The same code in `index.rs:299` (`Pages::remove`) uses `.expect("a used slot has a page")`.
**Fix:** Do what `index.rs` does:
```rust
let page = self.slots[i].page.take().expect("a used slot has a page");
self.bytes -= page.len();
```

## Info

### IN-01: The slab LRU is a near copy of `index::Pages`

**File:** `crates/storage-engine/src/snap_file.rs:57-143`, `crates/storage-engine/src/snap_file.rs:173-189`
**Issue:** These parts are copied almost line for line from `index.rs` (`Pages` and the room-first loop in `PageCache::with`, `index.rs:306-345`):

- `NIL`
- `Slot`
- `unlink`, `push_back`, `insert` and `remove`
- the room-first eviction loop

D-02 lets the planner copy the code. But a later fix in one copy (for example the `expect` in WR-02) can be missed in the other.
**Fix:** Optional. Move the code into one `LruSlab<K, V>` (key, value, byte length) and use it from both caches. The callers keep their own lock and hash check.

### IN-02: The FIFO baselines cannot be measured again

**File:** `crates/storage-engine/tests/dedup.rs:603`, `:607`, `:638`, `:710`
**Issue:** `FIFO_READS = 11_816` and `FIFO_DICT_AGAIN = 1_965` were measured with the FIFO code, and Phase 66 deleted that code. If a later change alters the layout of the 49-16 base (`LOC_ENTRY`, the page header, `first_read`, the dictionary encoding), these numbers no longer describe FIFO. The two `<` assertions can then pass for the wrong reason, or fail for a reason that has nothing to do with the cache. `at_dict == 1` and `too_soon == 0` are the real structural checks of the LRU policy, and they do not depend on these constants.
**Fix:** Add a comment that names the commit where the constants were measured (the parent of `752172aa`). Or accept them as documentation only, and rely on `at_dict` and `too_soon` for the policy.

### IN-03: The re-put test does not show that a re-put replaces the page

**File:** `crates/storage-engine/src/snap_file.rs:335-347`
**Issue:** `a_second_put_of_a_page_counts_once` puts the same page again (same hash, same length). The doc of `put` (line 172) says that a page at a kept offset "takes its place". No test checks a re-put with another hash or another length. So a `remove` that kept the old hash, or that took off the new length, would not be found. Real readers cannot make two valid pages at one offset, so the risk is low.
**Fix:** Put `(off 1, hash [7;16], 5 bytes)` and then `(off 1, hash [8;16], 9 bytes)`. Assert that `bytes() == 9`, that `get(1, &[7;16])` is `None`, and that `get(1, &[8;16])` is `Some`.

### IN-04: Docs say "the lock covers only its map"

**File:** `crates/storage-engine/src/snap_file.rs:14-15`, `crates/storage-engine/src/snapshot.rs:1052-1053`
**Issue:** The lock now also covers the use-order list, and a hit changes that list. The intent of the text (no backend read under the lock) is still true, but the words are no longer exact.
**Fix:** Write "The lock of the cache covers only its map and use order; a miss reads with no lock held."

---

_Reviewed: 2026-12-23T04:30:00Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_


## Resolution (2026-12-23)

- WR-01: fixed. `check_slots` asserts used+free = slots, slots <= pages of the limit, the links, the map and the bytes; `the_slots_are_used_again_and_stay_linked` runs 500 puts/hits. Without `free.push(i)` the test fails (checked).
- WR-02: fixed. `remove` uses `.expect("a used slot has a page")`, as `index.rs` does.
- IN-01: kept (D-02 allows a copy; key and page types differ).
- IN-02: kept; the LRU checks (`at_dict == 1`, `too_soon == 0`) are the tests, the FIFO numbers are history.
- IN-03: fixed. `a_new_page_at_a_kept_offset_replaces_the_old_one`.
- IN-04: fixed. The comments in `snap_file.rs` and `snapshot.rs` say the lock covers the map and the use order, and no read.
