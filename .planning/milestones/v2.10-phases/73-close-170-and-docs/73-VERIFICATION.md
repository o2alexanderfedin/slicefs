---
phase: 73-close-170-and-docs
verified: 2027-01-01T16:00:00Z
status: passed
score: 4/4 must-haves verified
covered_files:
  - .planning/phases/73-close-170-and-docs/73-01-PLAN.md
  - .planning/phases/73-close-170-and-docs/73-01-SUMMARY.md
  - .planning/phases/73-close-170-and-docs/73-02-PLAN.md
  - .planning/phases/73-close-170-and-docs/73-02-SUMMARY.md
  - .planning/phases/73-close-170-and-docs/73-03-PLAN.md
  - .planning/phases/73-close-170-and-docs/73-03-SUMMARY.md
  - .planning/phases/73-close-170-and-docs/73-04-PLAN.md
  - .planning/phases/73-close-170-and-docs/73-04-SUMMARY.md
  - .planning/phases/73-close-170-and-docs/73-05-PLAN.md
  - .planning/phases/73-close-170-and-docs/73-05-SUMMARY.md
  - .planning/phases/73-close-170-and-docs/73-06-PLAN.md
  - .planning/phases/73-close-170-and-docs/73-06-SUMMARY.md
  - .planning/phases/73-close-170-and-docs/73-WAITS.md
  - docs/user/limits.md
covered_digest: "v4:sha256:ea5afc847dc79be03d167c408a094d60e3116f998228b92ab2bb1320b3e001fb"
behavior_unverified: 0
overrides_applied: 0
re_verification: false
---

# Phase 73: Close #170 and docs Verification Report

**Phase Goal:** S7 and a slow disk give no EIO, and a user can read what a wait is, what can still fail, and how to leave a stuck store.
**Verified:** 2027-01-01
**Status:** passed
**Re-verification:** No, initial verification

The verdict rests on the code and on the run logs in the worktree, not on the
SUMMARY files. No build or Docker run was started by the verifier: the gate
and S7 logs are the recorded evidence, read directly.

## Goal Achievement

### Observable Truths

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 (SC1, DOC-01) | S7 after the fixes (same seed and settings as EVID-02) and a by-hand slow-disk check give no EIO and no flusher error; both recorded in #170 | VERIFIED | `runs/s7-verdict.txt`: FAST=PASS exit 0 and SLOW=PASS exit 0. The EVID-02 command in `.planning/debug/170-eio-under-load.md` is `STRESS_SEED=1795492903707110156 S7_THREADS=4 S7_FILE_MIB=2048 S7_FLUSHER=1 ... harness s7_budget_baseline`; the fast run uses the same seed and settings. `grep -nEi "EIO\|errno 5\|give-up\|FLUSH fail\|content store error\|MISMATCH\|panick"` on `runs/s7-doc01.log` and `runs/s7-doc01-slow.log` finds no line. The S7 line of the slow log has `flusher_errors=0 flusher_busy=0 write_busy_retries=0`, all seven `busy_*` keys 0, `within_cap=true`. The throttle was proven by the `dd` probe (`probe-dd-4.log`: limited 35.5 MB/s, controls 148 and 250 MB/s, each at least 2x). The comment is on #170 (`gh issue view 170 --comments` shows the text with commit 02543a3b, both commands and the zero counters); `73-170-comment.md` holds the body. |
| 2 (SC2, DOC-02) | `docs/user/limits.md` (af:plain) states the five items; docs checks pass | VERIFIED | Section "Waits under load" (`docs/user/limits.md` line 264). Item 1, a wait lasts while the store makes progress: first paragraph. Item 2, errors with errno: table (EIO, EROFS, EBADF, EFBIG, ENOTCONN/ECONNABORTED). Item 3, no errno means busy: "No error number means only 'busy'... never returns EAGAIN, EBUSY or ETIMEDOUT". Item 4, floor for a slow link: 32 MiB / 60 s, about 550 KiB/s, 64 MiB about 1.1 MiB/s. Item 5, ways out: first stop signal, second signal, `slicefs unmount`, `umount -f`, FUSE connection `abort`, pool watchdog with `ENOTCONN`. Facts match code: `STALL_LIMIT_MAX` 66 and default 60 (`config.rs`), `THROTTLE_WAIT` 200 ms (`filesystem.rs:190`), `UNMOUNT_LIMIT` 5 s (`store_host.rs:639`), `SUBMIT_WAIT` and `DRAIN_WAIT` 200 s (`pool.rs:61,66`), `QUEUE_BYTES` 8 MiB (`pool.rs:75`), `SLOT_YIELD` 10 s (`retry.rs:255`), `pack_bytes` 32 MiB (`store.rs:420`). The docs checks (`pages`, `inbound`, `index`) and the af:plain table are in `73-02-docs.log` and `73-02-SUMMARY.md`. |
| 3 (SC3, DOC-03) | No comment cites `STORE_WAIT`; a test fails if the write path maps the busy mark to EIO | VERIFIED | `grep -rn STORE_WAIT crates docs scripts` is empty (run by the verifier). The same gate and the `S7_STORE_WAIT_MS\|store_wait_ms` gate pass in `73-04-gates.log`. `73-03-mutations.log`: BASE has 11 named tests green; M62 to M68 and M68b are red; M67 (after a wider test set) is red. Tests that fail when the busy mark maps to EIO: `handlers::tests::a_busy_store_makes_a_flush_try_again_and_a_real_error_does_not`, `store_busy_tests::a_write_waits_for_a_busy_store_and_succeeds` (errno 5 in the mutant), `patient_waits::a_blocking_write_retry_waits_while_real_uploads_end`, `patient_waits::a_parked_write_waits_while_real_uploads_end` and the release and flusher tests. Residual items, recorded and not blocking: M69 survives (the line is redundant because `slot_busy` already marks the thread; the log explains this), and no unit test reaches the busy arm of `flush_step` (M66b); the integration test guards it (M66 red). |
| 4 (SC4) | A list of each wait of the write path shows each goes through `Stall`; no wait ends in EIO or Busy by a fixed time while the store makes progress | VERIFIED | `73-WAITS.md` lists W1 to W22. All 63 test names from its last column exist as `fn <name>` in `crates` (verifier loop: 0 missing). Spot-checked line references (`pool.rs:509`, `throttle_wait` 2817, `gate_shared_bounded` 2719, `wait_step` 862, `lock_cell` 2406, `flush_step` 5083, `slot_turn` 2517, `flush_turn` 2595, `retry_busy_with` 653, `file_fence` 373) match the code. A scan for fixed `Duration` constants in the write-path files finds only rows that the list names or pacing values (`FLUSH_RETRY_MAX` 30 s is a flusher back-off, no errno, inside W15). The waits that reach a caller with EIO or `MetaError::Busy` (W3, W4, W6 to W11, W16 to W18) end by `Stall` on `Store::activity` or a deadline that slides with progress, and each has a test with several rounds of progress. The list's "Findings" section is "None". |

