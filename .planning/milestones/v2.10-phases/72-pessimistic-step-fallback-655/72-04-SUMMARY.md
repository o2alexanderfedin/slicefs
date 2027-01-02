---
phase: 72-pessimistic-step-fallback-655
plan: 04
subsystem: filesystem-write-path
tags: [step-fallback, locked-twin, to-overlay, cap-step, gap-fill, red-first, mutation-check]

requires:
  - phase: 72-pessimistic-step-fallback-655
    provides: "StepPolicy, Tries, locked_step_done, stream_step_fallback, steps_dropped / step_fallbacks counters (72-01); policy in the App and the mount (72-02)"
provides:
  - "to_overlay_fallback: the switch to an overlay with Phase B under the cell lock (to_overlay_in with StepMode)"
  - "cap_step falls back to rebase_step_counted (locked) after the policy asks for it; one accounting for the locked and the unlocked cap step (mark_copy, count_published)"
  - "the gap fill, the append size read and the content check each run locked after the policy asks for it"
  - "no interim STEP_TRIES exit in the main loop of write_in_cell: only the Off policy gives up at 16 drops; After(K) with K above 16 is valid"
affects: [72-05, 72-06, 72-07, 72-08]

actuals:
  tokens: 8400    # chars/4 over the diff of the plan (33648 chars, git diff plan_head_before..HEAD -- crates)
  tasks: 3
  commits: 3
plan_head_before: 4f53c7f782c47a7965268286ec1904f65736e21a
plan_head_after: 12426761e396219f9103e48cd038f46a3cd79f50

tech-stack:
  added: []
  patterns:
    - "a step kind gets its locked twin by taking the StepMode of the step (Unlocked, Fallback), not by a copy of its body"
    - "accounting that two step forms must share lives in one private helper that both call, and a test compares the two forms"
    - "a read-only step (size read, content check) under a Locked decision runs inline with the cell held and counts one fallback"

key-files:
  created:
    - .planning/phases/72-pessimistic-step-fallback-655/72-04-red-site-a.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-04-tdd-red.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-04-mutations.log
  modified:
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs-cli/tests/step_fallback.rs

key-decisions:
  - "to_overlay keeps its signature; to_overlay_in(mode) is the body and to_overlay_fallback the locked form, so the flusher, pay_budget and setattr_size_open (unchanged) stay on the unlocked form."
  - "rebase_step keeps its destroy-only meaning (no accounting); the locked cap step calls rebase_step_counted, which is rebase_step_in with counting on. The shared helpers are mark_copy and count_published."
  - "cap_step asks the policy itself (tries.decide()), so the post-apply loop (site C) also falls back through it already; its own interim exit stays for Plan 72-05."
  - "A read-only step under the Locked decision (size read, content check) counts one step_fallbacks and does not reset the drops in a row (nothing is published); the decision of a turn is fixed at the loop top."

patterns-established:
  - "Mutation and tdd-red scripts as in 72-01 and 72-03 (session scratchpad): code and tests staged, one break applied to a staged file, one test run, the file restored from the index."

requirements-completed: []  # STEP-01 is NOT complete: sites B, C and D follow in Plan 72-05.

duration: 35min
completed: 2026-12-30
status: complete
---

# Phase 72 Plan 04: Site A complete Summary

**Every step kind of the main loop of `write_in_cell` now has a locked twin (switch to an overlay, cap step with its accounting, gap fill, size read, content check), the interim 16-drop exit of the loop is gone, and a random write, a write at the hard cap and a write past the reorder window each succeed at 16, 17 and 1000 dropped steps.**

## Performance

- **Duration:** about 35 min (the `-p slicefs --lib` run alone takes 258 s)
- **Completed:** 2026-12-30
- **Tasks:** 3 (1 tracer, 2 auto)
- **Files modified:** 2 under `crates/`, 3 logs

## Accomplishments

