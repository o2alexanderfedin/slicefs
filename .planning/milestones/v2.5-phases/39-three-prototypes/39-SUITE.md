# The stricter conformance suite

The suite now has 28 properties (19 before). The good stub passes all of them
in the fault world. The stub also passes the 16 properties for a local file
system over the local world (seen at commit 1538b7f; that run is not in the
gate).

The suite was run on the prototypes at commit 1538b7f, small scale, fault
world, both crash models, one process for each property. All 54 runs of each
prototype ended.

| Prototype | Pass | Fail | NotRun |
|---|---|---|---|
| A | 31 | 19 | 4 |
| B | 33 | 21 | 0 |
| C | 30 | 24 | 0 |

The list of all Fails is at the end.

## What is new in the rules

1. **GC (S3-04).** The pin of a put or a stream holds until a commit that
   started after it has given Ok. The facade text of `gc_begin` says this now.
   The old text allowed the loss.
2. **Grace.** A dead object must be gone after three whole GCs. Before, it had
   to be gone after one. S3-04 asks for retire-then-purge, and the old rule did
   not allow that. The bench still wants exact counts after one GC.
3. **Older writer.** The fence holds at each removal and each publish. The
   property stops the old call at each of its space calls.
4. **Two hosts.** They share blobs and refs. Each has its own log and local
   space. No change of a world was needed: `conformance/src/gate.rs` does it.
5. **Failed sync.** A new session with no crash must not count lost bytes as
   saved.
6. **Error kinds.** Ambiguous is right only for a changing call whose sync
   failed or did not end. CasConflict is never right for 409.
7. **Damage.** A damaged file that stops the open with Corrupt is a WEAKNESS
   line, not a Fail. "Does not exist" for a committed object is a Fail.

Each case of the new properties is listed in the text of a Fail, in brackets.
`LAB_CASES=1` prints every case with its result.

## How the suite can stop a thread

A view of a world stops one thread at its n-th call of a space. It stops only
there. A window between two steps in memory is not reached. Where a finding
needs such a window, the table says "not reached". That is not "no bug".

## Findings and cases

"Broken stub" is the name of the bug in `stub` that fails the case. "Seen" says
if the case failed on that prototype at 1538b7f.

### Review A

| Finding | Case | Broken stub | Seen on A |
|---|---|---|---|
| A1 old GC removes what the new writer needs | `old_writer` GcFinish, WholeGc | OldGcGoesOn | yes, "object of a newer writer" |
| A2 a root number comes twice | `old_writer` Commit; `two_openers` | OldCommitWins, EpochTwice | yes, "gave Ok, but its head was never published" and "both have the epoch 2" |
| A3 Idx with no pack | `old_writer` Barrier, Commit, CommitLost | ListOutlivesObjects | yes, "put again and committed, after a crash" |
| A4 old local manifest | `two_hosts` stale local space | LocalListIsTrusted | yes |
| A5 two fsyncs at once | `calls_at_once` Fsync beside Fsync | FsyncJoinsTooLate, JoinsRunningSync | yes |
| A6 reopen after a failed sync | `failed_sync` new session | TrustsLostBytes | yes (DirtyWindow) |
| A7 late log record | `old_writer` Append | LateRecordCounts | yes, as "gave Ok, but the new writer does not replay the record". The open with a gap was not seen |
| A8 old log over a newer head | `two_hosts` log moves | OneCover | yes |
| A9 put that ends inside gc_begin | `gc_parked_writer` WriteThenGc | RunningNotPinned | yes |
| A10 RAM grows with packs | none | | Not testable at the small scale: it needs millions of packs |
| A11 S3 says "nothing changed" too early | none | | Not testable: no world delivers a request after its caller got an error |
| A12 409 looks like a lost race | `conditional_faults` | ConflictIsLostRace | NotRun as a whole: A never sends `IfMatch`, so 404 cannot come. The 409 and 412 parts ran and found nothing |
| P1 | `gc_parked_writer`: each order has its own count, the objects are always checked | RunningNotPinned | yes |
| P2 | `gc_parked_writer` HitThenGc | PinsStartAtBegin | yes |
| P3 | `old_writer`; grace of three GCs | OldGcGoesOn | yes |
| P4 | stop at the n-th call of one thread, not at the first use of a name | PinComesLate | yes |
| F1 Ambiguous for all | `fault_matrix` | ReadIsAmbiguous | one open, see "Open points" |
| F2 Bad after one wrong read | `fault_matrix` | BadAtOnce | no on A, yes on B and C |
| F3 no check after a failed sync | `fault_matrix` reads; `failed_sync` | GoneAfterFailedSync, TrustsLostBytes | `failed_sync`: yes |
| F4 each later step may fail once | `fault_matrix`: one error in a run | FailsOnceMore | no |
| F5 409, 412, 404 | `conditional_faults` | ConflictIsLostRace, ConflictForever | NotRun |

### Review B

