---
phase: 32-gc-hardening-and-registry-scale
reviewed: 2026-11-30T16:59:38Z
depth: deep
files_reviewed: 18
files_reviewed_list:
  - crates/chunk-store/src/lib.rs
  - crates/chunk-store/tests/gc_fault_tests.rs
  - crates/chunk-store/tests/gc_tests.rs
  - crates/metadata/src/gc/mod.rs
  - crates/metadata/src/registry.rs
  - crates/metadata/src/store.rs
  - crates/metadata/tests/gc_prolly_tests.rs
  - crates/metadata/tests/ref_race_tests.rs
  - crates/metadata/tests/ref_scale_bench.rs
  - crates/metadata/tests/segment_registry_tests.rs
  - crates/prolly/src/lib.rs
  - crates/prolly/src/tests.rs
  - crates/prolly/src/visit.rs
  - crates/slicefs-cli/src/filesystem.rs
  - crates/slicefs-cli/tests/registry_gc_tests.rs
  - docs/design/limits.md
  - docs/research/ref-scale.md
  - docs/user/limits.md
findings:
  critical: 0
  warning: 3
  info: 6
  total: 9
  necessity: 0
status: issues_found
fix_status: 3 warnings fixed, 5 info fixed (IN-06 in part), 1 info skipped (IN-04)
---

# Phase 32: Code Review Report

**Reviewed:** 2026-11-30T16:59:38Z
**Depth:** deep
**Files Reviewed:** 18
**Status:** issues_found

## Summary

Scope: `git diff 0990db0..HEAD -- crates benchmarks docs` (18 files; `benchmarks/` has no change). I followed the call chains into code outside the diff: `ChunkStore::gc_run`, `gc_groups` and `gc_group` (where `touched` is taken and the index install runs), `put` and `read` (where objects are touched), `contains`, `space_check`, `begin_commit` and `commit_cut_begin` (where `commit_lock` is taken), `online_gc.rs` (the WR-06 skip), and the offline `gc.rs` (the fallback to a partitioned GC).

**GC-02 protocol C has no Critical finding.** I traced each interleaving that the task lists. In none of them does a ref end up pointing at swept objects:

- **Raw-hash path.** The verify runs only when `gc_state().active` is false. The publish runs under `commit_lock` and needs `gc_state()` to equal the state read before the verify. `gc_begin*` bumps `begun` and sets `touched` in one store-lock hold.
  - A GC that begins after the recheck cannot capture before the publish ends: its `commit_cut` → `begin_commit` waits for `commit_lock`, so `gc_capture` sees the ref.
  - A GC that begins before the recheck changes the state, so the ref is verified again or refused.
- **Sweep window.** The sweep never runs with `touched == None` while the index still lists objects it will remove. In the last group of `gc_group`, `touched.take()` and `install_gc` run under the same store-lock guard (lib.rs:2799-2852). The pack-file removal after that only removes objects the index no longer lists, so `contains` already answers false.
- **Failed finish.** `gc_abandon` or a failed install clears `touched` only after the earlier groups have installed their tombstones, so a later verify sees the swept state.
- **`gc_abort`.** It takes `self.gc`, so it cannot overlap a sweep.
- **Free path ("named").** It is computed and published under one `commit_lock` hold. `del_ref` and `begin_commit` (the only place that moves the head at runtime, store.rs:1486) need that lock too. So a named target is either a root of the capture or floor, or a commit whose objects were put during the GC (and so touched; dedup puts touch too, lib.rs:1916).
- **Partitioned GC.** Between parts `active` is false, so a raw-hash ref is verified against the swept state of the last part and then captured by the next part. The floor head is not kept, which is correct: anything that still names it is in the current registry.
- **Offline GC.** It runs in a separate process under the store lock, where no `put_ref` caller exists.

**Floor capture (32-03) is correct.** The order in `gc_start_with` is: `commit_cut`, `flush_wal`, `gc_capture`, `drop(gate)`. There is one floor per `gc_online_paced` run, used by the exact try and every part. `gc_roots_with_floor` keeps both ends of a moved ref. One small behavior change is noted under IN-02.

**Visited set (32-04) is correct.** A node is recorded only after it loaded. Strict walks end the whole mark on any error, and a stop also ends the mark. The set is per map, because the leaf callbacks differ by map. A fresh set is made per call and per part. Scrub (lenient) and `tree_nodes` pass `None`. The `RefCell` borrows in `walk_tree` never nest. The marked set cannot change.

