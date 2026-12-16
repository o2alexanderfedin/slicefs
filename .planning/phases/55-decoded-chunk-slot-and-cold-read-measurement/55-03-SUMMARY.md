---
phase: 55-decoded-chunk-slot-and-cold-read-measurement
plan: 03
subsystem: slicefs
tags: [READ-04, slots, read-path, pools, filesystem]
status: complete
requires:
  - storage_engine::Slots, SlotOwner (55-01)
  - chunk_store::file::FileReader::{with_slot, fork} (55-02)
provides:
  - one decoded-chunk slot per inode in the readers map (InodeReader::slot)
  - content::Reader::with_slot
  - SliceFsFilesystem::drop_slot (private), called at the last close and at a follower release
  - the slots part at the end of the pools line
  - extent buffer of the exact size for a lone object (storage-engine)
affects: [55-04, 55-06]
tech-stack:
  added: []
  patterns: [one SlotOwner per readers entry, slot freed by Drop of the last Arc or by drop_slot at close]
key-files:
  created:
    - crates/slicefs-cli/tests/read_slot_tests.rs
    - .planning/phases/55-decoded-chunk-slot-and-cold-read-measurement/deferred-items.md
  modified:
    - crates/storage-engine/src/reader.rs
    - crates/storage-engine/src/slots.rs
    - crates/chunk-store/tests/read_slot.rs
    - crates/slicefs/src/content.rs
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs-cli/tests/follow_tests.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs/src/config.rs
    - docs/user/config.md
decisions:
  - "The extent buffer of a batch round has gap room only for joins (distinct places - 1 per pack), so a lone object gets a buffer of its exact size; a kept 16 MiB chunk holds 16 MiB and four fit under the 64 MiB cap (orchestrator decision 1; the cap stays 64 MiB)"
  - "The opens of read_root_with go through open_reader(root, slot), which calls content::Reader::with_slot once; the reopen for a new content keeps the slot of the entry"
  - "drop_slot runs at every last close (uncount), not only for orphans; reclaim_inode still removes the entry"
  - "content::Reader::drop_slot was not added: drop_slot of the file system clears the slot owner of the entry directly, so a wrapper would be unused code"
metrics:
  duration: about 28 min (06:45Z to 07:13Z, with the Docker smoke and coverage runs)
  completed: 2026-12-16
actuals:
  tokens: 9800
  tasks: 3
  commits: 5
plan_head_before: 8f25f74e24560a6b715391bd030c1f05b78e2393
plan_head_after: 5732e41d6df50296aa97ea9713ec7cfa483fff6d
---

# Phase 55 Plan 03: One decoded-chunk slot per inode Summary

Each inode in the readers map now has one decoded-chunk slot that all its readers share (the per-inode reader, a reader opened again for a new content, the seed, its forks and a reader opened on the busy path). A second READ in flight on the inode uses the chunk that the first one fetched, with no reader lock. The slot is freed at the last close of the inode, at a release on a follower mount, at the clear of the full readers map and at the reclaim of a deleted inode. The unmount `pools:` line ends with the slot counters, and the text of the `pools` key says that it also switches the slot. First, as its own commit: a lone object gets an extent buffer of its exact size, so four 16 MiB chunks fit under the 64 MiB slot cap.

## Commits

| Commit | Task | What |
|---|---|---|
| 2054cf83 | orchestrator item 1 | extent room counts gap bytes only for joins; `four_big_chunks_fit_under_the_default_cap`; docs and asserts of `held_bytes` |
| c96c086c | 1 (tracer) | `InodeReader::slot`, `content::Reader::with_slot`, `open_reader(root, slot)`; tests of two READs in flight and of a new content |
| 5ff35478 | 2 (RED) | release, eviction, reclaim, pools line and follower tests |
| bb3f63b5 | 2 (GREEN) | `drop_slot` in `uncount` and in the follower branch of `release_logged`; slots part of `pools_line` |
| 5732e41d | 3 | text of `--pools`, `HostConfig::pools`, `docs/user/config.md` |

## What was built

