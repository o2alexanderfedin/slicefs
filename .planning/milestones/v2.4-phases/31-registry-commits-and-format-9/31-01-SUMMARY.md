---
phase: 31-registry-commits-and-format-9
plan: 01
subsystem: metadata
tags: [commit-object, segment-format, root-update, wal, rust]

requires:
  - phase: 30-prior
    provides: segment log with RootUpdate seeds, NodeWriter/NodeReader, finish_inner commit path
provides:
  - Commit object codec (commit.rs): canonical bytes, domain prefix, total decoder, write_commit / read_commit
  - RefId (registry.rs) with NIL and UUID text form
  - RootUpdate record v2 (RootState: owner, head commit, tree root, registry checkpoint bytes)
  - scan_store: one replay giving Head, snapshots and the write log; old loaders are wrappers
  - Every changing commit writes a commit object before the root record that names it
  - Unchanged-tree rule (CMT-02) and commit_head
  - Seed, non-FUSE load and rehash keep the parent chain
affects: [31-02 registry, 31-03 compaction removal, 31-05, 31-08 GC roots, 31-09 rehash, 31-10 snapshot removal]

actuals:
  tokens: 21000
  tasks: 2
  commits: 2

plan_head_before: 007a0248aab6da9ad3ea32fe42592fc63c737de0
plan_head_after: e63b7c706df77fbf1273f743a4bfaa11dd637a55

tech-stack:
  added: []
  patterns:
    - "Commit object put on the same NodeWriter as the root record, so the existing sync order makes it durable before RootUpdate"
    - "RootUpdate payload is versioned (v2) and decodes to None on any mismatch; the reader ends the segment on None"

key-files:
  created:
    - crates/metadata/src/commit.rs
    - crates/metadata/src/registry.rs
    - crates/metadata/tests/commit_tests.rs
    - crates/slicefs-cli/tests/commit_object_tests.rs
  modified:
    - crates/metadata/src/store.rs
    - crates/metadata/src/segment/mod.rs
    - crates/metadata/src/segment/switch.rs
    - crates/metadata/src/wal/mod.rs
    - crates/slicefs-cli/src/seed.rs
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/src/rehash.rs
    - crates/slicefs-cli/src/snapshot.rs

key-decisions:
  - "Unchanged tree is decided by the tree key against the head's tree key; the root record is still installed so the log rotates (2 segment files)"
  - "A detached store (new or load_from_root, no attach_refs) always writes its first commit object"
  - "mount does not read the head commit object: no GC path roots commit objects before plan 31-08, so it may be gone"
  - "Commit time is Unix seconds from the system clock; test_set_clock overrides it for tests"

patterns-established:
  - "RootState::empty_registry(owner, commit, root) is the single constructor for a store with no refs; plan 31-02 changes only its body"

requirements-completed: [CMT-01, CMT-02]

coverage:
  - id: D1
    description: "Every changing commit writes one commit object (tree, parents, time, node, message) before the RootUpdate that names it"
    requirement: CMT-01
    verification:
      - kind: unit
        ref: "crates/metadata/tests/commit_tests.rs#a_commit_writes_a_commit_object"
        status: pass
      - kind: unit
        ref: "crates/metadata/tests/commit_tests.rs#the_next_commit_names_the_first_as_parent"
        status: pass
    human_judgment: false
  - id: D2
    description: "A fresh scan_store reads the head back; seed, a non-FUSE load and a commit keep the parent chain"
    requirement: CMT-01
    verification:
      - kind: unit
        ref: "crates/metadata/tests/commit_tests.rs#scan_store_reads_the_head_back"
        status: pass
      - kind: integration
        ref: "crates/slicefs-cli/tests/commit_object_tests.rs#a_commit_after_seed_and_load_names_the_seed_commit_as_parent"
        status: pass
    human_judgment: false
  - id: D3
    description: "An unchanged tree writes no commit object, keeps the head, returns the same commit key, still rotates the log to 2 segment files"
    requirement: CMT-02
    verification:
      - kind: unit
        ref: "crates/metadata/tests/commit_tests.rs#an_unchanged_tree_writes_no_commit"
        status: pass
      - kind: unit
        ref: "crates/metadata/tests/write_log_tests.rs#each_commit_rotates_the_log_to_one_segment_and_keeps_snapshots"
        status: pass
    human_judgment: false
  - id: D4
    description: "Commit::decode never panics and rejects wrong prefix, version, trailing bytes, bad UTF-8; CommitStats does not count the commit object"
    verification:
      - kind: unit
        ref: "crates/metadata/src/commit.rs#random_bytes_never_panic"
        status: pass
      - kind: unit
        ref: "crates/metadata/tests/commit_counter_tests.rs"
        status: pass
    human_judgment: false

duration: ~50min
completed: 2026-11-30
status: complete
---

# Phase 31 Plan 01: Commit objects and RootUpdate v2 Summary

**Every changing commit now writes an immutable content-addressed commit object (tree, weak parents, time, node, message) before a versioned RootUpdate v2 record that names it; scan_store reads the head back, and seed, load and rehash keep the parent chain; an unchanged tree keeps the head commit.**

## Performance

- **Duration:** about 50 min (the start time was not recorded at the first tool call; the commit ledger was written about 35 min in)
- **Completed:** 2026-11-30T08:10Z
- **Tasks:** 2
- **Files modified:** 26 files in the plan range (4 new, 22 changed)

## Accomplishments

