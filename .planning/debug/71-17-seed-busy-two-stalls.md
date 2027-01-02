---
status: awaiting_human_verify
trigger: "PR #893 (gsd/phase-71-busy-store, 49e4cbbf), safety.yml coverage job run 52655441301: busy_exit_codes::seed_on_a_busy_store_exits_75 failed at line 547: the seed gave up after 14.85s, not at the stall limit 7s (exit 75; bound STALL <= took <= 2*STALL on the ManualClock)."
created: 2026-12-29T18:00:00Z
updated: 2026-12-29T21:30:00Z
audit_acknowledged:
  milestone: v2.10
  at: 2027-01-02
  status: awaiting_human_verify
---

## Current Focus

hypothesis: "CONFIRMED (Evidence 3-5): AND-gate. Product: a seed or an import whose build failed on a busy store starts new store waits, each with a new stall limit (the 71-03 engine rule: one stall per wait, from its first turn): the workers of a seed take the next file after their busy error (only the apply thread sets `stop`), and `finish` -> `cs.close()` flushes the failed build. Rig: it hid this by a free of the disk at the first give-up, but after the free it moved the clock while the released uploads were pending outside `HeldDisk::write` (the #851 gap), so one of those later waits could stall a second time; one advance(STEP) also went on past the arm of the hook (0.85 s)."
test: "done: red on 49e4cbbf, green on bf6e56f7, M1/M2 red, rig proof with forced delays, loops"
expecting: "seed and imports give up once: took 7 s, give-ups = first waits (4 and 1)"
next_action: "owner review of b955c741, bf6e56f7, 518f448c (not pushed); owner questions in 71-17-SEED-FLAKE.md"
bug_class: "Bohrbug for the product part (three stall windows every time with no progress); Heisenbug for the CI symptom (rig race)"
reasoning_checkpoint:
  hypothesis: "On a store with no progress, the seed ends after 3+ stall limits because, after its build failed, it starts new waits for uploads (next jobs of the workers, the flush of the close), and each new wait starts its own stall limit."
  confirming_evidence:
    - "DBG_NOFREE seed: worker stalls at 8 s, new worker waits from 8 s stall at 15 s, flush_turn of the command thread 15 s -> 22 s; exit 75 after 21 s"
    - "DBG_NOFREE imports: put stall at 8 s, flush_turn 8 s -> 15 s; 14 s"
    - "new rig with the disk held to the end on 49e4cbbf: seed 28 s / 9 give-ups, imports 14 s / 2 give-ups (71-17-red.log)"
  falsification_test: "with no new job after a failed file and no flush of a failed build, the seed still ends after more than one stall limit or more than one give-up per worker"
  fix_rationale: "a failed seed or import publishes nothing, so the flush of its build only waits; a file after the first failed file is never applied (the apply thread stops at the first error in walk order), so its put only waits. Neither wait can change the result."
  blind_spots: "a worker whose first wait starts late on a real clock (it took its job before the failure) still gets its own stall limit; an embedder that puts and then closes after a busy put waits twice (engine rule, owner decision). The lease is then given back by the drop of the front, not by close."
  candidate_causes:
    - "code (product): later waits of a failed build (seed.rs work/finish)"
    - "code (test rig): clock moves after the free while uploads are pending, and past the arm"
    - "environment: CI coverage build slows the upload threads (widens the rig window)"
  and_gate: "yes: the CI 14.85 s needs a later wait (product) and a clock move while real uploads were pending (rig); each fix alone removes the CI symptom only in part, so both are fixed"

## Symptoms

expected: the seed ends at the stall limit (7 s of the clock after the hook made the front busy), exit 75
actual: exit 75 after 14.85 s of the clock in one CI coverage run; local runs pass
errors: "/tmp/.tmpU6uYUk/src/f000: chunk store I/O: no pack upload of the store ended for 7 s (the upload slots stay full)"; assert at busy_exit_codes.rs:547
reproduction: CI coverage job (cargo llvm-cov nextest); locally the took values are 7 s, 7.85 s and 10 s (rig race visible, no failure yet)
started: test added in Plan 71-15 (review WR-03)

## Eliminated

- hypothesis: "the progress snapshot of a later wait (progress_at, #853) reads a stale count and so restarts the stall"
  evidence: "each later wait in the logs starts at the current time with the current count (progress 0, no upload end); progress_at is correct. The restart is by design (one stall per wait, 71-03 D-01); the cause is that the failed build starts the wait at all"
  timestamp: 2026-12-29T19:10:00Z

- hypothesis: "root_commit_on_a_busy_mount_exits_75 has the same pattern"
  evidence: "3 runs: one flush wait 1 s -> 8 s, the retry gives up, waited 7 s (71-17-nofree-all.log)"
  timestamp: 2026-12-29T19:10:00Z

## Evidence

- timestamp: 2026-12-29T18:10:00Z
  checked: CI log of run 52655441301
  found: "exit 75 after 14.85s; error of f000 (a stall error, not a hand-back); the test ran 0.158 s of real time"
  implication: "14.85 = 15 - 0.15: the arm of the hook is at a 150 ms hand-back deadline, the end at 15 s"

