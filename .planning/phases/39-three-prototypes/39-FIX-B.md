# Phase 39: fix round of prototype B

All 28 properties pass in the fault world, at the small scale, under each crash
model that the rule of the property names.

- Start: 2026-12-03 05:08 PST. End: 05:58 PST. 50 minutes of 120.
- Lines of `src/`, the same count as in the first summary:

| | Before | After |
|---|---|---|
| All | 3,443 | 4,388 |
| Without unit tests | 3,273 | 4,142 |
| Code (no comments, no empty lines) | 2,619 | 3,310 |
| `tests/` | 727 | 1,289 |

## What changed in the design

- **Log.** Each log has a name, and each record holds it. The head has one
  position per log. A Writer that opens adds a fence. A late record of an older
  writer after the fence never counts. The Writer also writes the records that
  no head covers again and syncs them.
- **Packs.** The head says for each epoch which packs are synced. A pack with no
  known sync can be read, but a put does not hit it. A GC writes its live
  objects again.
- **Damage.** A damaged pack is set aside. While it is there, "not found" gives
  Corrupt. Only a cut pack that no commit covers is removed at an open, and its
  name is in the durable head first.
- **Pins.** A put or a stream pins what it used, until a commit that started
  after it gave Ok.
- **Syncs.** Each sync, change of the head and removal checks for an earlier
  failed sync, under the lock that the failed call held.
- **Conditions.** After 409, 412 or a lost answer the code reads again. It tries
  4 times at most.
- **Sync calls.** B now calls `sync` in an `AckDurable` space too. Before, it
  skipped it, and `failed_sync` was then NotRun. On S3 this sends no request.

## The 28 properties

Fault world, `Scale::Small`, default sizes, both device mocks.

| # | Property | DirtyWindow | AckDurable |
|---|---|---|---|
| 1 | `round_trip_dedup` | Pass | Pass |
| 2 | `root_after_objects` | Pass | Pass |
| 3 | `torn_writes` | Pass | Pass |
| 4 | `fsync_promise` | Pass | Pass |
| 5 | `head_cas_race` | Pass | Pass |
| 6 | `ambiguous_outcome` | Pass | Pass |
| 7 | `epoch_replay` | Pass | Pass |
| 8 | `gc_pin` | Pass (was Fail) | Pass (was Fail) |
| 9 | `gc_parked_writer` | Pass (was Fail) | Pass (was Fail) |
| 10 | `removed_object_reads` | Pass | Pass |
| 11 | `list_pages` | Pass | Pass |
| 12 | `fault_matrix` | Pass (was Fail) | Pass (was Fail) |
| 13 | `bounded_memory` (small twin of G2) | Pass | Pass |
| 14 | `batch_equivalence` | Pass | Pass |
| 15 | `sweep_tolerance` | Pass (was Fail) | Pass (was Fail) |
| 16 | `offload_equivalence` | Pass | Pass |
| 17 | `offload_refusal` | Pass | Pass |
| 18 | `fencing` | Pass | Pass |
| 19 | `abandoned_uploads` | not in its rule | Pass |
| 20 | `old_writer` | Pass (was Fail) | Pass (was Fail) |
| 21 | `two_openers` | Pass (was Fail) | Pass (was Fail) |
| 22 | `two_hosts` | not in its rule | Pass (was Fail) |
| 23 | `killed_process` | Pass | Pass |
| 24 | `failed_sync` | Pass (was Fail) | Pass (was Fail) |
| 25 | `calls_at_once` | Pass | Pass |
| 26 | `damaged_store` | Pass (was Fail) | Pass (was Fail) |
| 27 | `stale_reads` | Pass (was Fail) | Pass (was Fail) |
| 28 | `conditional_faults` | Pass (was Fail) | Pass (was Fail) |

- One WEAKNESS is left: a wrong byte in the head stops each open with Corrupt.
- The tiny sizes: `whole_suite_with_tiny_sizes` passes. It has no
  `bounded_memory` and no `gc_parked_writer`.
- The in-process S3 server of `lab-s3-world`, with no local space: 16 of the 18
  S3 properties passed one time (before three small test changes; the code of
  `src/` was the same but for unit tests). `abandoned_uploads` is NotRun there:
  only a fault leaves an upload behind. `bounded_memory` was not run there.
  Four properties are in the gate (`tests/s3.rs`). This is no real S3 server.

## The findings

