---
phase: 67-evidence-counters-and-red-tests
plan: 02
subsystem: evidence
tags: [evid-03, evid-04, red-test, zero-digest]
requires:
  - phase: 67-01
    provides: busy counters plumbing
provides:
  - EVID-03 result (green on the current tree)
  - EVID-04 result (red, real bug, issue #830)
affects: [71]
key-files:
  created:
    - .planning/phases/67-evidence-counters-and-red-tests/67-02-EVID04-red.patch
    - .planning/phases/67-evidence-counters-and-red-tests/67-02-EVID04-red.log
  modified: []
requirements-completed: [EVID-03, EVID-04]
---

# Plan 67-02 Summary: EVID-03 and EVID-04

## EVID-03: green

- Test: `a_busy_store_at_the_last_release_of_a_replay_loses_no_data` (`crates/slicefs/src/mount.rs`).
- Tree: `570fb3cf`. Result: `test result: ok. 1 passed; 0 failed`.
- The final release of a write-log replay that meets a busy store fails the replay. The log stays, and the next start reads the file back (#792, fixed by #793, released in v2.8.1). No new test was made.

## EVID-04: red, real bug, issue #830

- The test `a_busy_manifest_page_put_installs_no_zero_digest` failed in 6 runs out of 6, on a manual clock:
  `EVID-04: flush Ok, took 150ms of the clock, digest zero: true, busy retries of the flush: 0`.
- Cause: `StoreIo::put_with` keeps the busy error and returns `ObjectKey::ZERO`. `prepare_manifest` never returns `Err`. `flush_cell` installs ZERO with `set_manifest_digest` and sets `cas_committed`.
- The test proves that it reached the page put. The data chunk and the root node were in the store before the disk was held. The one 150 ms slot wait can only come from the page put. No "content store error" line came from `end_padded`.
- Corrections to the plan found while the test was made:
  - `end_padded` also puts the root SFM node (class Ordinary), so the test puts the data chunk and the root node first.
  - A pack that is full by bytes still takes a small page. The test uses `rig_with(|t| t.pack_objects = 64)` so that the ordinary open pack is full by object count.

## Owner decision (2026-12-24)

"Fix now + patch". Issue #830 is open. The fix is made on the branch `hotfix/830-zero-digest` from `main` (v2.9.0). The test goes in with the fix and turns green there. Then a v2.9.x patch release, and the same fix goes into `develop`. The phase branch commits no copy of the test, so the two branches do not conflict.

The red patch and log are kept in this folder as evidence.

## Deviations

- No test commit on the phase branch (by the owner decision above).