**The weak parts are the cost model and the starvation behavior around these mechanisms, not safety:**

- The temp-space estimate assumes leaves are in the set. That stops being true at a few million files, so the estimate falls short by about 18x there (WR-01).
- The `begun` counter that protocol C relies on is not bumped on every sweep path the chunk-store API accepts (WR-02).
- A raw-hash `put_ref` on a large state can starve behind a periodic online GC (WR-03).

**Bench and docs (32-05):** the numbers match the bench output format and the summary log, and the docs contain no local paths. There are two small accuracy problems (IN-05).

## Fix Status (2026-11-30)

| Finding | Status | Commit |
|---|---|---|
| WR-01 | fixed | b43ba9d |
| WR-02 | fixed | 4fe2429 (clippy follow-up ec0ceeb) |
| WR-03 | fixed (error text; no verify-pending counter) | 7b5e316 |
| IN-01 | fixed | d405e2b |
| IN-02 | fixed (comment) | d405e2b |
| IN-03 | fixed (docs) | d405e2b |
| IN-04 | skipped (needs a new bench run; Phase 33) | - |
| IN-05 | fixed | d405e2b |
| IN-06 | fixed in part (I/O errors; `contains` index errors still "missing") | d405e2b, test 74cb640 |

Verification ran in the main checkout (no worktree): the crate tests of
chunk-store, metadata and four GC test files of slicefs-cli on macOS; the CI
clippy command on the pinned `RUST_STABLE` 1.100.0 for the whole workspace
(clean after 431d931, which fixes an older lint in `rehash_tests.rs`); and
`scripts/docker-linux-test/run.sh test` on Linux at 431d931: 2,087 passed, 0 failed,
16 ignored, in 101 test binaries (122 of the passed tests are the vendored fuser tests).

## Warnings

### WR-01: Temp-space estimate assumes leaves are in the visited set; past the leaf quota it is about 18x too low

**Status:** fixed — commit b43ba9d. `temp_keys` counts 131,072 keys (one level-1 subtree of the manifest and xattr maps, with slack) for each extra root when the largest root has more than 65,536 × 64 sorter keys (about 2M files), else 4,096; never more than the sum. Docs say it (limits.md, ref-scale.md). Test: `temp_keys_past_the_leaf_quota_counts_a_level_1_subtree_for_each_extra_root`. Known limit: the switch looks at the largest root only, but all roots of one mark share the leaf quota; near the ref cap the quota can fill below about 2M files, and extra roots whose changes reach the same level-1 node are then counted low. Not widened, because a wider rule would refuse the measured 10,000-ref case; the per-write space check still stops the mark before the disk is full.

**File:** `crates/metadata/src/gc/mod.rs:87-108` (`EXTRA_ROOT_KEYS`, `temp_keys`), `crates/metadata/src/gc/mod.rs:150-209` (`Seen`, leaf quota)

**Issue:** `EXTRA_ROOT_KEYS = 4,096` assumes that an extra root sharing a state walks "only its changed path", so it pushes about one manifest leaf of keys (comment at :86-92). That holds only while all shared leaves are in `Seen`.

- **When it stops holding.** Leaves are recorded first-come, in walk order (manifest map first), up to `max / 4 = 65,536`.
  - The measured 1M-file state has 30,290 objects, nearly all prolly nodes (`bulk_store` shares content per group). That is about 30k leaves per 1M files over the five maps.
  - So the leaf quota is full at about 2M files. The manifest map, walked first, keeps its leaves only up to about 65,536 × ~190 entries ≈ 12M files.
- **What happens past that point.** An extra root's changed manifest path ends in a level-1 node whose sibling leaves were never recorded. The walk loads all of them (~190 leaves × ~190 entries). That is about 36k manifest reads and about 72k sorter keys per extra root, against the 4,096 estimated.
  - At 10,000 refs that is about 720M keys more than the estimate (KEY_BYTES each, twice for the last merge): tens of GB of temp files that `check_temp_space` does not count.
- **Failure scenario.** A store of about 20M files with 2,000 refs.
  1. `check_temp_space` passes.
  2. The exact mark runs for a long time.
  3. The per-write space check then fails with `StorageFull`.
  4. `gc_exact_paced` / `gc::gc_exact` fall back to a partitioned GC, which walks every root again for each part.
