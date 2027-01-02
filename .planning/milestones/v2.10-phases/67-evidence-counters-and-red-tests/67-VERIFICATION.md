---
phase: 67-evidence-counters-and-red-tests
verified: 2026-12-24T23:59:00Z
status: passed
score: 4/4 must-haves verified
behavior_unverified: 0
overrides_applied: 0
covered_files:
  - ".planning/phases/67-evidence-counters-and-red-tests/67-01-PLAN.md"
  - ".planning/phases/67-evidence-counters-and-red-tests/67-01-SUMMARY.md"
  - ".planning/phases/67-evidence-counters-and-red-tests/67-02-PLAN.md"
  - ".planning/phases/67-evidence-counters-and-red-tests/67-02-SUMMARY.md"
  - ".planning/phases/67-evidence-counters-and-red-tests/67-03-PLAN.md"
  - ".planning/phases/67-evidence-counters-and-red-tests/67-03-SUMMARY.md"
  - ".planning/phases/67-evidence-counters-and-red-tests/67-04-PLAN.md"
  - ".planning/phases/67-evidence-counters-and-red-tests/67-04-SUMMARY.md"
  - ".planning/phases/67-evidence-counters-and-red-tests/67-05-PLAN.md"
  - ".planning/phases/67-evidence-counters-and-red-tests/67-05-SUMMARY.md"
  - "crates/chunk-store/src/engine.rs"
  - "crates/metadata/src/store.rs"
  - "crates/metadata/src/wal/journal.rs"
  - "crates/slicefs-cli/tests/lock_free_io.rs"
  - "crates/slicefs-cli/tests/store_busy_tests.rs"
  - "crates/slicefs-cli/tests/stress_harness.rs"
  - "crates/slicefs/src/app.rs"
  - "crates/slicefs/src/ctl.rs"
  - "crates/slicefs/src/filesystem.rs"
  - "crates/slicefs/src/fuse_callbacks.rs"
  - "crates/slicefs/src/handlers.rs"
  - "crates/slicefs/src/mount.rs"
  - "crates/slicefs/src/opener.rs"
  - "crates/slicefs/src/report.rs"
  - "crates/slicefs/src/retry.rs"
  - "crates/slicefs/src/stats.rs"
  - "crates/slicefs/src/store_host.rs"
  - "crates/storage-engine/src/busy.rs"
  - "crates/storage-engine/src/conformance/model.rs"
  - "crates/storage-engine/src/lib.rs"
  - "crates/storage-engine/src/store.rs"
  - "crates/storage-engine/src/writer.rs"
  - "crates/storage-engine/tests/seal.rs"
  - "docs/user/README.md"
  - "scripts/time-inventory.sh"
covered_digest: "v4:sha256:6252cf3ee89d365fa8a58c8cc68a2238712f26e6cb141dccbcfb9dfe08b4980a"
coincidental_reliance_items: []
---

# Phase 67: Evidence, counters and red tests - Verification Report

**Phase Goal:** The owner and each later phase know, from one run on current code, which wait or error produced each EIO and each flusher error of S7 and where the 45.6 s commit went, and each source of EIO or `Busy` on the write path counts itself. No behavior changes in this phase.
**Verified:** 2026-12-24
**Status:** passed
**Re-verification:** No - initial verification

## Observable Truths