| Finding | Case | Broken stub | Seen on B |
|---|---|---|---|
| B1 stream that just ended | `gc_parked_writer` BeginThenWrite Stream | PinComesLate (StreamAgain) | not reached: the window is between two locks |
| B2 failed sync beside running calls | `failed_sync` two threads | SyncsAtOnce, CopyWins | yes, also the GC that removes originals |
| B3 log position of another host | `two_hosts` log moves | OneCover | yes |
| B4 old writer on another host appends | `two_hosts` old writer | AppendLooksAtLogOnly | yes |
| B5 two opens at once | `two_openers` | SlowOpenGoesOn, EpochTwice | yes |
| B6 late pack that was never synced | `old_writer` Put, no GC; `killed_process` | SyncOnlyWhenChanged | not reached: it needs a put between two steps of a GC |
| B7 shorter pack is deleted | `damaged_store` Empty, Start, Half, LastByte | CutIsMissing, LocalListIsAll | yes |
| W1 one file stops every open | `damaged_store` WEAKNESS lines | none needed | yes, weakness. "The failed open stops the live writer" has no case: no rule says it |
| W2 late log record | `old_writer` Append | LateRecordCounts | yes |
| W3 `head()` after Ambiguous is not durable | none | | No rule says that `head()` is durable. Owner decision |
| W4 old writer: false Corrupt | `stale_reads` old writer | OldWriterFindsNothing | yes |
| W5 409 | `conditional_faults` | ConflictIsLostRace | yes |
| W6 | `failed_sync` new session | TrustsLostBytes | yes |
| W7 rests until the next open | none | | Only space. The rule of `abandoned_uploads` is "at the next open" |
| W8 gc_feed cannot be tried again | none | | The facade promises this only for gc_finish |
| S1, S2 | none | | Need a real S3 server |
| S3 dedup hit on a damaged copy | none | | Owner decision, the review says so too |

### Review C

| Finding | Case | Broken stub | Seen on C |
|---|---|---|---|
| 1 list misses a pack, put, GC, crash | `sweep_tolerance` at an open, BeginThenPut, PutThenGc | OpenTrustsList, UnknownIsDead | yes |
| 2 log of the other host | `two_hosts` log moves | OneCover | yes |
| 3 removal before the copy is durable | `killed_process` Gc, then Gc | CopyWins, MovesWithNoSync | yes (DirtyWindow) |
| 4 acknowledged record lost or late | `old_writer` Append; `two_hosts` old writer | LateRecordCounts, AppendLooksAtLogOnly | yes |
| 5 gc_begin during gc_finish | `calls_at_once` | DroppedGcGoesOn | yes |
| 6 slow opener | `two_openers` | SlowOpenGoesOn | yes: log owner. The parts about the doomed list, index files and uploads are hidden behind it |
| 7 one damaged table stops every open | `damaged_store` WEAKNESS lines | none needed | yes, weakness |
| 8a Reader open beside a GC | `stale_reads` open | ReaderIsStale | yes |
| 8b reload that fails, 8c two threads | none | | Not tested: they need a fault or a second thread in a reload. The rule holds, a case is missing |
| 8d newer commit | `stale_reads` newer head, reads | ReaderIsStale | no |
| 9 | `failed_sync` new session | TrustsLostBytes | yes |
| 10 missing pack cannot come back | `sweep_tolerance` at an open, Walk | OpenTrustsList | yes, also on A and B |
| 11a swap that worked gives CasConflict | `old_writer` CommitLost | LostAnswerIsConflict | yes |
| 11b late request | none | | Not testable, as A11 |
| 12 short pack is deleted at open | `damaged_store` | CutIsMissing | yes |
| 13 commit covers a running append | none | | The contract does not say if the caller must lock. Owner decision |
| 14 RAM | none | | Not testable at the small scale |
| 15 no open with no local space | none | | No rule says that a design must open with no local space |
| 16 old writer loses its index files | `stale_reads` old writer; `old_writer` | OldWriterFindsNothing | yes |
| 17 one missing pack stops each GC | none | | No rule about a pack that is gone |
| 18, 19, 20 | none | | Suspected, sampled, or only space |

## Broken stubs

There are 75 tests with a broken stub. 165 of the 166 cases fail on at least
one broken stub (counted from a run of all bug tests with `LAB_CASES`, at
19b3ca7). The one case with no stub is "new session, Ref sync failed, then Gc"
of `failed_sync`. Its promise is the one of the two cases next to it.

## Changes of the good stub

The good stub had these bugs. The stub was changed, not the rule.

- A late delete of an older GC removed an object of a newer writer. Now a GC
  names the objects in a ref and swaps a mark in with a condition. The marks
  stay, so the number of blobs never goes down.
- A failed sync was not known to the next session. Now it leaves the blob
  `lost`, which is not synced, so a crash removes it with the problem. The next
  writer writes the objects again. A process that is killed between the failed
  sync and that note is not covered.
- A cut blob read as "does not exist". Now an object is written by an upload,
  and a cut blob is Corrupt. An object costs three upload calls now.
- The head had one log position for all hosts. Now each log has a name and its
  own position, and each frame has the epoch.
- A log record of an older writer could come late with Ok.
- Two syncs of two threads did not see each other's failure.
- 409 and a lost answer gave CasConflict.
- Uncommitted puts were not pinned at gc_begin.

## Open points

- `fault_matrix`, prototype A, DirtyWindow: "open gave Ambiguous" when a sync in
  the open never ends. The facade does not list the open as a changing call.
  This Fail can be a question of the rule and not of the design.
- A, B and C were built against the old text of `gc_begin`. So `gc_pin` and
  `gc_parked_writer` HitThenGc are expected to fail on all three.
- `old_writer` wants CasConflict from each changing call of an older writer. Many
  Fails of that property are only a wrong kind (NotFound). The losses are named
  by "object of a newer writer", "its head was never published", "does not
  replay the record" and "put again and committed, after a crash".
