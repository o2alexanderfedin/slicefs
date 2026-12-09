# The suite after the second review

The suite still has 28 properties. Five of them have new cases. The good stub
passes all of them.

15 of the 18 blocker and high findings give a Fail on their prototype. The other
three are below "Owner decision": A N5, A N7 and B N6.

Run on A, B and C: fault world, small scale, matrix runner, one process for each
row. No prototype was changed.

| Prototype | Pass | Fail | NotRun |
|---|---|---|---|
| A | 47 | 6 | 1 |
| B | 46 | 8 | 0 |
| C | 48 | 6 | 0 |

D is DirtyWindow, A is AckDurable.

## Finding, case, broken stub, seen

Each case name is the text in brackets of a Fail. Cases with no property name
are in the property of the line above.

### Review A

| Finding | Case | Broken stub | Seen on |
|---|---|---|---|
| N1 wrong byte in an open pack or log | `damaged_store` after Ended, after Crashed; records | CutIsMissing; BadRecordEndsLog | A (D; records in both) |
| N2 GC after the repair of an Idx file | `damaged_store` then a GC, new host | GcDropsDamaged | A (A) |
| N3 lost Idx name, then a GC that stops | `failed_sync` a GC that is killed | CopyWins | A (D) |
| N4 failed sync of an old session | `failed_sync` old session (4 calls), beside a sync | ForgetsOtherSyncs | A (D), and B and C |
| N5 sync errors of other kinds | none, see "Owner decision" | | not testable |
| N6 `replay` of a Reader | `stale_reads` replay, commits false and true | ReplayKeepsCover | A (both), and B and C |
| N7 wrong byte in a local index copy | `damaged_store` then a GC: WEAKNESS line only | none needed | A (A), weakness |

### Review B

| Finding | Case | Broken stub | Seen on |
|---|---|---|---|
| N1 case 1, a running stream | `damaged_store` after InStream | CutIsMissing | B (both) |
| N1 case 2, a stream with an error | after AfterStreamError | CutIsMissing | B (both) |
| N1 case 3, barrier, then the next session commits | after AfterBarrier | CutIsMissing | B (both) |
| N2 two GCs and a newer writer | `calls_at_once` two GCs and a new writer | OldGcGoesOn | B (both) |
| N3 stream and GC | `stale_reads` stream, ends late false | StreamOwnsObjects | B (both) |
| N4 Reader that loads beside a GC | open, reads first; in head | ReaderKnowsPlaces; ReaderIsStale | B (both) |
| N5 failed sync, read, commit | `failed_sync` later session, ReadAndCommit | TrustsLostBytes | B (D) |
| N6 `head()` after a lost answer | `ambiguous_outcome`: WEAKNESS line; a Fail only if a GC for the seen head loses an object | GcTrustsHead | weakness on A, B and C (D) |

### Review C

| Finding | Case | Broken stub | Seen on |
|---|---|---|---|
| N1 damage that heals in a GC | `damaged_store` heals | GcDropsDamaged | C (both) |
| N2 failed sync of an old session, log | `failed_sync` old session, its Fsync fails | ForgetsOtherSyncs | C (both), and B |
| N2, blobs | beside a sync, Commit fails | ForgetsOtherSyncs | C (D), and A and B |
| N3 one epoch twice | beside an open, Commit and Gc fail | EpochNamesList | C (D): "committed by the last writer" |
| N4a wrong read at open, then a put | later session, WrongReadThenPut | WrongReadIsSkipped | C (D) |
| N4b GC, wrong read, GC | a GC, then a wrong read | CopyWins | C (D) |
| N5 trusted before the copy | later session, ErrorInGet | TrustsLostBytes | C (D) |

Cases that no finding asked for: `stale_reads` scan and `failed_sync`
WrongReadThenGc (broken stubs ReaderKnowsPlaces and WrongReadIsKept).

New problems that the reviews did not name: a later open that syncs beside the
failing call loses a record or a commit on A and B too, and `replay` of a Reader
loses records on B and C.

## How it works

