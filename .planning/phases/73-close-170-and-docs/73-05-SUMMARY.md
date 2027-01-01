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
  - runs/s7-doc01.log, the fast S7 run on H (verdict PASS)
  - runs/probe-dd.log, the dd probe of the slow-disk method (PROBE=fail, the throttled run did not run)
  - runs/s7-verdict.txt (H, FAST, PROBE, SLOW, COND01, COMMENT)
  - 73-COND-01.md, decision "owner decision" (slow evidence missing)
  - the section "DOC-01 runs after the fixes" appended to the #170 debug record
affects: [73-06 (must not post the #170 comment: COMMENT=not-allowed)]

actuals:
  tokens: 0
  tasks: 3
  commits: 3
plan_head_before: 8a3d7a878e4d159a542d6ec04ff413bc3885e822
plan_head_after: 6277085ecb2949e6b5b0498daac175801e8b2d16

key-files:
  created:
    - .planning/phases/73-close-170-and-docs/runs/s7-locks.log
    - .planning/phases/73-close-170-and-docs/runs/s7-doc01-warmup.log
    - .planning/phases/73-close-170-and-docs/runs/s7-doc01.log
    - .planning/phases/73-close-170-and-docs/runs/probe-dd.log
    - .planning/phases/73-close-170-and-docs/runs/s7-verdict.txt
    - .planning/phases/73-close-170-and-docs/73-COND-01.md
  modified:
    - .planning/debug/170-eio-under-load.md

key-decisions:
  - "FAST=PASS; the slow run did not run because the dd probe control was 41.1 MB/s, not 2 x the limited 34.2 MB/s (SLOW=NOT-RUN, PROBE=fail)"
  - "COND-01 is an owner decision: the rule needs both runs; the fast numbers alone would give not needed"
  - "COMMENT=not-allowed: plan 73-06 must not post on #170"

requirements-completed: []

completed: 2027-01-01
status: complete
---

# Phase 73 Plan 05: S7 runs on the final head, COND-01 and the #170 record Summary

**The fast S7 run on H passes (no EIO, `flusher_errors=0`, `flusher_busy=0`, all busy counters 0). The slow-disk run did not run: the dd probe showed no clear limit, so by the plan there is no throttled run. DOC-01 is not complete, COND-01 goes to the owner, and the #170 comment is not allowed.**

## Fast run (Task 1, D-01): PASS

Command, unchanged from EVID-02: `STRESS_SEED=1795492903707110156 S7_THREADS=4 S7_FILE_MIB=2048 S7_FLUSHER=1 timeout 1800 scripts/docker-linux-test/run.sh harness s7_budget_baseline`, `SLICEFS_TARGET_VOL=slicefs-target-4026934643`, in the shared lock (taken after 0 s), after a touch of 437 files under `crates/` and an unthrottled warm-up (its S7 line has `busy_steps_dropped=` and no `store_wait_ms=`). Start 2027-01-01T14:09:23Z, end 14:14:18Z, exit 0, the test ran 289.68 s (EVID-02: 122.42 s). Host load averages about 340 during the run.

```
S7 threads=4 serialize=false flusher=1 cap_checked=true file_mib=2048 write_mib=128 peak_rss_mib=239 vmhwm_mib=239 cap_mib=320 within_cap=true slowest_write_ms=11182.0 rebase_steps=490 max_dirty_mib=66 rss_start_mib=61 rss_after_writes_mib=239 commit_every_s=30 commits=8 commit_hold_max_ms=629.1 commit_total_max_ms=18471.7 commit_gate_wait_max_ms=2283.8 flusher_passes=1514 flusher_steps=143 flusher_published=34 flusher_drops=34 flusher_skips=75 flusher_errors=0 flusher_busy=0 throttled=795 throttle_timeouts=715 throttle_wait_max_ms=286 write_busy_retries=0 mmap_threshold=131072 heap_live_at_peak_rss_mib=250 malloc_free_at_peak_rss_mib=42 save_steps=422 freed_bytes=536283584 busy_slot_wait=0 busy_step_wait=0 busy_step_tries=0 busy_request_deadline=0 busy_gate_deadline=0 busy_parked_queue_space=0 busy_limit=0 busy_steps_dropped=0 busy_step_fallbacks=0
```

- EIO or give-up lines: 0 (lines `MISMATCH`, `fails with EIO`, `it gives up (`, `content store error:`, `[FLUSH] step ... failed`, `errno 5`). `test result: ok. 1 passed`.
- Peak RSS 239 MiB against the cap of 320 MiB (EVID-02: 247). Max dirty 66 MiB (budget 64, ceiling 152).
- Slowest write 11182.0 ms (EVID-02: 8900.3). Slowest commit n=1: 18466.1 ms total, gate 17.9, cut 5.4, finish 18442.8; in the head, `journal_sync_ms=5749` and `commit_branch_ms=11649`; the largest `[pack] sync` of the run took 606 ms. The commits are slower than in EVID-02 (9815.8 ms); the host load of EVID-02 was not recorded, so the cause is not known.
- The line of commit n=6 is torn in the log (the `S7 commit n=6` text sits inside a `[commit-finish]` line). Its values are read from that text and its `[commit-head]` line; the log is not edited.

## Slow-disk run (Task 2, D-03 to D-06): NOT RUN

The driver (hold B) created the volume `s7-slow-vol`, found the device, and ran the `dd conv=fsync` probe on that volume.

- Device: the mountinfo line names `/dev/vdb1` (btrfs), so the parent disk is `/dev/vdb`, the disk of E2 in the #170 record. The sysfs lookup by major:minor found nothing (btrfs device number 0:36); the driver used `/dev/vdb`.
- Limited (`--device-write-bps /dev/vdb:40mb`): 34.2 MB/s. In the band of 25 to 45.
- Control (no limit): 41.1 MB/s. Needed: at least 68.4 MB/s (2 x 34.2). **Fails.** The unthrottled disk was itself slow (host load averages 244 286 307 at the start of the hold), so the limit did not bite more than the disk already did.
- By the plan: `PROBE=fail`, `SLOW=NOT-RUN`. No warm-up, no touch, no throttled run, no second probe, no other limit or size. The device was already `/dev/vdb`, so the "one more driver B" clause does not apply. The volume is removed, the lock folder is gone, no container is left.

### Second try (after the orchestrator ruling)

The orchestrator asked for a new lock hold B: probe at 40mb, and if the 2 x control rule fails, probe at 15mb (a deviation from D-03, reason: loaded host) and run S7 at the limit that passes. Result, on `/dev/vdb` (host load averages 91 154 234 at the start):

- 40mb: limited 35.3 MB/s, control 39.1 MB/s (needs 70.6). Fail.
- 15mb: limited 15.5 MB/s, control 15.6 MB/s (needs 31.0). Fail.

The unthrottled control was as slow as the limited run at 15mb, and the disk gave about 39 and then about 15.6 MB/s with no limit within one minute. The cause is not known (the disk speed changes by itself, or another writer shares it). `SLOW=NOT-RUN` stays; no throttled run, no warm-up, no touch in that hold; volume removed, lock freed. The ruling covers only these two limits, so I did not try another. Files: `runs/probe-dd-2.log`, notes in `runs/s7-verdict.txt`, a sub-part in the debug record, a note in `73-COND-01.md`.

## COND-01 (Task 3, D-09): owner decision

`73-COND-01.md`: EVID-02 (RSS 247, dirty 65, timeouts 455 of 535), fast run (RSS 239, dirty 66, timeouts 715 of 795), slow run (no data). The ceiling is 4 x `hard_cap_of` = 4 x (32 + 4 + 2) = 152 MiB (read from `filesystem.rs` and `overlay.rs`). The fast run is within the cap and 86 MiB under the ceiling, and would give "not needed". The rule needs both runs, so the decision is "owner decision". No code is built.

## Verdict file

`runs/s7-verdict.txt`: `H=02543a3b...`, `FAST=PASS`, `PROBE=fail 34.2 MB/s on /dev/vdb, control 41.1 MB/s`, `SLOW=NOT-RUN`, `COND01=owner-decision`, `COMMENT=not-allowed SLOW=NOT-RUN`. **Plan 73-06 must not post the comment on #170.**

The code checks of Task 1 (notes in the verdict file) hold: `timed_commit` sets no hand-back, S7 sets no `stall_limit`, `slot_stall` or step fallback, and `Error::Busy(` has three producers in `writer.rs`. The STOP rule is a stricter reading than the parenthetical of D-06: it adds the stall counters to D-01's `flusher_busy=0` for both runs. It did not matter: no counter was above 0.

## Debug record (Task 3)

The section `## DOC-01 runs after the fixes (Phase 73, 2027-01-01)` is appended to `.planning/debug/170-eio-under-load.md`: 103 lines added, 0 deleted, the front matter and `status: awaiting_human_verify` are unchanged.

## Deviations from Plan

- **Missing evidence (not a rule deviation):** `runs/s7-doc01-slow-warmup.log` and `runs/s7-doc01-slow.log` do not exist, because the probe failed and the plan forbids a throttled run with an unproven limit. The plan's own branch for this is `SLOW=NOT-RUN`. DOC-01 is therefore not marked complete (`requirements-completed` is empty).
- The drivers wrote their logs to the scratch folder and the logs were copied into `runs/` after the hold, so that `git status --short` stayed empty after the touch, as the plan requires.
- The second hold B (ruling of the orchestrator) used a 15mb probe as a deviation from D-03; it also failed, so no run used it.

## Blocker for the owner

The Docker VM disk under the present host load (load averages 150 to 350) has no 2 x margin at a 40 MiB/s limit: the unthrottled control gave 41.1 MB/s. The owner decides between a rerun of the slow check on a quiet host (the second try at 40mb and 15mb failed the same way), another way to slow the disk, or accepting the fast run for COND-01. Until then DOC-01's slow-disk check and the #170 comment stay open.

## Flakes, bugs, new names

- Flake: none.
- Possible bug: none. The slower commits of the fast run (up to 18.5 s, EVID-02: 9.8 s) pass the run and are recorded as facts; no wait reached `stall_limit`.
- New public name: none.

## Task Commits

1. Task 1, fast run: `e1a07ac2`
2. Task 2, probe and NOT-RUN record: `d7f2da8f`
3. Task 3, COND-01 and the debug record: `6277085e`

## Known Stubs

None.

## Self-Check: PASSED

- `runs/s7-doc01.log` has the `S7 threads=4 ... file_mib=2048` line and `# END ... exit=0;`; `runs/probe-dd.log` has both dd rate lines; `runs/s7-verdict.txt` has H, FAST, PROBE, SLOW, COND01 and COMMENT; `73-COND-01.md` has 152 and the decision.
- No home path, worktree path or e-mail address in `runs/`, `73-COND-01.md` or the debug record (grep gate).
- Commits `e1a07ac2`, `d7f2da8f` and `6277085e` are in the history. `docker volume ls` shows no `s7-slow-vol`, and `/tmp/slicefs-linux-run.lock` is gone.
