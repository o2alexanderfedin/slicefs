---
phase: 32-gc-hardening-and-registry-scale
plan: 03
subsystem: metadata
tags: [gc, registry, capture, floor, partitioned-gc, forced-interleaving, rust]

requires:
  - phase: 32-gc-hardening-and-registry-scale
    provides: "put_ref protocol C: GcRunning, closure verify, gc_state recheck (plans 32-01, 32-02)"
provides:
  - "Registry::gc_roots_with_floor: roots of the floor entries plus the current entries not in the floor"
  - "GcCapture { registry, head, epoch }, DictMetadataStore::gc_capture (copy, no I/O), gc_roots_from(floor, capture) (commit reads, no lock)"
  - "gc_start_with(exact, floor): capture after commit_cut and before drop(gate); one floor per gc_online_paced run"
  - "metadata::gc::run_partitioned_with as doc-hidden pub; SliceFsFilesystem::test_gc_partitioned(parts, stop, before_part)"
affects: [32-04 mark cost, 32-05 registry scale, 33 ref commands]

actuals:
  tokens: 14000
  tasks: 2
  commits: 2

plan_head_before: 271d0fe
plan_head_after: 17863bc

tech-stack:
  added: []
  patterns:
    - "Capture is a copy under the gate hold; commit objects are read after the gate is dropped"
    - "The first capture of a run is a floor: each part roots floor + current registry + current head"

key-files:
  created: []
  modified:
    - crates/metadata/src/registry.rs
    - crates/metadata/src/store.rs
    - crates/metadata/src/gc/mod.rs
    - crates/slicefs-cli/src/filesystem.rs
    - crates/slicefs-cli/tests/registry_gc_tests.rs

key-decisions:
  - "Names: gc_roots_with_floor, GcCapture, gc_capture, gc_roots_from, gc_partitioned, test_gc_partitioned (Claude's discretion)"
  - "The capture is taken only when the commit cut succeeded (an Option); the failed-cut path aborts the GC as before"

requirements-completed: [GC-02]

status: complete
---

# Phase 32 Plan 03: Registry capture inside the gate hold, floor per run Summary

An online GC now copies the registry, the head and the registry epoch once per part, inside the exclusive gate hold, after `commit_cut` returns. The first copy of the run is a floor. Every later part (and the partitioned fallback after a failed exact try) roots the floor plus the current registry and the current head. A ref deleted during the run keeps its objects until the run ends. A ref or head commit made between parts is never swept.

## What was built

- **`Registry::gc_roots_with_floor`:** floor entries first, then current entries whose `(id, target)` is not in the floor (an unchanged ref is read once), then the mounted pair. Same strict `MissingCommit` error. `collect_roots` now takes an iterator of entries, so `gc_roots`, `gc_roots_lenient` and the new function share it.
- **Store:** `GcCapture`, `gc_capture` (clone under `refs`, no I/O), `gc_roots_from` (reads commit objects with no lock held, error text "GC roots: ..."). `gc_roots()` is built on the two. `gc_roots_at` is removed (no caller left).
- **`filesystem.rs`:** `gc_start_with(exact, floor)` copies after `commit_cut` and before `drop(gate)`; roots are read after the gate is dropped. The WR-06 pair is `(capture head tree, capture epoch)` and the first one of the run is kept. `gc_online_paced` owns `floor` and passes it to `gc_exact_paced` and to the new `gc_partitioned`. `test_gc_partitioned` (doc hidden) runs 2 or 3 parts with a callback before each part.
- **`gc/mod.rs`:** `run_partitioned_with` is `#[doc(hidden)] pub`.

## Tests

- `registry.rs`: 4 `gc_roots_with_floor_*` unit tests (floor-only and current-only refs, moved ref keeps both ends, floor equal to registry equals `gc_roots`, missing target in either part).
- `registry_gc_tests.rs` (14 tests, 2 new, 12 kept):
  - `refs_made_moved_and_deleted_during_an_online_gc_lose_nothing`: a tag is made, the pin moves, the temp ref goes and the head moves between `gc_start` and the mark; the captured registry and the final registry both read back, in RAM and from the closed store; `take_gc_roots_at` gives the epoch of the capture.
  - `refs_made_moved_and_deleted_between_parts_lose_nothing`: the same change before part 2 of a 2-part and of a 3-part run; one start per part.
- Mutation checks: a floor replaced by the current copy at each start makes the partitioned test fail (the deleted temp ref is swept); roots from the floor only (current registry and head dropped) makes it fail (the tag made between parts is swept). Source restored after each.

## Commits

- 0470c49 feat(32-03): floor roots of a registry and a lock-only capture (GcCapture, gc_capture, gc_roots_from)
- 17863bc feat(32-03): capture the registry inside the gate hold, one floor per GC run

## Verification

- `cargo test -p metadata --lib registry`: 22 passed. `--test gc_tests --test gc_prolly_tests --test ref_race_tests`: 8, 3, 11 passed.
- `cargo test -p slicefs-cli --test registry_gc_tests`: 14 passed. `--test gc_online_tests`: 5, `--test gc_cli_tests`: 17, `--test gc_sweep_tests`: 2 passed.
- `cargo test --workspace` (host): 1961 passed, 0 failed, 15 ignored (was 1955).
- `cargo clippy --workspace --all-targets`: no warning in `crates/` (two existing warnings in `benchmarks/prolly-bench`).
- Acceptance greps (comments excluded): `gc_roots_with_floor` 1, `gc_capture` 1, `gc_roots_from` 1, `run_partitioned_with` 1 and `gc_roots_at` 0 in store.rs; order in `gc_start_with` is `commit_cut() gc_capture() drop(gate)`; `meta.gc_roots_at()` 0; `floor` 3 in `gc_online_paced`.
- `scripts/docker-linux-test/run.sh test`: exit 0, 2070 passed, 0 failed, 15 ignored.

## Deviations from Plan

**1. Ledger.** The `gsd-plan-head-before` ledger file was not written; `plan_head_before` is the HEAD at plan start (271d0fe) and `git rev-list --count 271d0fe..HEAD` gives 2 (before the docs commit).

**2. Task 1 commit has a temporary wrapper.** To keep the workspace compiling after Task 1, the Task 1 commit holds `gc_roots_at` as a thin wrapper; the Task 2 commit removes it, as the plan says. No gate effect.

**3. Exact-case test strength.** The exact-GC test cannot tell a floor from the current copy: every ref change happens after the start, so the start's own roots keep everything. The floor and current-registry parts are proven by the partitioned test and its two mutation checks.

## Known Stubs

None.

## Threat Flags

None. T-32-08 (head or ref made between parts), T-32-09 (ref published between `gc_begin` and the capture) and T-32-10 (commit reads under the gate) are mitigated as planned.

## GC-02 status

All parts hold: a raw-hash ref is refused during a GC and verified before publishing (32-01, 32-02); the registry is captured inside the gate hold after `commit_cut`, and the first capture is the floor of the run (32-03, decision A1).

## Self-Check: PASSED

Files found: the five modified files and this summary. Commits 0470c49 and 17863bc are ancestors of HEAD.
