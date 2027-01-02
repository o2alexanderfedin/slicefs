---
phase: 71-release-replay-and-commit-on-a-busy-store-422
plan: 16
subsystem: busy-store
tags: [busy-store, slot-reservation, root-commit, d-15, wr-01, exit-75]
status: complete
requires:
  - phase: 71-15
    provides: "the WR-01 livelock finding, the growing hand-back (replaced here), the gate method"
provides:
  - "storage_engine::SlotReservation: the next free upload slot kept for one owner"
  - "root commit: the cut hands back at once at each try again (D-15); the retry keeps the next free slot for its next cut"
  - "store create: no exit 75 in its help and in the release note"
  - "Phase 71 complete: WAIT-03, REL-01, REL-02, REL-03"
affects: [phase-71-pr]
tech-stack:
  added: []
  patterns:
    - "a reservation guard that the caller makes (DI), with a thread owner scope as HandBack has; it is registered under the flight lock in the same hold that found no slot"
key-files:
  created:
    - crates/storage-engine/src/reserve.rs
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-16-PLAN.md
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-16-SUMMARY.md
  modified:
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/lib.rs
    - crates/storage-engine/tests/upload_slots.rs
    - crates/chunk-store/src/engine.rs
    - crates/slicefs/src/commit_timer.rs
    - crates/slicefs/src/ctl.rs
    - crates/slicefs/src/patient_wait_tests.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/cmd/store.rs
    - docs/design/request-handling.md
    - docs/user/config.md
    - docs/user/commands.md
    - docs/releases/whats-new.md
    - .planning/REQUIREMENTS.md
    - .planning/ROADMAP.md
    - .planning/STATE.md
key-decisions:
  - "Owner decision: a fair slot reservation replaces the growing hand-back of 71-15; the cut hands back at once at each try (D-15 holds again)"
  - "The reservation keeps one slot of the kind of the put that handed back; the owner scope covers the pre-gate sync and the cut, not the pause hook between them"
  - "The reservation ends at the made cut, at the drop (every end of the retry) and at set_closing; each end is a slot event (events + 1, then notify)"
  - "store create keeps exit_code at its fail site (the Q2 guard test needs it); only its help and the docs drop 75"
metrics:
  duration: "about 3 h 20 min (21:58Z to 01:15Z), most of it the gates"
  completed: 2026-12-30
actuals:
  tokens: 21907    # chars/4 of the crates and docs diff f25d4d44..HEAD (code, tests, docs)
  tasks: 8
  commits: 15      # git rev-list --count f25d4d44..HEAD before this summary commit
plan_head_before: f25d4d4481391143e418f4008807fb454cc0f67c
plan_head_after: b7ca69a7    # the gate-log commit; the summary commit follows it
---

# Phase 71 Plan 16: a slot reservation for the cut of `root commit`

**The growing hand-back of 71-15 is gone. The cut of `root commit` hands back at once at each try again (D-15), and the retry keeps the next free upload slot for its next cut (`storage_engine::SlotReservation`). With writers that fill the slots again before every cut, the commit now ends at its second try. Every try holds the gate for 0 s of the clock. Before the fix, the holds were 50 ms, 100 ms, ... 1.01 s over 7 tries. The busy end (exit 75) at `slot_stall` with no progress is the same. `store create` has no 75 in its help and in the release note any more. Phase 71 is complete. All gates ran on one head, `32095ddd`.**

## Commits

| Commit | What |
|--------|------|
| `b5cfab44` | the plan |
| `abf929e5` | engine: `SlotReservation`, `Flight::reserved`, `slot_free`, the flush slot check, the registration in `slot_turn`, the end at `set_closing`; tests res01-res05 |
| `3a4cb6f6` | slicefs: `commit_retrying` and `commit` use it; `next_cut_hand_back` is gone; the WR-01 rig and tests (2) and (3); docs (D-15, config) |
| `cc2641ce` | `store create`: its own exit block (0, 1, 2); `commands.md` again; `whats-new.md` |
| `abc45482` | test: a made cut keeps no reservation |
| `01797072` | REQUIREMENTS, ROADMAP, STATE: Phase 71 complete |
| `58f2522b` | test: res02 on the notify rig (Y3 was green) |
| `63317f2c` | test: one slot, the owner sync uses its kept slot (Y8 was green) |
| `a20bf96e` | logs: red WR-01, mutations |
| `d52a296d`, `5674d5e8` | tests res06-res08 (a second owner, another writer, the large kind) |
| `7fba1761` | logs: Y11-Y13, M13, M20, a 20-run loop |
| `f407e3d3` | test rig: the flake fix (see Flakes) |
| `32095ddd` | logs: the engine mutations again on the fixed rig |
| `b7ca69a7` | the gate logs |

