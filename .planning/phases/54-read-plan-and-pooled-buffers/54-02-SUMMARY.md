---
phase: 54-read-plan-and-pooled-buffers
plan: 02
subsystem: storage-engine
tags: [READ-03, check-in-place, zstd, safety]
status: complete
requires: []
provides:
  - storage_engine::Codecs::decompress_into
  - storage_engine::check_into (pack::check_into, re-exported at the crate root)
  - pack::check as a thin wrapper over the same checks
affects: [54-03, 54-04]
tech-stack:
  added: []
  patterns: [check where the bytes lie, frame size limits the zstd output area]
key-files:
  created:
    - crates/storage-engine/tests/check_in_place.rs
  modified:
    - crates/storage-engine/src/codecs.rs
    - crates/storage-engine/src/pack.rs
    - crates/storage-engine/src/lib.rs
decisions:
  - "decompress_into gives zstd only out[..frame size] when the frame tells its size (each frame of a store does): zstd otherwise uses the whole output as work space and changes bytes past n"
  - "A too short out for a frame with a size is None before a context is taken, so the pool keeps its good context; a context that fails inside zstd is still dropped"
  - "check_into is re-exported at the crate root (pack is a private module), for the integration test and the read path"
metrics:
  duration: 5 min (from the start mark after orientation)
  completed: 2026-12-15
actuals:
  tokens: 4560
  tasks: 2
  commits: 3
plan_head_before: a3fa17414ab13dd8d3e9e77813dd725bc56bca63
plan_head_after: d8addbc78bdb9e7c90fd585842b03760dc8b0be8
---

# Phase 54 Plan 02: Check in place and decompress into a caller buffer Summary

`pack::check_into` checks an object where it lies (kind 0: the hash of the stored slice, which it gives back with no copy; kind 1: zstd `decompress_to_buffer` into `out[..raw]` through the new `Codecs::decompress_into`, then the hash), `pack::check` keeps its signature over the same checks, and one changed byte of a stored object fails the read with Corrupt through Reader and Writer for both kinds.

## What was built

- `Codecs::decompress_into(&self, stored, out) -> Option<usize>`: a decompressor from the pool, `decompress_to_buffer` into a slice, a context that gave an error is dropped. When the frame tells its size, zstd gets only `out[..size]`, so the bytes past it do not change; a frame with a size above `out.len()` is None before a context is used.
- `pack::check_into<'a>(codecs, hasher, id, loc, stored: &'a [u8], out: &'a mut [u8]) -> Option<&'a [u8]>`: same order of checks as `check`; private helper `verified` (length and hash) shared with `check`. Doc: on `None` the bytes of `out` are not checked and must not be used.
- `pack::check`: kind 0 is `check_into(...).map(<[u8]>::to_vec)`, kind 1 keeps `codecs.decompress` (no zero fill) plus `verified`. Callers in reader.rs, writer.rs and collect.rs are not changed.
- `pub use pack::check_into` in lib.rs.
- `tests/check_in_place.rs`: `one_changed_byte_fails_the_read_for_both_kinds` (8 KiB noise = kind 0, 8 KiB text = kind 1, asserted from the table; first, middle and last stored byte; a new reader with no hold and the open writer both give `Error::Corrupt`; the damage is undone and the writer reads the right bytes again) and `check_into_rejects_one_changed_byte_of_real_pack_bytes` (stored bytes read from the pack with `SharedPacks::read`, 6 positions).
- Unit tests: pack.rs 4 new (`ptr::eq` no-copy, kind 1 into `&out[..raw]` with the tail kept, all None cases, `check` equals `check_into` for noise and text of 1, 100, 8 KiB, 32 KiB); codecs.rs 4 new (same bytes as `decompress` with the tail kept, short out / bad frame, frame with no size, each frame of `Codecs` tells its size).

## Commits

| Task | Commit | Message |
|---|---|---|
| 1 (tracer) | ff07d572 | feat(54-02): check an object in place; decompress into a caller buffer |
| 2 RED | 21ee5642 | test(54-02): edge tests of check_into and decompress_into |
| 2 GREEN | d8addbc7 | fix(54-02): decompress_into gives zstd only the size of the frame |