- **Switch (Task 1).** `to_overlay_in(g, mode)`: with `StepMode::Fallback` Phase B (`overlay_base`) runs with the cell held, takes no token and does not ask the drop hook; the generation and `last_committed_root` check stays. The switch arm of `write_in_cell` runs it after the policy says `Locked`, through `locked_step_done` (`Ok(false)` gives EIO, never a loop).
- **Cap step (Task 2).** `cap_step` asks the policy; on `Locked` it waits for any token first (as before), counts one fallback and runs `rebase_step_counted(ino, &mut g.file, free)` with the cell held; the trace line goes to `g.notes`. The bounded-copy mark (`mark_copy`) and `save_steps` / `freed_bytes` (`count_published`) are two private helpers that `rebase_unlocked` and the locked step both call. `rebase_step` keeps its numbers for `finalize_locked`. The doc of `rebase_step` no longer says "never on a request path" (it names the locked cap step and the hook rule: a test hook must not wait for a request of the same file).
- **Gap fill, size read, content check (Task 3).** The gap arm uses `stream_step_fallback` (both forms: a pending piece below the offset, or zeros to the offset). The append size read and `has_content` run inline with the cell held. The interim exit `in_a_row() >= STEP_TRIES` at the loop top is removed; only `StepDecision::GiveUp` (the `Off` policy) gives EIO and counts `step_tries`.
- Results (default policy `After(3)`, `test_drop_steps` 15, 16, 17, 1000, all green after the change):
  - switch: `Ok(4 KiB)`, `steps_dropped` +3, `step_fallbacks` +1, `step_tries` +0, the file is an overlay after it;
  - cap: `Ok(10 MiB)`, +3 and +1 (one cap step), dirty cost on return 11 534 336 (equal to the hard cap, not above);
  - gap: `Ok(4 KiB)`, +6 and +2 (the gap step falls back, then the in-order step falls back);
  - `After(20)` with 1000 drops: success, `steps_dropped` +20, `step_fallbacks` +1;
  - `Off` with 16 drops on the switch shape: EIO, `step_tries` +1, `steps_dropped` +16, nothing changed;
  - `AlwaysLocked`: first write of a new file gives `step_fallbacks` +2; an `O_APPEND` write to a 64 KiB file gives +3 and lands at offset 64 KiB.

### The cap shape (probe numbers, as the plan asked)

Dirty limit 8 MiB, so the hard cap is 8 MiB + 1 MiB + 2 MiB = 11 534 336. A 1 MiB file is closed and opened again; a write of 8 MiB - 64 KiB at offset 0 puts it in overlay mode with dirty cost 8 323 136 (under the limit: no step). The probe write of 10 MiB at 16 MiB predicts about 18.8 MB, above the cap, with cost before above 0: the gate runs one cap step with `free = 7 274 624`, which takes the head of the extent (7 274 624 bytes copied). After it the write fits exactly at the cap (cost 11 534 336, the check is `>`), so the post-apply cap loop (site C) does not run. The apply is over the limit, so the over-limit step of site B runs afterwards (`rebase_cell`, 4 194 240 bytes, no `Tries`, no counter of dropped steps); with 1000 drops it is dropped by the hook and the write still returns `Ok` with the cost at the cap. A smaller shape (limit 4 MiB, 3 MiB dirty, 4 MiB write) was tried first: it also gives one cap step, but its cap step copies less than the over-limit step, so the equivalence test could not see the bounded-copy mark. The big shape makes the cap step the larger copy (7.27 MB against 4.19 MB), which is what lets M28 be red. Test time: the whole `step_fallback` target takes about 4 s.

## Task Commits

1. **Task 1 (tracer): the switch to an overlay falls back to a locked `to_overlay`** - `85b027fa` (feat)
2. **Task 2: the cap step falls back to a locked `rebase_step` that keeps the step accounting** - `97d7b016` (feat)
3. **Task 3: gap fill, append size read, content check; the interim exit goes** - `12426761` (feat)

**Plan metadata:** the commit of this SUMMARY and the state files (docs).

## Red evidence

| Item | Log | Result |
|------|-----|--------|
| `sites_a_switch_drop_16/17/1000` | `72-04-red-site-a.log` (block 1) | FAILED with `Err(5)` on the base; `_15` ok (declared control) |
| `sites_a_cap_drop_16/17/1000` | `72-04-red-site-a.log` (block 2) | FAILED with `Err(5)`; `_15` ok |
| `sites_a_gap_drop_16/17/1000`, `policy_after_20_in_order_drop_1000` | `72-04-red-site-a.log` (block 3) | FAILED with `Err(5)`; `_15` ok. The counter assert of the gap tests was added after this run (it would also fail the control on the base: 15 drops, no fallback) |
| `policy_always_locked_first_write_of_a_new_file`, `policy_always_locked_append_to_a_file_with_content` | `72-04-tdd-red.log` (second block) | FAILED before Task 3 (1 fallback instead of 2, and 1 instead of 3); `policy_off_switch_drop_16_gives_eio` is green on the base (old rule), so its entry is a break |
| `policy_always_locked_cap_step_keeps_the_step_accounting`, `policy_always_locked_cap_step_failure_gives_eio`, `policy_off_switch_drop_16_gives_eio` | `72-04-tdd-red.log` (breaks) | one-break FAILED runs: the locked step counts nothing; the locked step skips `forced_fail`; the `GiveUp` exit is gone |
| mutations | `72-04-mutations.log` | M4, M12, M28, M29, M30, M31, M32 all `RESULT Mn: red`; tree under `crates/` clean after each restore |