- A view of a view stops two threads, or one thread twice (`src/gate.rs`).
- In the old session cases the failing call ends before the new writer ends its
  own sync. So a design that leaves a note can pass. The small window inside the
  old call is not asked for, because no note can come in time there.
- "The system writes back" in the killed GC case is a sync by somebody else. It
  does not save what a failed sync lost.

## Changes of the good stub

The stub had four bugs. The stub was changed, not the rule.

- A failed sync of an old session was seen only at the next open. Now each sync
  looks for a note after it ended, and an open starts again when a note came.
- An open cut the log before its own head was durable. Same change.
- After a failed sync, and after a GC of an older session, bytes that were read
  once were written back with no check.
- `replay` of a Reader lost records when a Writer opened beside it.

## Broken stubs

There are 94 tests in `tests/bugs.rs` (75 before), with 10 new bugs.

199 of the 200 cases fail on at least one broken stub (counted from a run with
`LAB_CASES`). The one case with no broken stub is an old one: "new session, Ref
sync failed, then Gc" of `failed_sync`.

## Owner decision

No contract rule covers these. No Fail was made for them. Each line is a
proposed rule.

1. **A N5.** "A sync that gives any error counts as failed." The world defines
   NoSpace and TimedOut as "nothing changed", so the suite cannot test it.
2. **A N7.** "Damage of data that can be made again from good data does not stop
   the reads." Today Corrupt is a right answer.
3. **B N6.** "A head that `head()` showed survives a crash, or `head()` gives an
   error." All three prototypes break it (WEAKNESS).
4. **Epoch (C N3).** "An epoch that a session had an Ok in never comes again."
   Today only the loss that comes from it is a Fail. All three give one epoch
   twice (WEAKNESS).
5. **Scan.** "A `scan` beside a running GC gives each object that is live all the
   time." Today it has a rule only while nothing changes.
6. **The window in an old call.** Must a sync of an old session that fails before
   any note be safe too? It needs a lock or a mark that processes share.
7. **An old session that breaks the new one.** The new writer may answer Io after
   a failed sync of an old one. That is safe, but the caller must open again.

## Not reached, not run

- Nothing at full scale, no 1 GiB test, no S3 server, no Docker, no mount, no
  measurement. The other ignored tests were not run.
- A second GC that stops at more than one removal call.
- `damaged_store` damages one value at a time. A lost value (A, B N7) has no case.
- Warnings of the reviews: not covered, except scan of a Reader (B N9 in part).
- **The limit of about 3 minutes does not hold.** On a busy host the three large
  test files took 330 s: bugs 186, properties 42, whole suite 101. A later run
  of bugs, with more output, took 254 s. Before the change they took 164 s (46,
  30, 88) on a less busy host. Tests that did not change were slower too, so a
  part of the difference is the host. The bug tests are the largest part. A fix
  is to let a bug test run only the cases that it looks at.
- proto-c `tests/small.rs` and `tests/suite.rs` did not end in the time given.
  The matrix rows of C did end.
- Clippy and rustfmt ran for `conformance` and `stub` only.

## Tests that fail now because of this change

- proto-a `tests/properties.rs`: stale_reads, damaged_store and failed_sync at
  auto, local and remote. `tests/local_fs.rs`: spaces::stale_reads.
- proto-b `tests/suite.rs`: whole_suite. `tests/tiny.rs`:
  whole_suite_with_tiny_sizes.
- proto-c `tests/no_local.rs`: fault_world_with_no_local_space, tiny_s3_server
  (both by stale_reads). `suite.rs` and `small.rs` must fail too, see above.
- matrix `tests/matrix.rs`: fault_world, directory_with_no_syncs.

All tests of local-world, world and facade that are not ignored pass. No list of
test names had to change.

## All Fails and NotRuns

Each case has the first bad run. "(and n more)" counts the others.

### Prototype A: 47 Pass, 6 Fail, 1 NotRun

`sweep_tolerance`

- NotRun (D): no list of a GC can have ListSkips

`failed_sync`

