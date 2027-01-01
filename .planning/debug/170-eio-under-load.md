---
status: awaiting_human_verify
trigger: "GitHub issue #170: write returns EIO under heavy S7 load (4 x 2 GiB): flusher errors and a 45 s commit. Owner wants it investigated and fixed (branch fix/170-eio-under-load from origin/develop)."
created: 2026-12-01
updated: 2026-12-01
audit_acknowledged:
  milestone: v2.4
  at: 2026-12-02
  status: awaiting_human_verify
---

## Current Focus

hypothesis: CONFIRMED. The write log gets the bytes of every write request and keeps them unsynced (PerOp: into the kernel at once, no sync, no back-pressure). The kernel holds up to ~1 GiB of them dirty, then writes them back in one burst; on a slow disk every other sync (8 MiB pack background sync, seal, commit syncs) and the record writes of the log wait behind that burst for (burst / disk rate) seconds; the 10 s store wait and the 10 s log wait end in errors -> EIO (write before the #170 retry, fsync now), flusher errors, long commits.
test: done (E1-E5, red/green of wal_write_behind_tests).
expecting: n/a
next_action: the owner confirms the fix in a real workflow (a mount on a slow or throttled disk under a heavy write load), then archive the session.
bug_class: Mandelbug (load- and disk-speed-dependent; deterministic once the disk is slower than the write rate: io.max reproduces it every run)

reasoning_checkpoint:
  hypothesis: "A ~1 GiB kernel writeback burst of unsynced write-log bytes makes every sync and log write wait > 10 s on a slow disk, because the log has no bound on its unsynced bytes while the packs have one (KEEP_LIMIT/KEEP_CAP)."
  confirming_evidence:
    - "E2 (40 MB/s): Dirty 1008 MiB = segment bytes, then writeback 1047 MiB drains at 40 MiB/s; put-wait 10000 ms ok=false; 5 x write log append failed; fsync errno 5; slowest write 26.5 s."
    - "E3 (same, request records off): Dirty <= 7 MiB, max pack sync 431 ms, no busy, no log timeout, ok."
    - "E4 (same, write-behind): Dirty+Writeback <= 48 MiB, slowest write 1.07 s, no busy, no log timeout, ok."
    - "wal_write_behind_tests: pre-fix 26 MiB unsynced after 26 MiB (red), fix at most 16 MiB of 64 MiB (green)."
  falsification_test: "If the burst were not the cause, E4 would still stall or E3 would stall; neither did. If the fix were wrong, the kernel-probe test would stay red or E4 would show put-wait ok=false."
  fix_rationale: "Bound the unsynced bytes of a segment as packs do: a background sync every 8 MiB, the request write-out waits at 24 MiB. No burst can form, so a sync waits at most for ~24 MiB of log bytes plus the pack window."
  blind_spots: "macOS has no write-behind (no errseq guarantee for a second description); the original run's disk speed is unknown (inferred from the burst point 214 MiB vs EIO at 202-205 MiB); a long commit inside commit_total was seen before the fix (ab-pre-c30: 23.1 s, the install-root segment fsync 20.6 s behind the burst), but the 45 s value itself was not reproduced; a disk that stops for > 10 s still ends in busy, 60 s retry, EIO (#174)."
  candidate_causes:
    - "code: unbounded unsynced write-log bytes (confirmed)"
    - "environment: a slow or loaded host disk (the trigger; io.max at 40 MB/s reproduces it)"
    - "config: STORE_WAIT/WRITE_WAIT 10 s (a limit, not the cause: the waits behind a 26 s burst pass any short limit)"
    - "code: a write-out wait timeout counted as a log failure (fsync EIO until the next commit) - a second defect, found in E2"
  and_gate: "yes: a disk slower than the write rate AND an unbounded write-log backlog. A quiet disk (E1) or a bounded backlog (E3, E4) gives no stall."

## Symptoms

expected: under load a write waits (throttle) or succeeds; it never fails with EIO only because the store is busy.
actual: one S7 run (4 x 2048 MiB, flusher on, seed 1795492903707110156, Docker Linux, tree 1a0c354) had 4 write EIO, flusher_errors=3, commit_total_max_ms=45634 (hold 182.8 ms), slowest_write_ms=16995.3, max_dirty_mib=124 (budget 64).
errors: errno 5 from write; flusher_errors=3.
reproduction: scripts/docker-linux-test/run.sh harness s7_budget_baseline with S7_FLUSHER=1 S7_SERIALIZE=0 S7_THREADS=4 S7_FILE_MIB=2048; not reproduced on a quiet host (row 7, r1).
started: seen once, 2026-11-23 (Phase 21). Prior session: write retry up to 60 s then EIO (still documented in docs/user/limits.md "Known issues").

## Eliminated

## Evidence

- timestamp: 2026-12-01
  checked: prior session .planning/debug/resolved/s7-write-eio-under-load.md and develop code
  found: develop has is_store_busy, handle_write_retrying (STORE_BUSY_RETRY_MAX 60 s), FlushStep::Busy. The EIO path then: put waits at KEEP_CAP (24 MiB unsynced in the open pack) behind a background sync; after store_wait (10 s) timed_out -> TimedOut/StoreWaitTimeout -> stream_step_in / step_io map to EIO. The prior session made the stall with an external dd+sync loop (r2); on a quiet disk (r1) max pack sync 0.78 s.
  implication: the cause of a > 10 s pack sync and of the 45 s commit in the original run was not shown; "a stalled disk" was the assumption.
- timestamp: 2026-12-01
  checked: s7-step-limit-NOTES (Phase 21, quiet host, store wait 10 s)
  found: slowest write 7.1 s and 7.5 s at 16 writers, "cause not identified"; throttle wait, gate wait and commit do not add up to it.
  implication: multi-second waits happen on a quiet host at high write load: candidate self-inflicted pack sync latency.
- timestamp: 2026-12-01
  checked: write path of the write log (oplog.rs Op::Write has the data; per_op.rs install_root does file.sync_all() of the current segment)
  found: every write's bytes go into the write log segment (PerOp: written into the kernel at once, no sync); the commit fsyncs the current segment before the root.
  implication: the write log doubles the bytes on disk and has no sync back-pressure; candidate for the unsynced backlog.
- timestamp: 2026-12-01
  checked: E1 = S7 4 x 2048 MiB, flusher, seed 1795492903707110156, develop 4f60e1a + DBG170 instrumentation, Docker Linux, quiet host (log scratchpad runs/e1-quiet.log)
  found: passed; commit_total_max_ms=921, slowest_write_ms=862, busy 0. Pack syncs of 8 MiB 20-200 ms. The write log segment grows about 105 MiB/s (the same as the file data); /proc/meminfo Dirty grows with it to about 800 MiB, then the kernel writes back about 650 MiB in 1-2 s (t+8 s: segments 856 MiB = 214 MiB per writer). Commit: the new segment after the cut is small (seg_mib=0, sync 2 ms); the big old segment is deleted, not synced. Longest put wait 819 ms (seal of the previous pack, idx_s=1.5 s).
  implication: on a quiet disk no stall (as r1). The first big kernel writeback burst comes at about 214 MiB per writer; the 4 EIO of the failed run were at 202-205 MiB per writer: the same point. Supports H-A (+ a slower disk at that moment).
- timestamp: 2026-12-01
  checked: E2 = S7 4 x 512 MiB, flusher, same seed, develop + DBG170, Docker with `--device-write-bps /dev/vdb:40mb` (cgroup io.max on the VM data disk; dd conv=fsync check: 38.7 MB/s). Log runs/e2-wal-40mb.log.
  found: the pack data goes at the disk rate (8 MiB background syncs, 0.1-0.4 s seals), but the write log segment collects the same bytes as dirty page cache with no sync: Dirty grows 40 MiB/s to 1008 MiB (segment 1012 MiB). Then in one second the kernel moves it all to writeback (dirty 0, writeback 1047 MiB), which drains at 40 MiB/s (26 s). All writers stop (segment stays at 1051 MiB). At +10 s: `put-wait ms=10000.4 ok=false` -> `[FUSE] stream: content store error: ... waited 10 s for a pack create, a record write, a seal or a background sync` -> busy retry.
  implication: H-A reproduced on demand: the store wait times out behind a ~1 GiB kernel writeback burst of write-log bytes, not behind its own pack sync work.
- timestamp: 2026-12-01
  checked: E2 result (develop, 40 MB/s disk)
  found: test FAILED: `S7 MISMATCH op=fsync errno 5`. Two bursts (707 MiB at t=321, 1047 MiB at t=367, and 438 MiB at t=411), each drained at 40 MiB/s. In each burst the write-log record write itself (pwrite of the segment tail, a page under writeback) blocks; the other writers' write-out waits for the record write in flight end at WRITE_WAIT 10 s: `write log append failed (fsync fails until the next commit): segment I/O error: a write-log record write did not end in time` (5 times) -> the log is marked failed -> the next fsync returns EIO. Store side: `write_busy_retries=4`, slowest write 26508 ms, commit pre-gate content sync 6260 ms and 22950 ms (not in commit_total_max_ms, which starts after it), gate wait up to 2013 ms.
  implication: develop still gives EIO under a slow disk, now on fsync (the 60 s write retry hides the store side). Same mechanism: every wait behind the write-log writeback burst passes a 10 s limit.
- timestamp: 2026-12-01
  checked: E3 = E2 with the request records off (`WalConfig::NoWal`: the log keeps roots and refs only), same disk limit, seed and sizes (runs/e3-nowal-40mb.log)
  found: test ok. Dirty at most 7 MiB; longest pack sync 431 ms (E2: 26501 ms); slowest write 611 ms (E2: 26508); pre-gate commit sync at most 188 ms (E2: 22950); write_busy_retries 0 (E2: 4); no write-log timeout (E2: 5); wall 89 s (E2: 156 s).
  implication: differential confirms the cause: the unsynced write-log bytes (the same bytes as the file data, PerOp writes them into the kernel with no sync and no back-pressure). The pack syncs alone stay under 0.5 s at 40 MB/s, because KEEP_LIMIT/KEEP_CAP already bound the unsynced pack bytes.
- timestamp: 2026-12-01
  checked: probe in Docker (C, sync_file_range + cachestat) on overlay /tmp, btrfs volume, tmpfs
  found: on overlayfs sync_file_range does nothing and cachestat sees 0 pages (the data is in the upper file); on btrfs both work; tmpfs has no dirty pages.
  implication: a sync_file_range write-behind would do nothing in Docker; use fdatasync (forwarded by overlayfs) on a second open of the segment. The kernel-probe test must run under CARGO_TARGET_TMPDIR (a volume in Docker) and skip on overlay/tmpfs.
- timestamp: 2026-12-01
  checked: E4 = E2 with the write-behind prototype (fdatasync in a thread every 8 MiB of segment bytes, writer waits at 24 MiB; PerOp), same 40 MB/s limit (runs/e4-fix-40mb.log)
  found: test ok. Dirty+Writeback at most 48 MiB (E2 1047); slowest write 1072 ms (E2 26508); write_busy_retries 0 (E2 4); write-log timeouts 0 (E2 5); no fsync EIO; pre-gate sync at most 835 ms (E2 22950). New cost: commit hold 1369 ms = the relog of 59 MiB under the exclusive gate paced at the cap (E2 193 ms).
  implication: the fix removes the stall with the log bytes still written. The relog under the gate must not wait (added `unpaced`).
- timestamp: 2026-12-01
  checked: E5 = the prototype on a quiet host, 4 x 2048 MiB (runs/e5-fix-quiet.log), against E1
  found: ok, wall 86.6 s (E1 133.9 s), slowest write 749 ms (E1 862), commit total max 579 ms (E1 921), Dirty+Writeback at most 39 MiB (E1 1161).
  implication: no throughput loss on a fast disk.

- timestamp: 2026-12-01
  checked: red/green of crates/metadata/tests/wal_write_behind_tests.rs in Docker Linux (store dir under CARGO_TARGET_TMPDIR = the btrfs volume; runs/redgreen2.log)
  found: green: PerOp most unsynced 13316 KiB, FlushOnFsync and Periodic 8452 KiB of 64 MiB logged. Red (pre-fix writer.rs, per_op.rs, buffered.rs): `PerOp: after 26 MiB of records the segment has 26628 KiB unsynced in the page cache (bound 26624 KiB)`, FAILED.
  implication: the regression test fails before the fix and passes after it.
- timestamp: 2026-12-01
  checked: gates for commit 66cc58b (fix 1)
  found: macOS `cargo test --workspace` 2266 passed, 0 failed (exit 0); `scripts/safety/clippy.sh` result=ok, UNSAFE files=39 tokens=179 ok; Docker Linux clippy --workspace --all-targets -D warnings exit 0.
  implication: fix 1 committed.
- timestamp: 2026-12-01
  checked: fix 2 red check (store test with the `is_write_wait` arm removed)
  found: `a_write_out_wait_timeout_does_not_fail_later_fsyncs` panics: `an earlier write-log append failed; nothing is durable until the next commit`; with the arm: ok.
  implication: the E2 fsync EIO path (write-out wait timeout counted as a log failure) is fixed by a 4-line change in `log_write_out`.

- timestamp: 2026-12-01
  checked: E7 (pre-fix + DBG170) and E6 (003836b + DBG170), 40 MB/s, S7_COMMIT_SECS=5, 4 x 512 MiB, same seed (runs/e7-prefix-40mb-c5.log, runs/e6-fix-40mb-c5.log)
  found: both ok. E7 -> E6: Dirty+Writeback max 336 -> 60 MiB; pack sync p99 3647 -> 2007 ms, max 7104 -> 2452 ms; slowest write 6161 -> 2043 ms; commit_total_max 12189 -> 13288 ms; commit finish max 11589 -> 13064 ms (pre_root sync up to 6.8 s); pre-gate sync max 7724 -> 3904 ms; commit_hold_max 431 -> 1502 ms; commit gate wait max 5272 -> 924 ms; wall 194 -> 230 s.
  implication: (a) the 45 s commit mechanism is seen: commit syncs inside finish (cs.sync, pre-root sync, segment and root-segment fsyncs) wait behind the log's writeback (E7 finish up to 11.6 s at 40 MB/s). (b) Trade-off of the fix: with frequent commits the old code let part of the log die in the page cache (deleted at commit before writeback); the write-behind writes all log bytes, so a disk-bound run with 5 s commits is 19 % slower and the commit hold grows; with the default 30 s commits (E2 vs E4) the wall time is the same (156 s), because the kernel wrote the log back anyway.

- timestamp: 2026-12-01
  checked: E8 (003836b + DBG170, 40 MB/s, 30 s commits) and the method of E6/E7/E8
  found: E8 slowest write 7189 ms, commit total max 12373 ms, wall 230 s, but Dirty+Writeback max 2165 MiB: the copy-s7.sh runs patch the copied tree each time (new mtimes), so cargo rebuilt the release test inside the throttled container, and the build output was written back at 40 MB/s during the run. E6, E7 and E8 are confounded by that; E2-E5 (no rebuild under the limit) are clean.
  implication: the E6/E7 trade-off numbers are not valid. Redo as clean A/B (ab-s7.sh: build unthrottled in a volume dir, sync, then run throttled with no rebuild), pre-fix vs final fix, at 30 s and 5 s commits.
- timestamp: 2026-12-01
  checked: E6 relog times (003836b: `unpaced` only skipped the wait)
  found: relog_ms 397-1499 for ~60 MiB (E7 pre-fix 131-430). On btrfs a sync holds the inode lock, so the relog's record writes into the new segment wait for the background syncs that the relog itself starts.
  implication: `unpaced` now gives no write-behind step at all (no start, no wait); the next write-out starts the sync. Also: the pace wait is now at most `BEHIND_WAIT` 2 s, once per write-out (inside the 200 s pool bound: 192.4 s).

- timestamp: 2026-12-01
  checked: clean A/B (ab-s7.sh: build unthrottled, sync, run throttled with no rebuild), 40 MB/s, 4 x 512 MiB, same seed, pre-fix vs final fix, 30 s and 5 s commits; host load average 35-40 (other users), so times vary (runs/ab-*.log)
  found: 30 s: wall 189 -> 218 s; slowest write 20384 -> 7558 ms; commit max 23119 -> 21391 ms; store-wait timeouts 7 -> 0; log timeouts 3 -> 0; Dirty+Writeback max 817 -> 56 MiB; max pack sync 18616 -> 7004 ms. 5 s: wall 246 -> 249 s; slowest write 16853 -> 3156 ms; commit max 21626 -> 9546 ms; Dirty+Writeback max 431 -> 63 MiB; max pack sync 17625 -> 3622 ms. Pre-fix 30 s run: `[wal-install] seg_mib=80 seg_sync_ms=20603` -> finish_ms=22904: the long commit inside commit_total (as in the original 45 s) is the install-root fsync of the new segment behind the burst. Fix relog 305 ms for 60 MiB (unpaced, no step).
  implication: the 45 s commit mechanism is observed (23 s here, inside commit_total like the original). The fix removes every timeout and bounds the backlog; the tails fall; the cost is the extra log bytes on disk (30 s commits +15 % wall on a loaded host; on a quiet host E2 vs E4 equal).

- timestamp: 2026-12-01
  checked: ab-fix-c30 around the relog (t=1796176415.05, 60 MiB, 305 ms)
  found: writeback jumps to 50 MiB at +0.6 s (the next write-out starts the sync of the relog bytes), then pack syncs of 3.3 s and a seal of 2.3 + 2.5 s; Dirty+Writeback stays <= 56 MiB. The 5.7 s put waits and the 11.4 s cs_sync come at t=425-426, when Dirty+Writeback is 3 MiB.
  implication: `unpaced` gives one burst of at most the dirty budget after each commit (here about 1.5 s of disk time at 40 MB/s); with a larger `--dirty-budget` or a slower disk it can reach the 10 s store wait once per commit (owner choice: a longer gate hold against this burst). The later 5.7 s waits are not explained by the log (host load 35-40).

## Resolution

root_cause: "AND-gate of two conditions. (1) code: the write log gets the bytes of every write request and keeps them unsynced with no bound (PerOp writes them into the kernel at once; the buffered modes past 4 MiB), while the packs bound theirs (KEEP_LIMIT 8 MiB background sync, KEEP_CAP 24 MiB wait). The kernel holds ~0.7-1 GiB of them dirty, then writes them back in one burst (E1: at ~214 MiB per writer, where the failed run's 4 EIO were at 202-205 MiB). (2) environment: a disk slower than the write rate; the burst then takes burst/rate seconds (E2: 1047 MiB at 40 MiB/s = 26 s). Every sync waits behind it: the 8 MiB pack background sync (a put at KEEP_CAP waits; STORE_WAIT 10 s -> StoreWaitTimeout -> stream_step_in/step_io EIO: the writer EIO before the 60 s retry, the flusher errors), the commit syncs (the 45 s commit: cs.sync, pre-root sync, segment fsync; E2: pre-gate sync 23 s), and the record writes of the log itself (other writers' write-out waits WRITE_WAIT 10 s -> log_write_out counts it as a log failure -> every fsync EIO until the next commit: E2 on develop). Second defect: that timeout loses nothing but was counted as a failure."
fix: "66cc58b: write-behind of the write-log segment (Linux): sync_data on a second open of the file in a wal-sync thread every BEHIND_START 8 MiB; the write-out of a request waits at BEHIND_CAP 24 MiB; fsync/cut/install do not wait. 003836b: wal::is_write_wait; log_write_out does not count a write-out wait timeout as a log failure. cc13b41: no write-behind step inside `unpaced` (the commit relog under the exclusive gate); the pace wait is at most BEHIND_WAIT 2 s once per write-out (pool sum 192.4 s); Miri ignores; docs with the measured cost."
verification: "Clean A/B at 40 MB/s (host loaded): no store-wait or log timeout with the fix (pre-fix 7 and 3), Dirty+Writeback <= 63 MiB (pre-fix up to 817), slowest write 20.4 -> 7.6 s (30 s commits) and 16.9 -> 3.2 s (5 s), longest commit 23.1 -> 21.4 s and 21.6 -> 9.5 s; wall 189 -> 218 s (30 s) and 246 -> 249 s (5 s). Quiet host: E2 vs E4 (40 MB/s) 156 s both, slowest write 26.5 -> 1.1 s; E1 vs E5 (no limit, 4 x 2048) 133.9 -> 86.6 s. wal_write_behind_tests red before / green after (Docker Linux, all three WAL modes). Store test red before / green after. Gates: macOS cargo test --workspace 2266, 2268, 2268 passed, 0 failed (one run per commit); clippy.sh ok each time; Docker Linux clippy --workspace --all-targets -D warnings ok; Linux (Docker, run.sh coverage on cc13b41): cargo test --workspace 2261 passed, 0 failed; COVERAGE tests workspace=95.40 (floor 95.00, develop 95.35) result=ok; the FUSE smoke ran with the instrumented daemon (merged 95.40). Miri (macOS, pinned nightly): MIRI_CRATES=metadata MIRI_MODULES=wal:: -> 24 passed, 9 ignored, MIRI ok (the Linux second-open path is off on macOS, so Miri did not reach it)."
files_changed: [crates/metadata/src/segment/writer.rs, crates/metadata/src/wal/per_op.rs, crates/metadata/src/wal/buffered.rs, crates/metadata/src/wal/mod.rs, crates/metadata/src/store.rs, crates/slicefs-cli/src/filesystem.rs, crates/metadata/tests/wal_write_behind_tests.rs, docs/design/write-log.md, docs/user/limits.md, docs/design/unsafe-review.md]

## EVID-02 run on current code (Phase 67, 2026-12-24)

This section is appended. The older evidence above is not changed. Status stays `awaiting_human_verify`.

### Run facts

- Tree: commit `d052f63d` of the branch `gsd/phase-67-evidence` (it has the Phase 67 counters and the S7 prints of plan 67-05). The tree was clean in `crates` and `scripts` when the run started.
- Host: Docker Linux (OrbStack), through `scripts/docker-linux-test/run.sh harness`. The test mounts nothing.
- Command: `STRESS_SEED=1795492903707110156 S7_THREADS=4 S7_FILE_MIB=2048 S7_FLUSHER=1 timeout 1800 scripts/docker-linux-test/run.sh harness s7_budget_baseline`
- Time: start 2026-12-24T23:02:36Z, end 2026-12-24T23:04:41Z (125 s with the container start). The test itself ran 122.42 s. Exit status 0. The test passed. The 1800 s limit did not end the run.
- Settings are the ones of the CONTEXT decision. Nothing was changed to force an EIO (no disk throttle, no other seed, size or thread count, no `S7_STORE_WAIT_MS`).
- `LOG_SYNCS` was on (the test turns it on, like `run_mount`). The stderr of the run is kept.
- Logs (in the phase folder `.planning/phases/67-evidence-counters-and-red-tests/runs/`): `s7-evid02.log` (98 KB, the run) and `s7-warmup.log` (1 thread, 64 MiB, to check that every new line prints).

### The S7 line

```
S7 threads=4 serialize=false flusher=1 cap_checked=true file_mib=2048 write_mib=128 store_wait_ms=0 peak_rss_mib=247 vmhwm_mib=247 cap_mib=320 within_cap=true slowest_write_ms=8900.3 rebase_steps=445 max_dirty_mib=65 rss_start_mib=62 rss_after_writes_mib=247 commit_every_s=30 commits=4 commit_hold_max_ms=181.8 commit_total_max_ms=9823.1 commit_gate_wait_max_ms=580.9 flusher_passes=485 flusher_steps=143 flusher_published=59 flusher_drops=38 flusher_skips=46 flusher_errors=0 flusher_busy=0 throttled=535 throttle_timeouts=455 throttle_wait_max_ms=367 write_busy_retries=0 mmap_threshold=131072 heap_live_at_peak_rss_mib=239 malloc_free_at_peak_rss_mib=50 save_steps=363 freed_bytes=535510208 busy_slot_wait=0 busy_step_wait=0 busy_step_tries=0 busy_request_deadline=0 busy_gate_deadline=0 busy_parked_queue_space=0 busy_limit=0
```

### The seven busy counters

All seven are 0 in this run.

- `busy_slot_wait=0`: waits for a free upload slot of a pack.
- `busy_step_wait=0`: waits between the tries of a busy step.
- `busy_step_tries=0`: tries of a busy step.
- `busy_request_deadline=0`: exits of a retry at the deadline of a request.
- `busy_gate_deadline=0`: exits of a wait for the commit gate at its deadline.
- `busy_parked_queue_space=0`: parks for queue space.
- `busy_limit=0`: exits of the 60 s busy limit of the blocking retry.

`request_deadline`, `gate_deadline` and `parked_queue_space` are 0 by construction in S7. S7 has no request scope and no retry park, and it takes the commit gate with no bound. A 0 there is not a finding. `slot_wait`, `step_wait`, `step_tries` and `busy_limit` can be above 0 in S7. They are 0 here, so no busy source fired in this run.

### EIO and flusher errors

No EIO and no flusher error were seen in this run.

- Lines `stayed busy for ... fails with EIO` (the 60 s busy limit): 0. This agrees with `busy_limit=0`.
- Lines `content store error:`: 0.
- Lines `[FLUSH] step of ino=.. failed (errno N)`: 0. This agrees with `flusher_errors=0` and `flusher_busy=0`.
- Lines `MISMATCH` and any other mismatch: 0. `write_busy_retries=0`. The test assertions (no mismatch, `within_cap`) passed.
- A search of the log for `EIO`, `error` and `fail` finds only the S7 line (`flusher_errors=0`) and the test result line (`0 failed`).

Issue #830 (a busy manifest-page put that installs a zero digest) is not on this branch. This run shows no EIO, no flusher error and no data mismatch, so there is no sign of it here. The run does not prove that #830 cannot happen.

### Commits

`commits=4` in the S7 line counts the commits of the committer thread. The `[commit-finish]` line at t=1798153358.499 is a commit from the setup, before the writers started. It has no `S7 commit` line.

| n | t (epoch s) | gate_wait_ms | hold_ms | total_ms | finish_ms (total - gate - hold) |
|---|-------------|--------------|---------|----------|---------------------------------|
| 1 | 1798153398.443 | 25.0 | 166.9 | 9815.8 | 9623.9 |
| 2 | 1798153430.220 | 580.5 | 181.7 | 1758.2 | 996.0 |
| 3 | 1798153461.174 | 78.4 | 93.1 | 930.2 | 758.7 |
| 4 | 1798153480.210 | 0.0 | 0.0 | 47.0 | 46.0 |

The slowest commit by total is n=1 (9815.8 ms). The slowest gate wait is n=2 (580.5 ms).

### The slowest commit (n=1) in parts

- gate: `gate_wait` 25.0 ms.
- cut: `hold` 166.9 ms. The line `[commit-cut] begin_ms=0 relog_bytes=59592704 relog_ms=162` (t=1798153388.819) shows that 162 ms of the cut is the relog of 59.6 MB.
- finish: 9623.9 ms. The line `[commit-cut] finish_ms=9623` (t=1798153398.443) agrees.
- Inside finish, from `[commit-finish]` (t=1798153398.443): `presync_ms=0.2`, `object_sync_ms=96` (`cs.sync` and the two object syncs before it), `content_sync_ms=19`, `head_ms=9507`.
- Inside the head, from `[commit-head]` (same time): `drain_ms=0`, `journal_sync_ms=456`, `commit_branch_ms=9050`.
- The parts add up: 0.2 + 96 + 19 + 9507 = 9622 ms (finish), and 0 + 456 + 9050 = 9506 ms (head).
- `[pack] sync` lines between the `begin_ms` line and the `finish_ms` line: `sync of 10495456 bytes took 96 ms` (t=1798153388.915) and `sync of 1706800 bytes took 19 ms` (t=1798153388.936). They match `object_sync_ms=96` and `content_sync_ms=19`. No `[pack] sync` line covers the 456 ms of the journal sync or the 9050 ms of `commit_branch`. Before the cut line there is one more line, `sync of 8534642220 bytes took 119 ms` (t=1798153388.627).

So 9050 ms of the 9815.8 ms of the slowest commit is in `commit_branch` (`ChunkStore::commit_branch`: `Writer::flush`, then `BranchLog::commit`), and 456 ms is the journal sync. The other commits show the same shape at a smaller size: n=2 has `journal_sync_ms=64 commit_branch_ms=879`, n=3 has `journal_sync_ms=75 commit_branch_ms=657`, and n=4 has `journal_sync_ms=1 commit_branch_ms=41`. In all four commits `commit_branch_ms` is the largest part of finish (n=2: 879 of 996 ms; n=3: 657 of 759 ms). `object_sync_ms` is 96, 41, 15 and 3 ms; `content_sync_ms` is 19, 10, 10 and 0 ms.

### Memory (input of COND-01)

`peak_rss_mib=247` and `vmhwm_mib=247` are below `cap_mib=320`, and `within_cap=true`. The cap check passed (`cap_checked=true`).

### What this record does not show

The record does not show what `commit_branch` waits for during its 9050 ms (`Writer::flush`, the lock of the writer slot, or the branch commit itself). The two new lines time `commit_branch` as one part. The slowest write of the run (`slowest_write_ms=8900.3`) is of the same size as the head time of commit n=1 (9507 ms). The run does not show whether the two are linked. It also shows no EIO, so it does not say which wait would produce an EIO on a slower disk.

## DOC-01 runs after the fixes (Phase 73, 2027-01-01)

This section is appended. The older evidence above is not changed. Status stays `awaiting_human_verify`. The owner closes the issue after the merge.

Result in one line: the fast run (4 x 2048 MiB) passes. The slow-disk run did not run, because the dd probe did not show that the limit bites. So there is no evidence yet for a throttled disk, and the comment on #170 is not allowed.

### Run facts

- Tree: H = `02543a3bb278da39a2dbb8805be90eaee2e76dba` (the code tree of the branch `gsd/phase-73-close-170-docs` after plan 73-03; plans 73-04 and 73-05 add only files under `.planning/`). `git diff --quiet H HEAD -- crates scripts docs Cargo.lock` was true at the start of each lock hold.
- Host: Docker Linux (OrbStack), through `scripts/docker-linux-test/run.sh harness`. The test mounts nothing. The host was busy: the load averages were 159 220 303 when hold A took the lock, 342 305 320 at the start of the fast run, 358 306 315 at its end, and 244 286 307 at the start of hold B.
- Before the warm-up, all 437 files under `crates/` were touched and `git status --short` was empty. The warm-up ran without a limit (1 writer x 64 MiB). Its S7 line has `busy_steps_dropped=` and has no `store_wait_ms=` key, so the new binary ran.
- Fast run command (the command of EVID-02, with `SLICEFS_TARGET_VOL=slicefs-target-4026934643`):
  `STRESS_SEED=1795492903707110156 S7_THREADS=4 S7_FILE_MIB=2048 S7_FLUSHER=1 timeout 1800 scripts/docker-linux-test/run.sh harness s7_budget_baseline`
- Fast run time: start 2027-01-01T14:09:23Z, end 2027-01-01T14:14:18Z. The test ran 289.68 s (EVID-02: 122.42 s; its host load was not recorded). Exit status 0. The 1800 s limit did not end the run.
- Nothing was changed to force or to avoid an EIO: same seed, size, thread count and command as EVID-02, no added retry, no changed limit.
- Logs: in the phase folder `.planning/phases/73-close-170-and-docs/runs/`: `s7-doc01.log`, `s7-doc01-warmup.log`, `probe-dd.log`, `s7-locks.log`, `s7-verdict.txt`.

### The S7 line of the fast run

```
S7 threads=4 serialize=false flusher=1 cap_checked=true file_mib=2048 write_mib=128 peak_rss_mib=239 vmhwm_mib=239 cap_mib=320 within_cap=true slowest_write_ms=11182.0 rebase_steps=490 max_dirty_mib=66 rss_start_mib=61 rss_after_writes_mib=239 commit_every_s=30 commits=8 commit_hold_max_ms=629.1 commit_total_max_ms=18471.7 commit_gate_wait_max_ms=2283.8 flusher_passes=1514 flusher_steps=143 flusher_published=34 flusher_drops=34 flusher_skips=75 flusher_errors=0 flusher_busy=0 throttled=795 throttle_timeouts=715 throttle_wait_max_ms=286 write_busy_retries=0 mmap_threshold=131072 heap_live_at_peak_rss_mib=250 malloc_free_at_peak_rss_mib=42 save_steps=422 freed_bytes=536283584 busy_slot_wait=0 busy_step_wait=0 busy_step_tries=0 busy_request_deadline=0 busy_gate_deadline=0 busy_parked_queue_space=0 busy_limit=0 busy_steps_dropped=0 busy_step_fallbacks=0
```

The key `store_wait_ms=` is gone from the line (plan 73-01 removed it). The line has the two Phase 72 keys `busy_steps_dropped` and `busy_step_fallbacks`.

The slow-disk line: there is none. The throttled run did not run.

### The counters of the fast run

- The seven busy keys are all 0: `busy_slot_wait`, `busy_step_wait`, `busy_step_tries`, `busy_request_deadline`, `busy_gate_deadline`, `busy_parked_queue_space`, `busy_limit`.
- The Phase 72 keys are 0: `busy_steps_dropped=0`, `busy_step_fallbacks=0`.
- `write_busy_retries=0`.
- The flusher keys: `flusher_passes=1514`, `flusher_steps=143`, `flusher_published=34`, `flusher_drops=34`, `flusher_skips=75`, `flusher_errors=0`, `flusher_busy=0`.
- Lines in the log that match `MISMATCH`, `fails with EIO`, `it gives up (`, `content store error:`, `[FLUSH] step of ino=<n> failed` or `errno 5`: 0.
- The test result line: `test result: ok. 1 passed`.

### The verdict

The rule of plan 73-05 has three verdicts. FAIL: exit not 0, or an EIO or give-up line, or a flusher error, or a mismatch, or a missing S7 line. STOP: exit 0 but one of `busy_slot_wait`, `busy_step_wait`, `busy_step_tries`, `busy_limit`, `busy_request_deadline`, `busy_gate_deadline`, `busy_parked_queue_space`, `write_busy_retries`, `flusher_busy` is above 0. S7 enters no hand-back scope (`timed_commit` gives none, and S7 has no FUSE callback and no park), so each of these counts a wait that saw `stall_limit` (60 s) with no store progress. PASS: none of the above.

- Fast run: **PASS**.
- Slow run: **NOT-RUN** (the probe failed, below).

### Slowest write

`slowest_write_ms=11182.0` in the fast run (EVID-02: 8900.3). The run had the flusher on and `throttled=795`, `throttle_timeouts=715` (90 %), `throttle_wait_max_ms=286`. The host load was about 340. The run does not show whether the slower write comes from the host load or from a change of the code.

### Commits of the fast run

`commits=8` counts the commits of the committer thread. The `[commit-finish]` line at t=1798812568.505 is a commit from the setup, before the writers started. It has no `S7 commit` line. The line of commit n=6 is torn in the log: the text `S7 commit n=6 ...` sits inside the `[commit-finish]` line of the same stamp (two threads wrote to stderr at the same time). The values of n=6 below are read from the torn `S7 commit` text and from its `[commit-head]` line. The log was not edited.

| n | t (epoch s) | gate_wait_ms | hold_ms | total_ms | finish_ms (total - gate - hold) |
|---|-------------|--------------|---------|----------|---------------------------------|
| 1 | 1798812617.151 | 17.9 | 5.4 | 18466.1 | 18442.8 |
| 2 | 1798812664.842 | 9.6 | 28.1 | 17611.8 | 17574.1 |
| 3 | 1798812703.229 | 975.2 | 303.5 | 8346.0 | 7067.3 |
| 4 | 1798812736.486 | 1450.7 | 368.0 | 3240.7 | 1422.0 |
| 5 | 1798812771.358 | 2282.1 | 629.0 | 4808.2 | 1897.1 |
| 6 | 1798812804.634 | 906.5 | 103.4 | 3111.0 | 2101.1 |
| 7 | 1798812835.234 | 7.2 | 0.3 | 493.8 | 486.3 |
| 8 | 1798812856.962 | 0.0 | 0.0 | 27.0 | 27.0 |

The slowest commit by total is n=1 (18466.1 ms). The slowest gate wait is n=5 (2282.1 ms). The largest `hold_ms` is n=5 (629.0 ms; it has a relog of 60.2 MB). The S7 line has `commit_total_max_ms=18471.7`, `commit_hold_max_ms=629.1` and `commit_gate_wait_max_ms=2283.8` (the same commits, at one more decimal of the counters).

### The slowest commit (n=1) in parts

- gate: `gate_wait` 17.9 ms.
- cut: `hold` 5.4 ms. The line `[commit-cut] begin_ms=0 relog_bytes=0 relog_ms=0` (t=1798812598.708) shows no relog.
- finish: 18442.8 ms. The line `[commit-cut] finish_ms=18442` (t=1798812617.151) agrees.
- Inside finish, from `[commit-finish]` (t=1798812617.151): `presync_ms=0.2`, `object_sync_ms=437`, `content_sync_ms=606`, `head_ms=17398`.
- Inside the head, from `[commit-head]` (same stamp): `drain_ms=0`, `journal_sync_ms=5749`, `commit_branch_ms=11649`.
- The parts add up: 0.2 + 437 + 606 + 17398 = 18441 ms (finish; 1.6 ms are not in a part), and 0 + 5749 + 11649 = 17398 ms (head).
- The two `[pack] sync` lines between the `begin_ms` line and the `finish_ms` line are `sync of 76583237 bytes took 437 ms` (t=1798812599.146) and `sync of 56983647 bytes took 606 ms` (t=1798812599.752). They match `object_sync_ms=437` and `content_sync_ms=606`. No `[pack] sync` line covers the journal sync (5749 ms) or `commit_branch` (11649 ms).

So 17398 ms of the 18466.1 ms of the slowest commit is in the head: 5749 ms of journal sync and 11649 ms of `commit_branch`. The same shape is in n=2 (`journal_sync_ms=5962`, `commit_branch_ms=11336`) and in n=3 (2122 and 4599). In commits n=1 to n=6, `commit_branch_ms` is the largest part of finish. This is the same shape as in EVID-02 (there `commit_branch_ms=9050` of 9815.8 ms), at about twice the size; the host load of EVID-02 was not recorded, so the run does not say if the load is the cause.

The largest `[pack] sync` of the whole run is `sync of 56983647 bytes took 606 ms` (the one above).

### The commit of the timer and the stall rule

The commit of the timer (`timed_commit`) takes the commit gate exclusively and gives no hand-back, so its waits for an upload slot end by the stall rule only (`stall_limit`, 60 s, no store progress). The counters for this item (the Phase 71 hand-over item): `busy_slot_wait=0`, `commit_hold_max_ms=629.1`, `commit_gate_wait_max_ms=2283.8`. The longest wait of the commit for the gate is 2.3 s, and the longest hold is 0.6 s, both far below 60 s. No wait of a commit reached `stall_limit`.

### Memory

`peak_rss_mib=239` and `vmhwm_mib=239` are below `cap_mib=320`, and `within_cap=true` (`cap_checked=true`). `max_dirty_mib=66` (the dirty budget is 64 MiB; the hard cap of four files is 152 MiB, see `73-COND-01.md`).

### The slow-disk run: not run

- Method (D-03 to D-06): the store of S7 on the named volume `s7-slow-vol` (TMPDIR), the container writes limited with `--device-write-bps <dev>:40mb`, seed `1795492903707110156`, 4 writers x 512 MiB, flusher on. Before it, a `dd conv=fsync` probe on the same volume must show that the limit bites: a limited rate of 25 to 45 MB/s and a control at least 2 x faster.
- The device: the mountinfo line of the volume names `/dev/vdb1` (btrfs), so the parent disk is `/dev/vdb`, the device of E2. The lookup by major:minor found nothing (btrfs gives the device number 0:36), so the driver took `/dev/vdb`, which is the same disk.
- Probe, limited (`--device-write-bps /dev/vdb:40mb`): `209715200 bytes copied, 6.12467 s, 34.2 MB/s`. In the band.
- Probe, control (no limit): `209715200 bytes copied, 5.10486 s, 41.1 MB/s`. The control needs at least 2 x 34.2 = 68.4 MB/s. **It is not.** The disk of the Docker VM was itself slow at that time (host load averages 244 286 307), so the limit did not make the disk slower than it already was.
- Result: `PROBE=fail`, `SLOW=NOT-RUN`. By the rule of the plan there is no throttled run with an unproven limit. No warm-up and no touch were done in that hold, no other limit or size was tried, and the probe was not repeated. The volume was removed and the lock was freed.
- For scale: the fast run wrote 4 x 2048 MiB = 8192 MiB of file data in 289.68 s. That is an average of about 28 MiB/s of file data (plus the journal and the packs) on an unthrottled run, which is near the 40 MiB/s limit. The disk had little room above the limit.

### What S7 does not exercise

S7 has no FUSE mount, no retry park, no request scope and no request deadline, and it takes the commit gate with no bound. So `busy_request_deadline`, `busy_gate_deadline` and `busy_parked_queue_space` are 0 by construction, and the waits W1, W3 and W10 to W13 of `73-WAITS.md` are not in this run. Their evidence is the virtual-time tests and the e2e tests of Phases 69 to 72.

### What this run is

The fast run is a regression check. The EVID-02 run saw no EIO before the fixes either, so a pass here shows that the fixes broke nothing on the fast path. It does not show that the fixes hold on a slow disk. That is what the slow run was for, and it has not run. The owner decides how to get it: a run on a quiet host, or another way to slow the disk (see `73-COND-01.md`).

### Second try of the slow-disk run (same day, by ruling of the orchestrator)

This sub-part is appended. The lines above are not changed.

- A new lock hold probed the limit again, on the same volume and on `/dev/vdb`. After it, a lower limit of 15 MiB/s was allowed, as a deviation from D-03 (reason: the host was loaded and the 40 MiB/s limit had no 2 x margin). A slower disk is a stricter test.
- 40mb: limited 35.3 MB/s, control (no limit) 39.1 MB/s. The control needs 70.6 MB/s. Fail.
- 15mb: limited 15.5 MB/s, control 15.6 MB/s. The control needs 31.0 MB/s. Fail.
- The unthrottled control was as slow as the limited run. In the first hold the control was 41.1 MB/s. The disk gave about 39 MB/s and then about 15.6 MB/s with no limit, within one minute. So the disk speed changed by itself, or another writer shares the disk. The cause is not known. The host load averages were 91 154 234 at the start of the hold.
- Result: `SLOW=NOT-RUN` stays. No throttled S7 run was made, no warm-up and no touch in that hold. The volume `s7-slow-vol` was removed and the lock was freed. Files: `runs/probe-dd-2.log`, `runs/s7-verdict.txt`.

### Third try of the slow-disk run: done, PASS (same day)

This sub-part is appended. It replaces the result line "the slow-disk run did not run" at the top of this section and the two sub-parts before it. The lines above are not changed.

#### Why the first two tries failed

The probe was wrong, not the disk. In the first two tries the control (no limit) wrote the same file `/v/probe` as the limited run, right after it. The controls followed the limit (41.1 and 39.1 MB/s at 40mb, 15.6 MB/s at 15mb), so the control was charged to the limited cgroup, or the writeback of that file was. A diagnostic hold tested this (`runs/probe-dd-3.log`): the control first on a new file gave 151 MB/s, the limited probe (40mb) on a second new file gave 36.8 MB/s, and a second control on a third new file gave 220 MB/s. The 15mb limit of the second try (a deviation from D-03) was a probe artifact and was not used.

#### Run facts

- Tree: H = `02543a3bb278da39a2dbb8805be90eaee2e76dba`; `git diff --quiet H HEAD -- crates scripts docs Cargo.lock` was true at the start of the hold.
- Probe of the run (`runs/probe-dd-4.log`, device `/dev/vdb`, new file for each step, `sync` between the steps): control 1 = 148 MB/s, limited 40mb = 35.5 MB/s, control 2 = 250 MB/s. Both controls are at least 2 x the limited rate. The probe is ok.
- Then all 437 files under `crates/` were touched (`git status --short` empty), and the unthrottled warm-up ran with the store on the volume (1 writer x 64 MiB; its S7 line has `busy_steps_dropped=` and no `store_wait_ms=`). The warm-up ended at 14:30:47Z. The throttled run started at 14:30:50Z with no touch in between.
- Command: `HARNESS_WRITE_BPS=40mb HARNESS_THROTTLE_DEV=/dev/vdb HARNESS_TMPDIR_VOL=s7-slow-vol STRESS_SEED=1795492903707110156 S7_THREADS=4 S7_FILE_MIB=512 S7_FLUSHER=1 timeout 1800 scripts/docker-linux-test/run.sh harness s7_budget_baseline` with `SLICEFS_TARGET_VOL=slicefs-target-4026934643`.
- Time: start 2027-01-01T14:30:50Z, end 14:34:16Z, exit 0, the test ran 200.61 s. Host load averages 442 285 248 at the start and 131 200 219 at the end.
- Nothing was changed to force or to avoid an EIO: same seed, thread count and size as E2, the plan limit, no added retry.
- Logs in `.planning/phases/73-close-170-and-docs/runs/`: `s7-doc01-slow.log`, `s7-doc01-slow-warmup.log`, `probe-dd-3.log`, `probe-dd-4.log`, `s7-slow-samples.log`, `s7-locks.log`, `s7-verdict.txt`.

#### Validity of the throttle (rule 2b)

- The S7 store was on the volume: a sample of the container (`runs/s7-slow-samples.log`) shows the mount `s7-slow-vol -> /s7tmp`, `TMPDIR=/s7tmp`, and `/s7tmp` on `/dev/vdb1` (btrfs).
- The limit was set: the container has `BlkioDeviceWriteBps` of `/dev/vdb` = 41943040 B/s (40 MiB/s).
- The disk was slow in fact: while the writers ran, `/s7tmp` grew by 380 to 440 MiB per 10 s sample (about 38 to 40 MiB/s), between the commits. The 4 x 512 MiB of file data took 200.61 s (10.2 MiB/s of file data). The fast run gave 8192 MiB in 289.68 s (28.3 MiB/s), so the slow run is 2.8 times slower per MiB.
- The binary was not rebuilt under the limit: its mtime was 2027-01-01 14:30:40 UTC before and after the run, which is before the start of the throttled run, and the throttled log has no `Compiling` line. The driver's own `stat` used a wrong path (this cargo puts the test binary under `target/release/build/slicefs-cli/<hash>/out/`), so the two driver lines show an error; the mtimes were read by hand on the right path (noted in `runs/s7-locks.log`).

#### The S7 line of the slow run

```
S7 threads=4 serialize=false flusher=1 cap_checked=true file_mib=512 write_mib=128 peak_rss_mib=247 vmhwm_mib=247 cap_mib=320 within_cap=true slowest_write_ms=8724.2 rebase_steps=429 max_dirty_mib=66 rss_start_mib=61 rss_after_writes_mib=238 commit_every_s=30 commits=6 commit_hold_max_ms=1447.0 commit_total_max_ms=13967.0 commit_gate_wait_max_ms=1211.1 flusher_passes=1232 flusher_steps=185 flusher_published=42 flusher_drops=37 flusher_skips=106 flusher_errors=0 flusher_busy=0 throttled=537 throttle_timeouts=411 throttle_wait_max_ms=292 write_busy_retries=0 mmap_threshold=131072 heap_live_at_peak_rss_mib=259 malloc_free_at_peak_rss_mib=25 save_steps=342 freed_bytes=524175552 busy_slot_wait=0 busy_step_wait=0 busy_step_tries=0 busy_request_deadline=0 busy_gate_deadline=0 busy_parked_queue_space=0 busy_limit=0 busy_steps_dropped=0 busy_step_fallbacks=0
```

#### Counters and verdict

- The seven busy keys, `busy_steps_dropped`, `busy_step_fallbacks` and `write_busy_retries` are all 0. `flusher_errors=0`, `flusher_busy=0`.
- Lines in the log that match `MISMATCH`, `fails with EIO`, `it gives up (`, `content store error:`, `[FLUSH] step of ino=<n> failed` or `errno 5`: 0. The test result line is `test result: ok. 1 passed`.
- Verdict of the slow run: **PASS**. The verdict of the fast run stays **PASS**. No REPRO run was needed.
- Slowest write: `slowest_write_ms=8724.2` (fast run: 11182.0; EVID-02: 8900.3).
- Peak RSS 247 MiB against the cap of 320 MiB, `within_cap=true`. `max_dirty_mib=66`.
- The largest `[pack] sync` of the run: `sync of 26348420 bytes took 1278 ms` (t=1798813929.937). The other large ones took 1211 ms and 1202 ms.

#### Commits of the slow run

`commits=6`. The `[commit-finish]` line at t=1798813853.998 is a commit of the setup, with no `S7 commit` line. The lines of commits n=4 and n=5 are torn in the log (two threads wrote to stderr at once, so an `S7 commit` text sits inside a `[commit-*]` line). The values below are read from the whole `S7 commit` text. The log was not edited.

| n | t (epoch s) | gate_wait_ms | hold_ms | total_ms | finish_ms (total - gate - hold) |
|---|-------------|--------------|---------|----------|---------------------------------|
| 1 | 1798813897.398 | 10.2 | 3.0 | 12187.4 | 12174.2 |
| 2 | 1798813942.426 | 192.2 | 3.7 | 13963.5 | 13767.6 |
| 3 | 1798813984.029 | 1210.4 | 1437.4 | 10389.7 | 7741.9 |
| 4 | 1798814021.869 | 427.6 | 1446.0 | 7278.1 | 5404.5 |
| 5 | 1798814053.509 | 0.0 | 0.0 | 464.1 | 464.1 |
| 6 | 1798814053.560 | 0.0 | 0.1 | 50.4 | 50.3 |

The slowest commit by total is n=2 (13963.5 ms). The slowest gate wait is n=3 (1210.4 ms). The largest `hold_ms` is n=4 (1446.0 ms; relog of 60.3 MB, `relog_ms=1445`).

The slowest commit (n=2) in parts:

- gate: 192.2 ms. cut: `hold` 3.7 ms (`relog_bytes=0`).
- finish: 13767.6 ms. The line `[commit-cut] finish_ms=13767` agrees.
- Inside finish, from `[commit-finish]` (t=1798813942.426): `presync_ms=0.2`, `object_sync_ms=1278`, `content_sync_ms=835`, `head_ms=11653`. Their sum is 13766 ms.
- Inside the head, from `[commit-head]`: `drain_ms=0`, `journal_sync_ms=188`, `commit_branch_ms=11464`. Their sum is 11652 ms.
- The `[pack] sync` line `sync of 26348420 bytes took 1278 ms` (t=1798813929.937) is the `object_sync_ms=1278`. No `[pack] sync` line covers `commit_branch`.

So 11464 ms of the 13963.5 ms of the slowest commit is in `commit_branch`, as in the fast run and in EVID-02. The commit took 14 s on a disk limited to 40 MiB/s. It is far below `stall_limit` (60 s), and the store made progress all the time.

#### The commit of the timer and the stall rule

`timed_commit` takes the commit gate exclusively and gives no hand-back. Counters for the Phase 71 hand-over item: `busy_slot_wait=0`, `commit_hold_max_ms=1447.0`, `commit_gate_wait_max_ms=1211.1`. No wait of a commit reached `stall_limit`.

#### What the two runs show, and what they do not

- The fast run (regression check) and the slow run both pass: no EIO, no flusher error, no mismatch, no stall period (all busy counters 0). The slow run is the check that the fixes hold on a slow disk: it is the E2 setup (seed, 4 x 512 MiB, flusher, 40 MiB/s), which gave EIO before the fix.
- The limit of the slow run is on the disk of the Docker VM. The run does not show behaviour on a disk that is slower than 40 MiB/s, or on a remote store.
- S7 has no FUSE mount, no retry park, no request scope and no request deadline, and it takes the commit gate with no bound. The waits W1, W3 and W10 to W13 of `73-WAITS.md` are not in these runs. Their evidence is the virtual-time tests and the e2e tests of Phases 69 to 72.
- COND-01 is "not needed" (`73-COND-01.md`): `max_dirty_mib` is 66 in both runs, 152 is the ceiling, and peak RSS is 239 and 247 MiB of 320.
- `runs/s7-verdict.txt` now has `FAST=PASS`, `PROBE=ok`, `SLOW=PASS`, `COND01=not-needed` and `COMMENT=allowed`.
