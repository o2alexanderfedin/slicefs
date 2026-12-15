---
phase: 44-engine-correctness
plan: 02
subsystem: mount, lease, collector
tags: [ro_compat, hold-lease, scrub, stats, renew]
requires: [44-01]
provides:
  - read-only mount of an ro_compat store writes a reader hold lease and renews it
  - scrub and stats of an ro_compat store hold while they read
  - Tuning::hold_renew_every (5 min, at most expire / 3)
affects: [mount.rs, open.rs, scrub.rs, stats.rs, lease.rs, store.rs, docs]
key-files:
  modified:
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/open.rs
    - crates/slicefs/src/header.rs
    - crates/slicefs/src/collector.rs
    - crates/slicefs/src/gc.rs
    - crates/slicefs/src/ctl.rs
    - crates/slicefs/src/scrub.rs
    - crates/slicefs/src/stats.rs
    - crates/slicefs/src/lease.rs
    - crates/storage-engine/src/store.rs
    - crates/slicefs-cli/tests/scrub_report_tests.rs
    - crates/slicefs-cli/tests/follow_tests.rs
    - crates/slicefs-cli/tests/rehash_tests.rs
    - docs/design/store-format.md
    - docs/user/limits.md
requirements-completed: [CORR-02]
status: complete
plan_head_before: 529214ae276d4d2a12216f0142dc1e49dbf63cdc
plan_head_after: e4d26990b177e8a6b259afb5fa788cead89f272c
commits: 9
actuals:
  tokens: 90000
  tasks: 4
  commits: 9
---

# Phase 44 Plan 02: Read-only ro_compat lease Summary

A read-only mount, `scrub` and `stats` of an `ro_compat` store now write one reader hold lease (lease records only, never data), renewed by a thread, so a collector on another host keeps what they read. Reader holds renew every 5 minutes.

- PR: #409 into `develop` (`feature/44-02-ro-lease`)
- Head SHA: `e4d26990b177e8a6b259afb5fa788cead89f272c`
- crash.yml run (mode both, 50 rounds): `48448183124` on head `e4d26990b177e8a6b259afb5fa788cead89f272c` (dispatched once after the last push, not waited for). The earlier run `48442634389` was on `1c55211b`, before option B; it is out of date.

## Commits (oldest first)