- **What does not happen.** The disk does not fill: `space_check` keeps `gc_tmp_reserve`. The cost is a long wasted exact mark plus the fallback, where the pre-phase estimate (sum of roots) would have chosen the partitioned GC at once.
- **The roots that share little.** Unrelated roots (a raw-hash ref to an old state) are also under-counted: largest + 4,096 instead of the sum. The doc comment at :117-120 states this, so it is a known trade-off.
- **The docs.** The `SEEN_CAP_BYTES` comment (:150-153, "At 1B files the internal nodes ... fit") and docs/design/limits.md:86-95 present the set as sufficient at large scale, but only internal nodes fit. ref-scale.md:106-112 does admit the leaf effect for time, but not for the temp estimate.

**Fix:** Make the per-extra-root amount depend on whether the leaves can fit. For example, estimate the largest root's leaf count from `referenced_estimate` and the average leaf fan-out, and fall back to a per-root cost of one level-1 subtree when it is above the leaf quota:

```rust
// in check_temp_space, after `estimates`:
let largest = estimates.iter().copied().max().unwrap_or(0);
// ~190 entries per leaf, 2 keys per manifest entry (see EXTRA_ROOT_KEYS)
let leaves = largest / (2 * 190);
let per_extra = if leaves as usize > SEEN_CAP_BYTES / SEEN_ENTRY_BYTES / 4 {
    2 * 190 * 190 // the sibling leaves under one changed level-1 node
} else {
    EXTRA_ROOT_KEYS
};
let keys = temp_keys_with(estimates, file_roots.len() as u64, per_extra);
```

Also say in docs/design/limits.md that past about 2M files (all maps), or about 12M files (manifest map), each extra ref costs one level-1 subtree, both in time and in temp space.

### WR-02: Protocol C's "same `gc_state` ⇒ no sweep" is not enforced by the chunk store: `gc_finish*` accepts a GC that never began and does not bump `begun`

**Status:** fixed — commit 4fe2429. Every `gc_finish*` refuses (I/O error, nothing changes) when no GC began: no begin, after `gc_abort`, or a second finish. So every sweep comes after a `begun` bump. Test: `every_gc_finish_refuses_a_gc_that_never_began` (all six finish entry points). Clippy follow-up: ec0ceeb.

**File:** `crates/chunk-store/src/lib.rs:2612-2616` (`gc_run` start), `:2284-2287`, `:2331-2334` (`gc_begun` bumped only in `gc_begin*`), `crates/metadata/src/store.rs:1574` (the recheck)

**Issue:** `put_ref` publishes a verified raw-hash target when `self.cs.gc_state() == s0`, with `s0.active == false`. That is safe only if every sweep is between a `begun` bump and the end of `touched`.

- `gc_run` explicitly tolerates a missing begin: `inner.touched.take().unwrap_or_else(Touched::exact)`, then it sets `touched = Some(...)` itself.
- So a `gc_finish*` / `gc_finish_paced` called after `gc_abort` (or with no `gc_begin`) sweeps with `begun` unchanged.

**Failure scenario:**

1. `put_ref` reads `s0 = {active: false, begun: n}` and verifies the closure.
2. A caller runs `gc_finish_exact(ids, boundary)` without a begin, and it sweeps part of the target.
3. `gc_state()` is `{false, n}` again, equal to `s0`, so the ref is published to a swept target.

No caller in the repo does this today: every path calls `gc_begin*` first (filesystem.rs:2435, gc.rs:134/151, run_partitioned). So the hole is latent. But the invariant that GC-02 rests on lives in a different crate, behind a public API that accepts the bad sequence quietly, and Phase 33 adds callers.

**Fix:** Make the counter cover the sweep itself, or refuse a finish with no begin:

```rust
// gc_run, step (1):
let mut inner = self.held(holds);
let Some(touched) = inner.touched.take() else {
    return Err(Error::Io(io::Error::other("gc_finish without gc_begin")));
};
inner.check()?;
inner.touched = Some(Touched::exact());
```

At the least, bump `inner.gc_begun` here too, and add a test that `gc_state()` differs before and after any `gc_finish*`.

### WR-03: A raw-hash `put_ref` can starve behind the periodic online GC on a large state; the error then says "a GC is running" when none is