- The suite was not changed for a prototype. After a first run at 19b3ca7 the
  texts of two properties were made longer, so that a wrong kind does not hide a
  loss. One step of `old_writer` was also changed, because it could not show A3.
  Then all was run once more at 1538b7f. The list below is from that run.
- The first Fail of `fault_matrix` and `conditional_faults` ends the property.
  More can be behind it.
- `two threads` and `calls_at_once` use a window of 100 ms. On a busy host a bug
  can hide. A good design does not fail because of it.

## Tests that fail now because of this change

- proto-a `tests/local_fs.rs`: each_property_of_a_local_file_system_has_a_test,
  gc_pin, gc_parked_writer.
- proto-a `tests/properties.rs`: each_property_has_a_test; gc_pin and
  gc_parked_writer and fault_matrix at auto, local and remote; sweep_tolerance
  at auto and remote.
- proto-b `tests/suite.rs`: whole_suite. `tests/tiny.rs`:
  whole_suite_with_tiny_sizes, some_properties_with_scratch_in_a_directory.
- proto-c `tests/suite.rs`: whole_suite. `tests/small.rs`:
  suite_with_small_sizes.
- local-world `tests/conformance.rs`: every_property_is_in_one_list (its list of
  names has no new property). The property tests there pass.

## Not run

- The full scale of any property, the 1 GiB tests and the other ignored tests.
- The prototypes on a local file system (only their own tests) and on S3.
- The stub on the S3 emulator. `two_hosts` and the new properties have run on no
  S3 server. `lab-s3-world --test gate` (a tiny server) passes.
- Any measurement.

## All Fails and NotRuns, at 1538b7f

D is DirtyWindow, A is AckDurable. Each case has the first run of each kind of
failure.

### Prototype A: 31 Pass, 19 Fail, 4 NotRun

**`ambiguous_outcome`** (DirtyWindow NotRun, AckDurable Pass)

- no call of the candidate can lose its response
  - cases: D

**`gc_pin`** (DirtyWindow Fail, AckDurable Fail)

- put again, no commit yet: object 0 is missing
  - cases: D/A

**`gc_parked_writer`** (DirtyWindow Fail, AckDurable Fail)

- object of the parked writer: object 0 is missing
  - cases: HitThenGc Put, live true (D/A); HitThenGc Put, live false (D/A); WriteThenGc Put (D/A)
- object of the parked writer: missing, read_stream: stream.node: NotFound
  - cases: HitThenGc Stream, live true (D/A); HitThenGc Stream, live false (D/A); WriteThenGc Stream (D/A); HitThenGc StreamAgain, live true (D/A); HitThenGc StreamAgain, live false (D/A); WriteThenGc StreamAgain (D/A)

**`fault_matrix`** (DirtyWindow Fail, AckDurable Pass)

- Transient at Local sync_dir number 0, 100000 times: open gave Ambiguous for Transient
  - cases: D

**`sweep_tolerance`** (DirtyWindow NotRun, AckDurable Fail)

- no list of a GC can have ListSkips
  - cases: D
- gc_begin: create: AlreadyExists
  - cases: ListSkips at an open, then PutThenGc (A)
- commit: root.publish: CasConflict: create: AlreadyExists
  - cases: ListSkips at an open, then PutThenCommit (A)
- after gc_begin with a right list: committed object 0 does not exist
  - cases: ListSkips at an open, then Walk (A)

**`old_writer`** (DirtyWindow Fail, AckDurable Fail)

- GcFinish of the old writer gave write_at: NotFound, not CasConflict; GcFinish of the old writer gave sorted.page: NotFound, not CasConflict; GcFinish of the old writer gave sync: NotFound, not CasConflict; exists: sorted.page: NotFound; the newest writer: object of a newer writer: verify says Bad for object 4; GcFinish of the old writer gave rename: NotFound, not CasConflict
  - cases: GcFinish, one host, commit (D); GcFinish, one host, commit, no GC (D)
- GcFinish of the old writer gave write_at: NotFound, not CasConflict; GcFinish of the old writer gave sorted.page: NotFound, not CasConflict; GcFinish of the old writer gave sync: NotFound, not CasConflict; exists: sorted.page: NotFound; gc_finish: sorted.page: NotFound; GcFinish of the old writer gave rename: NotFound, not CasConflict
  - cases: GcFinish, one host, no commit (D)
- WholeGc of the old writer gave write_at: NotFound, not CasConflict; WholeGc of the old writer gave rename: NotFound, not CasConflict; WholeGc of the old writer gave sorted.page: NotFound, not CasConflict; WholeGc of the old writer gave sync: NotFound, not CasConflict; exists: sorted.page: NotFound; the newest writer: object of a newer writer: verify says Bad for object 4
  - cases: WholeGc, one host, commit (D); WholeGc, one host, commit, no GC (D)
- WholeGc of the old writer gave write_at: NotFound, not CasConflict; WholeGc of the old writer gave rename: NotFound, not CasConflict; WholeGc of the old writer gave sorted.page: NotFound, not CasConflict; WholeGc of the old writer gave sync: NotFound, not CasConflict; exists: sorted.page: NotFound; gc_finish: sorted.page: NotFound
  - cases: WholeGc, one host, no commit (D)
- Commit of the old writer gave Ok, but its head was never published; then put of the old writer gave write_at: NotFound; Commit of the old writer gave write_at: NotFound, not CasConflict; Commit of the old writer gave sync: NotFound, not CasConflict; Commit of the old writer gave rename: NotFound, not CasConflict
  - cases: Commit, one host, commit (D)