- timestamp: 2026-12-29T18:20:00Z
  checked: "loop of 40 + 30 runs (10 in parallel, loaded host) with DBG lines in slot_turn, Core::upload and the rig (71-17-rig-7.85s.log, 71-17-rig-10s.log)"
  found: "took 7 s (63), 7.85 s (6), 10 s (1). 7.85 s: one advance(1 s) stops at 150 ms (the hook arms) and goes on to 1 s before any worker waits; all worker waits start at 1 s. 10 s: after the free at 8 s, two new worker waits start at 8 s with progress 0, the clock moves 8 -> 9 -> 10 -> 11 while the released uploads end at 8 s and 11 s"
  implication: "the rig moves the clock while the command does real work: in one advance past the arm, and after the free while uploads are pending outside HeldDisk::write"

- timestamp: 2026-12-29T18:30:00Z
  checked: "the seed with the disk held for the whole command (DBG_NOFREE, 71-17-nofree-all.log)"
  found: "armed at 1 s; worker stalls at 8 s (and 9, 10, 11 s for workers that started late); two new worker waits start at 8 s with progress 0 and stall at 15 s; then the command thread waits until 22 s (lease-renew gone: finish -> close); exit 75 after 21 s"
  implication: "the product waits the stall limit three times in a row with no progress: a worker put, new jobs after a Busy, and the close flush of finish"

- timestamp: 2026-12-29T19:00:00Z
  checked: "DBG_NOFREE on the three import tests and a flush_turn DBG line (71-17-nofree-all.log)"
  found: "seed: stall 3 is flush_turn of the command thread (15 s -> 22 s). Import (both) and import --tar-view: put stall at 8 s, then flush_turn 8 s -> 15 s: 14 s, exactly 2*STALL, so the old bound (<= 2*STALL) let it pass"
  implication: "the close flush of finish() is the shared extra wait of seed and import; the seed also has new-job waits"

- timestamp: 2026-12-29T19:20:00Z
  checked: "new rig (disk held until the command returns, clock only while the expected waiters wait, at most to the next deadline; bound STALL <= took < STALL + STEP and give-ups == first waits) on the product of 49e4cbbf (71-17-red.log)"
  found: "seed: 28 s, 9 give-ups; import: 14 s, 2; import --tar-view: 14 s, 2; root commit: 7 s (passes)"
  implication: "red-first tests for the product part"

## Resolution

root_cause: "AND-gate. (1) Product: after a failed build on a busy store, a seed or an import started new store waits, each with its own stall limit by the 71-03 rule: workers took the next file after their busy error (only the apply thread set `stop`), and `finish` closed the front, whose flush waited again. Seed: 3 stall limits, import: 2. (2) Rig: it freed the disk at the first give-up (so it hid (1)), then moved the clock while the released uploads were not yet counted (#851 gap), so a later wait of (1) could stall a second time; one advance also went past the arm of the hook (+0.85 s), and the clock moved with one waiter (late first waits)."
fix: "b955c741 (test): rig holds the disk until the command returns, moves the clock only while the expected waiters wait, at most to the next deadline; exact bound took == STALL and give-ups == first waits. bf6e56f7 (fix): seed.rs work() drops each job after the first failed file (failed_at); finish() does not close a failed build (the drop gives the lease back, no flush)."
verification:
  summary: "red on 49e4cbbf (71-17-red.log: seed 28 s/8, imports 14 s/2); green on bf6e56f7 (7 s, first waits only); rig proof with forced upload and open delays (71-17-rig-proof.log: the old rig fails, the value 14.85 s comes again with the old rig on the fixed product; the new rig passes); loops: 500 seed runs and 300 + 150 + 60 runs of the other three tests under parallel load, 0 failed (71-17-loops.log); Linux run.sh cli-test busy_exit_codes 15 of 15 passed (71-17-linux.log); the instrumented coverage build was not run"
  target_test: { result: pass, tests: "busy_exit_codes: seed_on_a_busy_store_exits_75, import_on_a_busy_store_exits_75, import_whose_tar_view_finish_meets_a_busy_store_exits_75" }
  mutation_check: { result: pass, tool: "manual mutations (Rust; no Stryker), 71-17-mutations.log", mutant_killed: "M1 (finish closes a failed build), M2 (no failed_at), M3 (failed build keeps its lease), X7c-X10c (the 71-15 WR-02/WR-03 mutations again on the new rig): all red" }
  no_op_deletion: { result: pass, deletion_justified_by_rca: true, note: "the fix removes the flush of a failed build and the later jobs of a failed seed; the RCA shows that neither can change the result (nothing is published, a later file is never applied)" }
  adjacent_tests: { result: pass, suites_run: ["71-suites.sh: 101 sets of slicefs and slicefs-cli on bf6e56f7, 0 failed", "seed_parallel_tests on 518f448c: 3 passed", "clippy -D warnings on slicefs and slicefs-cli", "scripts/time-inventory.sh --gate"] }
  revert_and_reconfirm: { result: pass, bug_returned_on_revert: true, fixed_on_reapply: true, note: "seed.rs of 49e4cbbf with the committed test: 28 s / 14 s / 14 s; seed.rs of bf6e56f7: 7 s" }
  guardrail_verdict: accepted
oracle_type: specified
files_changed: [crates/slicefs-cli/tests/busy_exit_codes.rs, crates/slicefs/src/seed.rs, crates/slicefs-cli/tests/seed_parallel_tests.rs]
