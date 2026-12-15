---
phase: 48-remote-store-layout-packs-and-snapshot-metadata
plan: 09
subsystem: storage-engine writer, chunk-store front
tags: [OBJ-01, D-07, D-16, tiers, one-entry-pack, three-class]
status: complete
requires: [48-03, 48-05, 48-08]
provides:
  - "Tuning.small_object_max (4 KiB), Tuning.large_object_min (1 MiB), Tuning.small_pack_bytes (8 MiB)"
  - "writer routes put by raw size to a small pack, an ordinary pack or a one-entry pack; put_node and collector copies to ordinary packs"
  - "ChunkStore::prepare sets small_object_max = min(profile.min, large_object_min) when the caller kept the default"
affects: [48-10, 48-15]
tech-stack:
  added: []
  patterns: ["one open pack per class under the one open lock", "one-entry pack sealed at once, takes an upload slot"]
key-files:
  created:
    - crates/storage-engine/tests/tiers.rs
  modified:
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/src/writer.rs
    - crates/chunk-store/src/engine.rs
    - crates/storage-engine/tests/big_objects.rs
    - crates/metadata/tests/scrub_walk_tests.rs
key-decisions:
  - "Collector copies (Writer::store_new) always go to the ordinary class: routed by size, a one-entry copy would be a small pack again for the next round"
  - "Small-class seal limit = min(small_pack_bytes, pack_bytes, backend max); check_tuning tests the configured small_pack_bytes"
  - "small_object_max == large_object_min is allowed (empty middle class)"
pr: 522
metrics:
  completed: 2026-12-11
actuals:
  tokens: 9600   # 38307 chars / 4 of git diff origin/develop HEAD -- crates
  tasks: 2
  commits: 9
plan_head_before: 1357bcc27f7c84ae7ea2427f2c3ea2675dbfcd2b
plan_head_after: ede3c69f2454017c50553365b575722b3c9ae5ce
---

# Phase 48 Plan 09: Size classes for objects Summary

The writer now sends each object to a pack of its size class: raw size below `small_object_max` to a small pack (8 MiB), at or above `large_object_min` (1 MiB) to a one-entry pack with its own key, everything else plus all tree nodes to an ordinary pack; the chunk store sets the small class from its profile minimum.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/522 (head ede3c69f, base develop, open, not merged; head contains origin/develop a8684e05)
- crash.yml (optional, not waited for): https://github.com/o2alexanderfedin/slicefs/actions/runs/48946344484 on cf2137fb (the later head ede3c69f only adds test asserts)
- Precondition: all four decision lines (`tiers = three-class`, `snapshot-object = seed-tag-snapshot`, `large_object_min = 1 MiB`, `large-chunk = one-entry-pack`) present once each on origin/develop `docs/design/store-format.md`.

## Commits (first parent)

