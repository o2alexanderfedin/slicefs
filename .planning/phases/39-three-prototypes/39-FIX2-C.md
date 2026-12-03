# Phase 39, last fix round of prototype C

Start: 2026-12-03 08:39 PST. End: 09:15 PST. Time used: 36 minutes of 120.

## Result

At the small scale in the fault world all 54 rows of C give Pass.
Before this round: 48 Pass, 6 Fail. No row gives Fail or NotRun.

| Lines | Before | After |
|---|---|---|
| Source, no empty and no comment lines, unit tests included (method of `39-FIX-RESULTS.md`) | 4,180 | 4,518 |
| Tests, the same method | 776 | 869 |

## What changed

- **A failed sync leaves a note.** A failed sync loses the unsaved changes of
  every session. Now the session that sees the error tells the others. For
  blobs and refs the note is a change of the ref `lost`. For the log it is a
  `LOST` record in the log.
- **Each sync looks for a note after its Ok.** When there is a new one, the call
  gives Io, or Ambiguous for a commit whose head was swapped. The caller opens
  again. An open that meets a note starts again by itself, 8 times at most.
- **Packs that nobody trusts yet.** A pack that may be lost is "suspect" until
  its objects are copied. A put does not count on it. Each barrier and commit
  tries the copy again. While one is suspect, a GC removes no pack.
- **Wrong reads.** The copy reads a wrong object two more times.
- **Two copies of an object.** The one in a proven pack wins.
- **Damaged packs and GC.** A pack cannot come back while a GC ends.
- **Epochs.** An open does not use an epoch that a pack already has. It takes
  the next one. Two packs with one number give Corrupt.
- **Replay beside a Writer.** It sees that records were dropped and reads again.
  When a commit covers what it already gave, it gives Transient.

## The 28 properties, fault world, small scale

| # | Property | DirtyWindow | AckDurable |
|---|---|---|---|
| 1 | `round_trip_dedup` | Pass | Pass |
| 2 | `root_after_objects` | Pass | Pass |
| 3 | `torn_writes` | Pass | Pass |
| 4 | `fsync_promise` | Pass | Pass |
| 5 | `head_cas_race` | Pass | Pass |
| 6 | `ambiguous_outcome` | Pass | Pass |
| 7 | `epoch_replay` | Pass | Pass |
| 8 | `gc_pin` | Pass | Pass |
| 9 | `gc_parked_writer` | Pass | Pass |
| 10 | `removed_object_reads` | Pass | Pass |
| 11 | `list_pages` | Pass | Pass |
| 12 | `fault_matrix` | Pass | Pass |
| 13 | `bounded_memory` | Pass, small scale only | Pass, small scale only |
| 14 | `batch_equivalence` | Pass | Pass |
| 15 | `sweep_tolerance` | Pass | Pass |
| 16 | `offload_equivalence` | Pass | Pass |
| 17 | `offload_refusal` | Pass | Pass |
| 18 | `fencing` | Pass | Pass |
| 19 | `abandoned_uploads` | does not apply | Pass |
| 20 | `old_writer` | Pass | Pass |
| 21 | `two_openers` | Pass | Pass |
| 22 | `two_hosts` | does not apply | Pass |
| 23 | `killed_process` | Pass | Pass |
| 24 | `failed_sync` | Pass (was Fail) | Pass (was Fail) |
| 25 | `calls_at_once` | Pass | Pass |
| 26 | `damaged_store` | Pass (was Fail), with weakness | Pass (was Fail), with weakness |
| 27 | `stale_reads` | Pass (was Fail) | Pass (was Fail) |
| 28 | `conditional_faults` | Pass | Pass |

Weakness lines that stay: a wrong byte in the ref `head` or `doomed`, or in the
log, stops the open with Corrupt. The rule permits this.

## The findings of the second review

