# Phase 39, third fix of prototype C

Two defects are fixed: the open window after a failed sync (N2), and a GC that
freed nothing while one pack did not read.

## Defect 1: a failed sync of another session

### Design

Each Writer has a small mark that the other sessions of the host can read. The
mark has one word for each of blobs, refs and log.

1. Before a sync, the session writes "a sync runs" into its word.
2. The sync runs.
3. The session writes "no sync runs". After a failure it also adds one to a
   count of failed syncs.

After its own Ok, a session reads the marks of the others:

| Word of another session | What this call does |
|---|---|
| More failures than when this session started | Io: open again |
| A sync runs, and the owner is dead | Io: open again |
| A sync runs, and the owner is alive | It waits for that sync |
| Anything else | Ok |

Why this is safe: a sync of another session can harm our bytes only when it
failed before our sync ended. Its "a sync runs" was written before that, so we
see it.

- **The mark.** It is the new `World::marks` of the facade. In the fault world
  it is memory. In a directory and beside S3 it is a file of 24 bytes. The owner
  holds the lock of the file. The system frees this lock when a process is
  killed. So the next reader sees "a sync runs" with a dead owner.
- **No disk sync is added.** A power loss ends all sessions. After it an open
  trusts only what is proven.
- **The old notes are gone.** There is no ref `lost` and no `LOST` frame. So an
  fsync no longer reads the end of the log, and a barrier no longer reads a ref.
- **The open does not wait.** When a sync of another session runs, the open goes
  on as "not sure". Then it proves no pack and drops no log frame. A later
  failure is seen by the first barrier, commit or fsync.
- **The log.** The `End` frame has the number of copies. When a copy is lost and
  the `End` is not, the older records count.

Nobody holds a lock during a sync. A single lock over the sync was not
used: the suite stops an old call in its sync and then opens a new Writer, and
that open must work.

### When a sync hangs

There is no deadlock. A barrier or an fsync of another session gives Transient
after 10 seconds, and that session can go on. A commit gives Transient before
its swap and Ambiguous after it. An open does not wait.

### What an Ok costs now

A sync writes 8 bytes two times and reads the marks of the host. In a directory
that is one directory list, and one small file for each session. Not measured.

## Defect 2: GC beside a pack that does not read

A GC now keeps only these packs because of a suspect pack with a live object
that does not read:

1. That pack.
2. A pack with an older copy of such an object. The GC reads the tables of the
   packs that it wants to remove, one table at a time.
3. A pack whose table does not read. Nobody knows what is in it.

All other dead packs go. When no live object is in a suspect pack, nothing is
kept for it. A get of the object that does not read gives Corrupt.

## Red on the old code

The marks were added first, with no use. On that code these tests were red:

| Test | What was lost or wrong |
|---|---|
| `an_old_fsync_fails` (log script, both crash models) | the record of the new Writer |
| `an_old_blob_sync_fails` (blob script) | 6 of 12 committed objects |
| `an_old_ref_sync_fails` | the committed head: 1, not 3 |
| `an_old_fsync_fails_beside_an_open` | a record that an earlier fsync saved |
| `an_old_blob_sync_fails_beside_an_open` | 6 of 12 committed objects |
| `a_process_that_is_killed_after_a_failed_sync` (a real child process) | fsync gave Ok at once |
| `a_gc_frees_space_beside_a_pack_that_does_not_read` | the dead packs stayed |
| `a_gc_keeps_an_older_copy_of_what_does_not_read` | the dead pack stayed |

In the first five tests the old session stops after its failed sync and before
it can say so. They are written to run again with an old session that dies
there. On the old code they stopped at the first form, so the second form was
not seen red one by one.

The child test shares the marks of a real directory between two processes. The
spaces of each process are fault worlds, because `LocalWorld` gives a directory
to one process at a time.

## Mutations

Each rule was broken one time. All 18 made a test red.

