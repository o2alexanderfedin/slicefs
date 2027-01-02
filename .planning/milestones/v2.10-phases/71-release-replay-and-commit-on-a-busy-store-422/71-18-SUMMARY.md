---
phase: 71-release-replay-and-commit-on-a-busy-store-422
plan: 18
subsystem: busy-store
tags: [busy-store, stall, give-up, exit-75, loom, slot-reservation]
status: complete
requires:
  - phase: 71-17
    provides: "the seed.rs fixes (failed_at, no close of a failed build) and the busy-front rig of busy_exit_codes.rs"
provides:
  - "the give-up state of a store: after a wait gave up at the stall limit, a later wait on the same store ends busy at once until an upload ends"
  - "storage_engine::OwnStall: with no write log that can replay, the whole final step of an unmount (each finalize and the final commit) keeps its own stall limit"
  - "loom models of the slot reservation of 71-16 (storage-engine joins scripts/safety/model.sh)"
affects: [phase-71-pr]
tech-stack:
  added: []
  patterns:
    - "a state as the progress count of the event (not a flag with a clear), keyed by the identity of the counter"
    - "a writer-side trait (Keeper) so a loom model runs the real reservation code"
key-files:
  created:
    - crates/storage-engine/tests/store_shape.rs
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-18-PLAN.md
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-18-SUMMARY.md
  modified:
    - crates/storage-engine/src/stall.rs
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/reserve.rs
    - crates/storage-engine/src/lib.rs
    - crates/storage-engine/Cargo.toml
    - Cargo.lock
    - crates/chunk-store/src/engine.rs
    - crates/slicefs/src/request.rs
    - crates/slicefs/src/handlers.rs
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/rehash.rs
    - crates/slicefs/src/app.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/patient_wait_tests.rs
    - crates/metadata/src/store.rs
    - crates/slicefs-cli/tests/busy_exit_codes.rs
    - crates/slicefs-cli/tests/upload_slot_waits.rs
    - crates/storage-engine/tests/upload_slots.rs
    - crates/chunk-store/tests/upload_slots.rs
    - scripts/safety/model.sh
    - docs/releases/whats-new.md
    - docs/design/request-handling.md
    - docs/user/config.md
key-decisions:
  - "The give-up state is the progress count at the give-up plus the identity of the counter, kept in the own part of the StopFlag of the store; Store keeps its fields (coordinator: no API break)"
  - "Only the two engine stall exits and the Stalled give-up of retry_busy_with record a give-up; a hand-back and the stall of a step, gate or park wait do not"
  - "With no write log that can replay (no-wal or a failed append; DictMetadataStore::log_can_replay), the whole final step of the unmount keeps its own stall limit (OwnStall): each finalize and the final commit (owner decision, option b); with a log that can replay, the 71-18 rule holds"
  - "An at-once end counts on busy.slot_wait like the stall exit"
metrics:
  duration: "about 30 h (2026-12-29 evening to 2026-12-30 night); most of it gate runs under a host load of 65-260 from other projects"
  completed: 2026-12-30
actuals:
  tokens: 31415    # chars/4 of the crates, docs, scripts and Cargo.lock diff d375fcd1..HEAD
  tasks: 8
  commits: 27      # git rev-list --count d375fcd1..HEAD before this summary commit
plan_head_before: d375fcd1a22bd29e9b287adbdb42bdc95bab381a    # f60922b8 before the rebase
plan_head_after: b61701cc2d715ff53ccbe9e90e3cb1c002f42c3b    # the final gated head; this summary commit follows it
---

# Phase 71 Plan 18: after a give-up with no store progress, a later wait ends at once

**When a wait on a store gives up because no pack upload ended for the stall limit, every later wait on the same store ends busy at once until an upload ends (a pack write that returns counts at once, before the engine counts the end under its slot lock). The cure is in the engine (`slot_turn`, `flush_turn`) and in the blocking retry (`retry_busy_with`), not in each command. So `root commit` with a replay of a write log and `root keep` now give up after 7 s (one stall limit), not 14 s, with exit 75. A program that puts, gets `Busy` and then calls `close` gets `Busy` from the close at once. One exception: at the unmount, when no write log can give the changes back (`no-wal` or a failed append), the whole final step (each finalize and the final commit) keeps its own stall limit, because it is the last chance to keep the changes. `Store` keeps its fields. The last gates ran on the final head `b61701cc` (after a rebase onto develop 9295e7b9).**