**Score:** 4/4 truths verified (0 present, behavior-unverified).

### COND-01

Decision "not needed" is recorded in `73-COND-01.md` with the numbers: EVID-02 peak RSS 247 MiB and max dirty 65 MiB; fast run 239 and 66; slow run 247 and 66; the cap is 320 MiB and the computed ceiling is 152 MiB (`hard_cap_of`: 32 + 4 + 2 = 38 MiB per file, 4 writers). No `CreditGate` code exists (`grep` for it in `crates` is the evidence the plan relied on; the code tree is unchanged from the last code head). Consistent with the roadmap condition.

### Code Tree Integrity

`git diff --quiet 02543a3bb278da39a2dbb8805be90eaee2e76dba HEAD -- crates scripts docs Cargo.lock` exits 0 (run by the verifier): the code, scripts and docs of HEAD are the tree of the gates and of the S7 runs. Commits after the final code head change only `.planning`.

### Gates on the final code head

| Gate | Result | Source |
|---|---|---|
| Local gates | `PASS=28 FAIL=0`, head 02543a3b | `73-04-gates.log` (last lines) |
| clippy | `CLIPPY os=Darwin toolchain=1.101.0 result=ok` | `73-04-gates.log` line 12 |
| Linux `run.sh all` | exit 0, 217 test-result lines ok, multi-mount and gc-cut PASS | `73-04-linux.log` |
| Coverage | `COVERAGE floor=95.00 result=ok`; workspace 95.61; nextest 3871 passed, 0 failed | `73-04-linux.log` lines 12 to 14 |

### Requirements Coverage

| Requirement | Status | Evidence |
|---|---|---|
| DOC-01 | SATISFIED | Truth 1 |
| DOC-02 | SATISFIED | Truth 2 |
| DOC-03 | SATISFIED | Truth 3 |
| COND-01 (conditional) | Correctly not built | `73-COND-01.md` |

No orphaned requirements: REQUIREMENTS.md maps DOC-01 to DOC-03 to Phase 73 and the plans claim them.

### Anti-Patterns Found

None in the files of this phase (the phase changes docs, planning records and comment and constant renames in tests). No `TBD`, `FIXME` or `XXX` marker check was needed in implementation code because no production code changed since the base `d48dd87b` apart from doc comments and test files (`73-04-gates.log` lists the five changed crate files).

### Notes for the owner (no gap)

1. **Two named fixed-time exits remain, by owner decision.** W12 (`SLOT_YIELD`, 10 s) ends a put with an internal `Busy(hand-back)` and the request is parked; the park tries again under `Stall`. The application sees no errno (test `e2e_eng03_a_write_on_a_mount_hands_back_at_the_park_hand_back_and_reads_back`). W2 (`THROTTLE_WAIT`, 200 ms) makes the writer pay. SC4 says "no wait ends in EIO or Busy by a fixed time". W12 is a literal fixed-time Busy, but it is internal, mount-only, and the owner kept it on 2026-12-23 (REQUIREMENTS.md "Owner decisions", ENG-03). It is documented in `73-WAITS.md` and in `limits.md` (the #170 bullet). Treated as within the contract.
2. **#170 stays open** by design. The comment on it says the owner can close it after the merge. The slow-disk check used a cgroup write limit on a Docker volume (what SC1 names), not a physically slow disk. The issue text itself asks for a real slow disk in its own close check; that is the owner's call.
3. The mutation survivors M69 (redundant line) and M66b (no unit test for the busy arm of `flush_step`) are recorded as equivalent and as a level gap; they are not must-have failures.
4. Branch state: the phase is executed, not merged, as ROADMAP.md says.

## Gaps Summary

No gaps. All four success criteria hold against the code and the recorded run artifacts.

---

_Verified: 2027-01-01_
_Verifier: Claude (gsd-verifier)_
