---
phase: 73-close-170-and-docs
plan: 05
subsystem: testing
tags: [s7, doc-01, cond-01, docker-harness, slow-disk, probe]

requires:
  - phase: 73-04
    provides: H = 02543a3bb278da39a2dbb8805be90eaee2e76dba, the final code head with all gates green
  - phase: 73-01
    provides: the HARNESS_WRITE_BPS, HARNESS_THROTTLE_DEV and HARNESS_TMPDIR_VOL knobs of run.sh harness
provides:
  - runs/s7-doc01.log, the fast S7 run on H (PASS)
  - runs/s7-doc01-slow.log, the S7 run on a 40 MiB/s disk on H (PASS), with the warm-up, the samples and the valid probe (probe-dd-4.log)
  - runs/s7-verdict.txt (H, FAST, PROBE, SLOW, COND01, COMMENT: one current line each)
  - 73-COND-01.md, decision "not needed"
  - the section "DOC-01 runs after the fixes" appended to the #170 debug record
affects: [73-06 (the #170 comment is allowed: COMMENT=allowed)]

actuals:
  tokens: 0
  tasks: 3
  commits: 5
plan_head_before: 8a3d7a878e4d159a542d6ec04ff413bc3885e822
plan_head_after: 0ce3e9ed931c866c0f612fd7629ba8e2035fbdc0

key-files:
  created:
    - .planning/phases/73-close-170-and-docs/runs/s7-locks.log
    - .planning/phases/73-close-170-and-docs/runs/s7-doc01-warmup.log
    - .planning/phases/73-close-170-and-docs/runs/s7-doc01.log
    - .planning/phases/73-close-170-and-docs/runs/s7-doc01-slow-warmup.log
    - .planning/phases/73-close-170-and-docs/runs/s7-doc01-slow.log
    - .planning/phases/73-close-170-and-docs/runs/s7-slow-samples.log
    - .planning/phases/73-close-170-and-docs/runs/probe-dd.log
    - .planning/phases/73-close-170-and-docs/runs/probe-dd-2.log
    - .planning/phases/73-close-170-and-docs/runs/probe-dd-3.log
    - .planning/phases/73-close-170-and-docs/runs/probe-dd-4.log
    - .planning/phases/73-close-170-and-docs/runs/s7-verdict.txt
    - .planning/phases/73-close-170-and-docs/73-COND-01.md
  modified:
    - .planning/debug/170-eio-under-load.md

key-decisions:
  - "FAST=PASS and SLOW=PASS on H: no EIO, flusher_errors=0, flusher_busy=0, every busy counter 0, exit 0"
  - "The first two probes failed by a fault in the probe method (the control wrote the same file as the limited run); a diagnostic hold proved it; the run that counts used the plan limit of 40mb, so the 15mb deviation was never used"
  - "COND-01 is not needed: both runs within_cap=true, max_dirty_mib 66 (ceiling 152)"
  - "COMMENT=allowed: plan 73-06 may post the #170 comment"

requirements-completed: [DOC-01]

completed: 2027-01-01
status: complete
---

# Phase 73 Plan 05: S7 runs on the final head, COND-01 and the #170 record Summary

**The S7 run on H passes on a fast disk (4 x 2048 MiB) and on a disk limited to 40 MiB/s (4 x 512 MiB, the E2 setup that gave EIO before the fixes): no EIO, no flusher error, no mismatch, every busy counter 0. COND-01 is not needed. The #170 comment is allowed.**

## Fast run (Task 1, D-01): PASS

Command, unchanged from EVID-02: `STRESS_SEED=1795492903707110156 S7_THREADS=4 S7_FILE_MIB=2048 S7_FLUSHER=1 timeout 1800 scripts/docker-linux-test/run.sh harness s7_budget_baseline`, `SLICEFS_TARGET_VOL=slicefs-target-4026934643`, in the shared lock (taken after 0 s), after a touch of 437 files under `crates/` and an unthrottled warm-up. Start 2027-01-01T14:09:23Z, end 14:14:18Z, exit 0, the test ran 289.68 s (EVID-02: 122.42 s). Host load averages about 340.

```
S7 threads=4 serialize=false flusher=1 cap_checked=true file_mib=2048 write_mib=128 peak_rss_mib=239 vmhwm_mib=239 cap_mib=320 within_cap=true slowest_write_ms=11182.0 rebase_steps=490 max_dirty_mib=66 rss_start_mib=61 rss_after_writes_mib=239 commit_every_s=30 commits=8 commit_hold_max_ms=629.1 commit_total_max_ms=18471.7 commit_gate_wait_max_ms=2283.8 flusher_passes=1514 flusher_steps=143 flusher_published=34 flusher_drops=34 flusher_skips=75 flusher_errors=0 flusher_busy=0 throttled=795 throttle_timeouts=715 throttle_wait_max_ms=286 write_busy_retries=0 mmap_threshold=131072 heap_live_at_peak_rss_mib=250 malloc_free_at_peak_rss_mib=42 save_steps=422 freed_bytes=536283584 busy_slot_wait=0 busy_step_wait=0 busy_step_tries=0 busy_request_deadline=0 busy_gate_deadline=0 busy_parked_queue_space=0 busy_limit=0 busy_steps_dropped=0 busy_step_fallbacks=0
```

- EIO or give-up lines: 0. `test result: ok. 1 passed`.
- Peak RSS 239 of 320 MiB. Max dirty 66 MiB. Slowest write 11182.0 ms (EVID-02: 8900.3). Slowest commit n=1: 18466.1 ms total; in its head 5749 ms of journal sync and 11649 ms of `commit_branch`; the largest `[pack] sync` took 606 ms. No wait reached `stall_limit`.
- The line of commit n=6 is torn in the log; its values are read from the text of the `S7 commit` line. The log is not edited.

## Slow-disk run (Task 2, D-03 to D-06): PASS

Command: `HARNESS_WRITE_BPS=40mb HARNESS_THROTTLE_DEV=/dev/vdb HARNESS_TMPDIR_VOL=s7-slow-vol STRESS_SEED=1795492903707110156 S7_THREADS=4 S7_FILE_MIB=512 S7_FLUSHER=1 timeout 1800 scripts/docker-linux-test/run.sh harness s7_budget_baseline`, after a touch and an unthrottled warm-up in the same lock hold. Start 14:30:50Z, end 14:34:16Z, exit 0, the test ran 200.61 s.

```
S7 threads=4 serialize=false flusher=1 cap_checked=true file_mib=512 write_mib=128 peak_rss_mib=247 vmhwm_mib=247 cap_mib=320 within_cap=true slowest_write_ms=8724.2 rebase_steps=429 max_dirty_mib=66 rss_start_mib=61 rss_after_writes_mib=238 commit_every_s=30 commits=6 commit_hold_max_ms=1447.0 commit_total_max_ms=13967.0 commit_gate_wait_max_ms=1211.1 flusher_passes=1232 flusher_steps=185 flusher_published=42 flusher_drops=37 flusher_skips=106 flusher_errors=0 flusher_busy=0 throttled=537 throttle_timeouts=411 throttle_wait_max_ms=292 write_busy_retries=0 mmap_threshold=131072 heap_live_at_peak_rss_mib=259 malloc_free_at_peak_rss_mib=25 save_steps=342 freed_bytes=524175552 busy_slot_wait=0 busy_step_wait=0 busy_step_tries=0 busy_request_deadline=0 busy_gate_deadline=0 busy_parked_queue_space=0 busy_limit=0 busy_steps_dropped=0 busy_step_fallbacks=0
```

- EIO or give-up lines: 0. `test result: ok. 1 passed`. Peak RSS 247 of 320 MiB, max dirty 66 MiB, slowest write 8724.2 ms, slowest commit n=2 13963.5 ms (11464 ms in `commit_branch`), largest `[pack] sync` 1278 ms.
- Validity (rule 2b): the S7 temp dir was on `s7-slow-vol` (mount and `TMPDIR=/s7tmp` in `runs/s7-slow-samples.log`); the container had the write limit 41943040 B/s on `/dev/vdb`; the store grew about 38 to 40 MiB/s between commits; file data went at 10.2 MiB/s against 28.3 MiB/s in the fast run (2.8 times slower). The binary mtime was 14:30:40 UTC before and after (read by hand, see Deviations), and the throttled log has no `Compiling` line.
- Probe of the run (`probe-dd-4.log`): control 148 MB/s, limited 35.5 MB/s, control 250 MB/s.

## How the probe went wrong twice (facts)

The first two holds failed the 2 x control rule (34.2 vs 41.1 MB/s at 40mb; 35.3 vs 39.1 at 40mb and 15.5 vs 15.6 at 15mb). The orchestrator asked to look at the probe method. The probe driver wrote the control to the same file `/v/probe` as the limited run, right after it, so the control followed the limit. A diagnostic hold (`probe-dd-3.log`) with a new file per step gave control 151, limited 36.8, control 220 MB/s. The probe driver was fixed in the scratch folder (H did not move) and hold B ran once more at the plan limit of 40mb. The 15mb limit, a deviation from D-03, was never used in a run.

## COND-01 (Task 3, D-09): not needed

`73-COND-01.md`: EVID-02 (RSS 247, dirty 65, timeouts 455 of 535), fast run (RSS 239, dirty 66, timeouts 715 of 795), slow run (RSS 247, dirty 66, timeouts 411 of 537). The ceiling is 4 x `hard_cap_of` = 4 x (32 + 4 + 2) = 152 MiB. Both runs are within the cap; `max_dirty_mib` is 66 in both, does not grow with file size or a slow disk, and is far below 152. No code is built.

## Verdict file

`runs/s7-verdict.txt` has one current line per key: `H=02543a3b...`, `FAST=PASS`, `PROBE=ok`, `SLOW=PASS`, `COND01=not-needed`, `COMMENT=allowed`. The earlier tries are under `# try N:` lines. There is no REPRO line. The STOP rule is a stricter reading than the parenthetical of D-06 (it adds the stall counters to D-01's `flusher_busy=0`); it did not matter, because no counter was above 0.

## Debug record (Task 3)

The section `## DOC-01 runs after the fixes (Phase 73, 2027-01-01)` is appended to `.planning/debug/170-eio-under-load.md`, with two sub-parts about the second and third try of the slow run (the third replaces the first result line of the section). 190 lines added, 0 deleted; the front matter and `status: awaiting_human_verify` are unchanged.

## Deviations from Plan

- **[Rule 3 - method, probe]** The probe of hold B had a method fault (control on the same file as the limited run). Fixed in the scratch driver (control first on a new file, `sync`, limited on a new file, `sync`, second control on a third new file); a diagnostic lock hold proved the fault; the hold B that counts ran once at the plan limit. The two failed probe logs stay as records with a note.
- **[Rule 3 - method, binary path]** The driver looked for the test binary at `target/release/deps/stress_harness-*`; this cargo puts it at `target/release/build/slicefs-cli/<hash>/out/`. The two `stat` lines of the driver show an error. The mtime was read by hand on the right path during the run and after it; both are 2027-01-01 14:30:40.377944164 UTC (noted in `runs/s7-locks.log`).
- The drivers wrote their logs to the scratch folder and the logs were copied into `runs/` after the hold, so that `git status --short` stayed empty after the touch.
- The orchestrator allowed a 15mb limit as a deviation from D-03 if the 40mb probe failed again; it was not needed.

## Flakes, bugs, new names

- Flake: none in the runs. The first two probes were a fault of the probe method, not of the product.
- Possible bug: none. The commits of the runs are slow (fast run up to 18.5 s, slow run up to 14.0 s) but the runs pass and no wait reached `stall_limit`. The fast run is slower than EVID-02 (9.8 s); the host load of EVID-02 was not recorded, so the cause is not known.
- New public name: none.

## Task Commits

1. Task 1, fast run: `e1a07ac2`
2. Task 2, first probe hold (failed probe record): `d7f2da8f`
3. Task 3, COND-01 and the debug record (first version): `6277085e`
4. Summary and state of the first version: `2b1e4e9c`
5. Second probe hold record: `0ce3e9ed`
6. Diagnostic hold, slow run, final records: the commit that carries this summary

## Known Stubs

None.

## Self-Check: PASSED

- `runs/s7-doc01.log` has `S7 threads=4 ... file_mib=2048` and `# END ... exit=0;`; `runs/s7-doc01-slow.log` has `S7 threads=4 ... file_mib=512` and `# END ... exit=0;`; `runs/probe-dd-4.log` has the dd rate lines and `# PROBE ok`; `runs/s7-verdict.txt` has exactly one line each of H, FAST, PROBE, SLOW, COND01, COMMENT.
- No home path, worktree path or e-mail address in `runs/`, `73-COND-01.md` or the debug record (grep gate).
- `docker volume ls` shows no `s7-slow-vol`; `/tmp/slicefs-linux-run.lock` is gone; no `slicefs-fusetest` container is left.
- Nothing was posted on GitHub; `crates/`, `scripts/` and `docs/` are unchanged (`git diff --quiet H HEAD -- crates scripts docs Cargo.lock`).