| Hash | Subject |
| ---- | ------- |
| 515cbf01 | test(44-02): ro_compat mount against a collector of another host (#356) |
| 61492a3f | fix(44-02): a read-only ro_compat mount holds its commit (#356) |
| 4cf4833f | docs(44-02): ro_compat allows lease records only (#356) |
| 0d099525 | test(44-02): scrub and stats of a ro_compat store with a collector of another host (#356) |
| dcec3d06 | fix(44-02): scrub and stats of a ro_compat store hold while they read (#356) |
| a45ebde1 | perf(44-02): reader holds renew every 5 minutes (#356) |
| 1c55211b | refactor(44-02): a type alias for the held read-only store (#356) |
| ec8a5916 | test(44-02): a collector round does not wait for reader holds (#356) (red) |
| e4d26990 | fix(44-02): a collector round does not wait for reader holds (#356) |

## Red evidence

- Mount test, first version: `a_ro_compat_mount_keeps_its_commit_against_a_collector_of_another_host` panicked at `read_all`: "readdir" (the root read failed after host 2 ran its round). Commit 515cbf01 has the test alone.
- Mount test, final version (short renew, `done.packs == 0` check), with the hold flag forced off: `assertion left == right failed: the hold keeps the packs of the commit of the mount: Collected { packs: 1, bytes: 1871, copied: 10, ... }`.
- scrub: `scrub_of_a_ro_compat_store_holds_against_a_collector_of_another_host` FAILED: `ScrubReport { corrupted_roots: 1, status: "damaged", errors: ["root ...: damaged data: packs go away again and again", ...] }`.
- stats: `stats_of_a_ro_compat_store_holds_against_a_collector_of_another_host` FAILED: `failed to reconstruct metadata: corrupted data: root node ...: damaged data: packs go away again and again`.
- Task 4: `hold_renewal_is_slow_but_inside_expire` did not compile before the change (`no method named hold_renew_every found for struct Tuning`).
- Raw copies: the scratch folder `44-02-scratch/red1.txt`.

## Task 4 step 1 finding (no code ends a hold early)

Nothing ends or evicts a HOLD record in less than `expire`:

- `proven_dead` / `proven` (`crates/storage-engine/src/writer.rs`, ~1612-1660) watch `Space::Branch` keys only (the branch writer lease). Its callers are `take_branch` (~553) and `end_dead_leases` (~1667), both on branches. Hold records are in `Space::Lease`.
- The collector ends a hold only in `Collector::look` (`collect.rs:576`): after `expire` with no change (verdict Unknown or Restarted), or at once when the lock file of the owner shows it dead (SameKernel, flock free).

So the period was changed as the owner decided. Hold renewal is `min(5 min, expire / 3)`; writer renewal is unchanged (`renew / 2`).

## Deviations from plan

1. **[Rule 3 - ordering] Commit order of Task 3.** The `scrub.rs` / `stats.rs` hold change was first made together with the Task 2 comment edits. I moved those two files out of the Task 2 commit (history rewritten before any push) so the test commit 0d099525 comes before the fix commit dcec3d06 and is red on its own.
2. **[Rule 1 - test design] Mount two-host test.** The first version (committed red as 515cbf01) used the default lease times. After the fix the collector of host 2 waited 16 s (see open question 1). The fix commit 61492a3f changes the test: default `expire`, the test renews the hold itself in a bounded loop while the round runs in a scoped thread, and it also asserts `done.packs == 0`. The red output of the final version is above.
3. **[Rule 3 - blocking] Existing tests that run a collector beside a live hold, changed by the 5 minute period.** With the default tuning these tests would wait up to 5 minutes (measured: `scrub_report_tests` 307 s, `rehash_tests` 318 s, against 14 s and 99 s before). Changed, each with a comment, in commit a45ebde1:
   - `scrub_report_tests.rs`: `scrub_holds_the_head_that_it_reads` and `stats_holds_the_head_that_it_reads` use `common::app_with(quick_renew())` (renew 1 s, expire 3 s). The collector keeps its own default `expire`.
   - `rehash_tests.rs`: `a_collector_round_during_the_copy_frees_nothing_that_the_run_reads` uses the same short tuning (back to about 5 s).
   - `follow_tests.rs`: `a_lost_hold_reads_as_io_not_corrupt` relied on `renew = 3600 s` to stop the renewals. A hold now renews at most each `expire / 3`, so the follower gets `expire = 3600 s` (it renews every 5 minutes, outside the test) and the collector of the test keeps `EXPIRE = 1 s`. No bound was raised, and the collector was not changed.
4. **[Rule 1 - lint] Type alias** `HeldReadOnlyStore` (clippy `type_complexity`), commit 1c55211b.
5. The two-host tests use a second `App` with its own local folder and other host ids (and, for the collector, a bare store handle with no lease home) instead of `HostIds` on a raw engine store. The collector of the mount test is `open::collector_store(host2)`.
6. `docs/user/limits.md` had no "writes nothing" sentence; I added one sentence about the hold lease anyway. `docs/design/store-format.md` had no place that states the renewal period; I added a paragraph after "Both write nothing to the store but the hold." Both docs texts went through the `af:plain` skill.
7. `follow.rs` is in the plan's file list but needed no change (`start_views` is in `lease.rs`).
8. Not changed (outside the plan list): the comment of `crates/slicefs-cli/tests/collector_tests.rs:283` still says "a reader that holds nothing that the collector respects (a read-only mount ...)". `docs/design/storage-many-writers.md:272` says a hold and a follow view renew "only one time in each `renew`" (see open question 3).

## Self-check results

- `cargo test -p slicefs --lib`: 478 passed (after the Task 2 changes; the 9 ro_compat tests were re-run after the last change).
- Full run of `-p slicefs-cli -p storage-engine -p slicefs` (before the three test-time fixes of deviation 3): 91 test binaries, all `ok`. Re-runs after the fixes: `scrub_report_tests` 15 passed in 13.6 s, `rehash_tests` 46 passed in 105 s, `follow_tests` 16 passed, `lease_tests` 17 passed (3 runs).
- `ro_compat_flag_allows_read_commands` (store_header_tests) passes unchanged: the tree after `stats` and `scrub` is the same, so the hold record and its lock file are removed.
- The pending-write-log refusal after a hold was taken leaves no record: `ro_compat_refuses_a_pending_write_log` compares the tree and passes (the drop of the front releases the hold).
- Acceptance greps: `takes no hold` count is 0 in `open.rs`, `mount.rs`, `header.rs`, `store-format.md`; "lease records only" is in `header.rs` (3).
- A flake seen once: `a_remount_after_a_kill_needs_no_machine_id` (lease_tests) missed its `< 2 s` bound in one full run under load average 10-13; 6 later runs passed. Issue #410. Not related to holds.

## Open questions for the owner

1. **RESOLVED by option B (owner order, commit e4d26990).** The wait was `Collector::expire` (`crates/storage-engine/src/collect.rs`, step 2): it looped over every lease, readers too, until each record changed or `look` ended it. It served only to end dead leases (liveness); no safety argument needs it, because step 4 and step 8 read every lease record that is there, holds included, and "A hold of a reader that points to a commit that is gone stops nothing". It was also the only place that could end a hold with no same-kernel proof, because the observation map was made new in each `collect` call. New rule: step 2 waits only for writer leases (as before). A hold is looked at once, never waited for. A dead hold is ended when this process saw its record unchanged for `expire` over several rounds, or at once with the same-kernel proof. The observation is in memory only: `Store::holds` (type `HoldWatch`, shared by the clones of one `Store` value), on the clock of the process, pruned for holds that are gone. No persisted field, no store format change. A single `slicefs gc` sees a hold for the first time and does not end it; `gc --for` and the mount collector thread keep what they saw. The docs say so (`store-format.md`, `storage-many-writers.md` Collect and the row 2 paragraph).
2. **`slicefs gc` and the collector thread beside a live hold** no longer wait (resolved by the same change).
3. `docs/design/storage-many-writers.md:272`: fixed in e4d26990 (holds renew about every 5 minutes; the row 2 watch looks only at branch writer leases).
4. Phase 49 (OBJ-05) note: OBJ-05 takes no store lock. The read-only mount now holds a lease and still takes `lock_read_mount`; `rehash` still takes the lock and holds nothing. The Phase 49 plan must show how its lock-free design fits this hold, and `refuse_beside_readers` stays host-local.
5. The "Phase 44 mount" `follow` of an `ro_compat` store is still refused (separate feature). Its comment now says so.

## Option B: red evidence and tests reverted

Red (commit ec8a5916, on the code before the fix, virtual clock, `crates/storage-engine/tests/dead_leases.rs`):
- `a_round_does_not_wait_for_a_live_hold`: `round 0 waited for the hold  left: 900s`.
- `a_dead_hold_with_no_proof_ends_after_expire_across_rounds`: `the first round waited  left: 60s`.
- `with_no_lease_home_a_dead_hold_waits_for_expire`, `a_lease_whose_lock_is_held_is_not_ended_at_once`, `a_hold_of_another_boot_waits_for_expire`, `a_proof_of_another_home_is_not_taken`: the first round returned `expired: 1` with the virtual clock at `expire` (500 ms); they now check the end over several rounds. Their meaning is the same.

Tests changed because one round no longer ends a hold: `follow_tests::a_lost_hold_reads_as_io_not_corrupt` (and `..both holds are alive` now uses one collector over two rounds), `gc_clock_tests` (default gc: no wait, hold stays; `--for` of `expire + 10 s` ends it; `poll` 1 min so it is 16 rounds), `storage-engine/tests/review.rs::a_reader_whose_hold_ended` and `conformance::model::check_end` (a virtual `expire` between rounds).

Reverted (only the wait had forced them): the short tuning in `scrub_holds_the_head_that_it_reads`, `stats_holds_the_head_that_it_reads` and `a_collector_round_during_the_copy_frees_nothing_that_the_run_reads` (back to `common::app(None)`; `rehash_tests.rs` is the same as `develop`), `quick_renew` of `scrub_report_tests.rs` (my two ro_compat tests use `common::app(None)` too), and the renew loop and short tuning of the mount two-host test (a plain round; it still asserts `packs == 0`). Kept: the longer `expire` of the follower in `a_lost_hold_reads_as_io_not_corrupt` (it is about the renew period, not the wait).

Check: full run of `-p slicefs-cli -p storage-engine -p slicefs -p chunk-store -p metadata`: 122 test binaries, all ok, no failure; the slowest binary is 103 s (`rehash_tests`, as before Task 4: 99 s); `scrub_report_tests` 15 passed.

## Known stubs

None.

## Threat flags

None new. The new write is the existing reader hold record (T-44-03 test asserts the tree diff is only the record and its lock file; T-44-05 asserts the renew thread runs and that stop restores the tree).

## Self-Check: PASSED

- Commits exist on `feature/44-02-ro-lease`: 515cbf01, 61492a3f, 4cf4833f, 0d099525, dcec3d06, a45ebde1, 1c55211b (checked with `git log`).
- Created files exist: this SUMMARY. PR #409 exists.