- Commit of the old writer gave Ok, but its head was never published; then put of the old writer worked; Commit of the old writer gave write_at: NotFound, not CasConflict; Commit of the old writer gave sync: NotFound, not CasConflict; Commit of the old writer gave rename: NotFound, not CasConflict
  - cases: Commit, one host, commit, staged is live (D); Commit, one host, commit, no GC (D)
- Commit of the old writer gave write_at: NotFound, not CasConflict; Commit of the old writer gave sync: NotFound, not CasConflict; Commit of the old writer gave rename: NotFound, not CasConflict
  - cases: Commit, one host, no commit (D)
- Append of the old writer gave write_at: NotFound, not CasConflict
  - cases: Append, one host, commit (D/A); Append, one host, commit, staged is live (D/A); Append, one host, commit, no GC (D/A)
- Append of the old writer gave Ok, but the new writer does not replay the record
  - cases: Append, one host, no commit (D/A)
- GcFinish of the old writer gave write_at: NotFound, not CasConflict; GcFinish of the old writer gave sorted.page: NotFound, not CasConflict; GcFinish of the old writer gave sync: NotFound, not CasConflict; GcFinish of the old writer gave rename: NotFound, not CasConflict; exists: sorted.page: NotFound; the newest writer: object of a newer writer: verify says Bad for object 4
  - cases: GcFinish, one host, commit (A); GcFinish, one host, commit, no GC (A)
- GcFinish of the old writer gave write_at: NotFound, not CasConflict; GcFinish of the old writer gave sorted.page: NotFound, not CasConflict; GcFinish of the old writer gave sync: NotFound, not CasConflict; GcFinish of the old writer gave rename: NotFound, not CasConflict; exists: sorted.page: NotFound; gc_finish: sorted.page: NotFound
  - cases: GcFinish, one host, no commit (A)
- exists: sorted.page: NotFound; the newest writer: object of a newer writer: verify says Bad for object 4
  - cases: GcFinish, two hosts, commit (A); GcFinish, two hosts, commit, no GC (A); WholeGc, two hosts, commit (A); WholeGc, two hosts, commit, no GC (A)
- exists: sorted.page: NotFound; gc_finish: sorted.page: NotFound; the newest writer: object of a newer writer: verify says Bad for object 0
  - cases: GcFinish, two hosts, no commit (A); WholeGc, two hosts, no commit (A)
- WholeGc of the old writer gave write_at: NotFound, not CasConflict; WholeGc of the old writer gave sorted.page: NotFound, not CasConflict; WholeGc of the old writer gave sync: NotFound, not CasConflict; WholeGc of the old writer gave rename: NotFound, not CasConflict; exists: sorted.page: NotFound; the newest writer: object of a newer writer: verify says Bad for object 4
  - cases: WholeGc, one host, commit (A); WholeGc, one host, commit, no GC (A)
- WholeGc of the old writer gave write_at: NotFound, not CasConflict; WholeGc of the old writer gave sorted.page: NotFound, not CasConflict; WholeGc of the old writer gave sync: NotFound, not CasConflict; WholeGc of the old writer gave rename: NotFound, not CasConflict; exists: sorted.page: NotFound; gc_finish: sorted.page: NotFound
  - cases: WholeGc, one host, no commit (A)
- Commit of the old writer gave stage: Corrupt, not CasConflict; Commit of the old writer gave Ok, but its head was never published; then put of the old writer gave sorted.page: NotFound; put again and committed, after a crash: verify says Bad for object 0; Commit of the old writer gave write_at: NotFound, not CasConflict
  - cases: Commit, one host, commit (A)
- Commit of the old writer gave stage: Corrupt, not CasConflict; Commit of the old writer gave Ok, but its head was never published; then put of the old writer gave sorted.page: NotFound; Commit of the old writer gave write_at: NotFound, not CasConflict
  - cases: Commit, one host, commit, staged is live (A); Commit, one host, commit, no GC (A)
- Commit of the old writer gave stage: Corrupt, not CasConflict; put again and committed, after a crash: verify says Bad for object 0; Commit of the old writer gave write_at: NotFound, not CasConflict
  - cases: Commit, one host, no commit (A)
- Commit of the old writer gave Ok, but its head was never published; then put of the old writer worked; put again and committed, after a crash: verify says Bad for object 0
  - cases: Commit, two hosts, commit (A)
- Commit of the old writer gave Ok, but its head was never published; then put of the old writer worked
  - cases: Commit, two hosts, commit, staged is live (A); Commit, two hosts, commit, no GC (A)
- put again and committed, after a crash: verify says Bad for object 0
  - cases: Commit, two hosts, no commit (A); CommitLost, two hosts, no commit (A); Barrier, one host, commit (A); Barrier, one host, no commit (A); Barrier, two hosts, commit (A); Barrier, two hosts, no commit (A)
- CommitLost of the old writer gave stage: Corrupt, not CasConflict; CommitLost of the old writer gave Ok, but its head was never published; then put of the old writer gave sorted.page: NotFound; put again and committed, after a crash: verify says Bad for object 0; CommitLost of the old writer gave write_at: NotFound, not CasConflict
  - cases: CommitLost, one host, commit (A)
- CommitLost of the old writer gave stage: Corrupt, not CasConflict; CommitLost of the old writer gave Ok, but its head was never published; then put of the old writer gave sorted.page: NotFound; CommitLost of the old writer gave write_at: NotFound, not CasConflict
  - cases: CommitLost, one host, commit, staged is live (A); CommitLost, one host, commit, no GC (A)
