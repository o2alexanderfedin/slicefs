---
phase: 72-pessimistic-step-fallback-655
plan: 09
subsystem: write-path
tags: [gap-closure, review-fixes, cr-01, wr-01, wr-02, in-03, in-06, sc4, docs]

requires:
  - phase: 72-pessimistic-step-fallback-655
    provides: "the step fallback (Plans 72-01 to 72-08), 72-REVIEW.md, 72-VERIFICATION.md"
provides:
  - "CR-01: a read error of the committed state is an errno at every reader of a write step (also the older unlocked twins, the release and the destroy)"
  - "WR-01: a setattr or xattr change waits for a cell with no namespace stripe held"
  - "WR-02: the store-wide --step-fallback is the policy that the App runs"
  - "IN-03: one 0 check at the composition root (field and injected policy)"
  - "IN-06 and SC4 tests; WR-04 asserts; docs"
affects: [verify, ship]

tech-stack:
  added: []
  patterns:
    - "try the cell lock under a stripe; wait for the cell with no stripe held, then start again"
    - "a metadata read of a write step maps only NotFound to 'no content'; every other error is an errno"

key-files:
  created:
    - .planning/phases/72-pessimistic-step-fallback-655/72-09-PLAN.md
    - .planning/phases/72-pessimistic-step-fallback-655/72-09-tdd-red.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-09-mutations.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-09-gates.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-09-gates-run1.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-09-linux.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-09-linux-run1.log
  modified:
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/patient_wait_tests.rs
    - crates/slicefs/src/app.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs-cli/tests/step_fallback.rs
    - crates/slicefs-cli/tests/stress_harness.rs
    - crates/slicefs-cli/src/cli.rs
    - scripts/storage-inventory.sh
    - docs/releases/whats-new.md
    - docs/user/config.md
    - docs/user/commands.md
    - .planning/phases/72-pessimistic-step-fallback-655/72-05-PLAN.md
    - .planning/phases/72-pessimistic-step-fallback-655/72-05-SUMMARY.md

key-decisions:
  - "CR-01 is fixed at every reader, not only at the three locked twins: the unlocked twins, overlay_base, the empty-file rule of the release (empty_rule) and of the destroy work (destroy_steps) had the same bug"
  - "WR-01: drop and retake the stripe (stripe, then cell stays the rank order); the reclaim of an unlinked inode keeps its wait under the stripes (issue #900: a deferred retire is a design change)"
  - "WR-02 with no new public API: the policy that runs is compared with the policy of the key by its Debug text (StepPolicy requires Debug); a different one shows as 'an injected policy (...)' and counts as given"
  - "IN-03: AppBuilder::build refuses an injected policy that locks the first step; in-crate tests that need AlwaysLocked use a cfg(test) pub(crate) builder path"
  - "IN-01 (the flusher waits behind a locked step) is documented, not changed: a try_lock in flush_step would also skip short memory holds"

actuals:
  tokens: 19581    # chars/4 over the diff of crates, docs and scripts (df8f7ca5..2133ca65)
  tasks: 10
  commits: 13      # MEASURED: git rev-list --count df8f7ca5..HEAD at the write of this file; the commit of this SUMMARY with the logs and the state comes after
plan_head_before: df8f7ca54170130dbaa28aa5bf2bc827e882f554
plan_head_after: 2133ca654fc76467e3561fc13baab4975684e058

duration: about 9 h (red tests and fixes about 3 h; mutations 40 min; two local gate runs of about 80 min each and three Linux turns, slowed by host load averages of 50 to 210 and the Phase 71 hold of the run lock)
completed: 2026-12-30
status: complete
---

# Phase 72 Plan 09: Gap closure of the review and the verification Summary

**A store read error of a file's committed state is now EIO at every write-path reader (it lost data before, also before Phase 72); a setattr or xattr change no longer holds a namespace stripe while it waits for a locked cell; the store-wide `--step-fallback` shows the policy that runs; `AppBuilder::build` refuses 0 from the field and from an injected `After(0)`; new IN-06 and concurrent SC4 tests; 11 red mutations (M43 to M53); all local gates pass on the final head (178 of 178), Linux coverage 95.61 (floor 95.00) and a clean Linux `run.sh all` under the lock.**

