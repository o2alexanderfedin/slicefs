---
status: awaiting_human_verify
trigger: "Is the stress harness (crates/slicefs-cli/tests/stress_harness.rs) really slower after Phase 56? 18.5 s against a 16.2 s baseline once, on a busy host (Phase 56 deferred item 2; audit PR #691 item (d))."
created: 2026-12-16T23:58:00Z
updated: 2026-12-16T23:58:00Z
audit_acknowledged:
  milestone: v2.7
  at: 2026-12-17
  status: awaiting_human_verify
---

## Current Focus

hypothesis: confirmed: the count of commit passes of the timed manual runs (5/5/9 and 3/3 vs 2/2/2 and 1/1 in the baseline), each stopping all workers, made the binary ~1.2x slower
test: done: run4-abf (F 16.06 s vs A 17.24 vs B 21.51), mutant, gates; PR #695 (head e627fa6c, develop merged)
expecting: CI green on PR #695 (first Linux run of check_timed)
next_action: owner to accept the coverage trade: in one-file mode the worker gate wait (requests that wait for a cut) drops from 1.8-4.1 s (B) / 0.05-2.2 s (A) to ~1 ms (F); requests still meet commits in long_run (scripts/safety/deadlock.sh, release gate)
bug_class: Bohrbug (deterministic pass counts; wall-time noise from host load)

reasoning_checkpoint:
  hypothesis: "B is ~1.2x slower because Phase 56 moved COMMIT_EVERY (250 ms) from real to virtual time: a timed run now commits at each 62.5 ops (5/5/9 passes in serialize_off_target, 3/3 in crash_replay) where the baseline, which waited 250 ms after a ~1 s pass, made 2/2/2 and 1/1; each pass on the tracked manual clock stops all workers until it ends"
  confirming_evidence:
    - "run3: Y (track kept, 2 passes per mode) 16.45 s vs A 15.98 (pair median 0.994); B 19.91 (1.208); serialize_off_target A 15.54 / B 19.82 / Y 16.42"
    - "equal passes give equal work time with or without the track: many-files X (no track, 2 passes) 3358 ms vs Y 3217 ms; multi-handle X 4 passes 2563 ms > B 9 passes 2270 ms"
    - "run2/run3: B one-file 5 passes = 5.3-5.7 s of a 7.0-7.3 s worker phase; A 2 passes"
    - "short_one_file (counted, 10 vs 12 passes, equal ops) is not slower in B"
  falsification_test: "if F (2/2/3 and 1/1 passes, track kept) is still > 1.10x A with the same ops, the pass count is not the cause"
  fix_rationale: "the passes are the cost (run3: equal pass counts give equal times with or without the track), so their count goes back to the baseline count; ops stay 250/250/500 and 250/250 (>= baseline). Corrected after run5: the remaining passes race almost no request (F worker gate_wait ~1 ms), and B's gate wait (1.8-4.1 s one-file) is lost; this is a coverage trade, not a free deletion"
  blind_spots: "per-pass gate wait not measured (deadline-pass hypothesis checked only by Y=0 and the F measurement); the ~1 s pass cost itself (macOS fsync under load) is not studied; Linux timing not measured"
  candidate_causes:
    - "code (harness): commit cadence in virtual time (count of passes) - confirmed"
    - "code (harness): tracked loop stops all workers per pass - contributes only through the count (X vs Y)"
    - "code (library): changes after Phase 56 - eliminated (C ~= B)"
    - "environment: host load / macOS fsync cost - amplifies the per-pass cost equally for A and B; interleaving removes it from the ratio"
  and_gate: "yes: (many passes) AND (each pass stops the workers for ~1 s on this host); on a host with cheap commits the same pass count would cost little"

## Symptoms

expected: the default stress_harness binary is not slower than before the manual clock (56-05 baseline 16.19 s, 3 runs)
actual: 56-08 median 18.54 s (20 runs), on host load 11 to 27; one setting spread 18.0 to 37.1 s
errors: none (all tests pass)
reproduction: cargo test -p slicefs-cli --test stress_harness (debug), compare finished-in times
started: 56-05 (3a98141b), harness on ManualClock

## Eliminated

- hypothesis: H1 alone: the tracked wait (workers stopped for the whole pass) is the cause, so overlapping the passes with the ops fixes it
  evidence: run3 X (no track, passes beside the ops) 17.41 s vs Y (track kept, 2 passes) 16.45 s; equal pass counts give equal work time (many-files X 3358 vs Y 3217 ms); overlapped ops run ~2x slower (op_sum 11.3 vs 6.3 s); multi-handle X 4 passes 2563 ms > B 9 passes 2270 ms
  timestamp: 2026-12-17T00:45:00Z