**Status:** fixed (error text) — commit 7b5e316. At the retry limit `put_ref` reads `gc_state` again: a running GC still gives `GcRunning`; otherwise the new `GcChangedDuringVerify` (the GC state changed during the verify; retry later), which names the ref. Not done: the "ref verify pending" counter that defers a due GC (outside the scope of this fix pass; no retry loop added). Tests: `a_gc_during_each_verify_refuses_the_ref_with_a_changed_state_error`, `a_gc_still_running_at_the_retry_limit_is_gc_running`.

**File:** `crates/metadata/src/store.rs:1556-1608`

**Issue:** The verify walks the whole state with no lock (`verify_closure` → `for_each_referenced` with no visited set, plus `contains` for every chunk of every value). That is at least the 3.95 s one-root mark at 1M files, and it grows linearly. The verify is thrown away if any GC begins during it. After two verifies, or whenever a GC is active at the start of a round, the call fails with `GcRunning`.

Nothing makes the GC wait for a pending ref verify. The online GC thread starts due GCs on its own schedule (`online_gc.rs:286-310`), and on a large store a GC run lasts minutes. So a raw-hash ref has to fit a full verify into a gap between GCs, and do so within two tries.

**Failure scenario:** On a 100M-file store:

- The verify takes several minutes.
- The GC is due often while writes continue.
- Phase 33's `slicefs tag <hash>` fails with `GcRunning` again and again.

Also, when the state changed because a GC began *and ended* during the second verify (round 3, `verifies == 2`, store.rs:1589-1591), the error text says "a GC is running ... retry after the GC" while no GC runs.

**Fix:** Add a small "ref verify pending" counter (an `AtomicUsize` on the metadata store) that `gc_start_with` checks before it starts a *due* (not requested) GC. While the counter is non-zero, defer the due GC by one poll; this does not change correctness. Also return a distinct error or text when the refusal comes from the retry limit rather than from an active GC (for example `GcRunning { .. }` only when `s0.active`; otherwise "a GC ran during the verify twice; retry"). Phase 33 should document the verify cost (see IN-04).

## Info

### IN-01: Unreachable `let Some(capture) = capture else` branch

**Status:** fixed — commit d405e2b. One `map` and one `match`; the capture still runs after `commit_cut` and before the gate is dropped.

**File:** `crates/slicefs-cli/src/filesystem.rs:2469-2478`

**Issue:** `capture` is `committed.is_ok().then(...)`, and the `if let Err(e) = committed` return comes before it. So `capture` is always `Some` at :2475, and the "GC start: no registry capture" branch is dead code.

**Fix:** Bind it in one match instead:

```rust
let committed = committed.map(|root| (root, self.meta.gc_capture()));
drop(gate);
let (_, capture) = committed.map_err(|e| { self.content.gc_abort(); (false, format!("GC start: commit failed: {e}")) })?;
```

### IN-02: The WR-06 slot is now set before the roots are read; a GC that fails on its roots now records a state, and the comment says it does not

**Status:** fixed (comment) — commit d405e2b. The behavior is kept; the comment in online_gc.rs now says a GC that failed on its roots leaves the state of its capture.

**File:** `crates/slicefs-cli/src/filesystem.rs:2485-2492`, `crates/slicefs-cli/src/online_gc.rs:316-318`

**Issue:** Before this phase, `gc_roots_at` was set only when the roots were read successfully. Now `get_or_insert` runs before `gc_roots_from`. So a GC whose registry roots fail (`MissingCommit`) leaves `(head tree, epoch)` in the slot. After one recheck run, the GC thread then skips due GCs until something changes, where before it retried every interval.

The effect is harmless, arguably better: the GC would fail the same way again. But the comment at online_gc.rs:317-318 ("A GC that took no roots leaves no state") is now wrong for this path.

**Fix:** Move the `get_or_insert` after a successful `gc_roots_from`, or update the comment.

### IN-03: The `Seen` RAM cap is counted at 64 B per entry; std `HashSet<ObjectId>` (33-byte IDs) uses up to about 78 B steady and about 117 B during a resize

**Status:** fixed (docs) — commit d405e2b. The count of 64 B per entry and the cap of 262,144 entries are kept (WR-01 uses the leaf quota). The code comment and the docs now say about 18 MiB when full and up to about 27 MiB while a table grows.

