# Phase 39: last fix round of prototype B

All 54 rows pass in the fault world (small scale). Before this round: 46 Pass,
8 Fail.

- Start: 2026-12-03 08:39 PST. End: 09:02 PST. 23 minutes of 120.
- Lines of `src/` with no empty and no comment lines, unit tests included (the
  method of `39-FIX-RESULTS.md`): 3,548 before, 3,908 after.

## What changed

- **Marks (N1).** The head names the exact packs that are synced, not one number
  per epoch. A commit also marks the packs of earlier sessions. Each log record
  says what the last barrier before it saved. So a shorter pack that a head or a
  log record counts on gives Corrupt, and no open drops it.
- **GC (N2).** A pack name gets into the list of removals only after the head
  that names it is durable.
- **Readers (N3, N4).** The head counts the GC steps that take packs away. A
  Reader loads until this count is the same before and after. It says "does not
  exist" only for the newest head. When a pack is gone, it loads all packs again.
- **Replay.** It reads the head again at its end. When the covered position
  changed, it gives Transient.
- **Failed sync of an old session.** It leaves a note that other sessions see: a
  ref for blobs and refs, a record for the log. Each sync looks for a new note
  before it counts. An open that finds one starts again. A session that finds
  one gives Io (Ambiguous for a commit whose new head can be seen), and the
  caller opens again.
- **Failed sync, then a commit (N5).** A barrier or a commit first writes the
  objects of packs with no known sync again.

## The 28 properties

Run of the matrix on the last code commit, one process for each row.

| # | Property | DirtyWindow | AckDurable |
|---|---|---|---|
| 1 | `round_trip_dedup` | Pass | Pass |
| 2 | `root_after_objects` | Pass | Pass |
| 3 | `torn_writes` | Pass | Pass |
| 4 | `fsync_promise` | Pass | Pass |
| 5 | `head_cas_race` | Pass | Pass |
| 6 | `ambiguous_outcome` | Pass (one WEAKNESS) | Pass |
| 7 | `epoch_replay` | Pass | Pass |
| 8 | `gc_pin` | Pass | Pass |
| 9 | `gc_parked_writer` | Pass | Pass |
| 10 | `removed_object_reads` | Pass | Pass |
| 11 | `list_pages` | Pass | Pass |
| 12 | `fault_matrix` | Pass | Pass |
| 13 | `bounded_memory` (small twin of G2) | Pass | Pass |
| 14 | `batch_equivalence` | Pass | Pass |
| 15 | `sweep_tolerance` | Pass | Pass |
| 16 | `offload_equivalence` | Pass | Pass |
| 17 | `offload_refusal` | Pass | Pass |
| 18 | `fencing` | Pass | Pass |
| 19 | `abandoned_uploads` | not in its rule | Pass |
| 20 | `old_writer` | Pass | Pass |
| 21 | `two_openers` | Pass | Pass |
| 22 | `two_hosts` | not in its rule | Pass |
| 23 | `killed_process` | Pass | Pass |
| 24 | `failed_sync` | Pass (was Fail) | Pass (was Fail) |
| 25 | `calls_at_once` | Pass (was Fail) | Pass (was Fail) |
| 26 | `damaged_store` | Pass (was Fail) | Pass (was Fail) |
| 27 | `stale_reads` | Pass (was Fail) | Pass (was Fail) |
| 28 | `conditional_faults` | Pass | Pass |

WEAKNESS lines. Only properties 6, 20, 24, 26 and 27 were looked at for them:

- A wrong head or log record stops an open. One wrong read of the head or the
  log does it too.
- A failed sync of an old session stops the new one.
- A head that was seen after Ambiguous can be gone after a crash (DirtyWindow).

## Findings of the second review

"Read" means that no test shows the old bug.