- hypothesis: H3: a library change after Phase 56 (Phase 55 slots etc.) made the harness slower
  evidence: C (444d68dd, end of Phase 56 harness work) 19.00 s vs B 19.20 s, interleaved, 10 runs each
  timestamp: 2026-12-17T00:13:00Z

## Evidence

- timestamp: 2026-12-16T23:58:00Z
  checked: .planning/phases/56-virtual-time-leftovers/56-05-SUMMARY.md, 56-08-SUMMARY.md, deferred-items.md
  found: baseline 16.19 s is the unchanged file at HEAD e8b89382 (plan_head_before of 56-05); first manual-clock commit 3a98141b; 56-08 end 444d68dd
  implication: A = e8b89382, B = develop (b177d260); 333 commits apart, library changed too (Phase 55 slots etc.), so 444d68dd (C) can split harness vs library effects

- timestamp: 2026-12-17T00:02:00Z
  checked: smoke run, 1 A B B A block (copied debug binaries, run from the scratchpad)
  found: A 15.79/16.53 s, B 18.78/19.93 s (pair ratios 1.19, 1.21). Per test: serialize_off_target 15.6 -> 19.3 s and crash_replay_matches_apply 12.0 -> 14.9 s; short_one_file 16.1 vs 16.3 and short_many_files 10.8 vs 10.3 (no change). user+sys only ~3 s of ~16-20 s wall
  implication: the cost is in the two timed tests; the runs mostly wait (fsync/locks), they do not burn CPU; the longest test of B is serialize_off_target

- timestamp: 2026-12-17T00:10:00Z
  checked: crates/slicefs/src/commit_timer.rs commit(); manual_clock.rs advance/settle; stress_harness keep_going
  found: a commit is pre-gate content sync + cut under the gate + the slow part after the gate (nodes, syncs, root; "FUSE requests wait only for the cut"). On the manual clock, keep_going -> advance(OP_TIME) stops at each commit deadline and settle() waits until the tracked commit loop is back in its wait, i.e. the whole pass. timed_commit times on fs.clock(), so its hold/total are virtual on a manual run
  implication: candidate cause: in B the slow part of each commit blocks all 4 workers; in A (and production) ops overlap it. Need real-time commit sums per phase (phases_patch.py)

- timestamp: 2026-12-17T00:13:00Z
  checked: run1, interleaved A (e8b89382) / B (develop b177d260) / C (444d68dd), 5 palindrome blocks, 10 runs each (research_notes/stress-harness-ab/run1-abc)
  found: wall median A 16.07 [15.21-17.47], B 19.20 [18.16-22.10], C 19.00 [18.14-21.02]; B/A 1.195, 10 of 10 pairs B slower, ranges apart; C/A 1.183; user+sys A 2.72 B 3.22. Per test B vs A: serialize_off_target 15.44 -> 19.18, crash_replay_matches_apply 11.81 -> 14.97, short_one_file 16.02 -> 16.43, short_many_files 10.07 -> 9.72
  implication: real slowdown (~3.1 s). B ~= C, so H3 (library changes after Phase 56) is eliminated; the cost came with the Phase 56 harness change

- timestamp: 2026-12-17T00:22:00Z
  checked: run2, instrumented A/B (phases_patch.py), 3 palindrome blocks, phases.py medians
  found: serialize_off_target B work vs A: one-file 7044 vs 3552 ms (B 5 commits = 5252 ms: pre 399, cut 1367, post 3486; ops 250 vs 162), many-files 4156 vs 3662 (5 vs 2 commits, post 2207), multi-handle 2230 vs 1584 (9 vs 2 commits, post 1455). adv_sum (workers inside ManualClock::advance) 13289 / 9138 / 4870 ms. A commits only 2 per mode (its loop waits 250 ms after a commit ends, and a commit takes ~1 s on this host) and the ops overlap them. Setup 1.5-2.5 s per run() in both A and B
  implication: H1 confirmed: in B the workers stand still for each whole commit pass; post (after the gate) is ~65% of a pass and in A/production it overlaps the ops. H2 (more ops and more commits by virtual-time pacing) adds to it: AND-gate