| Broken rule | Red tests |
|---|---|
| M1 a counted failure is ignored | `only_later_failures_count`, `an_old_fsync_fails`, `an_old_blob_sync_fails`, `an_old_ref_sync_fails`, `an_old_blob_sync_fails_beside_an_open` |
| M2 a dead owner is ignored | `a_process_that_is_killed_after_a_failed_sync`, `an_old_fsync_fails`, `an_old_blob_sync_fails` |
| M3 a running sync is ignored | `a_sync_that_hangs` and all six tests of two sessions |
| M4 no mark before the sync | the same seven |
| M5 a sync that is not sure proves packs | `an_old_blob_sync_fails_beside_an_open` |
| M6 a log open that is not sure drops frames | `an_old_fsync_fails_beside_an_open` |
| M7 the `End` has no count | `an_end_with_a_lost_copy_does_not_count` |
| M8 the mark of a failed session goes | `only_later_failures_count` and four of two sessions |
| M9 failures of before the start count | `only_later_failures_count` |
| M10 a later sync of the other holds this one | `a_new_sync_of_the_other_does_not_hold_this_one` |
| M11 an open waits | `a_sync_that_hangs`, `an_old_ref_sync_fails` |
| M12 a wait 100 times longer | `a_sync_that_hangs` |
| G1 older copies are not kept | `a_gc_keeps_an_older_copy_of_what_does_not_read` |
| G2 packs with a bad table go | `a_gc_keeps_a_damaged_pack_that_can_have_an_older_copy` |
| G3 the old rule: nothing goes | `a_gc_frees_space_beside_a_pack_that_does_not_read`, `a_gc_keeps_an_older_copy_of_what_does_not_read` |
| G4 the proven pack does not win at an open | `the_proven_copy_wins_at_an_open` |
| G5 the proven pack does not win when it comes late | `the_proven_copy_wins_when_it_comes_late`, `a_gc_keeps_a_damaged_pack_that_can_have_an_older_copy` |
| G6 the copy does not read again | `the_copy_of_an_open_reads_again` |

M10 and M12 stayed green at first, because the tests were too weak. G6 did not
compile at first. The tests and the change were made right, and all three were
run again. G4 to G6 are the two rules that were only shielded before.

The mutations ran the unit tests, `engine` and `two_sessions`, not the suite.

## Test code that changed

- `tests/small.rs` is gone. Its test `suite_with_small_sizes` is in
  `tests/suite.rs` with the same 52 rows. `bounded_memory` still runs first and
  alone.
- `old_writer`, `two_openers` and `failed_sync` run beside the other properties.

The reason: the suite stops an old session in its sync, and the new session now
must wait for it. That is idle time. No property and no test is weaker. The
conformance crate only passes `marks` through.

## Gate

| Check | Result |
|---|---|
| `cargo +1.100.0 test --workspace --no-fail-fast` | 716 passed, 0 failed, 17 ignored (1,722 s on this machine) |
| `cargo +1.100.0 clippy --workspace --all-targets --locked -- -D warnings` | clean |
| `cargo +1.85 fmt --all --check` | clean |
| `scripts/check-isolation.sh` | 5 PASS |
| `lab-matrix run --place fault --candidate proto-c`, default limit | **49 Pass, 0 Fail, 5 rows of C NotRun: the 300 s were over** |
| The same with `--limit-s 900` | 54 Pass, 0 Fail, 0 NotRun of C (312 s) |
| The same with `--jobs 3`, default limit | 54 Pass, 0 Fail, 0 NotRun of C (149 s) |
| `lab-matrix run --place local-no-sync --candidate proto-c` | 16 Pass, 0 Fail |

The matrix counts the rows of A and B as NotRun when they are not asked for, so
its exit code is 1.

After the whole test run only a comment and one function head changed. Clippy,
fmt, and the unit, `engine` and `two_sessions` tests ran again and passed.

Test time of C here, suite and small sizes: 243 s before (build included),
212 s now in the workspace run.

## Open

- **Time.** One row after the other, C needs more than 300 s in the matrix now.
  Use `--jobs 3` or a higher `--limit-s`. The reason is the wait for an old sync
  that the suite holds (3 to 5 s each time). In `old_writer`, `two_openers` and
  `failed_sync` this is about 170 s.
- **Less cover in one place.** In `failed_sync`, `beside a sync`, some orders do
  not come any more: the new session waits where the suite wants it to go on.
  The new tests in `two_sessions.rs` have this order.
- **Ready copy not used.** When two packs are both not proven, and the newer copy
  does not read, a get gives Corrupt although the older pack has a good copy.
  The GC keeps that pack. Nothing is lost.
- **Syncs inside other calls.** A world can sync inside a call that is no sync,
  such as `delete`. Such a sync has no mark. `LocalWorld` poisons itself after
  one that fails, so there each later sync fails too.
- **A killed process and real disks.** The child test uses fault worlds for the
  bytes. No test makes a real disk sync fail in one process while another one
  uses the same directory.
- **Network file systems.** The lock of a mark file can have no effect there.
- **Not run:** speed, Docker, S3 in Docker, Linux, full scale, mounts.
- The advisor was asked once and did not answer.