## Results by item

| Item | Fix | Red before the fix | Mutation |
|---|---|---|---|
| 1 CR-01 / SC1 | `committed_size`, `has_manifest`, `has_content -> Result`, `meta_read_err`. Callers: the append size read and the content check of `write_in_cell` (locked and unlocked), the content check of `setattr_size_open` (both), `overlay_base`, `empty_rule` (release), `destroy_steps` (destroy). Only `NotFound` is "no content". | 28 of 28 cases red: 24 lost the old bytes; the 4 appends with one failed inode read returned Ok and appended at the right place (the next turn read the size again), so they were red only for the missing errno. Data loss on an append needs two failed reads or a manifest fault (this corrects scenario 1 of the review). The release lost the file (0 bytes); the destroy reported success with an empty manifest; the integration test was 8 of 8 red (`72-09-tdd-red.log`) | M43, M44, M45, M46 red |
| 2 WR-01 / SC4 | `with_inode_locked` only tries the cell under the stripe; if it is held: stripe released, cell awaited with no stripe, pass again | open, create and unlink of other files in the stripe of A did not end in 10 s (red log) | M47 red |
| 3 WR-02 | `store_values` (host list and joiner list): an injected policy that is not the rule of the key shows as `an injected policy (<Debug>)`, given | the injected `Off` showed `3` and a join with `3` was let in (red log) | M48 red |
| 4 WR-04 | four dead branches are `debug_assert!`s; no behavior change (step_fallback 58, lock_free_io 33, stress short cases pass) | n/a (no behavior change) | M51 (inverted assert) red: the assert runs |
| 5 IN-03 | `AppBuilder::check_step_fallback` in `build`: the field through `check_step_fallback`; an injected policy with `decide(0) == Locked` refused (`InvalidInput`); in-crate tests use `step_policy_unchecked` (`cfg(test)`, `pub(crate)`) | both builds were Ok (red log) | M49, M50 red |
| 6 IN-06 | test only: a stop during a cell-lock wait behind a locked step parked in a slot wait | design check: green on the code (writer EIO and reader end at 7 s = the stall limit; the stop does not end it earlier) | M52 (retry of a busy put in the locked step) red |
| 7 SC4 concurrent | `serialize_off_one_file_writers_and_an_fsync_loop_with_forced_drops`: 7 writers + 1 fsync loop on one file, serialize off, 4 s of the manual clock, `drop_every` 1, `After(1)`, 64 KiB limit | with `off`: 864 dropped, 54 EIO writes (red log) | M53 red |
| 8 72-05 name | 72-05 PLAN and SUMMARY name `short_one_file_small_limit_drop_every_1_after_1` and the reason | n/a | n/a |
| 9 docs | whats-new: the CR-01 fix; `Config.write` for embedders; the 0 refusal; the injected-policy value. "Other files do not wait" (whats-new, config.md, `--help`, commands.md) now says that only the background flusher can wait, and then a write over the dirty budget waits at most 200 ms (IN-01). IN-04 (two reads and one step, also a `stat`) in config.md and the `stepping` doc; IN-05 doc. Text through af:plain | n/a | n/a |

Mutations M43 to M53 ran at `e79330e0`, before `8c0be1ce`; that commit changed only a test type alias, two `cfg(not(loom))` attributes and an inventory rule.

