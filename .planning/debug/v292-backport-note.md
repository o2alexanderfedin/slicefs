---
audit_acknowledged:
  milestone: v2.10
  at: 2027-01-02
  status: unknown
---

# v2.9.2 backport of #846, #847, #849

The fix of these three data-loss bugs comes from the branch
`fix/destroy-busy-finalize` (PR #850 into `develop`, commits
`origin/develop..fix/destroy-busy-finalize`, last commit `9bb51b8a`). This
branch (`hotfix/v2.9.2-unmount-data-loss`) puts it on `v2.9.1` (`162ae3da`)
for the patch release v2.9.2. The owner approved v2.9.2 with these fixes only.

## What each bug was

| Issue | Data loss | Since |
|---|---|---|
| #846 | The unmount could not store an open file (a busy store), wrote a line on stderr, and made the final commit. That commit covered the write log, so the bytes of the file were lost. The mount exited with code 0. | v2.3.0 |
| #847 | The replay counted a failed truncate (a busy put of the empty manifest page) as a skipped record, and any read error of an inode as a gone inode. Its commit covered the log, and the record was lost. | v2.9.1 (truncate on a busy store), v2.3.0 (read error) |
| #849 | An unmount or a mount start that left the write log for the next mount gave the lease of the branch back. A writer with another journal folder could take the branch and commit; then the log was set aside and not replayed. | v2.6.0 |

## Names in the test comments

The test comments use the names of the review of the fix (the file
`.planning/debug/destroy-busy-finalize-REVIEW.md` on the fix branch; it is
not on this branch):

- CR-01: with `no-wal`, the unmount must make the final commit of all that is stored.
- WR-01: the same after a failed append of the write log (the log has a hole).
- IN-01: the unmount syncs the write log before the first store of an open file.
- CR-02, WR-03: only a missing inode is a skipped record; a store read error stops the replay.
- WR-02: each replay error names the record, the errno and the inode.
- IN-05: the lease of the branch stays when the write log stays (#849).

## What differs from the fix branch

- `main` has `Tuning::slot_wait` (a fixed 10 s), not the `slot_stall` and
  `mount.stall_limit` of Phase 70, and no `busy_counters`, `HandBack` or
  `patient_wait_tests.rs`. The e2e tests of the busy unmount are new on the
  `ReplayHook` rig of `mount.rs`. A tracked thread frees the held disk at a
  clock time after the first give-up, and it waits in its pass until both
  helpers ended. The integration tests use the same rule. The IN-01
  integration test records the clock time at each sync, not the slot-wait
  count.
- `RecoverOpts` has no `stall_limit` on `main`.
- `filesystem::LEASE_STAYS` is before the doc comment of
  `SliceFsFilesystem`, so that comment stays on the struct.
- The docs are written again for `main` (no text about `mount.stall_limit`).
- No Phase 70 code came to this branch.

## Not ported

- The `.planning` files of the fix branch (the debug session, the review,
  the red log and the mutation log). This note and the two logs below are
  new.
- Open on `develop` too: #848 (no command mounts a branch whose write log
  does not replay) and IN-04 of the review (the abort paths of `destroy`
  can lose the RAM records of a buffered log).

## Evidence

- `v292-backport-red.log`: each new test fails on v2.9.1.
- `v292-backport-mutations.log`: each part of the fix, undone, makes its
  tests fail (20 mutants, 20 killed).
- The new busy rigs (the 6 e2e unmount tests and the busy truncate test of
  `mount.rs`; the 5 destroy and truncate tests of `store_busy_tests.rs`)
  ran 20 times each, one binary at a time, at a host load average of 137 to
  198: 0 failures.