## Design

- The caller makes the reservation (DI). `SlotReservation::enter` gives a thread owner scope, as `HandBack` does.
- A put in the owner scope that hands back in `slot_turn` registers the reservation in `Flight`. It does this in the same hold of the `flight` lock that found no slot, so no other put can take the slot between the look and the reservation. The reservation keeps the kind (`large`) of that put.
- While a reservation is registered, a put or a flush that is not the owner sees one slot fewer of that kind (`slot_free`). `flush` now calls `slot_free` too. The owner sees all slots.
- The reservation ends at `release` (after a made cut), at the drop (every exit of `commit_retrying`: success, busy end, stop, shut down, error), and at `set_closing(true)`. Each end adds 1 to `Flight::events` and wakes the slot waiters.
- There is one reservation of a kind for each writer, and one writer for each reservation. A second owner does not register.
- No new wait and no new timer. The hand-back of the cut stays zero. The wait for the kept slot happens outside the gate: in the retry pause and in the pre-gate sync, by the stall rule.
- Writers: with 2 slots (the default), they keep 1 slot. With 1 slot, they wait until the reservation ends, at most until the made cut or the end of the retry. The owner scope covers the pre-gate sync, so an owner never waits for its own reservation.
- No production site carries a hand-back into another thread. The only `HandBack::enter` sites in `chunk-store` are tests, and the cut puts on the commit thread (the WR-01 test shows its zero hand-back). So the thread scope reaches every put of the cut.

## Tests, red evidence and mutations

| # | Test | Red before the fix | Mutation (red again) |
|---|------|--------------------|----------------------|
| 1 | `wr01_a_root_commit_whose_slots_are_full_at_every_cut_while_the_store_makes_progress_ends`: the commit ends at try 2, each gate hold is below `PAUSE_MIN`, and a made cut keeps no reservation | `71-16-red-wr01.log`: holds `[0, 50ms, 100ms, 200ms, 400ms, 800ms, 1.01s]` on the 71-15 code | Y1 (others ignore the reservation: 12 tries), Y6 (the cut is not in the owner scope), Y9 (a made cut does not release), Y10 (a hand-back registers nothing) |
| 2 | busy end: `wr01_..._with_no_progress_gives_busy_at_the_stall_limit` (extended); stop: `wr01_a_root_commit_stopped_after_a_busy_cut_leaves_no_reserved_slot`. After each, no reservation is left and helpers fill both slots again; engine `res02` (the drop wakes a waiting put by its notify) | could not compile on the base (no reservation); the red evidence is the mutation | Y2 (the drop does not release: res02, busy end and stop are red), Y3 (the release does not wake: res02) |
| 3 | `wr01_a_writer_stores_while_a_root_commit_waits_for_its_reserved_slot`; engine `res03` | as (2) | Y4 (a reservation keeps all slots of its kind) |
| - | one slot: `wr01_with_one_slot_the_pre_gate_sync_of_the_owner_uses_its_kept_slot`; engine `res05` (a flush that is not the owner waits; the owner flush uses the slot) | - | Y8 (the pre-gate sync is not in the owner scope), Y5 (the flush ignores the reservation) |
| - | engine `res01`, `res04`, `res06`, `res07`, `res08` | - | Y1, Y7 (the close does not end it), Y12 (a second owner takes over), Y11 (a claim registers in a second writer), Y13 (the kind is ignored) |
| - | `store_create_help_has_no_busy_exit` (CLI) | - | covered by `docs-check commands` |