Not changed, with reasons:
- The `.ok()` on the read of `old` in `overlay_base` stays: a failed read there only makes one more install of the same digest, or the EIO of the `old.ok_or(EIO)` branch.
- "Requests for other files do not wait" still has one exception: the reclaim of an unlinked inode after a failed last release (#900). The docs do not name it (it needs a store error, a size change by path that falls back and an unlink at the same time).
- The `destroy_steps` fix changes an unmount: a manifest read error of a file that is open for writing now fails the unmount (no empty manifest). The whats-new text names the close only.

Info items: IN-01 documented (a `try_lock` in `flush_step` would also skip short memory holds; not changed). IN-02 not changed: `off` can count one `step_tries` less when the 16th drop of `drain_lined_up` is a retire; the result is not visible (the drain error is only printed), and a test needs a retire at exactly the 16th drop. IN-04 and IN-05 fixed in docs. IN-06 tested. WR-03 docs only; `#[non_exhaustive]` on `StepFallback` and `StepDecision` is an owner question (a public change).

## Gate numbers

Final code head: `8c0be1ce` (the gate log head `2133ca65` adds only `.planning` files). Base of the phase: `6bec6f9e`.

| Gate | Result | Log |
|---|---|---|
| Suite, one cargo per target under `timeout 590`, debug build | 164 of 164 cargo test targets PASS (158 suite targets + build + 5 extra targets); `slicefs --lib` 890, `step_fallback` 58, `stress_harness` 11 (6 ignored by design), `lock_free_io` 33, `slicefs-cli --lib` 90 | 72-09-gates.log |
| `cargo check --workspace --all-targets` | ok | gates |
| clippy (`scripts/safety/clippy.sh`, stable: clippy 0.1.100, rustc 1.100.0 (0ef1bc386 2026-11-09), `-D warnings`) | `CLIPPY result=ok`, `UNSAFE result=ok` | gates |
| loom (`scripts/safety/model.sh`) | `MODEL ok` (chunk-store 1, slicefs 12) | gates |
| `time-inventory.sh --gate` | ok (`unclassified=0 unmarked=0`) | gates |
| `storage-inventory.sh --gate` | ok (`unclassified=0 store-path=0`) | gates |
| `fault-ledger.sh --strict` | `LEDGER ok rows=22 pending=0` | gates |
| docs-check `commands`, `selftest`, `pages`, `index`, `facts` x2; `make-notes.sh --self-test` | all ok | gates |
| Invariants | `Cargo.lock`, `Cargo.toml`s, coverage floor unchanged against `6bec6f9e`; no crate outside `slicefs`, `slicefs-cli` and `storage-engine/src/busy.rs` changed (store format 11 untouched) | gates |
| Coverage (`scripts/safety/coverage.sh`, the command of job `coverage` in safety.yml), Linux Docker, under the lock | 3669 tests passed; `COVERAGE tests workspace=95.61` (slicefs 94.89, slicefs-cli 94.47); `COVERAGE floor=95.00 result=ok` | 72-09-linux.log |
| Linux `run.sh all` under the lock (`/tmp/slicefs-linux-run.lock`, `SLICEFS_TARGET_VOL=slicefs-target-4026934643`, after a touch of 393 files under `crates/`) | **turn 4, head `f70f306c` (code `8c0be1ce`): exit 0**; 222 cargo test results ok, 0 failed; `RESULT multi-mount: PASS`, `RESULT gc-cut: PASS`; quick-start ok; the mt-linux `steps:` line shows `steps_dropped=0 step_fallbacks=0`. Earlier turns: turn 2 (head `2133ca65`) all cargo tests ok, multi-mount failed 2 timing checks at load 145 (#903); turn 3 multi-mount PASS, gc-cut failed its first mount wait of 60 s at load 33 to 72 (#895, rerun PASS in 68 s), tag-cache, raw-names, tar-view, fixture-v11, quick-start passed | 72-09-linux.log |
| Mutation tally | 11 of 11 red (M43 to M53); phase total 56 red records (45 + 11) | 72-09-mutations.log |

### The first gate run (head `e79330e0`, kept as 72-09-gates-run1.log and 72-09-linux-run1.log)

- clippy `type_complexity` in the WR-01 test, loom (`--cfg loom` does not build `patient_wait_tests`, which two new unit tests used), and `storage-inventory --gate` (the new `try_lock_cell`) failed. Fixed in `8c0be1ce`; then the whole gate ran again on the new head.
- `storage-engine --test each_step` went over 590 s (load average 100 to 200); in the second run it passed in 564 s. Issue #902.
- Linux coverage: `front_16mib_chunks_8_writers_stay_below_512mib` (real 60 s stall) and `a_busy_store_at_the_last_release_of_a_replay_loses_no_data` (a clock pass over 60 s real time) failed under load; the second test passed 80 of 80 runs on macOS, and the second coverage run passed all 3669 tests. Issue #901.
- Linux `run.sh all`: `mount_roots_tests` aborted at its 120 s watchdog (all 11 tests over 60 s); alone it passed 11 of 11 in 102.8 s at load 200. Recorded on #901. The abort printed no stack and no line of a locked step, so the run cannot show whether a write of these tests fell back; the rerun on the final head passed, and the same target passes on macOS in 18 s.

## Deviations from Plan

1. **[Rule 2] CR-01 had more readers than the review named.** `empty_rule` (the empty-file rule of a release of a file opened `O_RDWR` with no write) and `destroy_steps` installed an empty manifest on a manifest read error: the file lost its content. Fixed in the same task with red tests.
2. **[Rule 3] Gate fixes** (clippy, loom, inventory) after the first gate run; see above.
3. **WR-02 needed no new API:** the policy that runs is compared with the key's policy by its `Debug` text, so the public `store_options` and the `StepPolicy` trait stay as they are.
4. **IN-03:** a `decide(0) == Locked` probe also refuses an injected `AlwaysLocked`, so the in-crate spike and IN-06 tests use a `cfg(test)` `pub(crate)` builder method.
5. **WR-01 audit:** `reclaim_inode` (last close of an orphan, unlink of the last link) still waits for a cell under stripes; it needs a failed last release plus a size change by path that falls back. Issue #900 (a deferred retire is a design change).

## Issues

- #900: a reclaim of an unlinked inode can wait for a locked step with stripes held.
- #901: two Linux coverage tests and `mount_roots_tests` fail on a loaded VM (real-time limits).
- #902: `each_step` needs 429 to 564 s, near and over the 590 s limit.
- #903: `multi-mount.sh` limit-stop-time over 10 s and signal-to-joined-client status 143 on a loaded VM. The run cannot show if a step of that stop fell back: `multi-mount.sh` prints no `steps:` line (the issue asks for it).

## Owner questions

- The public names of Phase 72 (unchanged; listed in 72-08-SUMMARY).
- `#[non_exhaustive]` on `StepFallback` and `StepDecision` (WR-03), a public change.
- IN-06: a stop does not shorten a locked step's slot wait (it ends at the stall limit). Accept, or let the locked step read the stop flag.
- The value text `an injected policy (<Debug of the policy>)` of `--step-fallback` (WR-02).
- SC4: the new concurrent case drives few locked steps of the workers (3 to 5) because the fsync loop keeps the dirty cost low; the old rule gives 54 EIO in the same case.

## Known Stubs

None.

## Threat Flags

None.

## Self-Check: PASSED

- Files: 72-09-PLAN.md, 72-09-SUMMARY.md, 72-09-tdd-red.log, 72-09-mutations.log, 72-09-gates.log, 72-09-gates-run1.log, 72-09-linux.log, 72-09-linux-run1.log exist.
- Commits a3bdc270, 0baacec5, 73086317, 9c64f63d, 7bfe79c1, 52627ba1, 65e2c20b, a85516ed, 9664276f, 1eece56b, e79330e0, 8c0be1ce, 2133ca65 are ancestors of HEAD.
- `git diff --quiet 8c0be1ce HEAD -- crates scripts docs Cargo.lock` exits 0: the gates, the coverage run and turn 4 ran on the code of `8c0be1ce`.
- 72-09-gates.log: `# end ... PASS=178 FAIL=0`; 72-09-mutations.log: 11 `RESULT ...: red`; 72-09-linux.log: `COVERAGE floor=95.00 result=ok` and `# END all ... exit=0` (turn 4).