## Verification

- `cargo test -p storage-engine --test check_in_place`: 2 passed.
- `cargo test -p storage-engine --lib -- pack:: codecs::`: 20 passed.
- `cargo test -p storage-engine --test mem_shared --test writer_get --test big_objects`: 2, 13, 7 passed (1 ignored, as before).
- `scripts/time-inventory.sh --gate`, `scripts/storage-inventory.sh --gate`, `scripts/fault-ledger.sh --strict`: exit 0.
- `cargo clippy -p storage-engine --all-targets`: no warning.
- Acceptance greps: `pub fn decompress_into` 1, `pub fn check_into` 1, `decompress_to_buffer` 1, `to_vec` in the `check_into` body 0, diff of `fn (seal|set_origin|read_table|loc_at|tail_hash)` since 0af6b690 is 0, `decompress_into` in codecs.rs 12, `check_into` in pack.rs 21, `ptr::eq` 1.
- Tracer gate after Task 1: the verify commands passed on the committed tree; expansion continued.
- Not run: the full workspace suite and the coverage measurement (CI does that). No read path uses the new functions yet, so no Linux FUSE test is needed.

## TDD Gate Compliance

| Task | RED | GREEN | Semantic assessment of RED |
|---|---|---|---|
| 2 | 21ee5642 | d8addbc7 | Two new codecs tests failed on their planned assertions with the Task 1 code: "the bytes past n do not change: 8192 bytes" (zstd used the tail of `out`), and `held` 0 instead of 1 after the short-out call. The pack.rs tests and the other codecs tests passed at RED, because Task 1 had already built `check_into`. |

The `gsd check tdd-red-evidence` classifier was not run (no adapter for the Rust libtest output); the RED evidence comes from the real test output.

## Deviations from Plan

1. **[Rule 1 - Bug] zstd changed bytes of `out` past `n`.** Found by the Task 2 test of the plan behavior "decompress_into leaves the bytes of out past n unchanged". zstd 1.5 keeps the literals of a block at the end of its output buffer, so with an `out` longer than the frame, bytes after `n` changed. Fix: `decompress_into` reads the frame size from the header and gives zstd only `out[..size]`. `check_into` was safe already (it passes `out[..raw]`), but the doc promise of `decompress_into` was not true. Commit d8addbc7.
2. **Short-out behavior differs from the plan text.** The plan wanted `held` 0 after a call with an `out` one byte too short. With the fix, that call is None before a context is taken, so the good context stays in the pool (`held` 1). The drop of a failed context is still tested: a truncated frame, and a frame with no size and a short `out` (zstd fails inside, `held` 0).
3. **[Rule 3 - Blocking] `pub use pack::check_into` in lib.rs.** `mod pack` is private, so the integration test could not reach `check_into`. lib.rs is not in `files_modified`.
4. **Writer read in the integration test.** The plan action describes only Reader reads; the must-have truth also names Writer. The test reads through the open writer too (before damage: right bytes; after: Corrupt; after undo: right bytes again). The file still has exactly 2 tests.
5. **Branch check of the executor.** The worktree is on `feature/54-read-plan`, not an `agent-*` branch; the orchestrator named this branch, so only the protected-branch check was applied (as in 54-01).
6. **No STATE.md / ROADMAP.md / REQUIREMENTS.md update.** The orchestrator does these; ROADMAP.md is owned by another agent in this worktree.

## Threat model

- T-54-03 (tampering): mitigated. The hash of the exact returned bytes is compared with the id for both kinds; one changed byte at first, middle and last positions fails through Reader, Writer and the raw `check_into`.
- T-54-04 (crash): mitigated. A short `out` or a bad frame is None, never a panic (`get_mut`, no indexing); a failed context is dropped (unit tests).
- T-54-SC: no new dependency.

## Known Stubs

None. No read path uses `check_into` yet; plans 54-03 and 54-04 do (as planned).

## Self-Check: PASSED

- FOUND: crates/storage-engine/tests/check_in_place.rs
- FOUND commits: ff07d572, 21ee5642, d8addbc7 (all ancestors of HEAD)
