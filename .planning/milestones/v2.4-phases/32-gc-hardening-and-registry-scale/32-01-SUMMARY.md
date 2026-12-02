---
phase: 32-gc-hardening-and-registry-scale
plan: 01
subsystem: metadata
tags: [gc, registry, put_ref, chunk-store, forced-interleaving, rust]

requires:
  - phase: 31-registry-commits-and-format-9
    provides: Registry, put_ref / del_ref, commit_lock, RefChangeError::NotACommit
provides:
  - "ChunkStore::gc_state() and GcState { active, begun } (store lock only, never the GC lock)"
  - "RefChangeError::GcRunning { id, name, target }: a raw-hash put_ref while a GC runs is refused, names the ref, changes nothing"
  - "put_ref free path: the head commit or the target of a ref is made as before, also during a GC"
  - "crates/metadata/tests/ref_race_tests.rs (new; later plans add to it)"
affects: [32-02 closure verify and hook, 32-03 capture at GC start, 33 ref commands]

actuals:
  tokens: 4600
  tasks: 2
  commits: 2

plan_head_before: b87fb67c1d7ab15caadc523cb942ce8cff7dcf24
plan_head_after: 4bcde75e9f0e615b71f7f25a2445c010e4a155ed

tech-stack:
  added: []
  patterns:
    - "Protocol C: a target named by the head or a ref is published with no walk; any other target is refused while gc_state().active, checked under commit_lock with the refs lock released"
    - "gc_state takes only the store lock, so a ref change never waits for a sweep"

key-files:
  created:
    - crates/metadata/tests/ref_race_tests.rs
  modified:
    - crates/chunk-store/src/lib.rs
    - crates/metadata/src/store.rs
    - crates/chunk-store/tests/gc_tests.rs
    - crates/chunk-store/tests/gc_fault_tests.rs

key-decisions:
  - "Names: GcState, gc_state, gc_begun, GcRunning (Claude's discretion)"
  - "The error text prints the name property as ` (name)` after the ref id"

requirements-completed: [GC-02]

status: complete
---

# Phase 32 Plan 01: Raw-hash ref refused during a GC (protocol C) Summary

A `put_ref` of a raw commit hash while a GC runs now fails with `RefChangeError::GcRunning`, naming the ref id and its name property; the registry, the epoch and the segment files do not change. A ref to the head or to a target that a ref already names is made as before.

## What was built

- **chunk-store:** `Inner.gc_begun` (bumped, saturating, in the same store-lock hold that sets `touched` in `gc_begin` and `gc_begin_full`), `pub struct GcState { active, begun }` and `ChunkStore::gc_state()`. It reads `touched.is_some()` under the plain store lock. It does not take `self.gc` (held for a whole sweep) and does not use `lock_no_create`.
- **metadata `put_ref`:** after `commit_lock` is taken, `named` is computed in the existing `refs` block (head commit or any registry target). With `refs` released, if not named and `gc_state().active`, it returns `GcRunning`. `del_ref` is unchanged.
- **Tests:** `ref_race_tests.rs` (3 tests: refused and names the ref, made after the GC ends, head or named target made during a GC and kept through mark, sweep and a second GC); `gc_state_follows_every_gc_from_begin_to_end` (gc_tests); `a_failed_gc_finish_ends_the_gc_state` (gc_fault_tests).

## Commits

- f79a1c5 feat(32-01): refuse a raw-hash ref while a GC runs (GcRunning)
- 4bcde75 test(32-01): gc_state lifecycle through finish, full finish, abort and a failed finish

## Verification

- `cargo test -p metadata --test ref_race_tests`: 3 passed.
- `cargo test -p chunk-store --test gc_tests gc_state`: 1 passed; `--test gc_fault_tests`: 8 passed.
- `cargo test --workspace` (host): 1947 passed, 0 failed, 15 ignored.
- `cargo clippy --workspace --all-targets`: no warning in `crates/`.
- Acceptance greps (comments excluded): `pub fn gc_state` 1, `gc_begun` 6, `GcRunning` 2, `gc_state()` 1 in `store.rs`.
- `scripts/docker-linux-test/run.sh test`: exit 0, 2056 passed, 0 failed.

## Deviations from Plan

None - plan executed as written, with two small choices:
- The pacer in `gc_state_follows_every_gc_from_begin_to_end` holds a `&ChunkStore` and a `Cell<bool>` instead of an `Arc` and an atomic (same thread, simpler).
- Research assumption A5 held: no end path of a GC left `touched` set, so no `lib.rs` end-path fix was needed.

## Known Stubs

None.

## Threat Flags

None. T-32-01 (raw-hash ref during a GC) and T-32-02 (gc_state blocking behind a sweep) are mitigated as planned.

## Deferred

The closure verify, the recheck and the verify-to-publish hook come in plan 32-02; the capture at GC start in plan 32-03.

## Self-Check: PASSED

Files found: `ref_race_tests.rs`, both edited chunk-store test files, `lib.rs`, `store.rs`. Commits f79a1c5 and 4bcde75 are ancestors of HEAD.