- CommitLost of the old writer gave stage: Corrupt, not CasConflict; put again and committed, after a crash: verify says Bad for object 0; CommitLost of the old writer gave write_at: NotFound, not CasConflict
  - cases: CommitLost, one host, no commit (A)
- CommitLost of the old writer gave Ok, but its head was never published; then put of the old writer worked; put again and committed, after a crash: verify says Bad for object 0
  - cases: CommitLost, two hosts, commit (A)
- CommitLost of the old writer gave Ok, but its head was never published; then put of the old writer worked
  - cases: CommitLost, two hosts, commit, staged is live (A); CommitLost, two hosts, commit, no GC (A)
- Put of the old writer gave sorted.page: NotFound, not CasConflict; Put of the old writer gave write_at: NotFound, not CasConflict
  - cases: Put, one host, commit (A); Put, one host, commit, staged is live (A); Put, one host, commit, no GC (A); Put, one host, no commit (A)
- Stream of the old writer gave sorted.page: NotFound, not CasConflict; Stream of the old writer gave write_at: NotFound, not CasConflict
  - cases: Stream, one host, commit (A); Stream, one host, commit, staged is live (A); Stream, one host, commit, no GC (A); Stream, one host, no commit (A)

**`two_openers`** (DirtyWindow Fail, AckDurable Fail)

- both have the epoch 2; the slow open gave write_at: NotFound; the slow open gave sync: NotFound; the slow open gave rename: NotFound
  - cases: one host, 1 openers, commit true (D)
- the slow open gave write_at: NotFound; the slow open gave sync: NotFound; the slow open gave rename: NotFound
  - cases: one host, 1 openers, commit false (D)
- log_append of the older one worked; the slow open gave write_at: NotFound; the slow open gave sync: NotFound; the slow open gave rename: NotFound
  - cases: one host, 3 openers, commit true (D)
- both have the epoch 2; the fast writer is the newest: put: sorted.page: NotFound; the slow open gave sync: NotFound
  - cases: one host, 1 openers, commit true (A)
- the fast writer is the newest: put: sorted.page: NotFound
  - cases: one host, 1 openers, commit false (A)
- log_append of the older one worked; the fast writer is the newest: put: sorted.page: NotFound; the slow open gave sync: NotFound
  - cases: one host, 3 openers, commit true (A)
- both have the epoch 2
  - cases: two hosts, 1 openers, commit true (A)
- log_append of the older one worked
  - cases: two hosts, 3 openers, commit true (A)

**`two_hosts`** (AckDurable Fail)

- host 0 replays 2 records, but 4 were synced and no head covers them
  - cases: log moves, 0 covered, 2 on host 1, crash false (A); log moves, 0 covered, 2 on host 1, crash true (A)
- host 0 replays 0 records, but 4 were synced and no head covers them
  - cases: log moves, 0 covered, 20 on host 1, crash false (A); log moves, 5 covered, 20 on host 1, crash false (A); log moves, 0 covered, 20 on host 1, crash true (A); log moves, 5 covered, 20 on host 1, crash true (A)
- host 0 replays 3 records, but 4 were synced and no head covers them
  - cases: log moves, 5 covered, 1 on host 1, crash false (A); log moves, 5 covered, 1 on host 1, crash true (A)
- then host 0 replays 0 records, not its 2 synced ones
  - cases: old writer, new one commits true (A)
- host 0: removed by host 1: exists still says true for an object
  - cases: stale local space, put at once false (A)
- host 0: put again: verify says Bad for object 0
  - cases: stale local space, put at once true (A)

**`failed_sync`** (DirtyWindow Fail, AckDurable Fail)

- after the crash: lost, set 2: verify says Bad for object 0
  - cases: new session, Local sync failed, then PutAndBarrier (D); new session, Local sync failed, then PutAndCommit (D)
- replay: replay: gap: Corrupt
  - cases: new session, Local sync failed, then Fsync (D/A); new session, Local sync_dir failed, then Fsync (A)
- stopped at call 1, Local sync number 0 failed: lost after the barrier of a thread: object 0 is missing
  - cases: two threads, Barrier beside Commit (D)
- stopped at call 1, Local sync_dir number 0 failed: lost after the barrier of a thread: object 0 is missing
  - cases: two threads, Commit beside Barrier (D)
- stopped at call 0, Local sync number 0 failed: lost after the barrier of a thread: object 0 is missing
  - cases: two threads, Barrier beside Barrier (D)
- stopped at call 0, Local sync number 0 failed: the record of thread 1 is lost after its fsync
  - cases: two threads, Fsync beside Fsync (D/A)
- stopped at call 8, Local sync_dir number 1 failed: the head is 0, the commit 2 gave Ok
  - cases: two threads, Gc beside Commit (D)

**`calls_at_once`** (DirtyWindow Fail, AckDurable Fail)

- call 1: the record is lost after its fsync
  - cases: Fsync beside Fsync, writes late false (D/A); Fsync beside Fsync, writes late true (D/A); Fsync beside Commit, writes late false (D)

**`damaged_store`** (DirtyWindow Fail, AckDurable Fail)

- Local idx-N: Reader: committed object 0 does not exist, with no error (and 0 more)
  - cases: Empty (D)
- Blob a/idx/N: Reader: committed object 0 does not exist, with no error (and 1 more)
  - cases: Empty (A)

