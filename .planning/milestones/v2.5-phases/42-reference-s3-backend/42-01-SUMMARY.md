---
phase: 42-reference-s3-backend
plan: 01
subsystem: storage-s3
status: complete
tags: [s3, gc, collector, parked-writer, test]
requires: []
provides:
  - "ignored test a_parked_writer_loses_nothing on a storage_engine::Store over S3Store, on VersityGW and RustFS"
affects: [S3-04, S3-02]
tech-stack:
  added: []
  patterns:
    - "order of threads fixed by two mpsc channels (hit, then go); the parked writer only renews"
key-files:
  created: []
  modified:
    - crates/storage-s3/tests/emulator.rs
key-decisions:
  - "The test keeps lease_home None and closes each writer. No round ends a lease early, so the test does not use the liveness shortcut (the parallel PR removes the other-boot shortcut)."
  - "The dead writer flushes after each put, so a round has dead packs to delete. The test checks that a parked round deleted packs (7 of 8), so a green result is not empty."
  - "The test prints one PARKED line for each round. Because of --nocapture, the line 'a_parked_writer_loses_nothing ... ok' is split: the 'ok' comes after the four PARKED lines."
requirements-completed: []
metrics:
  duration: "about 60 min"
  completed: 2026-12-07
actuals:
  tokens: 2800
  tasks: 2
  commits: 1
plan_head_before: 755f38737d5696822a681d47d14a01fd5d17a104
plan_head_after: ad1832934e66508e973d073dc87981c9269042ee
---

# Phase 42 Plan 01: A parked writer on S3 Summary

One ignored test in `crates/storage-s3/tests/emulator.rs` proves on VersityGW 1.11.0 and RustFS 1.0.7 that the product collector (`storage_engine::collect`) deletes no pack that a parked writer needs after a dedup hit. Product code did not change.

## The test

`a_parked_writer_loses_nothing` uses `Store::new` over `common::shared(&c)` (a real `S3Store`, the system clock) with `model::tuning()` and `expire` 20 s, `renew` 1 s, `poll` 200 ms.

1. A dead writer puts `blob(0..8)`, with a flush after each put, and closes with no publish. This gives 8 dead packs.
2. Writer W opens, puts `blob(3)` and flushes. The test checks that the list of packs did not change: the put was a dedup hit in a dead pack.
3. W is parked: it only calls `renew` each second. Two whole rounds of `collect(&store, &TestRefs, &options())` run beside it. The channels fix the order: hit, rounds, publish.
4. W publishes the tag `t` and closes. Two more rounds run.
5. Checks: each round has `damaged == 0` and `missing == 0`. The parked rounds deleted packs (sum > 0). Each pack of the commit was a dead pack and was still on the server after the parked rounds. `Reader::open_tag(&s, "t", false)` reads `blob(3)` back.

The round counts were the same on both servers, locally and in CI:

```
PARKED round Collected { packs: 7, bytes: 996, copied: 0, expired: 0, tombstones: 0, damaged: 0, missing: 0 }
PARKED round Collected { packs: 0, ... }   (rounds 2, 3 and 4)
```

Round 1 deleted the 7 dead packs that nobody needs and kept the pack of the hit.

## Red runs (not committed)

| Changed form | Server | Result |
|---|---|---|
| Plan form: W does not renew, `expire` 3 s | VersityGW, RustFS | FAILED. Round 1 ended the lease of W (`expired: 1`) and deleted all 8 packs (`packs: 8`). The `publish` of W returned `LeaseLost` |
| Collector form: the call `self.wait()?` of step 7 in `collect.rs` removed | VersityGW, RustFS, 3 runs each (6 of 6 red) | FAILED. Round 1 deleted all 8 packs (`packs: 8`, `expired: 0`). The publish returned Ok, but the commit names a deleted pack. The check of the commit packs failed (`...0000000000000003-a9`) |

After the red runs, `git checkout -- crates/storage-engine/src/collect.rs` and the test file restored the code. `git status` was clean before the commit.

## Local runs (Docker, script not changed)

- `scripts/storage-s3/emulator.sh test versitygw`: exit 0, "S3 versitygw: PASS". `emulator`: 5 passed (with `a_parked_writer_loses_nothing ... ok`), `emulator_memory` 1, `processes` 1, `s3_front_tests` 4 (1 filtered).
- `scripts/storage-s3/emulator.sh test rustfs`: exit 0, "S3 rustfs: PASS". The same counts.
- The test alone on our own containers: 3 green runs on each server, 5 s to 11 s each.
- The script removed its containers. The two containers that we started for the test runs and the red runs were removed by name. The containers of other projects were not touched.

## CI run by hand

`gh workflow run storage-s3.yml --ref feat/42-01-parked-writer` (the workflow has no inputs). Run 47898561866 at `ad18329`: success.

| Job | Result |
|---|---|
| S3 backend (versitygw) | success. `emulator`: 5 passed, with `a_parked_writer_loses_nothing` |
| S3 backend (rustfs) | success. `emulator`: 5 passed, with `a_parked_writer_loses_nothing` |
| Two machines (versitygw, Boost tree) | success |
| Two machines (rustfs, Boost tree) | success |

## Gates

- `cargo +1.100.0 clippy --workspace --all-targets -- -D warnings`: exit 0 (1.100.0 is the stable pin of `safety.yml`). The default local toolchain (a nightly of 2026-02-10) gives errors in `prolly-bench` and in `slicefs-cli` test `multi_handle_posix`. These files did not change.
- `cargo +1.100.0 test --workspace --no-fail-fast`: 137 test targets passed. 1 target failed: `slicefs-cli --test lease_tests`, `a_remount_after_a_kill_needs_no_machine_id` (the remount took 2.07 s, the limit is 2 s). The first run also failed `a_same_host_remount_after_a_kill_is_fast` (2.02 s). The machine ran other test loads at that time. `cargo test -p slicefs-cli --test lease_tests` alone: 17 passed. This plan changed only a test file of `storage-s3`, so it cannot change these times.

## Deviations from Plan

1. **Branch name.** The orchestrator gave `feat/42-01-parked-writer`. The plan said `feature/42-01-parked-writer-s3`. The orchestrator name was used.
2. **No merge, no dispatch on develop.** The orchestrator said not to merge. The S3 workflow was dispatched on the branch, not on develop after a merge.
3. **No change of STATE.md, ROADMAP.md or REQUIREMENTS.md** (plan rule 1). S3-04 and S3-02 stay Pending. S3-04 also waits for the owner answer in `42-CONTEXT.md` ("Open for the owner").
4. **Two more checks than the plan asked for:** the list of packs before and after the hit (proof of the hit), and `Collected.packs > 0` for the parked rounds (proof that the rounds did work). Without them, a run with no hit or with empty rounds could be green.

## Deferred Issues

- `lease_tests` `a_remount_after_a_kill_needs_no_machine_id` and `a_same_host_remount_after_a_kill_is_fast` fail with a 2 s limit when the machine has a high load. Not in the scope of this plan.

## Known Stubs

None.

## Self-Check: PASSED

- `crates/storage-s3/tests/emulator.rs` has `fn a_parked_writer_loses_nothing` (1 match).
- Commit `ad18329` is on the branch.
