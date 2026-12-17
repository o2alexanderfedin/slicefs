---
status: investigating
trigger: "Is the stress harness (crates/slicefs-cli/tests/stress_harness.rs) really slower after Phase 56? 18.5 s against a 16.2 s baseline once, on a busy host (Phase 56 deferred item 2; audit PR #691 item (d))."
created: 2026-12-16T23:58:00Z
updated: 2026-12-16T23:58:00Z
---

## Current Focus

hypothesis: H1: on the manual clock, the slow part of each commit pass (after the gate is released) blocks all workers, because advance() waits for the whole tracked pass; in A ops overlap it. H2: B does more ops than A in the timed tests (250/250/500 vs ~165/196/450 real-time ops). H3: library change after 444d68dd (B vs C).
test: run1 (A/B/C, 5 palindrome blocks) for B vs C; then instrumented A and B (phases_patch.py) interleaved: work_ms vs commit_sum_ms, ops, adv_sum_ms per mode
expecting: H1 true if B work_ms ~= ops-time + commit_sum_ms and adv_sum_ms is large; H3 false if B ~= C
next_action: when run1 ends, build instrumented A and B with ab.py build --patch phases_patch.py and run 3 A B B A blocks with --exact serialize_off_target and full binary
bug_class: Bohrbug (deterministic op/commit counts; noise from host load only)

## Symptoms

expected: the default stress_harness binary is not slower than before the manual clock (56-05 baseline 16.19 s, 3 runs)
actual: 56-08 median 18.54 s (20 runs), on host load 11 to 27; one setting spread 18.0 to 37.1 s
errors: none (all tests pass)
reproduction: cargo test -p slicefs-cli --test stress_harness (debug), compare finished-in times
started: 56-05 (3a98141b), harness on ManualClock

## Eliminated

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

## Resolution

root_cause:
fix:
verification:
files_changed: []
