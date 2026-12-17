---
phase: 54-read-plan-and-pooled-buffers
plan: 01
subsystem: pools, storage-engine, slicefs (composition root)
tags: [READ-02, buffers, pools, di, safety]
status: complete
requires: []
provides:
  - pools::BufferPool, BufferStats, ByteClasses, NoBuffers, PooledBuf, Poison, POISON
  - storage_engine::Buffers, BUFFER_CLASSES, DEFAULT_BUFFER_BYTES, Store.buffers
  - ChunkStore::buffers, App::buffers, AppBuilder::buffers
affects: [54-03, 54-04, 54-05, 54-06]
tech-stack:
  added: []
  patterns: [domain service over a pools trait (as Codecs), guard that owns an Arc of its pool, poison test decorator]
key-files:
  created:
    - crates/storage-engine/src/buffers.rs
  modified:
    - crates/pools/src/lib.rs
    - crates/storage-engine/src/lib.rs
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/src/conformance/model.rs
    - crates/slicefs/src/app.rs
    - crates/slicefs/src/opener.rs
    - crates/chunk-store/src/engine.rs
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/config.rs
    - crates/slicefs-cli/src/cli.rs
    - docs/user/config.md
decisions:
  - "PooledBuf keeps the Vec length as the high-water mark of initialized bytes and a separate filled count; only [0, filled) is readable, and area() zero-fills only past the high-water mark"
  - "ByteClasses keeps held_bytes inside the same Mutex as the idle lists, so the cap check and the push are one step"
  - "PooledBuf::commit may be called more than once for one area (it lowers the open area length); a commit past the area panics"
metrics:
  duration: 16 min
  completed: 2026-12-16
actuals:
  tokens: 11400
  tasks: 3
  commits: 7
plan_head_before: e4226a0eed98e516a16fe8936522e8169292af9c
plan_head_after: aa806eff304ec16274ad5104d0ffbe4a92542eda
---

# Phase 54 Plan 01: Byte pool and Buffers service Summary

A byte-capped pool of `Vec<u8>` in 2 size classes (192 KiB, 1152 KiB; 2 MiB idle cap) with a guard that shows only the bytes written since its take, wired as `Buffers` from `App` into every store, switched off by the existing `pools` key, counted on the unmount `pools:` line, and proven free of stale bytes by a poison decorator.

## What was built

- `pools` crate (std only, no `unsafe`): `BufferPool` trait, `BufferStats` (Display `hits=.. misses=.. returns=.. dropped=.. held=.. held_bytes=..`), `ByteClasses` (size classes, byte cap, drop of too-large or too-small buffers, `Shrink` largest class first), `NoBuffers`, `PooledBuf` (owns `Arc<dyn BufferPool>`; `take`, `area`, `commit`, `extend_from_slice`, `filled`, `Deref`, `len`, `is_empty`, `into_vec`, Drop gives back also on unwind, Debug shows only the filled length), `Poison` and `POISON = 0xA5`.
- `storage_engine::Buffers` (`new`, `pooled`, `none`, `take`, `stats`, `Default`, `Debug`), `BUFFER_CLASSES`, `DEFAULT_BUFFER_BYTES` (derivation in the doc comments), re-exports of the pool types, `Store.buffers` (pooled in `Store::new`; `Default` in the conformance model literal).
- `App::buffers`, `AppBuilder::buffers`; `build()` picks `Buffers::none()` with `pools = false`; `open_store` sets `store.buffers = self.buffers()`; `ChunkStore::buffers()`.
- Unmount line: `pools: compress ... decompress ... buffers hits=.. misses=.. returns=.. dropped=.. held=.. held_bytes=..` (prefix unchanged, one line).
- New text of the `pools` key in `--pools` help, `HostConfig::pools` doc and `docs/user/config.md` (table row kept).

## Commits

| Task | Commit | Message |
|---|---|---|
| 1 (tracer) | 9245fcc3 | feat(54-01): byte pool, Buffers service and Store.buffers |
| 2 RED | dcc3e478 | test(54-01): add failing tests for Buffers in App and the pools line |
| 2 GREEN | 0e84f163 | feat(54-01): App gives its Buffers to every store; pools line shows them |
| 3 RED | 21b7e0ac | test(54-01): add failing stale-bytes tests over a poison pool |
| 3 GREEN | 344a627d | feat(54-01): Poison fills returned buffers; new text of the pools key |
| - | 46bd0a30 | docs(54-01): complete byte pool and Buffers service plan (first SUMMARY) |
| 3 fix | aa806eff | docs(54-01): same pools facts in HostConfig doc; plain config.md text |