**File:** `crates/metadata/src/gc/mod.rs:155-159`, `docs/design/limits.md:89`, `docs/research/ref-scale.md:106`

**Issue:** `ObjectId` is 33 bytes (lib.rs:67-73), so a hashbrown bucket is 34 B. The bucket count is `next_pow2(n * 8 / 7)`, so steady cost is about 39-78 B per entry. When a table doubles, the old and new tables exist together: about 117 B per entry at that moment.

With 262,144 entries mostly in one map (manifest internal nodes plus leaves), the set takes about 18 MiB steady and about 27 MiB at the resize. The docs say "at most 16 MiB in total". It is still a constant bound, so the memory rule holds, but the documented number is too low.

**Fix:** Either set `SEEN_ENTRY_BYTES` to about 80 (the cap is then about 210k entries), or keep the count and change the docs to "about 16-27 MiB".

### IN-04: Raw-hash `put_ref` verify cost is not measured or documented

**Status:** skipped. A timed raw-hash verify at the largest bench size needs a new bench run (about 20 minutes) and its numbers in the docs; Phase 33, which adds the caller, should measure it.

**File:** `crates/metadata/tests/ref_scale_bench.rs:116-125`, `docs/design/limits.md:100-104`

**Issue:** The bench makes every tag on the free path ("no verify walk"). The docs say a raw-hash ref "is verified first (its commit and the whole state it names must read)", but give no cost. The cost is O(state): one full strict walk plus `contains` for every chunk, with no visited set and no stop. Phase 33 commands will call this path, and WR-03 depends on that cost.

**Fix:** Add one timed raw-hash `put_ref` (of a non-head commit) to the bench at the largest size. Record the result in ref-scale.md and in the limits bullet.

### IN-05: Small accuracy problems in the bench and research docs

**Status:** fixed — commit d405e2b. Short answer says "95 to 104 ms (85 ms with 1 ref)"; the bench doc says about 20 minutes; ref-scale.md, design/limits.md and user/limits.md say the 1M-file state shares its content, so the mark time is the tree walk.

**File:** `docs/research/ref-scale.md:9-10`, `crates/metadata/tests/ref_scale_bench.rs:10`

**Issue:**

- The short answer says a commit with 10,000 refs "takes 95 to 104 ms, the same as with 1 ref". The table and the section at :80-83 say 85 ms with 1 ref (about 10-20% less).
- The bench module doc says "a full run takes about an hour", but the recorded run took 1,194 s.
- The "1,000,000-file state" has 30,290 objects (content is shared per group). That is fine for node counts, but say it next to the mark numbers, so that nobody reads 3.95 s as the mark of a real 1M-file store with distinct content.

**Fix:** Change the short answer to "95 to 104 ms (85 ms with 1 ref)". Change the bench doc to "about 20 minutes on the recorded host". Add "content is shared; the mark time is the tree walk" next to the mark numbers.

### IN-06: `TargetUnresolved` also reports transient read errors as "not whole in the store"

**Status:** fixed (in part) — commit d405e2b. A read I/O error or a store wait timeout during the verify is now `RefChangeError::Store(MetaError::Io)`, not `TargetUnresolved`. Left as is: `ChunkStore::contains` still answers false on an index read error, so that case is still "missing". Test (commit 74cb640): `verify_closure_keeps_a_read_io_error_an_io_error` (a `MemIo` store with failing reads; it fails without the fix). The `put_ref` mapping itself is not tested end to end: its commit read comes first and uses the same reads.

**File:** `crates/metadata/src/gc/mod.rs:347-361`, `crates/metadata/src/store.rs:1596-1601`

**Issue:** `check_value` and the walk map every `MetaError` from a read to `TargetUnresolved`. That includes I/O errors, the `timed_out` store waits, and an index read error (`contains` returns false on `Err`, lib.rs:3471-3473). A caller (Phase 33) that shows "is not whole in the store" will tell the user that the commit is lost when the store was only busy or had a transient EIO. The `reason` text tells the cases apart, but the variant does not.

**Fix:** Keep `TargetUnresolved` for `chunk_store::Error::Missing` / "object ... is missing", and return `RefChangeError::Store(e)` for I/O errors from the verify.

---

_Reviewed: 2026-11-30T16:59:38Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: deep_