- 5b5cc30b test(48-09): failing tests for the size classes of the writer (RED)
- 78546ebb feat(48-09): size classes: small packs, one-entry packs, nodes in ordinary packs (#281)
- 47530b15 feat(48-09): the small class follows the chunk profile minimum
- ea25ab6e test(48-09): scrub tests damage the pack of the chunks, not the first listed
- cf2137fb Merge origin/develop (#514 map of places; conflict in writer.rs resolved)
- ede3c69f test(48-09): the gc test checks that round 1 merges the one-entry packs

`commits: 9` is `git rev-list --count 1357bcc2..HEAD` and counts the 3 commits of #518 that came with the develop merge; first-parent count is 6.

## Final names and defaults

- `Tuning::small_object_max: usize` = 4 KiB (4 << 10): raw size below it -> small pack
- `Tuning::large_object_min: usize` = 1 MiB (1 << 20): raw size at or above it -> one-entry pack
- `Tuning::small_pack_bytes: usize` = 8 MiB (8 << 20); effective seal limit = min(small_pack_bytes, pack_bytes, backend max)
- `writer.rs`: private `enum Class { Small, Ordinary, Large }`, `struct Opens { small, ordinary }` (field `open: Mutex<Opens>`), `Writer::put_as(data, node)`, `Writer::store_in(class, ...)`, `Writer::seal(data, entries, at, fl)` (split out of `detach`); `store_new` keeps its signature and means "ordinary" (collector copies)
- `check_tuning` new rules: `small_object_max <= large_object_min`; `small_object_max + ENTRY + TAIL <= small_pack_bytes` (BadInput otherwise)
- `ChunkStore::prepare`: `small_object_max = min(profile.min(), t.large_object_min)` when it is the default

## RAM bound

At most one open pack per class (small and ordinary) plus `seals_in_flight` sealed packs; a one-entry pack is a sealed pack and takes an upload slot with the same wait and `slot_wait`. Buffers: at most `2 + seals_in_flight` (was `1 + seals_in_flight`). Documented on `Tuning::seals_in_flight` and `Flight::spare`.

## Pack counts

- `pack_counts_per_class` (default tuning): 64 MiB of 2 KiB objects + 8 objects of 1 MiB -> `packs: 9 small, 8 with one entry, 17 in all`.
- Small-object data (2 KiB objects): 9 small packs for 64 MiB, so about 128-144 packs per GiB, against about 32 per GiB before (ordinary 32 MiB packs). This also counts for #515.
- Default profile 4/8/32 KiB: chunks 4-32 KiB are in the middle class -> ordinary 32 MiB packs, about 32 packs per GiB (unchanged). Only small files and short last chunks go to small packs.
- Profile 1/4/16 MiB: every chunk >= 1 MiB is a one-entry pack -> about 256 packs per GiB (before: about 16 packs of 64 MiB). At 37 bytes per pack in a commit record, the #515 limit (about 453,000 packs) is reached about 8 times sooner (about 1.7 TiB per commit record instead of about 13.8 TiB).

## Tests run (output lines)

- RED (5b5cc30b): `cargo test -p storage-engine --test tiers`: `test result: FAILED. 0 passed; 4 failed` (all on assertions)
- `cargo test -p storage-engine --test tiers`: `test result: ok. 4 passed; 0 failed` (each_object_goes_to_its_tier, a_bad_tier_tuning_is_refused, pack_counts_per_class, a_second_round_copies_no_large_object)
- `cargo test -p chunk-store --lib engine::`: `test result: ok. 2 passed; 0 failed; ... 51 filtered out`
- `cargo test -p storage-engine --features conformance --no-fail-fast`: first run 3 failures in big_objects (see deviation 2), then `big_objects`: `ok. 7 passed; 0 failed; 1 ignored`
- `cargo test --workspace --no-fail-fast` (before the develop merge, on ea25ab6e): exit 0, 2474 passed, 0 failed, 28 ignored. An earlier run on 47530b15: 2473 passed, 1 failed (`metadata scrub_walk_tests::a_damaged_chunk_is_damaged_and_the_others_are_read`, deviation 3)
- After the develop merge (cf2137fb): `cargo test -p storage-engine -p chunk-store -p metadata --no-fail-fast`: exit 0, 686 passed, 0 failed, 9 ignored; `--test tiers --test writer_get --test big_objects --test seal`: all ok
- `scrub_walk_tests` 5 runs in a row after the fix: `ok. 8 passed` each
- `cargo clippy -p storage-engine -p chunk-store -p metadata --all-targets`: no warning (before and after the merge)
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=35 tokens=144 result=ok`
- `scripts/storage-inventory.sh --self-test`: exit 0; `--gate`: exit 0 (before and after the merge)
- Not run: `big_objects_memory_1gib` (ignored, long). `big_objects_memory_256mib` passed; it keeps the default `for_chunk_max(16 MiB)` tuning, so its 16 MiB objects are one-entry packs: RAM evidence for the one-entry path.
- Plan verify on the head: `cargo test -p storage-engine --features conformance`: exit 0, 27 result lines ok, 247 passed, 0 failed, 2 ignored
- `a_second_round_copies_no_large_object` now asserts round 1 copies > 0 and leaves no one-entry pack (so #521 is real), round 2 copies 0 and leaves the same packs
- Other `.damage` sites read (attacks.rs:328 one pack, writer_get.rs:148 loops all packs, scrub_walk_tree_tests.rs:112 and rehash/mod.rs:1070 find the pack by content): no pack-order dependency
- Acceptance greps: `pub large_object_min: usize` 1, `pub small_object_max: usize` 1 (store.rs); `fn each_object_goes_to_its_tier` 1, `fn pack_counts_per_class` 1 (tiers.rs); `large_object_min` in writer.rs >= 1; `small_object_max` in chunk-store engine.rs >= 1; `gh pr list --head feature/48-09-object-tiers --base develop` -> 1; `git merge-base --is-ancestor origin/develop HEAD` -> 0

## Deviations from Plan

1. **[Rule 1] Collector copies stay in ordinary packs; one extra test.** `collect.rs` calls `store_new` for its copies. `pick` calls a pack small below `pack_bytes / 8` and merges all small packs once 8 exist. If copies were routed by size, a copied large object would get a new one-entry pack (new key: the tail holds writer and number) and be merged again each round. So `store_new` keeps its signature and always uses the ordinary class. Test `a_second_round_copies_no_large_object` (tiers.rs, not in the plan) proves a second round copies 0 and leaves the pack list. Known effect (not fixed, collector design): one-entry packs below `pack_bytes / 8` and, with 64 MiB packs, full small packs are merged into ordinary packs by gc -> issue #521.
2. **[Rule 3] `big_objects.rs`: two tests set `large_object_min` above 16 MiB** (`shared_packs()` helper). `a_16mib_object_round_trip(_sha256)` and `a_collect_copies_big_objects` test big objects in a shared pack (read from the open pack, from a waiting pack; collector copies of big objects). With the default 1 MiB, every 16 MiB object became a one-entry pack and the test premise no longer held. No bound or timeout was changed.
3. **[Rule 1] `metadata/tests/scrub_walk_tests.rs`: two tests took the first listed pack** (`names[0]`) and damaged its first byte, assuming one pack. Chunks (3000 B, small class) and nodes (ordinary class) are now in two packs; list order follows the pack keys, which include the random writer id, so the first workspace run failed and a later run passed by chance. Both tests now find the pack whose first entry is `chunks[0]` via `read_table` (`pack_that_starts_with`). Not a develop flake (develop had one pack); no flake issue filed.
4. **Small-class limit includes `pack_bytes`.** Many tests shrink `pack_bytes` (conformance model 700 B, slicefs-cli 512 KiB, ...) to force seals with objects below 4 KiB; those objects now go to the small class. The seal limit is min(small_pack_bytes, pack_bytes, backend max); `check_tuning` still tests the configured `small_pack_bytes` as the plan says.
5. **`a_large_chunk_profile_puts_and_reads` is a unit test in `chunk-store/src/engine.rs`** (storage-engine tests cannot use chunk-store). The file is about 9 MiB: 12 MiB of xorshift, cut 300 KiB after the last chunk end below 8.7 MiB, so the last chunk is surely short (a prefix that ends after a cut keeps the earlier cuts). The test also checks the root node is not in the small pack.
6. **`a_bad_tier_tuning_is_refused` also checks the allowed edge cases** (equal limits; small_pack_bytes 8 KiB).
7. **Develop merge conflict with #514** (map of places `at` in pack buffers, read path): resolved by giving each open pack of a class and each one-entry pack its own `at` map; `seal` takes `at`. The read-path change itself is untouched.
8. **`for_chunk_max` doc** updated: a put sends a chunk of `large_object_min` or more to its own pack; an ordinary pack holds one only as a collector copy.
9. GSD state steps (STATE/ROADMAP/REQUIREMENTS, windows ledger, docs commit) skipped per owner rules; this SUMMARY is written in the main checkout and not committed.

## Open points

- #521: `pick` does not know the classes (merges one-entry packs and, with 64 MiB packs, full small packs).
- #515 gets tighter with big-chunk profiles (about 256 packs per GiB at 1/4/16 MiB).
- Collector copies do not route nodes vs data (the collector has only the compression kind, not the object kind).
- `docs/design/store-format.md` names `small_object_max`; it is now a real `Tuning` field (no doc change in this plan; 48-15 owns the stale-text pass).

## af:plain

| text | af:plain | note |
|---|---|---|
| PR #522 body | yes | the scrub test line was added after the rewrite, in the same style |
| issue #521 | yes | |

## TDD Gate Compliance

- RED 5b5cc30b: tiers.rs 4 tests fail on assertions (Tuning fields added in the same commit so it compiles).
- GREEN 78546ebb: 4 passed. Task 2 tests (engine.rs) were written with the code (prepare rule is one `if`).

## Known Stubs

None.

## Threat Flags

None new. T-48-14 mitigated: one-entry packs take an upload slot (`seals_in_flight`, `slot_wait`), one open pack per class, `check_tuning` refuses class values that break the bound, `pack_counts_per_class` shows the count.

## Issues filed

- https://github.com/o2alexanderfedin/slicefs/issues/521 — gc merges the one-entry packs of large chunks into ordinary packs
- No flake seen (the scrub failure is deviation 3, caused and fixed by this change).

## Self-Check: PASSED

- tiers.rs, store.rs, writer.rs, engine.rs changes present on ede3c69f.
- Commits 5b5cc30b, 78546ebb, 47530b15, ea25ab6e, cf2137fb, ede3c69f are ancestors of the PR head; PR #522 open into develop.