The failure test (`policy_always_locked_cap_step_failure_gives_eio`) is green on the base too (the unlocked step fails the same way); it guards the locked path and is red only under its break.

## Files Created/Modified

- `crates/slicefs/src/filesystem.rs` - `to_overlay_in`, `to_overlay_fallback`; `cap_step` locked branch; `rebase_step_in`, `rebase_step_counted`, `mark_copy`, `count_published`; the locked arms and the removed interim exit in `write_in_cell`; docs.
- `crates/slicefs-cli/tests/step_fallback.rs` - the tests of the plan (26 in the file now, 18 new here); helpers `switch`, `cap`, `cap_with`, `gap`, `steps_val`.

## Decisions Made

See `key-decisions`. Nothing public changed: every new item is private to `filesystem.rs`.

## Deviations from Plan

### Auto-fixed Issues

None needed (Rules 1-3 did not trigger).

### Differences from the plan text (no behavior risk)

1. **The cap shape** is bigger than the plan's "near the limit with a small limit" (see above), chosen so the equivalence test can see the bounded-copy mark. An extra test, `policy_always_locked_cap_step_failure_gives_eio`, was added for the plan sentence "`test_fail_steps` still gives EIO through the locked step".
2. **`STEP_TRIES` in the body of `write_in_cell`** appears 3 times (the `GiveUp` arm text, and the two names in the post-apply loop). The comment that named it at the loop top now says "16".
3. **Site C already falls back through `cap_step`** (it asks the policy itself). Its own exit `in_a_row() >= STEP_TRIES` stays until Plan 72-05, so with `After(K)` and K above 16 the post-apply loop can still end with `after_err` at 16 drops. With the default 3 it never reaches 16.
4. **Counter assert of the gap tests** was added after the red run (a base-red run needs the control green); the same for the switch tests.
5. **The mutation script** put a `let _ = (cost_before, &s)` in M12 so the break compiles; it is in the log.

## Known Stubs

None. `drain_lined_up` and `setattr_size_open` still count their own `drops` (Plan 72-05); the stress case `short_one_file_drop_every_1` stays ignored until then (ledger entry from 72-01).

## Threat Flags

None new. T-72-10 (a locked switch or cap step holds one cell lock across bounded work, only after K drops): the cap step copies at most `final_step` (7.27 MB in the test); the stall bound is the Phase 70 stall seen in 72-02. T-72-11 (accounting): one shared helper, test and M12, M28. T-72-12 (a hook that waits under a held cell): the doc rule of `rebase_step`. T-72-SC: no package added (`git diff 6bec6f9e -- Cargo.lock crates/*/Cargo.toml` is empty).

## Verification

- `step_fallback` 26 passed; `lock_free_io` 33; `rebase_step_tests` 4; `flusher_tests` 28; `lock_wait_rows` (with `lock-stats`) 4; `dirty_budget_tests` 1; `memory_bound_tests` 1; `-p slicefs --lib` 875 passed.
- Gates: clippy (`RUST_STABLE=stable scripts/safety/clippy.sh`, result ok), `time-inventory.sh --gate`, `storage-inventory.sh --gate`, `fault-ledger.sh --strict` exit 0.

## Owner questions (one-way doors)

None. No public item, no on-disk format and no lock order changed.

## Issues

None opened. No flake was seen: the red runs failed for the named reasons; every green run passed.

## Next Phase Readiness

Plan 72-05 moves `drain_lined_up` (site B) and `setattr_size_open` (site D) onto `Tries`, probes and fixes the post-apply loop (site C, interim exit), and un-ignores the stress case `short_one_file_drop_every_1` (with `drop_every` 1 and 3).

## Self-Check

PASSED: the three created logs and the SUMMARY exist, and the three task commits (`85b027fa`, `97d7b016`, `12426761`) are ancestors of HEAD.