- [a GC that is killed] (D): Local sync_dir number 0 failed, killed at call 27 of 35: live, after the crash: object 3 is missing (and 1 more)
- [old session, its Fsync fails] (D): Local sync_dir of the old session, stopped at call 1: lost after the Barrier of the new writer: object 0 is missing (and 1 more)
- [beside an open, Fsync fails] (D/A): Local sync_dir of the old session, stopped at call 1, the new one at call 12 of 49: a record is lost after the fsync of the new writer
- [old session, its Barrier fails] (D): Local sync_dir of the old session, stopped at call 1: lost after the Barrier of the new writer: object 0 is missing (and 1 more)
- [beside a sync, Barrier fails] (D): Local sync_dir of the old session, stopped at call 1, the new one at call 0 of 2: lost after the Barrier of the new writer: object 0 is missing
- [old session, its Commit fails] (D): Local sync_dir of the old session, stopped at call 2: lost after the Barrier of the new writer: object 0 is missing (and 1 more)
- [beside an open, Commit fails] (D): Ref sync of the old session, stopped at call 4, the new one at call 2 of 49: a record of the old session is lost, its fsync gave Ok
- [beside a sync, Commit fails] (D): Local sync_dir of the old session, stopped at call 2, the new one at call 0 of 2: lost after the Barrier of the new writer: object 0 is missing
- [old session, its Gc fails] (D): Local sync_dir of the old session, stopped at call 30: lost after the Barrier of the new writer: object 0 is missing (and 3 more)
- [beside an open, Gc fails] (D/A): Local sync_dir of the old session, stopped at call 43, the new one at call 14 of 49: a record of the old session is lost, its fsync gave Ok
- [beside a sync, Gc fails] (D): Local sync_dir of the old session, stopped at call 30, the new one at call 0 of 2: lost after the Barrier of the new writer: object 0 is missing

`damaged_store`

- [after Ended] (D): stream call 0, Half of Local pack-0000000100000001: Reader: committed object 2 does not exist, with no error (and 3 more)
- [after Crashed] (D): stream call 0, Half of Local pack-0000000100000001: Reader: committed object 2 does not exist, with no error (and 3 more)
- [after InStream] (D): stream call 0, Half of Local pack-0000000100000001: Reader: committed object 2 does not exist, with no error (and 3 more)
- [after AfterStreamError] (D): stream call 1, Half of Local pack-0000000100000001: Reader: committed object 0 does not exist, with no error (and 0 more)
- [records] (D/A): byte 0 of Local segment-0000000100000000 is wrong: Reader: replay gave Ok with 0 of 6 synced records (and 8 more)
- [then a GC, new host] (A): Empty of Blob a/idx/0000000100000001: after its GCs: live object 0 was good and is Corrupt now (and 1 more)

`stale_reads`

- [replay, commits false] (D/A): stopped at call 2 of 6: replay gave Ok with 0 records, 4 were synced
- [replay, commits true] (D/A): stopped at call 1 of 6: replay gave journal: gap: Corrupt

### Prototype B: 46 Pass, 8 Fail, 0 NotRun

`failed_sync`

- [later session, ReadAndCommit] (D): Blob sync number 0 failed, then None: after the crash: lost, read and then committed: object 0 is missing (and 2 more)
- [old session, its Fsync fails] (D/A): Log sync of the old session, stopped at call 0: a record is lost after the fsync of the new writer (and 1 more)
- [beside an open, Fsync fails] (D/A): Log sync of the old session, stopped at call 0, the new one at call 12 of 21: a record of the old session is lost, its fsync gave Ok
- [beside a sync, Fsync fails] (D/A): Log sync of the old session, stopped at call 0, the new one at call 0 of 1: a record is lost after the fsync of the new writer
- [beside a sync, Barrier fails] (D): Blob sync of the old session, stopped at call 2, the new one at call 2 of 3: lost after the Barrier of the new writer: object 0 is missing
- [beside an open, Commit fails] (D): Ref sync of the old session, stopped at call 4, the new one at call 4 of 21: lost after the Barrier of the new writer: object 0 is missing
- [beside a sync, Commit fails] (D): Blob sync of the old session, stopped at call 2, the new one at call 2 of 3: lost after the Barrier of the new writer: object 0 is missing
- [beside an open, Gc fails] (D): Ref sync of the old session, stopped at call 11, the new one at call 20 of 21: a record of the old session is lost, its fsync gave Ok
- [beside a sync, Gc fails] (D): Blob sync of the old session, stopped at call 9, the new one at call 2 of 3: lost after the Barrier of the new writer: object 0 is missing

