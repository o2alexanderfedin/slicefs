---
phase: 47-gc-policy-index-memory-and-sharding-note
plan: 06
subsystem: gc
tags: [collector, gc, no-collector, docs, arch-01]
status: complete
requires: [47-04]
provides:
  - "NoCollector proof: a mount and slicefs gc delete nothing, with positive controls"
  - "composition-root.md: AppBuilder::collector, CollectorService, the limit 'only the engine deletes'"
affects: []
tech-stack:
  added: []
  patterns: ["a test waits on a count of ended rounds, so advance_until waits for the end of the pass"]
key-files:
  created: []
  modified:
    - crates/slicefs-cli/tests/collector_wiring_tests.rs
    - docs/design/composition-root.md
decisions:
  - "The NoCollector mount test checks packs by name after the unmount (a write adds packs, so a count alone cannot show a freed pack)"
  - "Counting gets a second counter, ended (count at the end of a round); the NoCollector mount test waits on it so no round is in flight at the unmount. calls still counts at the start, so the 47-04 tests keep their meaning"
metrics:
  duration: "17 min (09:15 worktree to 09:32 last push)"
  completed: 2026-12-11
actuals:
  tokens: 3724     # chars/4 of git diff plan_head_before..HEAD
  tasks: 2
  commits: 3       # git rev-list --count plan_head_before..HEAD
plan_head_before: 1c957ea03f4f34283d286ee05915ee383ad0ffb1
plan_head_after: e950ff2ab6bad8f9defc7a642eff5030a298fee6
---

# Phase 47 Plan 06: NoCollector proof and the composition-root page Summary

With `NoCollector` a mount on a `ManualClock` ends 3 collector rounds, writes and reads a file and deletes no pack; `slicefs gc` prints one `gc: freed 0 packs` round and still removes an ended pin; a positive control with the default collector frees packs on the same setup. `docs/design/composition-root.md` names the collector service and the limit "only the engine deletes".

PR: #498 (feature/47-06-no-collector-proof into develop), head e950ff2a. Not merged.
#389 comment: https://github.com/o2alexanderfedin/slicefs/issues/389#issuecomment-7628870766 (comment count before: 0, after: 1; state OPEN).
Crash run: none (the PR changes only a test file and a docs page).

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | a9b3d5e7 | test(47-06): with NoCollector a mount and slicefs gc delete nothing |
| 2 | 0bdf4a5d | docs(47-06): the collector service in the composition root |
| 1 fix | e950ff2a | test(47-06): keep the start count of Counting; wait on a count of ended rounds |

## Mutation outputs (EngineCollector in place of NoCollector, on the final code e950ff2a; edit dropped, not committed)

`a_mount_with_no_collector_deletes_nothing`:
```
thread 'a_mount_with_no_collector_deletes_nothing' panicked at crates/slicefs-cli/tests/collector_wiring_tests.rs:294:5:
no pack goes: ["pack/aa2bde2f08d42200b62cbb251120d2a3/0000000000000000-407cea", "pack/ac8cfd2235b0ecf164d6bf27f9738c40/0000000000000000-3f1"]
["gc: freed 2 packs, 4227291 bytes; copied 2103963 bytes; expired 0; names freed 0; damaged 0; missing 0; skipped 0"]
test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 4 filtered out; finished in 6.04s
```

`gc_with_no_collector_ends_after_one_idle_round_and_still_ends_a_pin`:
```
thread 'gc_with_no_collector_ends_after_one_idle_round_and_still_ends_a_pin' panicked at crates/slicefs-cli/tests/collector_wiring_tests.rs:321:5:
assertion `left == right` failed: one idle round:
expiry: removed 1 ended ref(s)
gc: freed 2 packs, 4227291 bytes; copied 2103963 bytes; expired 0; names freed 0; damaged 0; missing 0; skipped 0
gc: freed 0 packs, 0 bytes; copied 0 bytes; expired 0; names freed 0; damaged 0; missing 0; skipped 0
store disk usage: before 4228478 bytes (4 packs), after 2114290 bytes (3 packs)
  left: 2
 right: 1
test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 4 filtered out; finished in 2.52s
```

## af:plain

| file | kind | af:plain | same-facts |
|------|------|----------|------------|
| docs/design/composition-root.md | changed | yes | ok |

## Tests run

- `cargo test -p slicefs-cli --test collector_wiring_tests`: `test result: ok. 5 passed`; 10 runs in a bounded loop at 0bdf4a5d: 10/10 passed (11.7-12.3 s each); 5 runs at e950ff2a: 5/5 passed (12.2-12.9 s each).
- `slicefs-cli` was tested by the one changed target only; CI runs the rest.
- `python3 -I scripts/docs-check.py pages docs/design/composition-root.md`: `pages: ok`; `same-facts draft final`: ok.
- `storage-inventory.sh --self-test` and `--gate`: exit 0; `time-inventory.sh --gate`: exit 0.
- `cargo clippy -p slicefs-cli --all-targets`: exit 0, no warning in the changed file; `scripts/safety/clippy.sh`: CLIPPY result=ok, UNSAFE result=ok.
- Acceptance greps: the three test names 1 each; `thread::sleep|Instant::now` 0; `CollectorService` 2, `NoCollector` 1, `only the engine deletes` 1, `The three traits, and` 0.

## Deviations from Plan

1. **[Rule 1 - Bug] Test hang under the mutation.** The first mutation run of the mount test did not fail clean: it hung until the 60 s watchdog aborted the process. Inferred cause (from the `advance_until` doc and from the fix working; not traced): `Counting` counted a round when it started, so `calls >= before + 3` was true while the third `EngineCollector` round still slept on the `ManualClock`; after `advance_until` returned no one moved the clock, and the unmount waited for that round. A first fix moved the count of `calls` to the end of a round (0bdf4a5d); that weakened the 47-04 assert "no call before the interval", so e950ff2a puts `calls` back at the start and adds a second counter `ended` that the `NoCollector` mount test waits on. No bound or timeout changed. Not a flake (it was deterministic under the mutation), so no issue.
2. **Mount test shape.** The plan said "the pack count is not lower than before". A write through the mount adds packs, and an `EngineCollector` round frees 2 and copies 1, so a count alone may not fail under the mutation. The test checks that every pack name from before is still there after the unmount, and also that the count is not lower. All asserts come after the unmount, so a failed assert leaves no mount up.
3. **Fixed `Fresh.ms`** for the pin (1000) and the ref map opened through the test's `App`, so the test file reads no wall clock. The expiry pass of `gc_with` still reads the system time; the pin end (10 s after the epoch) is in the past on any real clock.
4. Process: STATE.md / ROADMAP.md / REQUIREMENTS.md not updated and this SUMMARY not committed, per the owner execution rules for this run.

## Known Stubs

None.

## Issues filed

None. The hang above was seen only under the throwaway mutation and its cause is fixed in this PR; the real tests passed 10/10.

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/tests/collector_wiring_tests.rs, docs/design/composition-root.md
- FOUND: a9b3d5e7, 0bdf4a5d, e950ff2a (ancestors of the branch head)
- PR #498 open into develop; head contains current origin/develop.
