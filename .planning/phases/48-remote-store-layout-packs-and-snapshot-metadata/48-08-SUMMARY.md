---
phase: 48-remote-store-layout-packs-and-snapshot-metadata
plan: 08
subsystem: storage, storage-s3, storage-engine (pack keys, layout, records, collector)
tags: [OBJ-01, D-04, D-06, D-08, D-16, D-17, K1, pack-key-B]
status: complete
requires: [48-03, 48-05, 48-06, 48-07]
provides:
  - "storage::PackKey (33 bytes, 66 lowercase hex, parse/of_path round-trip, path() = <h2>/<hex>)"
  - "storage::PackName { key, len }; Display = <hex>"
  - "packs at pack/<h2>/<hex> on the directory, memory and S3 backends (S3: PREFIX/pack/<h2>/<hex>), create-once on all three"
  - "records code each pack as key (33 bytes) + short length; moved/ key = <hex>"
  - "collector: origin only from the tail; Look::Unread (never condemned or doomed, counted in damaged); order-free count credit (holder)"
affects: [48-15]
tech-stack:
  added: []
  patterns: ["create-once pack write under lock-pack in the directory backend", "order-independent live-byte credit: fewest dead bytes, then longer, then named by a live commit"]
key-files:
  created:
    - crates/storage-engine/tests/pack_keys.rs
  modified:
    - crates/storage/src/shared.rs
    - crates/storage/src/lib.rs
    - crates/storage/src/shared_dir.rs
    - crates/storage/src/mem_shared.rs
    - crates/storage/src/conformance.rs
    - crates/storage/tests/backends.rs
    - crates/storage/tests/mem_shared.rs
    - crates/storage-s3/src/shared.rs
    - crates/storage-s3/tests/stub.rs
    - crates/storage-s3/tests/common/stub.rs
    - crates/storage-s3/tests/emulator.rs
    - crates/storage-engine/src/pack.rs
    - crates/storage-engine/src/record.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/collect.rs
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/tests/seal.rs
    - crates/storage-engine/tests/attacks.rs
    - crates/storage-cli/tests/processes.rs
    - docs/design/storage-many-writers.md
key-decisions:
  - "Directory backend: part file in temp/<hex>.part; under lock-pack: refuse an existing <hex> or <hex>.new, make <h2> (sync pack/), rename to .new, sync <h2>; last rename outside the lock. <h2> folders are never removed."
  - "A moved/ key is the bare <hex> (store-format.md); clean_moved keys its maps by PackKey"
  - "Collector count credits a live object to the holder with the fewest dead bytes, then the longer pack, then one named by a live commit (list order is now hash order)"
  - "PackName Display = key hex (sim and error texts need a Display)"
pr: 517
metrics:
  completed: 2026-12-11
actuals:
  tokens: 24800   # 99190 chars / 4 of git diff origin/develop...HEAD -- crates docs
  tasks: 3
  commits: 15
plan_head_before: dabc2e6bacb990157e132b7222f34f26fc98320e
plan_head_after: 4c0214cc72eff2b17c73b54512cbaf92d2171833
---

# Phase 48 Plan 08: Pack key = hash of the pack, one layout Summary

A pack is now named by the store hash of its bytes and stored at `pack/<h2>/<hex>` on the directory, memory and S3 backends, written once on each; records code (key, length); the collector reads the writer only from the tail, keeps packs whose table does not read, and credits live bytes in an order-free way.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/517 (head 4c0214cc, base develop, not merged; head contains origin/develop adbfa2ef; CI checks at report time: Linux, macOS, Release scripts pass)
- crash.yml (optional, not waited for): https://github.com/o2alexanderfedin/slicefs/actions/runs/48939287681 on 4c0214cc (run 48936940265 on cf938ee1 is superseded)
- storage-s3.yml: https://github.com/o2alexanderfedin/slicefs/actions/runs/48937699276 on 4c0214cc, success (see "Emulator run")
- Precondition: `decision pack-key = B` and `decision d17 = accepted` (all 7 decision lines) present on origin/develop `docs/design/store-format.md` before work started.

## Commits (first parent)

