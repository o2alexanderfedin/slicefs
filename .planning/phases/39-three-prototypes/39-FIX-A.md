# Phase 39: fix round of prototype A

No property fails with the default backend. 26 of the 28 properties pass in
every crash model of their rule. Two have one NotRun each. A NotRun is not a
Pass, so the goal "all 28 Pass" is not met.

## Time and size

| What | Value |
|---|---|
| Base | `91b4fdb` |
| Start | 2026-12-03 05:08 PST |
| End | 2026-12-03 06:13 PST, 65 of the 120 minutes |
| Source, with comments | 4030 lines before, 5237 after |
| Source, code only | 3277 lines before, 4271 (75 of them are unit tests) after |
| Tests, code only | 681 lines before, 962 after |

"Code only" leaves out empty lines and lines that are only a comment. The new
tests also use one file of `s3-world` (its tiny server). It is not counted.

## The main changes

1. **One head.** It is a ref with compare and swap. With only a directory it is
   a file under a file lock. It holds the epoch, the commit, the covered
   position of each log, and the number of the Dead file.
2. **Retire, then remove.** A GC first writes the dead places to a Dead file and
   publishes it in the head. Only then it removes bytes. A new writer does not
   use dead places, so a late removal does no harm. Index files never change.
3. **Pins until a commit.** They go to disk above 32768 ids.
4. **Take over.** A new writer renames local log segments, open packs and index
   runs of the old one. A late write by the old name then fails.
5. **Write again.** An open writes open packs and uncovered log records to new
   files and syncs them. So a failed sync before the open loses nothing.
6. **Two hosts.** Each host log has its own covered position. A local index
   copy counts only for the Dead file that it was made with.

## The 28 properties

Fault world, small scale, default backend: local files under DirtyWindow, blobs
under AckDurable.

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
| 13 | `bounded_memory` | Pass (small scale) | Pass (small scale) |
| 14 | `batch_equivalence` | Pass | Pass |
| 15 | `sweep_tolerance` | **NotRun** | Pass |
| 16 | `offload_equivalence` | Pass | Pass |
| 17 | `offload_refusal` | Pass | Pass |
| 18 | `fencing` | Pass | Pass |
| 19 | `abandoned_uploads` | not in its rule | Pass |
| 20 | `old_writer` | Pass | Pass |
| 21 | `two_openers` | Pass | Pass |
| 22 | `two_hosts` | not in its rule | Pass |
| 23 | `killed_process` | Pass | Pass |
| 24 | `failed_sync` | Pass | **NotRun** |
| 25 | `calls_at_once` | Pass | Pass |
| 26 | `damaged_store` | Pass | Pass |
| 27 | `stale_reads` | Pass | Pass |
| 28 | `conditional_faults` | Pass | Pass |

- 15, DirtyWindow: the world can make only blob lists wrong. Local files have
  no blob list.
- 24, AckDurable: one case of many did not run, "Barrier beside Barrier". The
  barrier makes no sync on blobs that are durable at once, so no sync of it can
  fail. All other cases pass.

I did not add a blob list or a useless sync only to get a Pass.

### Other places

| Place | Result |
|---|---|
| Real directory, world with spaces | all 15 of its small properties Pass, with no real sync |
| Real directory, world with no spaces | 10 Pass, 5 NotRun: nothing can stop a call there |
| S3 requests to a tiny server in the process, no local space | 15 of 15 Pass, and the store opens on a second host. 3 of them (`old_writer`, `two_openers`, `gc_parked_writer`) are ignored in the gate because they are long; I ran them by hand |
| Local files, AckDurable | Fail: `old_writer`, `two_openers`, `two_hosts`. Two hosts cannot share one local disk |
| Blobs, DirtyWindow | Fail: `failed_sync`. Blobs are not written again after a failed sync. S3 has no such sync |

The default never picks the last two.

## Review findings

