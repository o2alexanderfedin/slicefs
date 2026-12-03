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
| 6 | `ambiguous_outcome` | After a lost response the caller reads again and finds the whole old or the whole new head; a second try makes no second change | F | both |
| 7 | `epoch_replay` | After a crash between the head change and the log drop nothing is replayed twice and nothing is lost | F L S | both |
| 8 | `gc_pin` | An object put, put again or read after gc_begin survives; dead objects go; a crash at any step of a GC loses no live object | F L S | both |
| 9 | `gc_parked_writer` | A writer that is parked between a dedup hit and the head change loses no object to a GC that runs beside it (gate G3) | F L S | both |
| 10 | `removed_object_reads` | A reader that was open before the removal gives right bytes or a clean NotFound, as info() says; a get of a live object during a GC that moves it always works | F L S | both |
| 11 | `list_pages` | Pages give each id once, at every page size from 1 to 7, and show an object at once after its put | F L S | both |
| 12 | `fault_matrix` | NoSpace, Transient, TimedOut, SyncFails and CorruptRead each give the right error kind or succeed after a retry, and never wrong bytes; the store works after the fault ends | F | both |
| 13 | `bounded_memory` | A streamed write of 1 GiB and a read of 256 MiB hold at most 64 MiB of payload in one call and raise the peak RSS by at most 256 MiB (gate G2) | F L S | both |
| 14 | `batch_equivalence` | put, get, exists and verify give the same for batch sizes 1, 2, max_batch_items, and through the split helper over the limit | F L S | both |
| 15 | `sweep_tolerance` | A GC over a list that skips and repeats names never removes a live object and never loses a later put | F | both |
| 16 | `offload_equivalence` | For each op of info().ops the device result is equal to the host result, bit for bit; with no device op every host path works | F | both |
| 17 | `offload_refusal` | With each op set to Refuse, Fail, Wrong, Busy or LostCompletion the operation ends right, or the wrong result is found before any removal (gate G5) | F | both |
| 18 | `fencing` | Every changing call of an older epoch gives CasConflict and changes nothing; after a crash the new epoch wins | F L S | both |
| 19 | `abandoned_uploads` | After a crash in the middle of an upload, the next open as Writer leaves no abandoned upload behind | F S | AckDurable |

## Results

- `Pass`: the candidate has the property.
- `Fail`: it does not, and why. A fault that was set and never came is a Fail.
- `NotRun`: the property did not run, and why. This is never a pass. It comes
  when the world has no such fault, or when the candidate makes no call that
  the fault can change. The second one is for a person to decide: the rule
  above says that the property applies.

## Where a rule needs more words

- On L and S, properties 2, 4 and 7 crash between the calls, and property 8
  only after a GC. Property 9 parks the writer between its calls.
- 1: a design that writes by another way than the spaces of the world must add
  its bytes to the Meter.
- 9: a put that ends before `gc_begin` returns counts as put earlier. The live
  set that the caller makes after `gc_begin` must have its objects.
- 12: after a failed sync the store works again after a crash. The session
  that saw it need not go on. While a read is wrong, `Bad` is a right answer of
  `verify`.
- 13: the small scale (64 MiB and 16 MiB, 32 MiB in one call, 64 MiB of RSS)
  runs for each commit. Only the full scale is the gate.
- 17: with a wrong device result the host may check a sample only (D6). A
  sample has one item at least. So an answer for one item must be right, and
  an answer for many must be safe. A GC must lose no live object, and `get`
  must give no wrong bytes. A design with no op passes when every host path
  works, as PREREG says for N4.
