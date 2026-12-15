---
phase: 48-remote-store-layout-packs-and-snapshot-metadata
plan: 07
subsystem: storage-engine (pack format, writer, collector)
tags: [OBJ-01, D-16, K1, pack-key-B, origin]
status: complete
requires: [48-03, 48-05]
provides:
  - "pack tail with origin (writer id 16 bytes, number 8 bytes) inside the bytes that the key hashes"
  - "pack::Origin, pack::Table, seal(.., origin), read_table -> Table, set_origin, key_of"
  - "collector step 3 classifies packs by the tail origin; direct lease read for writers that no list shows"
affects: [48-08, 48-15]
tech-stack:
  added: []
  patterns: ["number fixed at seal, new number and re-stamped copy on every later try"]
key-files:
  created: []
  modified:
    - crates/storage-engine/src/pack.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/collect.rs
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/src/reader.rs
    - crates/storage-engine/src/conformance/model.rs
    - crates/storage-engine/src/lib.rs
    - crates/storage-engine/tests/seal.rs
key-decisions:
  - "Tail hash (16 bytes of BLAKE3) covers the table and the origin, so a changed origin is Corrupt (T-48-09)"
  - "The number of the seal is used by the first write try only; every later try (unclear answer or a new upload of a failed pack) takes a new number and writes a re-stamped copy"
  - "Collector reads the listed leases after the pack list as before, then reads an unlisted writer's lease directly when a tail names it (no second table read, no tables held in RAM)"
pr: 510
metrics:
  completed: 2026-12-11
actuals:
  tokens: 9061   # 36244 diff chars / 4 from plan_head_before
  tasks: 2
  commits: 3
plan_head_before: 1bf23c9f2c6750ba7b248d979912b1107a25078f
plan_head_after: ed132375b8f331bc92a73332f4e41cd10147dbae
---

# Phase 48 Plan 07: The pack tail holds the writer and the number Summary

Pack tail variant B: each pack tail carries its writer id and number under a tail hash that covers table and origin; the writer fixes the number at seal and re-stamps a copy on every retry; the collector judges live-writer packs by the tail origin.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/510 (head ed132375b8f331bc92a73332f4e41cd10147dbae, base develop, not merged)
- Crash run (optional, not waited for): https://github.com/o2alexanderfedin/slicefs/actions/runs/48926589814
- Precondition: `decision pack-key = B` (and all 7 decision lines) found on origin/develop `docs/design/store-format.md` before work started.

## Commits

- c0dbcbb5 test(48-07): failing tests for the writer and number in the pack tail (RED)
- b36575da feat(48-07): the pack tail holds the writer and the number (K1 variant B) (GREEN, Task 1)
- ed132375 feat(48-07): the collector reads the writer of a pack from its tail (Task 2)

## Tail layout (TAIL = 56 bytes, was 32)

| Offset | Bytes | Field |
|---|---|---|
| 0 | 8 | magic `slfspak2` (was `slfspak1`) |
| 8 | 4 | entry count, u32 LE |
| 12 | 4 | data length, u32 LE |
| 16 | 16 | first 16 bytes of BLAKE3(table bytes, then origin bytes) |
| 32 | 16 | writer id, u128 LE |
| 48 | 8 | pack number, u64 LE |

## Final names

- `pack::Origin { writer: WriterId, num: u64 }`
- `pack::Table { origin: Origin, entries: Vec<(ObjectId, Loc)> }`
- `pack::seal(data, entries, origin)`
- `pack::read_table(packs, name) -> Result<Table>`
- `pack::set_origin(pack: &mut [u8], origin)` (re-stamps origin and tail hash)
- `pack::key_of(hasher, bytes) -> ObjectId`
- Re-exported from the crate root: `Origin`, `Table`, `key_of`, `read_table`
- `Store::table -> Result<Option<Table>>`; `OnTable` gets `Option<Table>`
- `Writer::take_num` (private), `Job.num` / `Sealed.num: Option<u64>` (number of the seal until its first try)
- `Collector::floor_of(writer)` (private): direct lease read for a writer that a tail names

## Name-field uses that remain (for plan 48-08)

- `collect.rs` step 3: the origin of a pack whose table does not read comes from `name.writer` / `name.num`; the debug check `t.origin == (name.writer, name.num)`.
- `writer.rs` `State::saved`: `p.writer == id`, `p.num >= self.next`, `self.own.get(&p.num)`.
- `writer.rs` `State::noted`: `self.own.get(&pack.num)`.
- `writer.rs` `write_pack`: builds `PackName { writer, num, len }`.
- `record.rs` pack-list encoding (commit records, moved records): groups by `a.writer == b.writer`, deltas of `p.num`.