| # | State | Test |
|---|---|---|
| N1 | fixed for all 3 cases, and for a log record with no commit. One limit is below | `damaged_store`, `a_pack_that_a_barrier_saved_is_never_dropped`, `a_mark_holds_for_its_own_epoch_only` |
| N2 | fixed | `calls_at_once` |
| N3 | fixed | `stale_reads` stream |
| N4 | fixed | `stale_reads` open reads first, in head |
| N5 | fixed | `failed_sync` ReadAndCommit, `a_commit_saves_what_a_failed_sync_lost` |
| N6 | **open**: it is owner point 3, so no code was added | `ambiguous_outcome` WEAKNESS |
| N7 pack file gone | **open**: it needs a list of all packs | none |
| N8 TimedOut | fixed | `a_timeout_at_a_removal_does_not_stop_the_open` |
| N9 `scan` of an old writer | fixed: CasConflict | `a_scan_of_an_old_writer_gives_a_conflict` |
| N10 heal beside a GC | fixed, read | none |
| N11 the good copy goes first | fixed, read | none |
| N12 floor of 256 epochs | fixed: older packs are written again | unit test of the marks |
| N13 false CasConflict | fixed, read. Only when the published head did not change | none |
| N14 pins | fixed: the runs of pins are merged | `a_set_with_runs_has_what_was_added` |
| N15 `note_blob` | fixed, read | none |
| N16 `head()` beside a commit | **open**: the same as owner point 3 | none |

None was refuted. Two problems that only `39-SUITE2.md` names are fixed too: the
replay of a Reader, and a failed sync of an old session (`failed_sync`,
`a_note_of_a_failed_sync_stops_the_other_session`).

Known findings of the first review that stay open: a wrong head or log record
stops each open. A failure after the epoch is taken still fences the live
writer. The log lock on S3. S1, S2 and S3. A late pack with a lost answer stays
until the next Writer.

`39-FIX-B.md` is wrong in two places since commit 1968876. B makes no `sync` in
an AckDurable space, and the rule of `failed_sync` is not open any more.

## Owner points: what B does today

1. Other errors of a sync: only Io counts as failed.
2. Damage of data that can be made again: the index is made from the packs at
   each open. A wrong page of a scratch file gives Corrupt to that session.
3. Head after Ambiguous: `head()` can show a head that a crash takes back.
4. Epoch: one epoch can come again after a crash. No such line came in the rows
   above.
5. `scan` beside a GC: no promise for its content.
6. Window in an old call: not closed. The note comes after the failed sync.
7. An old session that breaks the new one: yes, with Io. The next open is good.

## New costs and limits

- The first barrier or commit after a crash writes all objects again that no
  mark covers. Its time and its space grow with them.
- With a write window, each barrier and each change of the head reads one more
  small ref. On S3 it does not.
- A `get` of a Reader that finds nothing, and each `scan` page of a Writer, read
  the head once.
- A Reader that lost a pack to a GC reads the tables of all packs again. When
  the store changes 8 times beside a load, it gives Transient.
- A log record is 8 bytes longer. The store format changed.
- After a barrier with no commit and no log record after it, a pack that got
  shorter cannot be told from a torn one. It is dropped. No head and no log
  record names its objects.

## Gates

| Gate | Result |
|---|---|
| Matrix, fault world, B, last code commit | 54 Pass, 0 Fail, 0 NotRun |
| `cargo +1.100.0 test -p lab-proto-b --no-fail-fast`, commit 8e71be4 | rc 0, 41 passed, 0 failed, 4 ignored |
| The same without `tests/suite.rs` and `tests/full.rs`, last code commit | rc 0, 40 passed, 0 failed, 3 ignored |
| clippy `-D warnings`, all targets, last code commit | clean |
| `cargo +1.85 fmt` | applied |

One own test changed: `a_hit_on_a_late_pack_is_durable_after_the_commit`. The
session there now stops with Io. So the test opens again, and then it checks the
same objects after the crash.

## Not run

- Full scale, the 1 GiB test, any measurement, the four ignored tests.
- A real S3 server, Docker, Linux, a local file system, a mount.
- The tests of the other crates. `tests/matrix.rs` of the matrix was not run.
- No bug was put in on purpose to see if the new tests find it.
- The advisor was asked once and timed out.