- beedd08d test(48-08): failing tracer for packs at pack/<h2>/<hex> (RED)
- ce8a45a7 feat(48-08): pack key = hash of the pack, one layout pack/<h2>/<hex> (#281, #419) (GREEN, Task 1)
- f1998b04 test(48-08): backend conformance and the S3 stub with pack keys (Task 2)
- daf25a6f fix(48-08): of two equal packs, a live object counts for the named one
- 19bb30b7 test(48-08): two writers with equal objects, and all crates on pack keys (Task 3)
- 38fc1515 docs(48-08): packs at pack/<h2>/<hex> in the many-writers page
- 07259653 test(48-08): storage-cli counts pack files, not pack folders
- cf938ee1 merge of origin/develop (48-18, #512; trailer added)
- 4c0214cc fix(48-08): a longer pack wins before a named one; emulator sorts keys

`commits: 15` is `git rev-list --count dabc2e6b..HEAD`; it counts the 6 commits of #512 that came in with the develop merge. First-parent count: 9.

## Final names

- `storage::PACK_KEY = 33`
- `storage::PackKey(pub [u8; 33])`: `Display` (66 lowercase hex), `PackKey::parse(&str) -> Option<PackKey>` (only text that Display gives), `PackKey::path() -> String` (`<h2>/<hex>`, `<h2>` = hex chars 3-4), `PackKey::of_path(&str) -> Option<PackKey>` (only text that path() gives)
- `storage::PackName { key: PackKey, len: u64 }`, `Display` = `<hex>`; `tail`, `of_tail`, `parse`, `writer`, `num` are gone
- `storage::Listed { name, len, sure }`: `name.len == len` (the length that is there)
- `storage::conformance::test_key(n, data) -> PackKey` (test keys; the storage crate does not hash)
- Engine: `pack::key_of(store.hasher, bytes)` names each write try; `State::own_nums: HashMap<PackKey, u64>`, `State::own_of`, `State::saved(keep)` (no writer id)
- Collector: `Look::Unread` (replaces `Look::Damaged`), `struct Full { bytes, named }`, `fn holder(packs, full, at)`, `Collector::full`

## Record coding sizes and MAX_ROOT

- Each pack in a record: 33-byte key + short length (4 bytes for 2 MiB..256 MiB) = **37 bytes** (old delta coding: about 5).
- One commit record under `MAX_ROOT` = 16 MiB: **about 453,000 packs** = about 13.8 TiB of 32 MiB packs; a branch record (head + committing) about half that.
- 1B-file goal (mean 64 KiB = about 61 TiB, about 1.9 M packs) is over the limit: issue https://github.com/o2alexanderfedin/slicefs/issues/515 (no record change here).
- Unit test: `record::tests::a_pack_costs_37_bytes_in_a_record` (asserts `1000 * 37 + 1` bytes for 1000 packs and 450,000..460,000 capacity).

## Tests run (output lines)

- `cargo test -p storage-engine --test pack_keys`: `test result: ok. 2 passed; 0 failed` (RED before: `0 passed; 1 failed`, `<h2> has 2 characters ... left: 32`)
- `cargo test -p storage --lib`: `test result: ok. 22 passed; 0 failed`
- `cargo test -p storage -p storage-s3`: storage lib 22, backends 4, mem_shared 16; storage-s3 lib 4, clock_adapter 2, emulator 3 ignored, stub 16 (`test result: ok. 16 passed`), tls ok
- `cargo test -p storage-engine --no-fail-fast` (conformance feature on via dev-dep): exit 0, 26 result lines ok
- `cargo test --workspace --no-fail-fast` on 4c0214cc: exit 0, 2468 passed, 0 failed, 28 ignored (160 result lines ok)
- earlier run on f1998b04+: 2466 passed, 1 failed (`storage-cli processes::a_directory`, counted empty `pack/<h2>` folders) -> fixed in 07259653
- `cargo test -p storage-engine --no-fail-fast` on 4c0214cc: exit 0; `--test fork` 22 passed; `--lib collect::` 3 passed
- After the develop merge: `cargo clippy --workspace --all-targets` (no warning in changed files; only pre-existing warnings in vendored fuser, prolly-bench whole.rs, slicefs-cli multi_handle_posix.rs), `cargo test -p storage-engine --test pack_keys` ok
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=35 tokens=144 result=ok`
- `scripts/storage-inventory.sh --self-test`: exit 0; `--gate`: exit 0
- `python3 -I scripts/docs-check.py pages docs/design/storage-many-writers.md`: `pages: ok`
- Acceptance greps: `pub struct PackKey` 1; `pub writer: WriterId` in shared.rs 0; `/packs/` in storage-s3 shared.rs 0; `if_none_match` 1; both pack_keys tests 1 each; both stub tests 1 each; `thread::sleep` in stub.rs 0; `name.writer\|name.num` in storage-engine/src 0; `git merge-base --is-ancestor origin/develop HEAD` 0

## Emulator run

- Run 48936942680 on cf938ee1: failed only in `full_pages` (rustfs and versitygw): the test compared a sorted listing with names that were no longer sorted (test keys are not in number order). Fixed in 4c0214cc (sort the names).
- Run 48937699276 on 4c0214cc: success, all four jobs (S3 backend rustfs, versitygw; two machines rustfs, versitygw, Boost tree).

## Deviations from Plan

1. **[Rule 1 - Bug] Collector count depended on list order (#325 regression exposed).** `count` gave a live object to the first listed holder. With hash keys the list order changed, and `fork::a_skipped_round_leaves_a_clean_state` copied again in each skipped round. A develop run with debug prints showed the test passed only because the collector writer id (`ce75…`) sorted before the branch writer (`e99f…`). Fix: `holder` credits the holder with the fewest dead bytes, then the longer one (a collector merge wins over the named small packs it merged), then one that a live commit names (K1: two equal packs of equal length). `count` feeds only `pick`; `copy` and `decide` (the safety parts) are unchanged. Unit test `a_live_object_counts_for_its_copy_in_any_order` tests both orders. Commits ce8a45a7, daf25a6f, 4c0214cc (rank order longer-before-named; test now uses real `named` values).
2. **[Plan behavior] `attacks::a_collector_beside_a_damaged_pack` changed; the many-writers page now says a damaged pack stays.** It asserted that a damaged pack goes when nothing is missing. D-16 of this plan keeps an unread pack, so the test now asserts that it stays and that each round counts it. Effect on `slicefs gc` / `storage-cli gc` (exit 1 while `damaged > 0`, no command removes the pack): issue https://github.com/o2alexanderfedin/slicefs/issues/516.
3. **K1 test on the conformance simulator, not on `ManualClock` + `MemShared`.** On a plain store a round condemns, dooms and deletes in one call, so W2 cannot come between the condemn and the delete. The test uses `Sim` (in-memory, virtual time) and stalls the collector right after its condemn swap of `gc/state`; W2 runs in that stall. The test has a real-time watchdog. The tracer test uses `ManualClock` on the directory backend as planned.
4. **Files outside `files_modified` (the compiler or a test named them):** `storage-engine/src/store.rs` (moved key), `storage-engine/tests/seal.rs` (writer from the tail, key = hash), `storage-engine/tests/attacks.rs` (item 2), `storage-s3/tests/emulator.rs` (`full_pages` builds `PackName`), `storage-cli/tests/processes.rs` (counts files in `pack/<h2>`), `docs/design/storage-many-writers.md` (48-05 note). `PackName` got a `Display` (key hex) so `reader.rs`, `conformance/{sim,model}.rs` compile with no edit.
5. **Directory backend part file in `temp/`, `<h2>` folders kept.** The plan said "write under temp/"; the old code wrote the part in the writer folder. Part files are now `temp/<hex>.part`; `remove` cleans dead parts there. `<h2>` folders are made under `lock-pack` and never removed. The exists check, the rename to `.new` and the `<h2>` sync all run under `lock-pack`, so no two processes sync one folder at the same time (the failed-sync argument of "A local directory"; page updated through af:plain).
6. **`the_cache_of_open_files_stays_bounded_and_forgets_removed_packs` uses a no-op sync.** Each of its 128 packs is in a new `<h2>` folder, so the full syncs took 9 s; the test does not depend on syncs.
7. **Conformance keys:** the `storage` crate has no hash, so `conformance::test_key(n, data)` makes a key from `n` and crc32c of the bytes. The conformance group now also asserts create-once (`AlreadyExists`, bytes unchanged) on every backend.
8. **`Collected.damaged` now counts every unread pack** (before: only those not of a live writer).
9. **Deferred to 48-15:** `store-format.md` lines "This build does not write them yet" and "Format 10 names" are stale for packs; three test comments that name the old form (`common/mod.rs:355`, `statfs_tests.rs:187`, `scrub.rs:1356`).
10. **GSD state steps skipped** per the owner rules: no ROADMAP/STATE/REQUIREMENTS update, no `windows append`, no docs commit; this SUMMARY is written in the main checkout and not committed.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/design/storage-many-writers.md | changed | yes | not run (new text, no draft kept) |

PR body and issue texts #515, #516: af:plain applied.

## TDD Gate Compliance

- Task 1: RED beedd08d (tracer failed on `<h2> has 2 characters`, left 32) -> GREEN ce8a45a7.
- Tasks 2 and 3: the new tests were written with or after the code (the S3 stub tests need the new `PackName`; the K1 test first failed on the order issue of deviation 1, which daf25a6f fixed).

## Known Stubs

None.

## Threat Flags

None new. T-48-11 (strict `PackKey::parse` / `of_path`; directory and S3 listings skip other names; unit test `names_of_packs_and_writers`, `files_of_others_are_left_alone`), T-48-12 (create-once on all three backends; `a_second_put_of_a_pack_key_is_refused`, `a_lost_answer_on_a_pack_is_found_by_its_mark`, conformance), T-48-13 (`equal_objects_of_two_writers_survive_a_round`; `Look::Unread` never condemned) mitigated.

## Issues filed

- https://github.com/o2alexanderfedin/slicefs/issues/515 — commit record limit at 37 bytes per pack (about 453,000 packs)
- https://github.com/o2alexanderfedin/slicefs/issues/516 — an unreadable pack stays, so each later `slicefs gc` fails
- No flake seen.

## Self-Check: PASSED

- Files: pack_keys.rs and all key files present in the worktree at 4c0214cc.
- Commits beedd08d, ce8a45a7, f1998b04, daf25a6f, 19bb30b7, 38fc1515, 07259653, cf938ee1, 4c0214cc are ancestors of HEAD; PR #517 open.