## Verification

- `cargo test -p pools --lib`: 23 passed.
- `cargo test -p storage-engine --lib buffers`: 5 passed.
- `cargo test -p slicefs --lib opener`: 7 passed (incl. `the_store_uses_the_buffers_of_the_builder`, `the_key_pools_off_gives_buffers_with_no_pool`).
- `cargo test -p slicefs --lib the_pools_line`: 1 passed.
- `cargo test -p slicefs-cli --test flusher_tests the_flusher_lowers_the_total`: 1 passed (file not edited).
- `cargo build -p metadata`, `cargo build -p slicefs-cli`, `cargo test --no-run` for pools, storage-engine, chunk-store, slicefs, metadata: ok.
- `scripts/time-inventory.sh --gate`, `scripts/storage-inventory.sh --gate`, `scripts/fault-ledger.sh --strict`: exit 0.
- `python3 -I scripts/docs-check.py pages docs/user/config.md`: `pages: ok`.
- All acceptance greps of the 3 tasks give the expected counts (`unsafe|set_len` in pools: 0).
- Tracer gate after Task 1: verify commands re-run, all pass.
- `cargo clippy -p pools -p storage-engine -p chunk-store -p slicefs -p slicefs-cli --all-targets`: no warning in the changed files (one old warning in `slicefs-cli/tests/multi_handle_posix.rs`, not touched).
- Not run: full workspace test suite and coverage measurement (CI does that); no Linux FUSE test needed (no read path changed).

## TDD Gate Compliance

| Task | RED | GREEN | Semantic assessment of RED |
|---|---|---|---|
| 2 | dcc3e478 | 0e84f163 | The 3 target tests compiled and failed on their planned assertions: `Arc::ptr_eq(&a.buffers(), &buffers)` false, hits `1 != 0` with `pools(false)`, pools line without ` buffers hits=`. |
| 3 | 21b7e0ac | 344a627d | `poison_fills_a_returned_buffer` failed on "every initialized byte is poison"; the service test failed on the poison check of the reused area. |

The `gsd check tdd-red-evidence` classifier was not run: it has no adapter for the Rust libtest output, and `tdd.md` does not accept a self-check in its place. The RED evidence above comes from reading the real test output only. In the Task 3 RED commit, two of the new pool tests (`a_reused_buffer_shows_no_stale_byte`, `many_threads_over_poison_see_only_their_own_bytes`) were already green, because Task 1 had built the guard that hides old bytes; only the poison-fill tests were red.

## Deviations from Plan

1. **Task 3 GREEN commit holds the key texts too.** The plan has Task 3 as one task with tdd; the Poison fill and the three texts went into one GREEN commit (344a627d).
2. **RED stubs.** To get a RED that fails on assertions, not on a build error, the RED commits held unwired stubs (`App::buffers` returning a new pool, `AppBuilder::buffers` ignoring its argument, `Poison::give` not filling). The GREEN commits replaced them.
3. **Branch check of the executor.** The worktree is on `feature/54-read-plan`, not an `agent-*` branch; the orchestrator named this branch and the plan forbids a branch switch, so only the protected-branch check was applied.
4. **Fix after review (aa806eff).** `HostConfig::pools` first lacked the caps and the same-bytes fact of the other two texts; the doc of `PooledBuf::area` now says that the area can hold old bytes and that the caller commits only what it wrote; the config.md paragraph was checked again with the writing-plainly rules (the zstd context is explained, "is" became "contains").
5. **No STATE.md / ROADMAP.md update and READ-02 not marked complete.** ROADMAP.md is owned by another agent in this worktree (do not touch), and STATE.md must not advance past ROADMAP. READ-02 is only partly done by this plan. The orchestrator does these updates.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/config.md | edit | yes | ok |

## Threat model

- T-54-01 (disclosure): mitigated. Readable bytes are only `[0, filled)`; `filled` grows only through `commit` or `extend_from_slice`; the Poison tests at the pool and the service level and the 8-thread poison test pass.
- T-54-02 (memory): mitigated. Byte cap 2 MiB; a 16 MiB + 1 buffer is dropped on return (`a_buffer_for_a_16_mib_chunk_is_not_kept`); `Shrink` frees idle buffers.
- T-54-SC: no new dependency.

## Known Stubs

None. No read path uses `Buffers` yet; plans 54-03 to 54-06 do (as planned).

## Self-Check: PASSED

- FOUND: crates/storage-engine/src/buffers.rs
- FOUND commits: 9245fcc3, dcc3e478, 0e84f163, 21b7e0ac, 344a627d, 46bd0a30, aa806eff (all ancestors of HEAD)
