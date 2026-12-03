# The properties of the conformance suite

A candidate is seen only through the facade. The rule of a property says where
it applies, and a design cannot change that (gate G1).

Where: F is the fault world, L is a local file system, S is an S3 server. On L
and S a crash is the end of the process: the session is dropped with no close,
and nothing is injected.

A test compares the names, the rules and the column "Where" with the code.

| # | Name | Rule | Where | Crash models in F |
|---|---|---|---|---|
| 1 | `round_trip_dedup` | What was put can be read. The second put of the same bytes stores no second copy (write_bytes of the Meter) | F L S | both |
| 2 | `root_after_objects` | After a crash at any step the head is the old one or the new one, and every object of it can be read | F L S | both |
| 3 | `torn_writes` | A write cut at any byte never shows half an object, half a head or half a log record | F | both |
| 4 | `fsync_promise` | After fsync and a crash every record is there. With no fsync the rest is a prefix: no gap, no other order | F L S | both |
| 5 | `head_cas_race` | Of 8 threads that commit with the same expected version exactly one wins; the others get CasConflict; the head is the winner's | F L S | both |
| 6 | `ambiguous_outcome` | After a lost response the caller reads again and finds the whole old or the whole new head; a second try makes no second change; after GCs for the head that was seen each object of the head survives a crash | F | both |
| 7 | `epoch_replay` | After a crash between the head change and the log drop nothing is replayed twice and nothing is lost | F L S | both |
| 8 | `gc_pin` | An object put, put again or read after gc_begin survives; dead objects go; a crash at any step of a GC loses no live object | F L S | both |
| 9 | `gc_parked_writer` | A writer that is parked between a dedup hit and the head change, or in a put, a stream or a commit, loses no object to a GC that runs beside it or starts after the hit (gate G3, S3-04) | F L S | both |
| 10 | `removed_object_reads` | A reader that was open before the removal gives right bytes or a clean NotFound, as info() says; a get of a live object during a GC that moves it always works | F L S | both |
| 11 | `list_pages` | Pages give each id once, at every page size from 1 to 7, and show an object at once after its put | F L S | both |
| 12 | `fault_matrix` | NoSpace, Transient, TimedOut, SyncFails and CorruptRead each give the right error kind or succeed after a retry, and never wrong bytes; the store works after the fault ends | F | both |
| 13 | `bounded_memory` | A streamed write of 1 GiB and a read of 256 MiB hold at most 64 MiB of payload in one call and raise the peak RSS by at most 256 MiB (gate G2) | F L S | both |
| 14 | `batch_equivalence` | put, get, exists and verify give the same for batch sizes 1, 2, max_batch_items, and through the split helper over the limit | F L S | both |
| 15 | `sweep_tolerance` | A list that skips and repeats names, in a GC or at an open, never makes a GC remove a live object, never loses a later put, and hides no committed object after the next gc_begin | F | both |
| 16 | `offload_equivalence` | For each op of info().ops the device result is equal to the host result, bit for bit; with no device op every host path works | F | both |
| 17 | `offload_refusal` | With each op set to Refuse, Fail, Wrong, Busy or LostCompletion the operation ends right, or the wrong result is found before any removal (gate G5) | F | both |
| 18 | `fencing` | Every changing call of an older epoch gives CasConflict and changes nothing; after a crash the new epoch wins | F L S | both |
| 19 | `abandoned_uploads` | After a crash in the middle of an upload, the next open as Writer leaves no abandoned upload behind | F S | AckDurable |
| 20 | `old_writer` | A call of an older writer that is stopped at any space call while newer writers open, hit, write, collect and commit publishes no head, loses no object of a newer writer and leaves no log record that the newer writer does not replay | F L S | both |
| 21 | `two_openers` | When two writers open at the same time, one is the newest and can make every call, the other one is fenced, the epochs differ, and nothing that has an Ok is lost | F L S | both |
| 22 | `two_hosts` | A host never deletes, replays or trusts the log position of the log of another host; an older writer on another host changes nothing; what a host keeps for itself is not trusted after another host changed the store | F S | AckDurable |
| 23 | `killed_process` | A process that is killed at any space call, then a new writer with no crash, its GC or its dedup hits, then a crash: nothing that has an Ok is lost | F | both |
| 24 | `failed_sync` | After a failed sync with no crash, also one of an older session, a new session and a thread beside it count no lost byte as saved: what they get an Ok for survives a crash | F | both |
| 25 | `calls_at_once` | A sync that returns Ok beside a sync that still runs has saved its own data; a GC that another gc_begin dropped removes nothing that it had to keep, and two GCs take nothing from a newer writer | F L S | both |
| 26 | `damaged_store` | A committed blob, ref or local file that is shorter or has a wrong byte never makes a committed object or the head not exist, or a synced record go, and a GC after it removes no live object; an open gives Corrupt or works | F | both |
| 27 | `stale_reads` | A Reader, and an older writer, never say that a live object does not exist or is damaged, also beside a GC that moves it and after a newer commit, and a Reader replays no part of the records for all of them | F L S | both |
| 28 | `conditional_faults` | A server that answers 409, 412 or 404 to a call with a condition, and changes nothing, gives a retry with an end, or Transient; CasConflict only for 412 and 404 of a commit or an open; the store works after the fault ends | F | both |