- `commit.rs`: canonical commit encoding with the `slicefs-commit-v1\0` prefix; a total decoder (checked lengths, 64 KiB message cap, UTF-8, no trailing bytes) with truncation tests at every length and a random-bytes proptest.
- `RootState` and the 0x02 record v2 (87 byte head plus registry bytes); `scan_store` is the one replay (`Head`, `StoreState`); `load_store_from_segments`, `scan_store_with_log` and `load_store_with_log` keep their signatures as wrappers, and the duplicated loop is gone.
- `finish_inner` puts the commit object on the same `NodeWriter` as the root record, so the existing sync order makes it durable before the record; `commit_root` (snapshot switch) and rehash write commits too.
- `head_commit`, `commit_head`, `attach_refs(RefsInit)`, `test_set_clock`; `commit()` and `finish_commit` still return the tree root.
- CMT-02: tree key equal to the head's tree key means no commit object, same head, same key returned, and the root segment is still installed (2 segment files).

## Task Commits

1. **Task 1: Tracer - commit object, RootUpdate v2, scan_store, seed and load** - `173f3fc` (feat)
2. **Task 2: Unchanged tree writes no commit object (CMT-02)** - `e63b7c7` (feat)

**Plan metadata:** the commit that adds this file (docs).

## Files Created/Modified

- `crates/metadata/src/commit.rs` - Commit, CommitError, write_commit, read_commit
- `crates/metadata/src/registry.rs` - RefId only
- `crates/metadata/src/segment/mod.rs` - RootState, Head, StoreState, scan_store, wrappers, RootState unit tests
- `crates/metadata/src/store.rs` - RefState, commit write in finish_inner, commit_root, head_commit, commit_head, attach_refs
- `crates/metadata/src/segment/switch.rs`, `wal/*` - `RootUpdate(RootState)` ripple
- `crates/slicefs-cli/src/{seed,mount,rehash,snapshot}.rs` - seed writes the head commit; loads attach the head; rehash writes a commit on the new tree
- `crates/metadata/tests/commit_tests.rs`, `crates/slicefs-cli/tests/commit_object_tests.rs` - new; other metadata tests changed for the record shape

## Decisions Made

See key-decisions. Also: `buffered.rs` `record_len` and `reader.rs` needed no edit (they already take the encoded length and call `parse_root_update`), though the plan listed them.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] Object-count assertion in a rehash unit test**
- **Found during:** Task 1 (`cargo test -p metadata --lib`)
- **Issue:** `rehash::tests::a_root_rehashes_to_the_same_tree` asserted that a first commit of a loaded root adds no object. It now adds the commit object.
- **Fix:** The assertion allows exactly the objects one probe node of the same size costs (the commit object), so a new tree object still fails it.
- **Files modified:** `crates/metadata/src/rehash/mod.rs` (not in the plan's `files_modified`)
- **Committed in:** `173f3fc`

**2. [Rule 1 - Bug] Hand-built v1 root payload in a segment test**
- **Found during:** Task 1
- **Issue:** `test_unknown_record_type_skipped` framed a raw 33-byte payload as record 0x02, which v2 does not decode.
- **Fix:** The payload is `RootState::encode()`.
- **Files modified:** `crates/metadata/tests/segment_tests.rs`
- **Committed in:** `173f3fc`

**3. [Process] Task 2 RED was not committed on its own**
- The task is `tdd="true"`, but the dispatch says commit code only when tests pass. RED was run and observed locally: after adding a pass-through `commit_head` stub so the tests compile, `an_unchanged_tree_writes_no_commit` and `a_change_after_an_unchanged_commit_links_to_it` failed on the planned assertion (`left == right: the same commit key`). GREEN is the `finish_inner` check. Tests and change are one commit. RED was not run through `gsd_run check tdd-red-evidence`, and the plan is `type: execute`, not `type: tdd`.

**4. [Process] Commit trailer**
- The dispatch asks for `Claude Opus 5.5`; the harness attribution reminder gave `Claude Sonnet 5.5`. The commits use the reminder's line. The orchestrator may want to amend.

---

**Total deviations:** 2 auto-fixed (both Rule 1) and 2 process notes.
**Impact on plan:** None on scope. Both fixes follow from the new record shape.

## Issues Encountered

- The first `cargo test` of Task 1 stopped at the first failing test binary, so later binaries ran only after the two fixes above. The final Task 1 `<verify>` line was run again in full before the commit.
- Full gate: `scripts/docker-linux-test/run.sh test` was green once on the Task 1 tree and once on the final tree (exit 0, no failed results).

## Known Stubs

None.

## Threat Flags

None. T-31-01 (total decoder), T-31-02 (prefix and version first) and T-31-03 (commit object put before `w.result()` and the existing syncs) are mitigated as planned. Until plan 31-08 no GC path roots commit objects, so a GC can free a head commit object; nothing reads one in this plan.

## Next Phase Readiness

- Plan 31-02 can make `RootState::empty_registry` emit the empty-registry checkpoint and add the rest of `registry.rs`; callers do not change.
- Plan 31-08 must root commit objects in GC (the head commit and rehash's new commit are unrooted today).
- `RootUpdate` v2 stays unreadable by older builds, as the no-compat rule allows.

## Self-Check: PASSED

- Files found: commit.rs, registry.rs, commit_tests.rs, commit_object_tests.rs
- Commits found: `173f3fc`, `e63b7c7` (both ancestors of HEAD)