## Commits

The branch was rebased onto `origin/develop` 9295e7b9 (#898) before the final gates. The hashes below are the rebased ones. The logs of the superseded heads name the old hashes (11bb951e = `7bf8395c`, ff74481e = `d9a65b00`, 3003925e = `85e0e5a3`).

| Commit | What |
|--------|------|
| `604e777f` | the plan |
| `3f7bcd2d` | red tests: engine gu01 (+ guards gu02-gu04), the embedder close, `retry_busy`, offline `root commit` and `root keep` (14 s), rehash (7 s on the base: a guard) |
| `d35a08f0` | the fix: `Stall::given_up`, the give-up mark, `slot_turn`/`flush_turn`, `Patience::start_retry`, `store_shape`; rig fixes |
| `df71610c` | `reserve.rs`: `Keeper` and `Book`; four loom models; `storage-engine` in `model.sh` |
| `d2a40e1d`, `67b1524c` | gu05 (a flush give-up), a late give-up keeps the newer count; gu02 made to see G3 |
| `a2c67258`, `0a962130` | docs (release note, design, config, engine docs), mutation log |
| `36f5f81d` | advisor and coordinator corrections: `OwnStall` for the final commit of the unmount; only a busy retry records a give-up; no API break (`RecoveryPoint::CopyOpened` in place of a new `RehashArgs` field; no new `Pause` variant; new methods `doc(hidden)`); the destroy tests back to their first rigs; gu06 |
| `7bf8395c` | mutations on that code |
| `8c15c0fc` | red gu07 (a write that returned after a give-up, still in the gap of #851) and the test seam `Writer::test_after_write` (`conformance` feature); the #851 rule in three rigs |
| `24b7686f` | the cure of the gap: the activity count (writes that returned + counted ends); gu08 |
| `d9a65b00` | mutations C1, C2 |
| `85e0e5a3` | the `seal` slot-wait test lets the put see the last upload end before the clock moves (a rig race seen once in the suites) |
| `f4befffe`, `b252d6d3`, `3f2ec918`, `c59fac98` | gate logs; no home or temp path in the logs; the summary draft, STATE and ROADMAP |
| `349d2093` | red: a pack write that returned is progress for a busy retry too (advisor finding: the retry stall counted only the counted ends, its record used the activity count) |
| `d581f2b8` | the cure: `Patience` compares the activity count too |
| `98f8d1ae`, `f78ab68c`, `ed5985ed` | the gate logs on `ed5985ed`, the summary, STATE |
| `2a5c533e` | red: a `no-wal` unmount after a busy release must wait its own limit and keep the bytes (owner decision: option b of the owner question) |
| `505814f7` | the extension: `DictMetadataStore::log_can_replay`; one `OwnStall` scope over the whole final step of the unmount when the log cannot replay (the commit-only scope is gone); release note and design paragraph |
| `b61701cc` | mutations U1-U3 and G9 of the extension; the `ed5985ed` gate logs keep their head in the name |

## Design (final)

- **The rule.** A wait for uploads that gives up at its stall limit records the activity count of the store (`Store::note_give_up`). A later wait whose first turn reads the same count ends busy at once, at its stall check: after the upload again of a failed pack, the lost-lease check and the closing check (`Stall::given_up`, `Store::in_give_up_at`). A wait that started before the give-up keeps its own stall. The first change of the count ends the state.
- **The activity count** (`Store::activity`) is the number of pack writes that returned plus the number of upload ends that the engine counted (`progress`). The upload thread notes the return of its write at once, before it takes the slot lock. So a write that returned is progress in the gap of #851. The engine waits observe this count.
- **Where it lives.** `Store` keeps its fields (coordinator: no break of a released API). The give-up mark and the count of returned writes are in the own part of `Store::stop` (`StopFlag`, private fields), which the clones of one `Store` share. The mark also holds the identity of the `progress` counter, so it never matches another store. `crates/storage-engine/tests/store_shape.rs` builds `Store` with a struct expression of all its fields, as an embedding program does (mutation S1: a new field breaks that build).
- **Who records.** The two engine stall exits, and the `Stalled` give-up of `retry_busy_with` (its tries met a busy store; a retry whose tries hand back gives up with no engine stall). Not a hand-back, and not the stall of a step, gate or park wait (that can come on a store with no upload in flight).
- **`Patience` (the slicefs waits)** compares the activity count too, so a returned write is progress for a busy retry, a park, a step and a gate wait, and a retry give-up never records a count that a returned write already passed.
- **Who honours.** The first turn of `slot_turn` and `flush_turn`, and the start of `retry_busy_with` (`Patience::start_retry`: it gives up at the check after its first try). The park, step and gate waits of a request keep their own stall; their engine waits end at once.
- **Exception: the final step of the unmount when no write log can replay.** With `no-wal` or a write log with a failed append (`DictMetadataStore::log_can_replay` is false), the whole final step (`final_commit_step`: the finalize of each open file and the final commit) runs in one scope of `storage_engine::OwnStall` and waits its own stall limit. It is the last chance to keep the changes, and a store that recovers within the limit keeps them (the destroy tests of #846 CR-01/WR-01 and the new `e2e_no_wal_a_destroy_after_a_busy_release...` show it; mutations G9, U1, U3). With a write log that can replay, the final step follows the rule, and the log keeps the changes for the next mount (U2).
- **Counters.** An at-once end is `Busy(slot_stall)` and counts on `busy.slot_wait`, as the stall exit does; no `slot_yields`, no reservation.
- The 71-17 `seed.rs` fixes stay.

## Tests, red evidence and mutations

Red logs: `71-18-red.log`. Mutation log: `71-18-mutations.log` (each mutant restored from git; the tree was clean after each run).

| Test | Red before the fix | Mutations that kill it |
|------|--------------------|------------------------|
| engine gu01: after a give-up, a put and a flush end at once; after one upload end a put waits the whole limit | red (the put waits) | G1 |
| gu02: a wait that started before the give-up keeps its own stall (and runs a turn after it) | guard | G3 (green until gu02 made P2 turn after the give-up) |
| gu03: a hand-back is no give-up | guard | G2 |
| gu04: a wait in the state still uploads a failed pack again | guard | G4 |
| gu05: a flush that gives up is a give-up | - | G5 |
| gu06: a wait in an `OwnStall` scope waits its own limit | - | G9 |
| gu07: a write that returned after a give-up ends the state before its count | red (Busy at once) | C1 |
| gu08: a write that returned before the stall limit is progress | - | C1, C2 |
| chunk-store: a close after a busy put ends at once (the embedder) | red (the close waits) | G1, G1b |
| slicefs `retry_busy` after a give-up gives up after its first try; after progress it waits the full limit | red (10 s) | R1, R2b |
| `offline_root_commit_whose_replay_meets_a_busy_store_gives_up_at_one_stall_limit` | red: 14 s | G1, G1b |
| `root_keep_whose_replay_meets_a_busy_store_gives_up_at_one_stall_limit` | red: 14 s | G1, G1b |
| `rehash_into_a_busy_copy_gives_up_at_one_stall_limit` | green on the base (7 s): a guard | none (G1R green: the rehash makes no later wait) |
| the 71-17 seed and import tests: exactly `STALL`, give-ups 4 and 1 | still green | 71-17 M1, M2 (now killed by the give-up count, `took` stays 7 s), M3 |
| `store_shape`: struct expression of `Store`; read order; late give-up; another counter | - | S1, G6, G7, G8 |
| no-wal and failed-log destroy tests (#846 CR-01/WR-01, first rigs) | - | G9, U1, U3 (P2 retired with the commit-only scope) |
| `e2e_no_wal_a_destroy_after_a_busy_release_waits_its_own_limit_and_keeps_the_bytes` | red on `f78ab68c` (the finalize ended at once, errno 5, the bytes lost) | U1 |
| `e2e_fsynced_overlay_bytes_survive_a_busy_release_and_a_busy_destroy` (a log that can replay keeps the rule) | - | U2 |
| loom: release, drop and close of a reservation wake the writer that waits for the kept slot; two owners register one reservation | - | L1-L4 (loom deadlock or assert) |

Runner errors, corrected: the first L1-L4 runs exited 127 (`MODEL_CRATES=` after `timeout`): not a valid red; run again with `env`, all red. R1 is green on the command test, as expected (the engine rule alone covers those commands); the retry test kills it.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/releases/whats-new.md | two new items (Changes; Changes for programs that embed SliceFS) | yes | ok |
| docs/design/request-handling.md | new paragraph (the give-up state, the activity count, the exception at the unmount) | yes | ok |
| docs/user/config.md | one new sentence | yes | ok |

Each text went through af:plain (writing-plainly) before it went into the page; later edits of the design paragraph (the activity count, the scope of the record) were written in the same rules. same-facts: each final text was compared with its draft by hand.

## Gates (on the final head `b61701cc`)

The code of `b61701cc` is the code of `505814f7` (the last code commit); `b61701cc` changes only `.planning`. The code delta from `ed5985ed` is the extension: `crates/metadata/src/store.rs`, `crates/slicefs/src/filesystem.rs`, `crates/slicefs/src/patient_wait_tests.rs` and two docs pages. Each run below names `b61701cc` in its first line.

| Gate | Result |
|------|--------|
| up to date | `origin/develop` 9295e7b9 was current when the gates ran and is an ancestor (`71-18-gates.log`, step 0). Before the push, develop moved to `82056ca3` (#906, Rust 1.101.0). This head does not contain it (`git merge-tree` with it: no conflict). All gates here ran on toolchain 1.100.0. Before the merge: a rebase onto develop and the gates again on 1.101.0 (owner call) |
| clippy (`scripts/safety/clippy.sh`, 1.100.0, `-D warnings`) | `CLIPPY result=ok`, `UNSAFE files=38 tokens=184 result=ok` (`71-18-gates.log`) |
| `cargo check --workspace --all-targets` | exit 0 |
| loom (`scripts/safety/model.sh`) | `MODEL ok`: chunk-store 1, slicefs 15, storage-engine 4 |
| time-inventory `--gate` | exit 0, `unclassified=0`, `fixed-wait=0`, `unmarked=0` (in the gates log, and again after the Linux run started: same totals) |
| storage-inventory `--gate` | exit 0, `unclassified=0`, `store-path=0` (twice, same totals) |
| fault-ledger `--strict` | `LEDGER ok rows=22 kept=20 retired=2 pending=0` (twice) |
| docs-check (selftest, pages, index, facts, inbound of the changed pages, commands; make-notes self-test) | all ok; `GATES done failed=0` |
| no `red until 71-`; limits; format 11 | 0 lines; same; 11 |
| suites of the touched crates (`metadata`, `slicefs`, `slicefs-cli`: every lib, doc, bin and test target, one cargo per target, each under `timeout 590`) | 125 of 125 sets ok: 2612 passed, 0 failed, 19 ignored (`71-18-suites.log`) |
| Linux `run.sh all` (shared volume `slicefs-target-4026934643`, the `mkdir` lock, every file under `crates/` touched first) | first run: `metadata --test snapshot_tags_tests` aborted by its 120 s watchdog, `exit=101` (`71-18-linux-b61701cc-snapshot-tags-flake.log`; see "Flakes and issues", item 8). Second run: 3885 passed, 0 failed, 33 ignored; `snapshot_tags_tests` 13 passed in 2.39 s; dedup probe "content ok", self-test ok, quick-start ok; `exit=0` (`71-18-linux.log`) |
| coverage (`scripts/safety/coverage.sh`, floor 95.00; same lock, files touched first) | 3749 passed, 33 skipped; `COVERAGE tests workspace=95.62`; `COVERAGE floor=95.00 result=ok`; merged 95.63; `exit=0` (`71-18-coverage.log`) |
| mutations | sixth run on `505814f7` (`71-18-mutations.log`): G9, U1, U2, U3 red; P2 retired. The fifth run (on `d581f2b8`): G1b, G2-G9, R1, R2b, R3, P2, S1, C1, C2, L1-L4 and 71-17 M1-M3 killed; G1R green (the rehash test is a guard) |
| loops (load average 26-173) | gu01-gu08 200 runs, chunk-store close 200, busy_exit_codes 60 x 7, retry 100, destroy e2e 60: 0 failed (on `d9a65b00`, before the `seal` rig fix and the `Patience` cure) |

Earlier full cycles: `ed5985ed` (the code of `d581f2b8`, before the extension) passed every gate: 215 suite sets with 2 sets passed alone on a rerun, Linux 3884 passed, coverage 3748 passed, workspace 95.61 (`*-ed5985ed.log`). `3003925e` (before the rebase and the `Patience` cure): 215 of 215 sets (3689 passed), Linux 3883 passed, coverage 3747 passed, workspace 95.63 (`*-3003925e.log`).

## Deviations from Plan

1. **[Coordinator] No new `Store` field.** The plan put the mark in a new `Store` field. All fields of `Store` are public, so any new field breaks a struct expression. The mark is in the own part of `StopFlag`; `store_shape.rs` guards the shape.
2. **[Advisor, data first] The final commit at the unmount keeps its own stall** (`OwnStall`). With the plain rule, the `no-wal` and failed-log final commit ended at once after the finalize gave up, and a store that recovered within the next stall limit no longer kept the changes. I first changed those tests to fit (wrong) and then put the first rigs back. The owner then chose option (b): with no write log that can replay, the whole final step keeps its own stall (item 13).
3. **[Advisor] Only a busy retry records a give-up.** The first version recorded every `Patience` stall; a step, gate or park stall can come on an idle store.
4. **[Coordinator] No public API change:** `RehashArgs::on_front` (a new field) and `Pause::FinalCommitBegin` (a new variant) are gone. The rehash test uses `RecoveryPoint::CopyOpened` of the `doc(hidden)`, explicitly unstable test hook of the `App`. New items: `OwnStall` and the `Store`/`ChunkStore` methods are `doc(hidden)`; `Writer::test_after_write` exists only with the `conformance` feature.
5. **[Rule 1, Linux] The gap of #851.** Linux `run.sh all` on 11bb951e failed twice in `upload_slots` (`71-18-linux-11bb951e.log`). A forced 30 ms delay after `write_pack` reproduced it 3 of 3 (`71-18-red.log`). The coordinator asked for a cure in the product: the activity count (above), red gu07, gu08, mutations C1 and C2. The three rigs that put right after they freed the disk now wait for the engine count (the #851 rule).
6. **[Rule 3] Rig fixes for the new rule:** the fill of the REL-02 rig and of `upload_slot_waits` hands back (it was a give-up before the command started); the overlay destroy test asserts the at-once end (the release gave up first, no progress since).
7. **Loom model of the mark: not built.** `Store::progress` is a public std `AtomicU64`, so a loom model cannot drive the real read order. The mark is one lock section; the read order (count, mark, count) is covered by `store_shape` (G6, G7, G8 red). The reservation models copy the lock and wake rules of `Core` (`ModelCore`); they run the real `Claim`, `SlotReservation`, owner scope and `Book`.
8. **`Cargo.lock` changes by one edge** (`storage-engine` -> `loom`, only under `cfg(loom)`; loom 0.7.3 was already locked).
9. **Superseded gate runs.** 11bb951e: Linux found the gap of #851 (item 5). ff74481e: the Linux build met a `slicefs-traits` of another tree (a parallel build on the shared volume; the coordinator then added a `mkdir` lock, which my runner uses), and the suites aborted `seal` (item 11). 3003925e: all gates passed; then develop moved, and I rebased.
10. **Rule slips:** a few commits had no separate `git log` check right before them (the check was in the same command for most). A first load loop of the `seal` test did not run (an `xargs` error), so the `seal` race was not reproduced on demand.
11. **[Rule 1] A rig race in `seal.rs`, seen once** (predates this plan): the watchdog aborted `a_writer_that_waits_for_slots_waits_while_uploads_end_and_gives_busy_at_the_stall` under load. Fixed in `85e0e5a3` (the put must run a turn after the last upload end before the clock moves).
12. **Runs that tripped real-time bounds under load** (other projects kept the host at load average 65-170): see "Flakes and issues".
13. **[Owner decision] The unmount exception extended** (option b of the owner question): `DictMetadataStore::log_can_replay` (no write, no flush) decides; one `OwnStall` scope covers `final_commit_step` when the log cannot replay. Red first (`2a5c533e`: the finalize ended at once with errno 5 and the next mount could not read the file), then the cure (`505814f7`), then mutations U1-U3 and G9 (all red; P2 retired, because the commit-only scope is gone).

## Known limits

- A give-up at a short `Tuning::slot_stall` also ends a later busy retry with a longer `mount.stall_limit` at its first check.
- With a write log that can replay, a wait that is already in the give-up state when the unmount starts ends busy at once (the finalize of an open file and the final commit); the next mount replays the log. With no log that can replay, the whole final step waits its own limit.
- A put that the program tries again after `Busy` fails at once while no upload ends (documented in the release note).

## Flakes and issues (for the coordinator: issues to file today)

I may not push or open PRs, so I did not file these. Each ran into a real-time bound while the host ran at load average 65-260 from other projects (none of these tests is changed by this plan); each passed in the 3003925e cycle and on a rerun.

1. `metadata --test names_tests a_pin_of_an_older_commit_never_names_what_a_round_deletes` (Linux): "the round dooms the packs of the old commit: Timeout". The test waits 60 s of real time for a collector round on the system clock; it takes about 8 s on an idle host. `71-18-linux-f4befffe-names-flake.log`.
2. `scripts/docker-linux-test/dedup-probe.sh` hung: the mount came up later than its 10 s wait for the mount point, the script copied into the plain folder and called `slicefs unmount` before the mount existed, and `wait $MP` has no bound. The daemon log shows a mount and no unmount request. `71-18-linux-b252d6d3-probe-hang.log`. Cure: fail when the mount point does not come up, and bound the wait.
3. `slicefs-cli --test fuse_mount_tests mount_with_a_worker_pool` (Linux): "the SliceFS daemon has not exited" 30 s after the unmount; commits of that run took up to 5 s (`head_ms=4976`). `71-18-linux-b252d6d3-fusemount-flake.log`.
4. `storage-engine --test each_step` runs 327-566 s as one target; under load it passes the 590 s bound of the suite job. Split it, or give it its own job.
5. `storage-engine --test pack_list` aborted by its 300 s watchdog twice under load (the `seeded_merges_keep_every_pack...` and `a_commit_names_more_than_453000_packs` tests run 72-240 s on a quiet host). `71-18-suites-ff74481e-stopped.log`, `71-18-suites.log`.
6. `slicefs report::tests::the_helper_probe_has_the_order_of_fuser_and_a_time_limit`: a fake two-line shell tool gave no version within 20 s of real time at load average about 230. `71-18-suites.log`.
7. The coverage run beside the macOS suites: `chunk-store file_writers_memory file_writers_with_16mib_chunks_stay_below_512mib` (system clock: no upload ended for 60 s) and `a_deleted_name_stays_taken_in_its_grace_time` (a clock pass over 60 s of real time). I stopped that run (`71-18-coverage-f4befffe-overload-stopped.log`).
8. `metadata --test snapshot_tags_tests` (Linux, first `run.sh all` on `b61701cc`, which ran beside the macOS suites of the same head): all 13 tests ran over 60 s, 8 then passed, and one hit the 120 s real-time watchdog (SIGABRT, `exit=101`). The binaries before it in the same run were not slower than in the `ed5985ed` run, so the stall was in this binary only. The code delta from `ed5985ed` cannot reach this test: it adds `DictMetadataStore::log_can_replay` (a read of two counters, not called by the test) and changes the unmount of `slicefs`. The test makes real `fsync` calls in a temp folder of the container. Cause: not proven; most likely an I/O stall of the Docker VM under host load (load average 70-90). The rerun alone (no macOS suites beside it) passed: 13 tests in 2.39 s. `71-18-linux-b61701cc-snapshot-tags-flake.log`. A rerun that passes does not close it: issue to file.

## Owner question (answered)

- **The scope of the exception at the unmount.** Owner decision: option (b). When no write log can give the changes back (`no-wal` or a failed append), the whole final step of the unmount (each finalize and the final commit) waits its own stall limit, also after an earlier give-up with no progress since. With a log that can replay, the 71-18 rule holds. Red `2a5c533e`, cure `505814f7`, mutations U1-U3 and G9 (`b61701cc`, sixth run of `71-18-mutations.log`).
- **Force push.** The rebase onto 9295e7b9 rewrote the commits that were on `origin/gsd/phase-71-busy-store` (PR #893, old head `3003925e`). The push after this summary is `git push --force-with-lease`.

## Self-Check

## Self-Check: PASSED

- Files: `crates/storage-engine/tests/store_shape.rs`, `71-18-PLAN.md` and the logs `71-18-red.log`, `71-18-mutations.log`, `71-18-gates.log`, `71-18-suites.log`, `71-18-linux.log`, `71-18-linux-b61701cc-snapshot-tags-flake.log`, `71-18-coverage.log` (all on `b61701cc`) and the `*-ed5985ed.log` set exist.
- Commits `604e777f` to `b61701cc` of the table are ancestors of HEAD.
- No mutation is left in the tree (`git status --porcelain -- crates` is empty).
- The 71-18 logs have no home path, temp path or e-mail address (grep).
- `docs-check.py summary 71-18-SUMMARY.md d375fcd1 HEAD`: `summary: ok`.
- The rebase changed only the `Cargo.toml` of #898 (`git diff --stat 3003925e 85e0e5a3`).