- **Orchestrator item 1 (`reader.rs`).** `read_located_into` sized the extent buffer as `stored + min(left, read_gap x count)`. A gap is only between two distinct places of one pack, so the code now counts `joins` (distinct places - 1 per pack). A lone 16 MiB object gets a buffer of exactly 16 MiB (a take above the largest class is `Vec::with_capacity(min_len)`, so no cap fallback was needed). The measured line: `SLOT write noise: ... held_bytes=16777216` (it was 16842752). The `DEFAULT_SLOT_BYTES` doc now says four such chunks fit and a fifth evicts.
- **`content.rs`.** `Reader::with_slot(self, Arc<SlotOwner>)`. The doc of `fork` now says that it shares the slot (the old text said that a fork has an empty slot).
- **`filesystem.rs`.** `InodeReader` has `slot: Arc<SlotOwner>`, made from `self.content.buffers().slots().owner()` at the first read of the inode. `open_reader(root, slot)` opens with `with_slot`, for the first read, the reopen for a new key and the busy path with no usable seed. The 64-entry `readers.clear()` stays. `drop_slot(ino)` clones the entry out of the map and calls `slot.clear()`. It never takes the reader or seed lock. `uncount` calls it when the open count reaches 0, after the handle table lock is released. On a follower mount, `release_logged` calls it on the file system of the view of the handle before the view drops (comment: another handle of the inode on that view fetches the chunk again, which costs time, never wrong bytes). `pools_line` prints `pools: <codecs> buffers <buffers> slots <slots>`.
- **Texts.** The help of `--pools` and the doc of `HostConfig::pools` say "decoded-chunk slot", 64 MiB for all files, freed at close, and that `false` fetches and checks such a chunk again (slow for 16 MiB chunks). The `config.md` paragraph says the same in user words (af:plain). The key row is unchanged.

## Tests

- `cargo test -p chunk-store --test read_slot`: 11 passed (new: `four_big_chunks_fit_under_the_default_cap`: four readers of 16 MiB kind 0 chunks in turn, rounds 2-8 are 28 hits and 0 misses, `decodes` +0, `evicted=0 held=4 held_bytes=64 MiB`).
- `cargo test -p slicefs-cli --test read_slot_tests`: 7 passed, about 7 s. `two_reads_in_flight_decode_one_chunk_once` (decodes +1, a slot hit, no cold reader, B finished within 5 s while A was parked), `two_reads_in_flight_with_pools_off_decode_twice` (decodes +2), `a_new_content_keeps_the_slot_of_the_inode`, `the_last_release_frees_the_slot`, `evicted_readers_free_their_slots` (held 64 after the 64th file, 1 after the 65th, 0 after all releases, `held_bytes` at or below the cap all the time), `a_deleted_inode_frees_its_slot`, `the_pools_line_shows_the_slots`.
- `cargo test -p slicefs-cli --test follow_tests`: 18 passed (new: `a_follower_release_frees_the_slot`; the current view stays, the slot is freed).
- Mutation check: with the reopen given a new slot owner, `a_new_content_keeps_the_slot_of_the_inode` fails (decodes 3, expected 2).
- `multi_handle_posix` 14, `read_buffers_tests` 3, `streaming_tests` 25, `memory_bound_tests` 1, `flusher_tests` 28 (the prefix test `the_flusher_lowers_the_total` unedited and passing), `cargo test -p slicefs --lib` 563, `-p slicefs --test store_v11_fixture` 4, `storage-engine --lib` 104, `read_batch` 2, `check_in_place` 12, `chunk-store --lib` 63, `read_plan` 10, `file_tests` 11, `front_parity` 8, `front_faults` 54, `profile_tests` 9: all passed.
- Linux FUSE smoke (`SLICEFS_TARGET_VOL=slicefs-target-54 timeout 2400 scripts/docker-linux-test/run.sh smoke`): `smoke exit=0`, fixture count 9, for example `== fixture-v11: /src/crates/slicefs/tests/fixtures/store-v11`, `fixture sha256sum: ok`, `fixture read-only: ok`.
- Coverage (`SLICEFS_TARGET_VOL=slicefs-target-54 COVERAGE_FLOOR=95.00 timeout 3600 scripts/docker-linux-test/run.sh coverage`), `coverage exit=0`:
  - `COVERAGE tests workspace=95.50 chunk-store=96.61 metadata=96.13 object-core=96.28 pools=99.21 prolly=97.69 slicefs=94.47 slicefs-cli=92.79 slicefs-traits=100.00 storage=97.58 storage-cli=90.27 storage-engine=96.41 storage-s3=93.48 fuse_callbacks=84.37`
  - `COVERAGE floor=95.00 result=ok`
  - `scripts/safety/coverage-floor.txt` unchanged.