- timestamp: 2026-12-17T00:45:00Z
  checked: run3, instrumented A/B/X/Y interleaved, 3 palindrome blocks (research_notes/stress-harness-ab/run3-xy); X = xp_untracked.py, Y = xp_interval.py
  found: wall medians A 15.98, B 19.91, X 17.41, Y 16.45; pair medians B/A 1.208, X/A 1.084, Y/A 0.994. serialize_off_target A 15.54 B 19.82 X 17.13 Y 16.42. Passes one-file/many/multi: A 2/2/2, B 5/5/9, X 3/2/4, Y 2/2/2. crash_replay unchanged in X and Y (15.4-15.8 s vs A 11.8; 3 vs 1 passes)
  implication: the pass count is the cause; the track matters only through it

- timestamp: 2026-12-17T00:50:00Z
  checked: per-run worker gate_wait of serialize_off_target one-file in run3; worker_one_file / write_blocks
  found: Y gate_wait 0-1 ms in 6/6 runs, B 1.8-4.1 s, A 0.05-2.2 s. A one-file op is write + read-back (2 gate holds). Y has no pass at the run deadline; B has one at 1000 ms where the other workers see now >= deadline, leave their loops and send release_fh while the commit is queued
  implication: on the tracked clock the mid-run passes race no request; the racing is in the pass at the deadline. Keep a pass at the deadline, drop the quiet mid-run ones

- timestamp: 2026-12-17T01:30:00Z
  checked: run4-abf (A/B/F uninstrumented, 5 blocks), run5-f-phases (instrumented F, 4 runs), mutant
  found: F 16.06 s vs A 17.24 vs B 21.51 (one B run 94 s in a host I/O burst, all its tests 3-4x slower); F passes 2/2/3 and 1/1; F worker gate_wait 1/1/19 ms (the deadline-pass race claim was wrong); mutant fails check_timed
  implication: the fix removes the slowdown; the serialize_off_target doc claim about the deadline race was corrected

## Resolution

root_cause: "Phase 56 (56-05) kept COMMIT_EVERY = 250 ms when it moved the stress harness to the manual clock, so a timed run commits at each 62.5 ops: serialize_off_target made 5/5/9 passes and crash_replay_matches_apply 3/3, where the real-time runs (which waited 250 ms after a ~1 s pass) made 2/2/2 and 1/1; AND on the tracked manual clock each pass stops all workers until it ends (~1 s on a busy macOS host). Not measured per pass: which of B's passes made its worker gate wait (1.8-4.1 s in one-file); F and Y (2 passes) show ~0-1 ms."
fix: "Config::commit_every per run (crates/slicefs-cli/tests/stress_harness.rs): serialize_off_target 1 s (a pass at the deadline in each mode, one more in the middle of multi-handle: 2/2/3), crash_replay_matches_apply 500 ms (one cut in the middle: 1/1), counted runs and system-clock runs 250 ms (COMMIT_EVERY). Ops unchanged. check_timed(cfg, o, want) asserts the exact pass count of each timed run (f6603177)."
verification:
  target_test: { result: pass, detail: "run4-abf (A/B/F, 5 blocks, 10 runs each, uninstrumented): F 16.06 s [14.78-19.53], A 17.24 [15.83-23.49], B 21.51 [19.23-94.26]; median pair ratio F/A 0.901 (F slower in 2 of 10 pairs), B/A 1.265 (9 of 10)" }
  mutation_check: { result: pass, reason_if_skipped: "no Stryker for Rust; manual mutant instead", mutant_killed: "xp_mutant.py (serialize_off_target commit_every back to 250 ms): check_timed fails '5 commit passes, want 2' (research_notes/stress-harness-ab/mutant)" }
  no_op_deletion: { result: flagged, deletion_justified_by_rca: partly, detail: "the fix removes commit passes (5/5/9 -> 2/2/3, 3/3 -> 1/1); ops unchanged. It also removes coverage: worker gate wait in one-file B 1.8-4.1 s, A 0.05-2.2 s, F ~1 ms; only 600 ms and 1 s were tried with 2 passes. Coverage trade for the owner to accept" }
  adjacent_tests: { result: pass, detail: "stress_harness 6 passed; serialize_off_target --features deadlock-detect passed; time-inventory.sh --gate exit 0 fixed-wait=0; clippy +1.100.0 --tests and deadlock-detect exit 0" }
  revert_and_reconfirm: { result: pass, detail: "B (no fix) and F (fix) in the same interleaved run4: bug present in B (1.265), gone in F (0.901)" }
  guardrail_verdict: accepted
  oracle_type: specified (exact pass count per timed run)
  gate_wait_note: "instrumented F (run5-f-phases): worker gate_wait 1/1/19 ms; the deadline pass does not race the end-of-run requests (pre-gate sync drains them); the first doc text that said so was corrected"
files_changed: [crates/slicefs-cli/tests/stress_harness.rs]