## Results

- `Pass`: the candidate has the property.
- `Fail`: it does not, and why. A fault that was set and never came is a Fail.
- `NotRun`: the property did not run, and why. This is never a pass. It comes
  when the world has no such fault, or when the candidate makes no call that
  the fault can change. The second one is for a person to decide: the rule
  above says that the property applies.

A property with more than one case runs all of them. The text of a Fail names
each case that failed in brackets, with the first bad run of the case. A case
whose order never came makes a NotRun.

With the variable `LAB_CASES` each case is printed with its result.

A line that starts with `WEAKNESS` in the output is for a person. The rule
permits what it says, so it is no Fail: a store that does not open because one
file is damaged, or because a sync failed, or because another host committed.

## Where a rule needs more words

- On L and S, properties 2, 4 and 7 crash between the calls, and property 8
  only after a GC.
- 1: a design that writes by another way than the spaces of the world must add
  its bytes to the Meter.
- 8 and each other property with a GC: a design may keep a dead object for a
  grace bound. After three whole GCs it must be gone.
- 8 and 9: the pin of a put or of a stream holds until a commit that started
  after it has given Ok (S3-04). The pin of a read ends with its GC. The live
  set is the one of the head that is published when `gc_begin` returns.
- 9, 20, 21, 23, 24, 25 and 27 stop one thread at its n-th call of a space, through a
  view of the world (`src/gate.rs`). A design that does not use the spaces of
  the world cannot be stopped. That is a NotRun.
- 9, 24 and 25: two calls of one session. When the second one does not end in
  100 ms, it waits for the stopped one. Then the first one goes on, and the
  objects are checked all the same.
- 20 and 21: one host, and two hosts. Two hosts share the blobs and the refs,
  and each has its own log and local space. They have only AckDurable.
- 20: a late put of an older writer may store a good object that nobody needs.
  It must not take an object away, and nobody may trust it before a sync.
- 20: a `log_append` that was running when a newer writer opened gives Ok only
  when the newer writer of the same host replays the record.
- 21: a slow open that fails gives CasConflict, Transient or Io. The store is
  good, so Corrupt and NotFound are not true.
- 27: a Reader can see the newest head or the one of its open. The objects of
  the head that it sees are there.
- 22: a host that comes back replays all its own records that no head covers,
  or it does not open (a weakness). An append that was running when a writer of
  another host opened may give Ok: that host does not see the record.
- 23: the machine goes on when the process is killed, so a change with no sync
  is still there.
- 24: a new session after a failed sync writes the lost bytes again, or it does
  not open before a crash (a weakness).
- 26: the damage comes when no session is open. It can also come after a
  process that ended with no close. A byte of a log record is damaged only when
  more whole records come after it. The last record stays good: one that is cut
  or has a wrong end cannot be told from one that a crash cut.
- 26: an object that a session could read before a GC, and that is live, can be
  read after the GC. An object that was Corrupt can stay Corrupt. When the
  damage goes away during a GC, "does not exist" is still wrong.
- 24: the failed call of an older session ends before the new writer ends its
  own sync. So a note that the older one leaves comes in time. A window inside
  the older call is not asked for. A new writer that gives an error is a
  weakness. "The system saves what it can" is a sync by somebody else: what a
  failed sync lost stays lost.
- 24: an epoch that comes again after a crash is a weakness. A loss that comes
  from it is a Fail.
- 27: `scan` beside a running GC has no rule for its content. A scan that
  starts after the GC gives each live object. `replay` beside an opening writer
  may give Transient.
- 6: a head that was seen after Ambiguous and that a crash takes back is a
  weakness.
- 12: after a failed sync the session that saw it need not go on, but a read
  never loses an object. While each read is wrong, `Bad` is a right answer of
  `verify`. After one wrong read it is not. Ambiguous is right only for a
  changing call whose sync failed or did not end.
- 28: the world gives 409, 412 and 404 the same kind, as an S3 client does. So
  a design must read again to know if the compare failed.
- 13: the small scale (64 MiB and 16 MiB, 32 MiB in one call, 64 MiB of RSS)
  runs for each commit. Only the full scale is the gate.
- 17: with a wrong device result the host may check a sample only (D6). A
  sample has one item at least. So an answer for one item must be right, and
  an answer for many must be safe. A GC must lose no live object, and `get`
  must give no wrong bytes. A design with no op passes when every host path
  works, as PREREG says for N4.