- All 13 Y mutations are red (`71-16-mutations.log`). Y3, Y8 and Y12 first stayed green. The tests were then made stronger (the notify rig, a one-slot test, a real hand-back of the second owner), and after that the three were red. After the flake fix of the rig, Y1-Y5, Y7 and Y11-Y13 ran again and were red.
- Earlier mutations on changed lines: M13 (71-08, the pre-gate sync is swallowed) and M20 (71-03) ran again on this code and are red. The first M13 run was a compile error, not a valid red; the log says so. X13 (71-15, the cut hand-back stays zero) is retired: zero is the design again, and Y1, Y6 and Y10 kill the new cause. M1-M47 and X1-X12 are not changed by this plan (M31 is still equivalent).
- The gate hold assert counts slot waits only. The pack writes of the `root commit` thread do not wait in the hold of the rig (`CUT_THREAD`), so the hold does not include the time of the cut's own upload.
- Test (1) is the only one with a red log before the fix. Tests (2) and (3) need the new API, so the mutations are their red evidence.

## store create

- Its help has its own exit block (`STORE_CREATE_EXIT_HELP`: 0, 1, 2). `docs/user/commands.md` was made again with `docs-check commands --write`. `whats-new.md` no longer lists `store create` in the 75 list.
- `cmd/store.rs` still passes the code through `exit_code`, because the Q2 guard test (`every_fail_site_passes_exit_code`) requires this at each fail site. A busy error cannot happen there, so this is harmless. Only the help and the docs changed.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/design/request-handling.md | changed paragraph (D-15) | yes | ok |
| docs/user/config.md | changed sentences | yes | ok |
| docs/releases/whats-new.md | changed item, the 75 list | yes | ok |
| docs/user/commands.md | generated block (the new exit block of `store create`, written under the writing-plainly rules, no rewrite) | yes | ok |

`same-facts` of the draft before af:plain against the final paragraph: `same-facts: ok` for each of the three pages. `docs-check.py summary 71-16-SUMMARY.md f25d4d44 HEAD`: see the self-check.

## Gates (all on `32095ddd`; after it only `.planning` changed: `git diff --stat 32095ddd HEAD -- crates scripts Cargo.toml Cargo.lock docs` is empty)

| Gate | Result |
|------|--------|
| up to date | origin/develop `6bec6f9e` is an ancestor (fetched before the gates, after them, and before this summary) |
| D-28 merge and its 39 tests | ancestor; 39 of 39 ok |
| clippy (`scripts/safety/clippy.sh`, 1.100.0, `-D warnings`) | `CLIPPY result=ok`, `UNSAFE files=38 tokens=184 result=ok` |
| `cargo check --workspace --all-targets` | exit 0 |
| loom (`scripts/safety/model.sh`) | `MODEL ok`, slicefs 15 passed |
| time-inventory `--gate` | exit 0, `unclassified=0` |
| storage-inventory `--gate` | exit 0, `unclassified=0` |
| fault-ledger `--strict` | `LEDGER ok rows=22` |
| docs-check (selftest, pages, index, facts x2, inbound of all changed pages, commands; make-notes self-test) | all ok |
| no `red until 71-`; no dependency change; limits; format 11 | 0 lines; unchanged; same; 11 |
| suites (`71-suites.sh`, 214 sets, one cargo per test target, each under `timeout 590`) | `SUITES runs=214 failed=0`; 3672 passed, 0 failed, 33 ignored |
| Linux `run.sh all` (`SLICEFS_TARGET_VOL=slicefs-target-4026934643`) | 3866 passed, 0 failed, 33 ignored; mount scripts and quick-start ok; `exit=0`. Before the run: no other `slicefs-fusetest` container (waited 0 s), every file under `crates/` and every tracked file touched, HEAD in the log (the shared-volume rule of the coordinator) |
| coverage (`scripts/safety/coverage.sh`, floor 95.00) | 3730 tests passed; `COVERAGE tests workspace=95.60`; `floor=95.00 result=ok`; merged 95.61; `exit=0` (same volume rule as Linux) |
| mutation tally | Y1-Y13 red; M13, M20 red again; X13 retired; earlier tally unchanged. Y6, Y8, Y9, Y10, M13 and M20 ran again after the gates on the gate crates tree (all red); the others ran on it after the rig fix |