- Gates: `time-inventory.sh --self-test` 0, `--gate` 0, `storage-inventory.sh --self-test` 0, `--gate` 0, `fault-ledger.sh --strict` `LEDGER ok rows=22 kept=20 retired=2 pending=0`.
- Clippy was run on the four changed crates, not the whole workspace: `cargo clippy --keep-going -p storage-engine -p chunk-store -p slicefs -p slicefs-cli --all-targets -- -D warnings`: one error, in `crates/slicefs-cli/tests/multi_handle_posix.rs:58` (a leading irrefutable pattern in a let chain). That code is the same on `develop` (54-05) and this plan did not touch the file, so it is in `deferred-items.md`. No other error.

- `ab.sh` keeps the whole `pools:` line (`grep -m1 -o 'pools: .*'`) and picks no field by name, so the added slots part does not change its parse. No sample `pools:` line is in `docs/` or `scripts/`.
- Known limit: a READ with no open handle (or a release before the first READ of an inode adds its entry) keeps its slot until the map clear or the cap evicts it. It stays under the 64 MiB cap.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/config.md | edit | yes | ok |

`python3 -I scripts/docs-check.py pages docs/user/config.md`: `pages: ok`. `same-facts` of the draft against the final paragraph: `same-facts: ok`.

## TDD Gate Compliance

Task 2: RED commit 5ff35478 first. `the_last_release_frees_the_slot` failed (`held=1 held_bytes=196608`, expected 0), `evicted_readers_free_their_slots` failed only at the final release (held 64 and held 1 passed before), `the_pools_line_shows_the_slots` failed (no ` slots hits=`), `a_follower_release_frees_the_slot` failed (`held=1`). `a_deleted_inode_frees_its_slot` passed at RED: `reclaim_inode` already removed the entry, so it is a regression test. GREEN commit bb3f63b5. No `gsd_run check tdd-red-evidence` record (no libtest adapter, as in 55-01 and 55-02).

## Deviations from Plan

### Auto-fixed Issues

**1. [Orchestrator item 1] Extent buffer of the exact size for a lone object**
- Files outside the plan list: `crates/storage-engine/src/reader.rs`, `crates/storage-engine/src/slots.rs`, `crates/chunk-store/tests/read_slot.rs` (the test of plan 55-02's file). Commit 2054cf83.

**2. [Rule 1 - Bug] The new-content test needs an open handle**
- **Found during:** Task 2 GREEN. The release of the write handle in `a_new_content_keeps_the_slot_of_the_inode` was the last close, which now frees the slot, so the test saw a fetch. The test keeps a read handle open across the write. Commit bb3f63b5.

**3. Smaller choices**
- `content::Reader::drop_slot` was not added (see decisions): it would be unused. `drop_slot` of the file system calls `SlotOwner::clear` on the entry.
- The opens use one helper, `open_reader(root, slot)`; `with_slot` appears in it and in the doc of `read_root_with` (the grep `with_slot` gives 2).
- The tests of release, eviction and the pools line read 1 KiB, not 4 KiB: a chunk of the default profile can be exactly 4 KiB, and the slot keeps only a chunk larger than the READ.
- `a_deleted_inode_frees_its_slot` reads with no open handle, so the unlink reclaims the inode at once (the plan said: unlink, then release of the last handle). With a handle, the release would also run `drop_slot`, so the test would not show the reclaim path by itself.
- `evicted_readers_free_their_slots` commits once after the 65 files (19 s to 7 s for the file).
- The extra test `a_new_content_keeps_the_slot_of_the_inode` covers the reopen branch (the plan's two Task 1 tests pass also without the per-inode slot, because a fork of the seed already shared the slot of the reader since 55-02).

### Process notes

- Commits are on `feature/55-chunk-slot` as instructed (not an `agent-*` branch); detached-HEAD and protected-branch checks passed.
- No roadmap, state or requirements update was run, as instructed. No push.

## Known Stubs

None.

## Threat Flags

None. T-55-08 (one `SlotOwner` per readers entry), T-55-09 (`drop_slot` takes only the map lock to clone the entry; the busy READ never waits, tested with the read hook) and T-55-10 (the four free tests) are in place.

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/tests/read_slot_tests.rs, deferred-items.md
- FOUND: 2054cf83, c96c086c, 5ff35478, bb3f63b5, 5732e41d (ancestors of HEAD)
