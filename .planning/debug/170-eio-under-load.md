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
