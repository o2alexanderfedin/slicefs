# fix-flusher-passes — Summary

Issue #437 · PR #440 (into develop) · branch `fix/437-flusher-passes` · head `3dd5d1e0`
Crash gate: run 48672420583 (`crash.yml`, mode both, 50 rounds) — in_progress at report time; PR CI pending at report time

## Flake

Develop CI run 48659976314 (head 55158974), macOS job:
`flusher_tests::a_hot_file_above_half_the_budget_does_not_kick_after_an_empty_pass`
gave 3 passes (at most 2), steps 0. Linux passed.

## Root cause

Not time. The test ran under 1 s against a 60 s pass interval and a 1 h hot window; the
flusher condvar is parking_lot (no spurious wakeups); `before.passes` was 0.

Race in the flusher kick, two paths, either one gives a third empty pass:
- (a) `throttle_write` read `empty_pass` with no lock, then `kick_flusher` set `kicked` under the
  flags lock. A write that read `false` during pass 1 set `kicked` after the flusher took the kick of pass 2.
- (b) `kick_flusher` notified after the unlock; `flusher_loop` makes a pass after every wakeup, so a
  late notify woke the flusher for a kick it already took.

## Fix (crates/slicefs only)

- `FlushCtl::kick_for` (replaces `kick_flusher`): lock-free fast path kept; below the budget re-reads
  `empty_pass` under the flags lock; notifies with the lock held.
- `FlushCtl::end_pass` (from the end of `flush_pass`): stores `empty_pass` under the flags lock with
  `pass_done` / `pass_stuck`.
- New loom model `loom_a_kick_from_before_an_empty_pass_makes_no_third_pass`.
- Test unchanged; bound stays 2.

## Proof

Loom (bound 3): old = FAILED 3 passes; re-check only = FAILED; notify-under-lock only = FAILED; both = ok.

Stress under `taskpolicy -b`, scratch widening patch (3 ms pause check->lock, 5 ms hold before end of pass; not committed):
- before: 42/50 failed (3 passes x42, 2 x8)
- after: 0/150 failed (1 pass x17, 2 x133); re-check dropped a late kick in 80/100 runs
- plain base: 0/40 full-binary runs, 0/3200 parallel single-test runs (stdout captured, no pass counts); a separate 200-run --nocapture loop had 1 pass each — rate not measurable locally
- stress widens only path (a); path (b) is proven by loom only. CI log cannot tell which path hit CI (both give 3 passes, 0 steps)

## Checks

- `cargo test -p slicefs`: 528 passed
- `cargo test -p slicefs-cli`: 1038 passed
- flusher_tests full binary x25 under `taskpolicy -b`: 0 failed
- `scripts/safety/model.sh` (MODEL_CRATES=slicefs): 11 models ok
- `scripts/storage-inventory.sh --gate`: ok
- `scripts/safety/clippy.sh`: ok

## Deviations

- Loom found a second race (b, late notify) that the widened stress did not target; fixed in the same PR.
- Guard gap: the new loom model runs only in safety.yml (release gate), not on PR CI; ran by hand here.

- Cure is in production code (flusher kick), not a ManualClock conversion: the time suspects were refuted.
- Debug session file kept uncommitted in the worktree: `.planning/debug/437-flusher-passes.md`.