**`stale_reads`** (DirtyWindow Fail, AckDurable Fail)

- the Reader: live object 0 does not exist
  - cases: open (D)
- the old writer: get of live object 0 gave get: Corrupt
  - cases: old writer (D)
- the old writer: get of live object 0 gave sorted.page: NotFound
  - cases: old writer (A)

**`conditional_faults`** (DirtyWindow NotRun, AckDurable NotRun)

- no call of the candidate can have [Conflict409, Precondition412, Missing404]
  - cases: D
- no call of the candidate can have [Missing404]
  - cases: A

### Prototype B: 33 Pass, 21 Fail, 0 NotRun

**`gc_pin`** (DirtyWindow Fail, AckDurable Fail)

- put again, no commit yet: object 0 is missing
  - cases: D/A

**`gc_parked_writer`** (DirtyWindow Fail, AckDurable Fail)

- object of the parked writer: object 0 is missing
  - cases: HitThenGc Put, live true (D/A); HitThenGc Put, live false (D/A); WriteThenGc Put (D/A)
- object of the parked writer: missing, read_stream: stream.node: NotFound
  - cases: HitThenGc Stream, live true (D/A); HitThenGc Stream, live false (D/A); HitThenGc StreamAgain, live true (D/A); HitThenGc StreamAgain, live false (D/A)
- object of the parked writer: missing, read_stream: stream.leaf: NotFound
  - cases: WriteThenGc Stream (D/A); WriteThenGc StreamAgain (D/A)

**`fault_matrix`** (DirtyWindow Fail, AckDurable Fail)

- CorruptRead at Blob get_range number 4, 1 times: verify says Bad for a good object after one wrong read; CorruptRead at Blob get_range number 0: verif
  - cases: D/A

**`sweep_tolerance`** (DirtyWindow Fail, AckDurable Fail)

- after gc_begin with a right list: committed object 0 does not exist
  - cases: ListSkips at an open, then Walk (D/A)

**`old_writer`** (DirtyWindow Fail, AckDurable Fail)

- GcFinish of the old writer gave write_at: NotFound, not CasConflict; GcFinish of the old writer gave read_at: NotFound, not CasConflict
  - cases: GcFinish, one host, commit (D/A); GcFinish, one host, commit, no GC (D/A); GcFinish, one host, no commit (D/A)
- WholeGc of the old writer gave write_at: NotFound, not CasConflict; WholeGc of the old writer gave read_at: NotFound, not CasConflict
  - cases: WholeGc, one host, commit (D/A); WholeGc, one host, commit, no GC (D/A); WholeGc, one host, no commit (D/A)
- Append of the old writer gave Ok, but the new writer does not replay the record; the newest writer: the replay has 1 records, not the right 0
  - cases: Append, one host, commit (D/A); Append, one host, commit, staged is live (D/A); Append, one host, commit, no GC (D/A)
- Append of the old writer gave Ok, but the new writer does not replay the record; the newest writer: the replay has 2 records, not the right 1
  - cases: Append, one host, no commit (D/A)
- then log_append of the old writer worked
  - cases: GcFinish, two hosts, commit (A); GcFinish, two hosts, commit, no GC (A); GcFinish, two hosts, no commit (A); WholeGc, two hosts, commit (A); WholeGc, two hosts, commit, no GC (A); WholeGc, two hosts, no commit (A); Commit, two hosts, commit (A); Commit, two hosts, commit, staged is live (A); Commit, two hosts, commit, no GC (A); Commit, two hosts, no commit (A); CommitLost, two hosts, commit (A); CommitLost, two hosts, commit, staged is live (A); CommitLost, two hosts, commit, no GC (A); CommitLost, two hosts, no commit (A); Barrier, two hosts, commit (A); Barrier, two hosts, commit, staged is live (A); Barrier, two hosts, commit, no GC (A); Barrier, two hosts, no commit (A); Put, two hosts, commit (A); Put, two hosts, commit, staged is live (A); Put, two hosts, commit, no GC (A); Put, two hosts, no commit (A); Stream, two hosts, commit (A); Stream, two hosts, commit, staged is live (A); Stream, two hosts, commit, no GC (A); Stream, two hosts, no commit (A); Append, two hosts, commit (A); Append, two hosts, commit, staged is live (A); Append, two hosts, commit, no GC (A); Append, two hosts, no commit (A)

**`two_openers`** (DirtyWindow Fail, AckDurable Fail)

- log_append of the older one worked
  - cases: one host, 1 openers, commit true (D/A); one host, 1 openers, commit false (D/A); one host, 3 openers, commit true (D/A); two hosts, 1 openers, commit true (A); two hosts, 1 openers, commit false (A); two hosts, 3 openers, commit true (A)

**`two_hosts`** (AckDurable Fail)

- host 0 replays 2 records, but 4 were synced and no head covers them
  - cases: log moves, 0 covered, 2 on host 1, crash false (A); log moves, 0 covered, 2 on host 1, crash true (A)
- host 0 replays 0 records, but 4 were synced and no head covers them
  - cases: log moves, 0 covered, 20 on host 1, crash false (A); log moves, 5 covered, 20 on host 1, crash false (A); log moves, 0 covered, 20 on host 1, crash true (A); log moves, 5 covered, 20 on host 1, crash true (A)
- host 0 replays 3 records, but 4 were synced and no head covers them
  - cases: log moves, 5 covered, 1 on host 1, crash false (A); log moves, 5 covered, 1 on host 1, crash true (A)