The shared volume built this tree: the suites, Linux and coverage each have 14 tests more than in 71-15 (3658 to 3672, 3852 to 3866, 3716 to 3730). That is the count of this plan: 8 engine `res` tests, 3 `reserve` unit tests, 3 mount tests and 1 CLI test, less the removed doubling test. The Linux and coverage logs are quiet, so they do not name the tests.

Logs: `71-16-gates.log`, `71-16-suites.log`, `71-16-linux.log`, `71-16-coverage.log`, `71-16-mutations.log`, `71-16-red-wr01.log`.

## Deviations from Plan

1. **[Rule 1] A flake in my own test rig, seen once.** The first suite run (on `7fba1761`) failed `res03` once: a put found no slot right after `Turnstile::release_one`. Cause: the turnstile returns when the backend write ends, but the writer frees the slot and counts the event after that, in one lock hold on the upload thread. A loop of 300 runs then showed a second rig race in `res06` (2 of 400): the owner thread of `as_owner` sent its result before it dropped its handle, so the drop of the test was not the last one. Fix in `f407e3d3`: `release_one_freed` waits for the slot event of writer A, and the owner thread drops its handle first. Loops after the fix: `res0` 400 of 400, the whole `upload_slots` binary 50 of 50, the slicefs `wr01_` tests 60 of 60. The first suite run was stopped. All gates then ran again on the new head. No GitHub issue: the flake is fixed the same day, and the engine code was right.
2. **[Rule 2] Tests that the plan did not list:** a made cut releases (Y9); one slot (Y8); a second owner, another writer, the large kind (res06-res08). Each came from a mutation that stayed green, or from a claim in the docs that no test covered.
3. **`store create`:** the exit code still goes through `exit_code` (see above). The owner asked for a change of the help and the docs only.
4. **ROADMAP and STATE by hand where the tools did not fit.** `requirements.mark-complete` did not mark the two partial items (WAIT-03, REL-02); I checked them by hand. `roadmap.update-plan-progress 71` gave `"complete": false` and wrote "16/16 plans executed"; I set "complete" by hand, as the task asks. STATE `completed_phases: 5` and `percent: 71` come from the `[x]` phases of v2.10 in ROADMAP (67 to 71 of 67 to 73); `state.update-progress` gives plan counts only.
5. **Rule slips:** six commits (`58f2522b`, `63317f2c`, `d52a296d`, `5674d5e8`, `7fba1761`, `32095ddd`) had no `git log` check right before them (the other commits had one). Their content is correct. The first try of the fast-gate run did not start (a wrong pre-check line, then a missing exec bit). No gate ran on a mixed head.

## Flakes and issues

- One flake, in a new test of this plan, is fixed (see deviation 1). #864, #865, #866 and #867 did not show. No new issue.

## Facts to note

- New `doc(hidden)` public items: `storage_engine::SlotReservation`, `storage_engine::OwnerScope`, `Writer::slot_reserved`, `ChunkStore::slot_reserved`. No released public item changed shape; `StopReport` is unchanged; no store format change.
- With one upload slot of a kind, other writers wait while a reservation is in place: at most one retry pause and the next try, or the stall limit with no progress.
- The reservation has no loom model. The loom gate ran the existing models only.

## Owner questions

- None new. Still open from 71-15: a typed busy field in `StopReport` (not built), and M31 accepted as equivalent (gc order 3 before 75).

## Self-Check: PASSED

- Files: `crates/storage-engine/src/reserve.rs`, `71-16-PLAN.md` and the six `71-16-*.log` files exist. The logs have no home path, tmp path or e-mail address (grep).
- Commits `b5cfab44`, `abf929e5`, `3a4cb6f6`, `cc2641ce`, `abc45482`, `01797072`, `58f2522b`, `63317f2c`, `d52a296d`, `5674d5e8`, `f407e3d3`, `32095ddd`, `b7ca69a7` are ancestors of HEAD.
- No mutation is left in the tree (`git status --porcelain -- crates` is empty).
- `docs-check.py summary 71-16-SUMMARY.md f25d4d44 HEAD`: `summary: ok`.
- A multi-line search (`rg -nU "store\s+create"`) over `docs` and `README.md` finds no line that names 75 or busy for `store create`.