| # | State | Test or reason |
|---|---|---|
| N1 | Fixed | `damaged_store` heals |
| N2 | Fixed, but for one window | `failed_sync` old session, beside a sync, beside an open. Open: the old sync fails, the new one gives Ok, and the note comes after that |
| N3 | Fixed | `failed_sync` beside an open; `an_epoch_of_a_pack_is_not_used_again` |
| N4 | Fixed | `failed_sync` WrongReadThenPut, and a GC, then a wrong read |
| N5 | Fixed | `failed_sync` ErrorInGet; `a_put_does_not_count_on_a_pack_that_was_not_copied` |
| N6 | Fixed | `an_append_with_no_look_is_ambiguous` |
| N7 | Fixed | `opens_with_no_commit_make_no_more_copies` |
| N8 | Fixed | `a_late_list_does_not_stop_the_next_one` |
| N9 | Fixed | `a_reader_finds_what_its_first_list_left_out`. The limit of tries (16) has no test |
| N10 | Fixed in code, no test | A Reader on a directory uses that directory |
| N11 | Fixed | `a_commit_with_a_lost_answer_is_never_corrupt` |
| Barrier change, small risk | Fixed in code, no test | The ref barrier asks for the model of refs. No world has two models |

No finding is refuted. The `replay` Fail of `39-SUITE2.md`, which no finding
names, is fixed too (`stale_reads` replay).

## Owner decision points: what C does

No code was added only for these.

1. **Sync errors of other kinds.** Transient and TimedOut count as "nothing
   changed". Each other error counts as failed.
2. **Damage of data that can be made again.** A wrong block of a local index
   file gives Corrupt until the next open.
3. **`head()` before it is durable.** It can show a head that a crash takes back
   (weakness).
4. **Epoch again after a crash.** It can come again when the old session wrote
   no pack. When it wrote one, it does not.
5. **Scan beside a GC.** A live object never leaves the index, so `scan` should
   give it. No test shows this.
6. **The window in an old call.** Not safe, see N2.
7. **An old session that breaks the new one.** Yes: the new Writer gets Io and
   must open again.

## Costs to know

- With DirtyWindow, each barrier reads the ref `lost` one time. A commit reads
  it two times. On S3 there is no such read.
- Each `fsync` reads the end of the local log.
- An open that made copies publishes that they are durable: one swap and one
  ref sync.
- A miss in a Reader lists the packs.
- A suspect pack that never reads whole is read again at each barrier, and no
  GC frees space while one of its live objects is damaged.
- While a pack is damaged and a GC ends, a miss gives Transient.
- A pack of a much higher epoch (more than 8) needs more than one open.

## Open from before

- 7: a wrong `head` or `doomed` ref stops the open.
- 10: an object that the list of a Writer left out is "not there" before the
  next `gc_begin`.
- 14: the index filter of a Writer, the map of packs, and the ids of one sweep.
- 19 and 20, and the stated limits of `39-FIX-C.md`.
- `bounded_memory` on the tiny S3 server: the review shows that the S3 client
  and the server hold the memory. Not run again.

## Can the tests fail?

I broke 14 rules of the new code, one at a time. In the end 11 made a test red.
Three stay green:

- **The copy reads again.** Each barrier and GC tries the copy again anyway.
- **The proven pack wins.** A GC removes nothing while a pack is suspect anyway.
- **An open starts again after a note.** Without it the open gives Io, which the
  suite permits. So this is only for comfort.

In the first run two more stayed green. One has a new test now, and one test was
too weak and is fixed.

## Gate

| Check | Result |
|---|---|
| `cargo +1.100.0 test -p lab-proto-c --no-fail-fast` | 37 passed, 0 failed |
| `cargo +1.100.0 clippy -p lab-proto-c --all-targets -- -D warnings` | clean |
| `cargo +1.85 fmt -p lab-proto-c --check` | clean |
| `lab-matrix run --place fault --candidate proto-c` | 54 Pass, 0 Fail, 0 NotRun for C |

After the whole test run and the matrix run, one line of a unit test changed for
clippy. Then only the unit tests ran again (11 passed).

No test or rule of the suite was changed. No own test changed its rule: two
calls in unit tests of the log changed, because `replay` takes a way to read
the head now.

## Not run

- Full scale, 1 GiB, any measurement, Docker, a mount, real S3, Linux.
- Properties on a local directory (local-world).
- The eight slow properties with no local space, and `bounded_memory` on S3.
- `abandoned_uploads` on the tiny S3 server gives NotRun. This is not a pass.
- The crash of a real process. Ignored tests.
- The advisor was asked once at the start and did not answer.

What I saw of the others: the Fails of A and B in `39-SUITE2.md`, the file names
of the stub and the names of the crates. No code of them.

`labs/storage-lab/Cargo.lock` is not committed.