| # | State | Test |
|---|---|---|
| B1 GC deletes a new stream pack | fixed: pack and objects become known in one step | the window cannot be stopped; `everything_at_one_time_loses_no_live_object` now reads its streams back. No test shows the old bug for certain |
| B2 failed sync beside running calls | fixed | `failed_sync` |
| B3 log position of another host | fixed | `two_hosts` |
| B4 old writer on another host appends | fixed, with one window that the rules permit | `two_hosts`, `old_writer` |
| B5 two opens at once | fixed. An open that a newer one overtook gives CasConflict | `two_openers`, `an_open_that_a_newer_one_overtook_gives_a_conflict`, `only_files_of_lower_epochs_are_old` |
| B5, log file lock on S3 | open: the lock is in the S3 world, which is closed | none |
| B6 late pack with no sync | fixed | `a_hit_on_a_late_pack_is_durable_after_the_commit`, `a_late_pack_of_an_older_epoch_gives_no_hit_to_the_session_after` |
| B7 shorter pack is deleted | fixed | `damaged_store` |
| W1 one file stops every open | mostly fixed: packs stop no open and no GC, a short Transient is tried again, a damaged head or log is found before the epoch is taken. Open: a wrong head or log record still stops each open. A failure after the epoch is taken still fences the live writer | `a_damaged_pack_stops_nothing`, `a_short_fault_does_not_stop_the_open`, `an_open_that_fails_early_leaves_the_writer_alone` |
| W2 late log record | fixed | `old_writer`, `copies_count_only_with_their_head_and_late_records_never` |
| W3 head after Ambiguous | fixed when the sync can be tried again. After a sync that failed with Io, `head()` can still show a head that a crash takes back | `the_head_that_is_seen_after_ambiguous_survives_a_crash` |
| W4 old writer: false Corrupt | fixed: CasConflict | `stale_reads`, `old_writer` |
| W5 409 | fixed | `conditional_faults` |
| W6 failed sync, then a new session | fixed | `failed_sync` |
| W7 rests until the next open | fixed for uploads. Open: a pack whose `complete` had no answer and that lands later stays until the next Writer | `a_gc_drops_the_uploads_that_stayed` |
| W8 `gc_feed` again | fixed | `a_gc_feed_can_be_made_again` |
| S1, S2 | open: they need a real S3 server | none |
| S3 dedup hit on a damaged copy | open: owner decision | none |

None was refuted. Two more bugs came up and are fixed:

- A put that got AlreadyExists (412) counted as stored with no look at the blob.
  `conditional_faults` shows it.
- A commit whose answer was lost could say CasConflict although its head was
  published. `old_writer` CommitLost shows it.

## The other rules of the brief

- No local space: `a_store_opens_with_no_local_space`, `tests/s3.rs`. With no
  directory either, the scratch files go to a temporary directory.
- An open never gives Ambiguous: it gives the kind of the failed sync, or
  Transient for a lost answer.
- Memory: the pins have a limit in RAM and then go to scratch. The head grows by
  12 bytes for each of 256 epochs and by 32 bytes for each log name.

## Broken on purpose

21 changes were made to the new code, one at a time. For 16 a test failed. For 5
no test failed, so new tests came, and now each of the 21 is found. One more (a
lost answer that becomes a conflict) had a wrong search text and was not made.
`old_writer` failed on that code before the fix.

## New costs and limits

- An open of a Writer writes the uncovered log records again. With no space left
  for them, it gives NoSpace.
- `log_append` reads the head once. On S3 that is one request.
- A Writer that looks for an object that is not there reads the head once.
- After a crash, packs that were synced but not committed are written again when
  they are put again.
- A log that a crash empties gets a new name. Its old entry stays in the head.
- The answer "does not exist" costs a read of each damaged pack table while a
  damaged pack is there.

## Rules that can be wrong or that need an owner

- `failed_sync` AckDurable is NotRun for a design that skips a sync that does
  nothing. The skip is right, and the rule cannot see that.
- "No space, no open": the facade does not say if an open may need space.
- An append that runs when another host opens may give Ok. The record then
  counts only on its own host, over a newer head. The rule permits it.
- `tests/s3.rs` uses the server file of `lab-s3-world` by its path, read only.
  It adds `lab-s3-world` to the dev-dependencies. `Cargo.lock` changed and is not
  committed.

## Gates

| Gate, on the last code commit | Result |
|---|---|
| `cargo +1.100.0 test -p lab-proto-b --no-fail-fast` | rc 0, 36 passed, 0 failed, 4 ignored |
| `cargo +1.100.0 clippy -p lab-proto-b --all-targets -- -D warnings` | clean |
| `cargo +1.85 fmt -p lab-proto-b --check` | clean |
| The two ignored tests of `tests/tiny.rs`, by hand | 2 passed (485 s) |

## Not run

- Full scale of any property, the 1 GiB test, any measurement: NOT RUN.
- A real S3 server, Docker, Linux: NOT RUN.
- A local file system (`lab-local-world`): NOT RUN.
- `all_properties_on_a_tiny_server` (ignored, 6 minutes) on the last commit: NOT
  RUN. Its properties ran before, see above.
- The other crates of the lab: NOT RUN, none changed.
- The advisor was asked once and timed out.