- log_append of the old writer on host 0 worked, a second log_append of the old writer on host 0 worked, then host 0 replays 4 records, not its 2 synced
  - cases: old writer, new one commits false (A)
- log_append of the old writer on host 0 worked, a second log_append of the old writer on host 0 worked, then host 0 replays 1 records, not its 2 synced
  - cases: old writer, new one commits true (A)

**`failed_sync`** (DirtyWindow Fail, AckDurable Fail)

- after the crash: lost, set 0: object 0 is missing
  - cases: new session, Blob sync failed, then PutAndBarrier (D); new session, Blob sync failed, then PutAndCommit (D)
- after the crash 1 records are replayed, fsync kept 2
  - cases: new session, Log sync failed, then Fsync (D/A)
- stopped at call 0, Blob sync number 0 failed: lost after the commit of a thread: object 0 is missing
  - cases: two threads, Barrier beside Commit (D); two threads, Gc beside Commit (D)
- stopped at call 0, Blob sync number 0 failed: lost after the barrier of a thread: object 0 is missing
  - cases: two threads, Commit beside Barrier (D); two threads, Barrier beside Barrier (D)
- stopped at call 0, Log sync number 0 failed: the record of thread 0 is lost after its fsync
  - cases: two threads, Fsync beside Fsync (D/A)
- stopped at call 8, Blob sync number 0 failed: live, after a crash: object 0 is missing
  - cases: two threads, Commit beside Gc (D)

**`damaged_store`** (DirtyWindow Fail, AckDurable Fail)

- Blob p/N: Reader: committed object 0 does not exist, with no error (and 1 more)
  - cases: Empty (D/A); Start (D/A); Half (D/A); LastByte (D/A)

**`stale_reads`** (DirtyWindow Fail, AckDurable Fail)

- the old writer: get of live object 0 gave get: Corrupt: a pack is missing
  - cases: old writer (D/A)

**`conditional_faults`** (DirtyWindow Fail, AckDurable Fail)

- Conflict409 at Blob put number 0, 1 times: step 5 gave CasConflict for Conflict409
  - cases: D/A

### Prototype C: 30 Pass, 24 Fail, 0 NotRun

**`gc_pin`** (DirtyWindow Fail, AckDurable Fail)

- put again, no commit yet: object 0 is missing
  - cases: D/A

**`gc_parked_writer`** (DirtyWindow Fail, AckDurable Fail)

- object of the parked writer: object 0 is missing
  - cases: HitThenGc Put, live true (D/A); HitThenGc Put, live false (D/A); WriteThenGc Put (D/A)
- object of the parked writer: missing, read_stream: stream.node: NotFound
  - cases: HitThenGc Stream, live true (D/A); HitThenGc Stream, live false (D/A); WriteThenGc Stream (D/A); HitThenGc StreamAgain, live true (D/A); HitThenGc StreamAgain, live false (D/A); WriteThenGc StreamAgain (D/A)

**`fault_matrix`** (DirtyWindow Fail, AckDurable Fail)

- CorruptRead at Blob get_range number 4, 1 times: verify says Bad for a good object after one wrong read; CorruptRead at Blob get_range number 0: verif
  - cases: D/A

**`sweep_tolerance`** (DirtyWindow Fail, AckDurable Fail)

- committed, after a crash: live: object 0 is missing
  - cases: ListSkips at an open, then PutThenGc (D); ListSkips at an open, then BeginThenPut (D/A)
- after gc_begin with a right list: committed object 0 does not exist
  - cases: ListSkips at an open, then Walk (D/A)

**`old_writer`** (DirtyWindow Fail, AckDurable Fail)

- GcFinish of the old writer gave read_at: NotFound, not CasConflict; GcFinish of the old writer gave upload_part: NotFound, not CasConflict; GcFinish of the old writer gave upload_complete: NotFound, not CasConflict
  - cases: GcFinish, one host, commit (D/A); GcFinish, one host, commit, no GC (D/A); GcFinish, one host, no commit (D/A)
- WholeGc of the old writer gave write_at: NotFound, not CasConflict; WholeGc of the old writer gave read_at: NotFound, not CasConflict; WholeGc of the old writer gave upload_part: NotFound, not CasConflict; WholeGc of the old writer gave upload_complete: NotFound, not CasConflict
  - cases: WholeGc, one host, commit (D/A); WholeGc, one host, commit, no GC (D/A); WholeGc, one host, no commit (D/A)
- CommitLost of the old writer gave CasConflict, but its head was published
  - cases: CommitLost, one host, commit (D/A); CommitLost, one host, commit, staged is live (D/A); CommitLost, one host, commit, no GC (D/A); CommitLost, one host, no commit (D/A)
- Append of the old writer gave Ok, but the new writer does not replay the record; the newest writer: the replay has 1 records, not the right 0
  - cases: Append, one host, commit (D/A); Append, one host, commit, staged is live (D/A); Append, one host, commit, no GC (D/A)
- Append of the old writer gave Ok, but the new writer does not replay the record; the newest writer: the replay has 2 records, not the right 1
  - cases: Append, one host, no commit (D/A)
- then log_append of the old writer worked; GcFinish of the old writer gave upload_part: NotFound, not CasConflict; GcFinish of the old writer gave upload_complete: NotFound, not CasConflict
  - cases: GcFinish, two hosts, commit (A); GcFinish, two hosts, commit, no GC (A); GcFinish, two hosts, no commit (A)
