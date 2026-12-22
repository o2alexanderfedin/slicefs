---
phase: 61-several-mounts-2
plan: 02
subsystem: storage-engine conformance (model, sim, each-step, siblings)
tags: [several-mounts, MULTI-03, E1, siblings, conformance, gc]
status: complete
requires:
  - phase: 61-01
    provides: the guard removed; GC runs beside several roots
  - phase: 60-06
    provides: the sibling set of the writers of one store process
provides:
  - four collector cases beside sibling hits on the ManualClock (siblings.rs)
  - Sim::one_process and Host::siblings (actors that are one process, one kill, one sibling set)
  - model::sibling_run, sibling_writer, Log::sibling_hits; test nothing_published_is_lost_with_sibling_hits
  - each_step Mode::Siblings with three cases
  - conformance::condemned (the condemned list of the collector state, for tests)
affects: [61-03, 61-12]
actuals:
  tokens: 9000
  tasks: 3
  commits: 3
plan_head_before: e07dff538b9e78b449ece00bfb8bd9f80bd2b8b9
plan_head_after: faf38a946f2e1e61725556875c2b099f04cb095e
tech-stack:
  added: []
  patterns:
    - "A count of a run proves a path only with a control: with the sibling set off, the count must be 0"
key-files:
  created: []
  modified:
    - crates/storage-engine/tests/siblings.rs
    - crates/storage-engine/src/conformance/mod.rs
    - crates/storage-engine/src/conformance/model.rs
    - crates/storage-engine/src/conformance/sim.rs
    - crates/storage-engine/tests/model.rs
    - crates/storage-engine/tests/each_step.rs
decisions:
  - "A sibling hit is counted as a pack that a commit names, that the other writer of the process wrote, and that was not in the store at the open or last refresh of the writer; the collectors of the sibling run build no store index"
  - "a_collector_beside_siblings runs one fault per call (every 9): all 9 fates at each call take more than 30 min here"
metrics:
  duration: 39 min (wall time, with the 61-03 drafts in the waits)
  completed: 2026-12-21
---

# Phase 61 Plan 02: Engine proof of E1 with the shared writer set Summary

The conformance model now runs two branch writers that are one store process (one sibling set, one kill) beside tag writers, collectors, readers and the deleter; over 12 seeds 58 commits named packs that only the sibling lookup could find, and the checker found nothing live deleted and nothing published lost. Four ManualClock cases and three each-step cases show the same for single collector rounds and for a fault at each call. No engine bug was found; no engine code outside `conformance/` changed.

## Tasks

| Task | Name | Commit | Files |
|---|---|---|---|
| 1 | Collector cases beside sibling hits (ManualClock) | 605cfff3 | tests/siblings.rs, src/conformance/mod.rs |
| 2 | Conformance model with a shared sibling set per process | bcb4c99f | src/conformance/model.rs, src/conformance/sim.rs, tests/model.rs |
| 3 | Each-step runs with a shared sibling set | faf38a94 | tests/each_step.rs |

## Tests and results

| Test | Result | Time |
|---|---|---|
| siblings.rs `a_condemn_after_a_sibling_hit_keeps_the_pack` | pass; the side thread saw P in the condemned list before B renewed; P stays, B's commit names P | 9 tests of the file: 0.05 s |
| siblings.rs `the_hit_pack_stays_when_a_closes_or_dies` | pass, both runs (A closes; A stops to renew and the rounds end its lease after `expire`) | |
| siblings.rs `a_writer_that_opens_after_the_condemn_gets_no_hit` | pass; B opened while P was condemned, wrote its own copy; P gone after the rounds | |
| siblings.rs `a_dead_pack_of_a_stays_while_b_has_a_noted_hit` | pass; a round condemned P (dead for A); B's lease, then B's head keep it | |
| model.rs `nothing_published_is_lost_with_sibling_hits` | pass, seeds 0..12: 58 sibling hits, 289 published, 43 rounds, 370 packs removed | 6.9 s |
| model.rs, the two old tests | pass, unchanged numbers in form | 3 tests: 9.9 s |
| each_step `a_writer_with_a_sibling` | pass, 1800 runs (each fate at each call) | the two writer cases ran together in under 8 min |
| each_step `a_second_writer_with_a_sibling` | pass, 702 runs | |
| each_step `a_collector_beside_siblings` | pass, 1075 runs (one fault per call) | 197 s |

All on virtual time (ManualClock or the sim), with the real-time watchdog of the file in siblings.rs. `cargo clippy -p storage-engine --tests -- -D warnings`: ok.

**Controls (run by hand, not committed):** (1) siblings.rs setup (a) with no put of X by B: the rounds free P, so the cases can see a loss. (2) `sibling_run` with the sibling set off: 0 sibling hits over the 12 seeds (the first form of the count gave 116 there, see deviation 2).

## Engine bugs

None found. Each case and seed passed on the first run with the engine as it is (these are proof tests: they are green from the start, so there was no RED step to show).

## Deviations from Plan

**1. [Rule 3] `conformance::condemned` added to src/conformance/mod.rs** (not in the file list of Task 1): the cases must see that a round condemned P before B renews, and `record::Gc` is crate-private. Inside `conformance/`, so the acceptance "no change outside conformance/" holds.

**2. [Rule 1] The first hit count counted packs that an open finds.** A branch writer reads the tables of the packs that are in the store at its open (and at `refresh`), so a commit can name a pack of the other writer without the sibling lookup: with the set off the count was 116. The count now takes only packs that were not in the store at the open or the last refresh of the writer, and the collectors of the sibling run build no store index (else `index_find` is a second path). With the set off it is 0; with it on 58.

**3. Process model.** The two branch writers are two actors (two threads, as two roots of one store process) tied by `Sim::one_process`: a kill of one kills both, and both stores share the set. They write the branches `s0` and `s1` from one pool of 30 blobs, so hits happen.

**4. `a_collector_beside_siblings` runs every 9th pair.** With all 9 fates at each of its 1075 calls (9675 runs) it did not end in 30 min (`timeout 1800`, rc 124; the process was gone after it). It now runs one fault at each call, and the fate turns from call to call (the step rule of `each_with`), so each fate meets about 120 calls. `EACH_STEP_SEEDS=2` runs every pair. The writer cases run every pair.

**5. Sibling runs use `small_packs: usize::MAX` in siblings.rs** (the ManualClock cases only), so a pack goes only because nothing uses it; the model and each-step runs keep `options()`.

## Known Stubs

None.

## Threat Flags

None. T-61-03 (a sibling hit in a condemned pack) is mitigated: the four cases, the model runs and the each-step runs found no loss.

## Self-Check: PASSED

- Files: the six modified files exist.
- Commits: 605cfff3, bcb4c99f, faf38a94 are ancestors of HEAD.