## Test output lines

- `cargo test -p storage-engine --test seal` (before: 10 tests): `test result: ok. 13 passed; 0 failed`
- `cargo test -p storage-engine --lib pack::`: `test result: ok. 6 passed; 0 failed; ... 51 filtered out`
- `cargo test -p storage-engine --lib collect::`: `test result: ok. 2 passed; 0 failed` (incl. `a_pack_of_a_live_writer_is_kept_by_its_tail`)
- `cargo test -p storage-engine --features conformance`: exit 0, all 25 result lines ok (lib 58 passed; seal 13 passed; attacks, model, takeover, review all ok)
- `cargo clippy -p storage-engine --all-targets --features conformance`: no warning
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=35 tokens=144 result=ok`
- `scripts/storage-inventory.sh --self-test`: exit 0; `--gate`: exit 0
- Acceptance greps: `pub fn key_of` 1; `pub const TAIL: usize = 32;` 0; `slfspak1` in pack.rs 0; `origin` in collect.rs 20; `fn equal_objects_of_two_writers_get_two_keys` 1; PR count for the branch 1; `git merge-base --is-ancestor origin/develop HEAD` 0

## Deviations from Plan

1. **[Rule 1 - correctness] A fresh number for every write try, not only after an unclear answer.** The plan said "on a retry after an unclear answer take a new number". A pack whose upload fails with a clear error stays in flight and comes back through `claim`; reusing its sealed number would send a name twice (the simulator asserts "a pack name is sent one time only"). `Sealed.num` becomes `None` after the first try; every later try takes a new number and re-stamps a copy.
2. **Collector order: no "read all tables first, then classify".** The place records carry the pack class (`GOOD`/`OF_WRITER`/`NOT_SURE`) at push time, so the class must be known inside the table callback. The collector reads the listed leases after the pack list (as before) and, when a tail names a writer with no known lease, reads that lease directly (cached per round). Every lease read stays after the pack list, which is what step 3 of the proof needs. No second table read and no tables held in RAM.
3. **Tail hash covers the origin** (the plan text only said "short hash of the table"). Needed so a changed origin is `Corrupt` (threat T-48-09).
4. **Retry test backend**: `MemShared` has no ambiguous-answer switch; `tests/seal.rs` has a small `LoseFirstAnswer` wrapper (stores the first write, returns `Ambiguous`). `crates/storage` was not changed.
5. **New public re-exports** in `lib.rs` (`Origin`, `Table`, `key_of`, `read_table`) so the integration tests can reach them. `lib.rs` was not in `files_modified`.

6. **Collector test clock**: `a_pack_of_a_live_writer_is_kept_by_its_tail` runs on the conformance simulator (`Sim`, its own virtual clock), like the other collector unit test, not on a `ManualClock` with a watchdog. It does no wait, so no hang is possible.
7. **Spec check**: `store-format.md` "Pack keys" says only "writer id (16 bytes) and a number (8 bytes)" in the tail; no field order or byte order is fixed, so the layout above agrees. Its line "This build does not use them yet" is now stale for the pack tail; deferred to plan 48-15 (format bump), not changed here.
8. **GSD state steps skipped**: no ROADMAP/STATE/REQUIREMENTS update, no `windows append`, no docs commit, per the owner rules (only this SUMMARY, uncommitted, in the main checkout).

## TDD Gate Compliance

- Task 1: RED c0dbcbb5 (3 seal tests failed on asserts: origin was zero) -> GREEN b36575da.
- Task 2: no RED commit. In this plan the name and the tail origin must be equal (debug check), so the old name-based code passes the same test; the test is a regression guard for plan 48-08, which removes the name fields.

## Known Stubs

None.

## Threat Flags

None. (T-48-09 mitigated: origin under the tail hash; T-48-10 mitigated: number held in `writing` from the seal, live-writer test from the tail, conformance simulator green.)

## CI at report time

`gh pr checks 510` (no wait, no re-run): Release scripts pass; Linux and macOS jobs pending. Only storage-engine tests ran locally; workspace clippy shows that the dependent crates compile with the 56-byte tail, CI shows if their tests pass.

## Issues filed

None (no flake seen).

## Self-Check: PASSED

- Files: pack.rs, writer.rs, collect.rs, tests/seal.rs present in the worktree at ed132375.
- Commits c0dbcbb5, b36575da, ed132375 are ancestors of HEAD; PR #510 open.