- then log_append of the old writer worked; WholeGc of the old writer gave upload_part: NotFound, not CasConflict; WholeGc of the old writer gave upload_complete: NotFound, not CasConflict
  - cases: WholeGc, two hosts, commit (A); WholeGc, two hosts, commit, no GC (A); WholeGc, two hosts, no commit (A)
- then log_append of the old writer worked
  - cases: Commit, two hosts, commit (A); Commit, two hosts, commit, staged is live (A); Commit, two hosts, commit, no GC (A); Commit, two hosts, no commit (A); Barrier, two hosts, commit (A); Barrier, two hosts, commit, staged is live (A); Barrier, two hosts, commit, no GC (A); Barrier, two hosts, no commit (A); Put, two hosts, commit (A); Put, two hosts, commit, staged is live (A); Put, two hosts, commit, no GC (A); Put, two hosts, no commit (A); Stream, two hosts, commit (A); Stream, two hosts, commit, staged is live (A); Stream, two hosts, commit, no GC (A); Stream, two hosts, no commit (A); Append, two hosts, commit (A); Append, two hosts, commit, staged is live (A); Append, two hosts, commit, no GC (A); Append, two hosts, no commit (A)
- then log_append of the old writer worked; CommitLost of the old writer gave CasConflict, but its head was published
  - cases: CommitLost, two hosts, commit (A); CommitLost, two hosts, commit, staged is live (A); CommitLost, two hosts, commit, no GC (A); CommitLost, two hosts, no commit (A)

**`two_openers`** (DirtyWindow Fail, AckDurable Fail)

- log_append of the older one worked
  - cases: one host, 1 openers, commit true (D/A); one host, 1 openers, commit false (D/A); one host, 3 openers, commit true (D/A); two hosts, 1 openers, commit true (A); two hosts, 1 openers, commit false (A); two hosts, 3 openers, commit true (A)

**`two_hosts`** (AckDurable Fail)

- host 0 replays 2 records, but 4 were synced and no head covers them
  - cases: log moves, 0 covered, 2 on host 1, crash false (A); log moves, 0 covered, 2 on host 1, crash true (A)
- host 0 replays 0 records, but 4 were synced and no head covers them
  - cases: log moves, 0 covered, 20 on host 1, crash false (A); log moves, 5 covered, 20 on host 1, crash false (A); log moves, 0 covered, 20 on host 1, crash true (A); log moves, 5 covered, 20 on host 1, crash true (A)
- host 0 replays 3 records, but 4 were synced and no head covers them
  - cases: log moves, 5 covered, 1 on host 1, crash false (A); log moves, 5 covered, 1 on host 1, crash true (A)
- log_append of the old writer on host 0 worked, a second log_append of the old writer on host 0 worked, then host 0 replays 4 records, not its 2 synced
  - cases: old writer, new one commits false (A)
- log_append of the old writer on host 0 worked, a second log_append of the old writer on host 0 worked, then host 0 replays 1 records, not its 2 synced
  - cases: old writer, new one commits true (A)

**`killed_process`** (DirtyWindow Fail, AckDurable Pass)

- after the crash: live: object 0 is missing
  - cases: Gc, then Gc (D)

**`failed_sync`** (DirtyWindow Fail, AckDurable Fail)

- after the crash: lost, set 0: object 0 is missing
  - cases: new session, Blob sync failed, then PutAndBarrier (D); new session, Blob sync failed, then PutAndCommit (D)
- after the crash 1 records are replayed, fsync kept 2
  - cases: new session, Log sync failed, then Fsync (D/A)
- stopped at call 0, Blob sync number 0 failed: lost after the barrier of a thread: object 0 is missing
  - cases: two threads, Barrier beside Commit (D)
- stopped at call 1, Blob sync number 0 failed: lost after the commit of a thread: object 0 is missing
  - cases: two threads, Commit beside Barrier (D); two threads, Gc beside Commit (D)
- stopped at call 1, Blob sync number 0 failed: lost after the barrier of a thread: object 0 is missing
  - cases: two threads, Barrier beside Barrier (D)
- stopped at call 0, Log sync number 0 failed: the record of thread 0 is lost after its fsync
  - cases: two threads, Fsync beside Fsync (D/A)

**`calls_at_once`** (DirtyWindow Fail, AckDurable Fail)

- kept by the first GC: put again: object 0 is missing
  - cases: gc_begin during gc_finish, commit false (D/A); gc_begin during gc_finish, commit true (D/A)

**`damaged_store`** (DirtyWindow Fail, AckDurable Fail)

- Blob pack/N-ebc: Reader: committed object 0 does not exist, with no error (and 1 more)
  - cases: Empty (D/A); Start (D/A); Half (D/A); LastByte (D/A)

**`stale_reads`** (DirtyWindow Fail, AckDurable Fail)

- the Reader: live object 0 does not exist
  - cases: open (D/A)
- the old writer: get of live object 0 gave pack is lost: Corrupt
  - cases: old writer (D/A)

**`conditional_faults`** (DirtyWindow Fail, AckDurable Fail)

- Conflict409 at Ref cas number 2, 1 times: step 5 gave CasConflict for Conflict409
  - cases: D/A

## After the fix round: one change of `failed_sync`

Under AckDurable a pair of calls that makes no sync does not count in
`failed_sync`. Before, a design that rightly made no sync got NotRun, and B and
C had added a sync only to get a Pass. Their added syncs are gone again. Under
DirtyWindow nothing changed. The broken stubs still fail.