`calls_at_once`

- [two GCs and a new writer] (D/A): stopped at call 6 of 14, then at ["cas"]: verify: get: Corrupt: a pack is missing (and 0 more)

`damaged_store`

- [after InStream] (D/A): stream call 1, Half of Blob p/0000000100000001: Reader: committed object 0 does not exist, with no error (and 2 more)
- [after AfterStreamError] (D/A): stream call 2, Half of Blob p/0000000100000001: Reader: committed object 0 does not exist, with no error (and 0 more)
- [after AfterBarrier] (D/A): stream call 0, Half of Blob p/0000000100000000: Reader: committed object 0 does not exist, with no error (and 1 more)

`stale_reads`

- [open, reads first] (D/A): stopped at call 3 of 4: the Reader: live object 0 does not exist
- [in head] (D/A): stopped at call 2 of 3: the Reader, of the newer head: live object 0 does not exist
- [replay, commits false] (D/A): stopped at call 1 of 2: replay gave Ok with 1 records, 4 were synced
- [replay, commits true] (D/A): stopped at call 1 of 2: replay gave Ok with 1 records, 4 were synced
- [stream, ends late false] (D/A): after a GC: live object 0 does not exist

### Prototype C: 48 Pass, 6 Fail, 0 NotRun

`failed_sync`

- [later session, WrongReadThenPut] (D): Blob sync number 0 failed, then Some((Blob get_range, 2)): after the crash: lost, put again: object 2 is missing (and 2 more)
- [later session, ErrorInGet] (D): Blob sync number 0 failed, then Some((Blob put, 0)): after the crash: lost, put again: object 3 is missing (and 23 more)
- [a GC, then a wrong read] (D): Blob sync number 0 failed, read number 3 of Blob was wrong: live, after the crash: object 0 is missing (and 0 more)
- [old session, its Fsync fails] (D/A): Log sync of the old session, stopped at call 0: a record is lost after the fsync of the new writer (and 1 more)
- [beside an open, Fsync fails] (D/A): Log sync of the old session, stopped at call 0, the new one at call 8 of 27: a record of the old session is lost, its fsync gave Ok
- [beside a sync, Fsync fails] (D/A): Log sync of the old session, stopped at call 0, the new one at call 0 of 1: a record is lost after the fsync of the new writer
- [beside a sync, Barrier fails] (D): Blob sync of the old session, stopped at call 2, the new one at call 2 of 3: lost after the Barrier of the new writer: object 0 is missing
- [beside an open, Commit fails] (D): Ref sync of the old session, stopped at call 3, the new one at call 2 of 27: a record of the old session is lost, its fsync gave Ok
- [beside a sync, Commit fails] (D): Blob sync of the old session, stopped at call 0, the new one at call 2 of 3: lost after the Barrier of the new writer: object 0 is missing
- [beside an open, Gc fails] (D): Ref sync of the old session, stopped at call 12, the new one at call 4 of 27: committed by the last writer: object 0 is missing
- [beside a sync, Gc fails] (D): Blob sync of the old session, stopped at call 8, the new one at call 2 of 3: lost after the Barrier of the new writer: object 0 is missing

`damaged_store`

- [heals] (D/A): FlipLast, InFinish(1): Blob pack/0000000100000000-1d58: after the GC: live object 0 was good and is Corrupt now (and 1 more)

`stale_reads`

- [replay, commits false] (D/A): stopped at call 3 of 4: replay gave Ok with 1 records, 4 were synced
- [replay, commits true] (D/A): stopped at call 3 of 4: replay gave Ok with 1 records, 4 were synced