| Finding | State | Test |
|---|---|---|
| A1 old GC deletes needed packs | fixed | `old_writer` GcFinish, WholeGc |
| A2 a root number comes twice | fixed | `old_writer` Commit, `two_openers` |
| A3 Idx file with no pack | fixed | `old_writer` Barrier, Commit, CommitLost |
| A4 old local manifest | fixed | `two_hosts` stale local space, `a_manifest_from_before_many_gcs_is_not_trusted` |
| A5 two fsyncs at once | fixed | `calls_at_once`, `failed_sync` two threads |
| A6 reopen after a failed sync | fixed | `failed_sync` new session |
| A7 late log record | fixed | `old_writer` Append |
| A8 old log over a newer head | fixed | `two_hosts` log moves |
| A9 put that ends inside `gc_begin` | fixed | `gc_parked_writer` WriteThenGc |
| A10 RAM grows with packs | part, see below | `many_idx_files_become_a_few_runs` |
| A11 "nothing changed" too early | fixed for the head | `a_request_that_can_still_arrive_is_ambiguous` |
| A12 409 and a lost upload | fixed | `a_409_at_the_end_of_an_upload_is_no_lost_race`, `an_upload_that_is_gone_starts_again` |
| P1 to P4 GC test was too weak | suite, closed to me; the bugs of A behind it are fixed (A9, A1) | `gc_parked_writer`, `old_writer` |
| F1 to F5 fault test was too weak | suite, closed to me; the bugs of A behind it are fixed (A6, A12) | `fault_matrix`, `failed_sync`, `conditional_faults` |

No finding is refuted.

A last check near the end found one more loss of the A4 kind in my new
code. No property showed it: the number of the Dead file could become empty
again, and then a very old local manifest looked right. I wrote the failing
test first (see A4). Now the head has a GC number that never comes again.

My test of A12 found one more bug: an upload that was gone while a part was
sent never started again. It is fixed.

A10: an open now merges at most 64 index files at once, and the manifest lists
only packs that exist. Open: the pack numbers stay in RAM (about 16 bytes each,
by estimate), and a GC still copies all half-dead packs before it removes the
first one.

## Open points

1. A GC needs free space for all its copies (A10).
2. After an open with a wrong list, `get` can say "does not exist" for a
   committed object until the next `gc_begin`. The property permits this.
3. Each put and each log append reads the head once. On S3 that is one request.
4. A wrong byte in the middle of a local pack that was never sealed looks like a
   cut end. An open then drops the records after it. The log has the same limit.
5. An open copies all uncovered log records and all open packs. It takes time
   and disk space in proportion to them.
6. On a real directory, a log write that meets a takeover can give Ambiguous.
7. The calls of `FileStore` still carry no epoch (R4 is "part").
8. `Location::Memory` with no local space still gives Unsupported.

## Deviations

1. The head is a ref of the world when the world has refs. So with the default
   on local files, design A is not only files any more.
2. `rename` is on the `FileStore` trait, and the namespace `Root` became `Dead`.
3. Three new dev-dependencies: `lab-local-world`, `lab-s3-world` and `tempfile`.
   So `Cargo.lock` changed. It is not committed, as ordered.
4. One test file includes `mini.rs` of `s3-world`.
5. Not every fix had its own failing test first: the suite had most cases. The
   tests for A10, A11 and A12 came after the main change.
6. The main change is one large commit, not small steps.

## My own tests that changed

- `tests/store.rs` and `tests/gc_retry.rs`: a commit before the GC, because a put
  is now pinned until a commit. `gc_retry` also has faults of the refs. One
  list of remote names has `dead` in place of `root`.
- `tests/properties.rs`: 9 new names. `ambiguous_outcome` must pass on local
  files now, and `torn_writes` on blobs under DirtyWindow. The NotRun and Fail
  results above are the new expected ones.
- `tests/local_fs.rs`: a second world with spaces, and 4 new names. The 5
  properties that stop a call are NotRun on the world with no spaces.

## Rules that I think are wrong

- `failed_sync`: a pair of calls that makes no sync should be skipped, as
  `old_writer` skips a call that cannot lose its answer.
- `sweep_tolerance`: "both" crash models needs a design with a blob list. A
  design of local files can never pass it under DirtyWindow.

## Not run

Full scale, the 1 GiB test, Docker, mounts, measurements, a real S3 server,
real power loss, the local world with real syncs, Linux, product tests, and the
tests of the whole workspace.

## Gates

All on the last code, commit `a6be2df`.

| Gate | Result |
|---|---|
| `cargo +1.100.0 test -p lab-proto-a --no-fail-fast` | 145 passed, 0 failed, 4 ignored |
| `cargo +1.100.0 clippy -p lab-proto-a --all-targets -- -D warnings` | clean |
| rustfmt of toolchain 1.85 | clean |
| each property alone | as in the table |
| `old_writer`, `two_openers`, `failed_sync`, `calls_at_once`, `gc_parked_writer` alone, a second time | the same results |

A green test run does not mean 28 Pass: some tests expect NotRun or Fail, as
the tables above say.