| # | Truth (ROADMAP success criterion) | Status | Evidence |
|---|---|---|---|
| 1 | `slicefs stats` shows an always-on counter for each of the seven sources; a virtual-time test forces each source once and sees +1 (EVID-01) | VERIFIED | `crates/storage-engine/src/busy.rs`: seven `AtomicU64` with the exact keys. `fetch_add` sites by grep: `slot_wait` writer.rs:1944; `step_wait`/`request_deadline` filesystem.rs:725-747; `gate_deadline` filesystem.rs:2476; `step_tries` x4 (3159, 3878, 4066, 5097); `request_deadline`/`busy_limit` handlers.rs:592-650 and retry.rs:545/738; `parked_queue_space` retry.rs:297. Transport: ctl `Op::Stats` -> `stats.rs` `live.busy_sources` (key absent with no live mount). I ran: `cargo test -p slicefs --lib -- busy stats_ ctl wait_step retry gate step_tries sixteen parked` = 100 passed; `storage-engine --test seal -- slot_wait` = 3 passed; `slicefs-cli --test store_busy_tests` = 7 passed. Tests assert whole snapshots (own counter +1, others unchanged). Counters are in memory only (no timer file). |
| 2 | One S7 run on current code, recorded in `.planning/debug/170-eio-under-load.md` with stderr and counters; names the source of each EIO/flusher error (or says none); splits the slowest commit into gate, cut, finish (EVID-02) | VERIFIED | Record section at 170-eio-under-load.md:134 (appended; old evidence kept). Logs `runs/s7-evid02.log` (S7 line at 559: `flusher_errors=0 flusher_busy=0 write_busy_retries=0`, all seven `busy_*=0`; test `ok`, 122.42 s) and `runs/s7-warmup.log`. grep of the log for `EIO / content store error / fails with / step .. failed` = 0 hits, so "none seen" is backed. Slowest commit n=1: gate 25.0 ms, cut 166.9 ms, finish 9623.9 ms (object_sync 96, content_sync 19, journal_sync 456, commit_branch 9050). Command in record uses seed 1795492903707110156, 4 x 2048 MiB, flusher on, via `scripts/docker-linux-test/run.sh`. |
| 3 | A test makes the final release of a replay meet a busy store and shows whether data is lost (EVID-03) | VERIFIED | `mount::tests::a_busy_store_at_the_last_release_of_a_replay_loses_no_data` passes on this tree (in the 100-test run). Loss was real (#792), fixed #793, v2.8.1. Recorded in 67-02-SUMMARY.md. |
| 4 | A test makes a manifest-page put meet a busy store and shows whether a ZERO digest is installed; result recorded; if installed, a separate bug issue is open (EVID-04) | VERIFIED | Test was RED 6/6 (`67-02-EVID04-red.log`: "EVID-04 RED: a busy manifest-page put installed a ZERO digest"). Recorded in 67-02-SUMMARY.md with owner decision. `gh issue view 830` exists (title "A busy manifest-page put makes flush return Ok and installs a ZERO manifest digest"); state CLOSED. PR #831 MERGED 2026-12-24 into main. The test `a_busy_manifest_page_put_installs_no_zero_digest` is at `origin/main:crates/slicefs-cli/tests/store_busy_tests.rs:490`. Criterion text ("recorded; if installed, a separate issue is open") is met; the issue was then fixed. |

**Score:** 4/4

### No-behavior-change check

The diff `e09bfb4f..HEAD` outside `.planning` is counters (`fetch_add` on failure exits only), the ctl `stats` op and client (`slicefs stats` only), `Box<StoreStats>` (clippy), the two LOG_SYNCS-gated stderr lines, and S7 harness prints. No timeout, retry or errno changed. The review fix WR-01 changed which counter an exit counts, not the exit.

## Requirements Coverage

| Requirement | Source Plan | Status | Evidence |
|---|---|---|---|
| EVID-01 | 67-01, 67-03, 67-04 | SATISFIED | Truth 1 |
| EVID-02 | 67-05 | SATISFIED | Truth 2 |
| EVID-03 | (done 2026-12-23, #793) | SATISFIED | Truth 3; REQUIREMENTS.md already `[x]` |
| EVID-04 | 67-02 | SATISFIED | Truth 4 |

No orphaned requirement IDs: REQUIREMENTS.md maps only EVID-01..04 to Phase 67.

## Anti-Patterns

No TBD/FIXME/XXX debt markers in phase-modified code (the one `XXXXXXXXXX` hit is a test payload). Code review (67-REVIEW.md, 6 warnings) was fixed in 67-REVIEW-FIX.md: W1-W4, W5 flag leak and W6 fixed; W5 log lines left by owner decision.

## Warnings (non-blocking, no must-have failed)

1. REQUIREMENTS.md still shows EVID-01, EVID-02 and EVID-04 as unchecked "Pending"; the traceability table needs updating on phase close.
2. The EVID-04 test and the #830 fix are on `main` (v2.9.1), not on this branch, and `origin/develop` (fc6dd20a) does not yet contain them. The main-to-develop back-merge is still due; this branch does not contain `main` either.
3. EVID-02 ran on commit `d052f63d`, before the review-fix commits. Those fixes only change counter attribution (WR-01/02), so the S7 result stands, but it is not literally the final tree.
4. The S7 run did not reproduce a 45.6 s commit (slowest 9.8 s) and did not show what `commit_branch` waits for during its 9050 ms (timed as one part). The record says so. This leaves a question for Phase 68+ and COND-01; it does not fail the criterion.
5. `[commit-finish]` / `[commit-head]` lines print in every production daemon (follow the existing LOG_SYNCS lines; owner-accepted).
6. Not run by me: the S7 Docker run (relied on the kept log) and the `slicefs-cli` Linux FUSE tests.

---

_Verified: 2026-12-24_
_Verifier: Claude (gsd-verifier)_
