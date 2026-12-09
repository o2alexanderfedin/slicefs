# Review of prototype C (proto-c), commit 6fa4ee5

Scope: all files of `labs/storage-lab/crates/proto-c/src`, the facade contract,
and the parts of the worlds that decide if a sequence is possible.

I only read code. I ran no test and changed nothing.

- **Proven** = each step is in the code, and the fault world or the facade
  contract allows it. Not reproduced by a run.
- **Suspected** = it also needs something that I could not settle by reading.

File names without a path are in `proto-c/src`.

## Result

| # | Severity | Class | Finding | Sure? |
|---|---|---|---|---|
| 1 | Critical | BLOCKER | R8: a GC removes the only durable copy of a committed object | Proven, both crash models |
| 2 | Critical | BLOCKER | Two hosts: the log position of one host deletes the log of the other | Proven |
| 3 | Critical | BLOCKER | A GC removes the old pack while its copy is not durable | Proven for the facade contract; LocalWorld hides most of it |
| 4 | Critical | BLOCKER | R4: an append just before a new Writer gets Ok and fsync Ok, then is lost; on two hosts the old Writer is never stopped | Proven |
| 5 | High | BLOCKER | `gc_begin` during `gc_finish` drops the pins of the running GC | Proven |
| 6 | High | BLOCKER | A slow opener breaks a newer Writer (log owner, doomed list, index files, uploads) | Proven |
| 7 | High | BLOCKER | One damaged pack table stops every open | Proven |
| 8 | High | BLOCKER | A Reader says "does not exist" for live objects (four ways) | Proven |
| 9 | High | BLOCKER | After a failed sync, a new session gives dedup hits and Ok for lost bytes | Proven for the contract |
| 10 | High | BLOCKER | R8: the missing pack cannot come back for a caller that walks the tree | Proven |
| 11 | Medium | WARNING | A swap that worked can be reported as CasConflict ("nothing changed") | Proven; way b needs a late request |
| 12 | Medium | WARNING | An open deletes a pack whose length is wrong, with no check | Proven |
| 13 | Medium | WARNING | A commit can cover a record whose `log_append` has not returned | Proven order; loss depends on the caller |
| 14 | Medium | WARNING | RAM grows with the store or with the GC time | Proven |
| 15 | Medium | WARNING | Design C does not open on the S3 world, so no S3 path was tested | Proven |
| 16 | Medium | WARNING | An old live Writer loses its index files and gives NotFound | Proven |
| 17 | Low | WARNING | One missing pack stops every GC of the session | Proven |
| 18 | Low | WARNING | `adopt` can replace a fresh copy with an older unchecked one | Suspected |
| 19 | Low | WARNING | Device answers "Good", "not there" and cut ids are only sampled | Suspected |
| 20 | Low | WARNING | Lost uploads stay until the next Writer open | Proven |

## Answers to the two limits

### R4 (late put or log append)

- **Late put: it harms no head.** The pack has a number of the old epoch. The
  new Writer either lists it or takes it in at its next GC. Entries that it has
  already win. The objects are sound.
- **But the list of calls is too short.** These also write packs after a new
  Writer opened: `commit` (it flushes before its swap, `session.rs:287`),
  `barrier`, `gc_begin` (it seals, `gc.rs:273`) and `gc_finish`. A GC checks the
  epoch once (`gc.rs:315`) and then copies every pack until its publish. So
  "changes nothing" does not hold for them, but I found no loss.
- **Late log append: it loses acknowledged data.** See finding 4. On two hosts
  the append is not "just before": it works forever.

### R8 (a list at open leaves a pack out)

- **Can the GC lose such objects? Yes.** When the caller stores the object
  again in this session, the GC trusts the new copy and removes the missing
  pack. The new copy can be only in RAM. See finding 1.
- **Without a second put:** no. A pack that the session does not know is never
  a victim (`victims` reads only `st.packs`). After the GC takes it in, objects
  in the live set and pinned objects stay. But the caller often cannot make
  that live set. See finding 10.
- **Can a dedup decision rely on a missing pack?** The put itself is safe: it
  misses and stores again. The unsafe decision is the one of the GC: "X is in
  the index, so the copy in the missing pack is dead". See finding 1.
- **Can it rely on a stale pack?** Not on one that another Writer removes: the
  doomed list works (see the end). Yes on a pack whose bytes a failed sync lost
  (finding 9), and on a pack that is damaged or gone, because a hit never looks
  at the pack.

## Critical

### 1. R8: the GC removes the only durable copy of a committed object

`host.rs:259` (`adopt` keeps no entry when the id has any other place),
`gc.rs:322-330` (removal with no seal and no blob barrier before it).

**Proven. Both crash models, so also S3.**

1. X is in pack P. P is durable, and the head needs X.
2. A Writer opens. Its list leaves P out. X is not in the index.
3. `gc_begin`.
4. The caller stores the same file again. The put of X finds nothing, so X goes
   to the open pack. That pack is in RAM.
5. `gc_feed` with X in the live set.
6. `gc_finish`: the list now shows P. `adopt` finds X in the open pack, so it
   does not keep the place in P.
7. The sweep sees no live byte in P. P is published as doomed and deleted.
   With some other live objects in P, P is copied without X and then deleted.
8. The process ends before a barrier or a commit. X is gone. The head still
   needs it, and it was in the live set.

With DirtyWindow the put may also come before `gc_begin`: `begin` seals the
pack, but nobody syncs it before P is removed.

A wrong list is not the only way to step 2. `load` also skips a pack after any
NotFound (`host.rs:245`). That can be a wrong 404 for the pack, or a deleted
index file: `adopt` calls `roll`, and `roll` reads those files (finding 6).

The test for R8 does not see this: it never stores the objects again. The
property `sweep_tolerance` injects its fault after the open.

**Fix:** flush (seal and blob barrier) before each publish of a doomed list.
The seal must come after the sweep. Or let the place in the older, durable pack
win in `adopt`.

### 2. Two hosts: one host deletes the fsynced log of the other

`session.rs:59` (`drop_before(head.covered)`), `session.rs:290` (`covered`).

**Proven.** The covered log position is in the shared head. The log is on one
host, and each host counts from 0. Nothing says of which log the number is.

1. Host 1 appends records 0 to 10 and fsyncs. The head covers 5. Host 1 stops.
2. Host 2 opens. Its own log starts at position 5. It appends 100 records and
   commits. Now `covered` is 105.
3. Host 1 opens again and calls `drop_before(105)` on **its** log. This is
   durable at once. Records 5 to 10 were fsynced, no head has them, and they
   are gone. `replay` gives nothing and no error.

**Fix:** give each log a random id and store that id with `covered`. With
another id, keep the log and stop or ask. The design must say what an
uncovered log on another host means.

### 3. The GC removes the old pack while its copy is not durable

`host.rs:242` (at open the newer pack wins), `gc.rs:325-330` (only the refs are
synced before the removal).

**Proven for the facade contract (DirtyWindow).**

1. X is in P1: durable, in the head.
2. Session A copies X to G. `upload_complete` works. Before or at the blob sync
   A stops (process killed, or the sync fails). There is no machine crash, so G
   is visible but not durable.
3. Session B opens and lists P1 and G. G has the higher number, so it wins.
4. B runs a GC before its first commit or barrier. P1 has no live object.
   Nothing is copied, so `Out::finish` does not run and there is no blob sync.
5. The doomed list is published, the refs are synced, and P1 is deleted. A
   delete is durable at once.
6. Power fails. G is gone, P1 is gone, X is gone.

If the sync of A failed (EIO), a commit of B does not help: the facade says
that a later sync does not save those bytes, and B never writes G again.

**On LocalWorld today** most of this is hidden: `upload_complete` and `delete`
sync the blob directory themselves. Its comment says that this is more than the
facade asks for. After a failed directory sync and a new process it can still
happen.

**Fix:** sync the blobs before each removal. Do not let an unproven pack win at
open over an older one: after a failed sync the copy must be written again.

### 4. R4: an acknowledged log record is lost or comes back late

`session.rs:239-240` (check, then append), `session.rs:65-68`, `session.rs:275`
(`log_end`), `session.rs:245` (`fsync` has no epoch check), `root.rs:249-273`.

**Proven, same host:**

1. Writer A passes `check_journal` and stops for a moment.
2. Writer B opens, reads the log, and its caller replays it.
3. A appends record r and gets Ok. A calls `fsync` and gets Ok, because
   `fsync` does not look at the epoch. The application of A is told "saved".
4. B appends its own record, which has a higher position, and commits. The
   cover is one position, so it takes r in. `drop_before` removes r.
5. r is in no head and is never replayed. An fsynced record is lost.

If B appends nothing, r stays and the next open applies it on top of the newer
state. A frame has no epoch, so `replay` cannot tell.

**Proven, two hosts:** the owner file is local. After host 2 takes the epoch,
`log_append` and `fsync` on host 1 say Ok **without end**. RULES.md says only
"just before". The contract says CasConflict.

**Fix:** put the epoch in the frame and drop frames of an older epoch that come
after the start of a newer one. Check the shared epoch before `fsync` gives Ok.
Both need care with the order: the check must come after the sync.

## High

### 5. `gc_begin` during `gc_finish` loses pinned objects

`gc.rs:293` (`st.gc.replace`), `gc.rs:412-427` (the sweep takes the pins of
whatever GC is current), `gc.rs:337` (it checks the id only at the end).

**Proven.** It needs two GC calls at the same time in one session.

1. `gc_begin` gives ticket 1. A put of X is a dedup hit, so GC 1 pins X. X is
   not in live set 1.
2. Thread 1 is in `gc_finish(1)`, after `job()` and before the pins are read.
3. Thread 2 calls `gc_begin`. It takes no GC lock. The pins of GC 1 are gone.
4. Thread 1 reads the pins of GC 2. X is not there, so X is removed.
5. Live set 2 has X, but X is gone. A commit that needs X works anyway.

`gc_finish(1)` even gives Ok. The contract says NotFound for a dropped ticket.

**Fix:** let `begin` take the GC lock, or check `g.id == gc.0` at each place
that reads the pins.

### 6. A slow opener breaks a newer Writer

`session.rs:51-59`, `root.rs:236-246` (`take_doomed`), `root.rs:249-257`
(`take_journal`), `session.rs:92-104` (`clean`).

**Proven.** Only `take_epoch` is guarded. The steps after it do not check that
the epoch is still the newest.

B takes epoch 2 and stops. C takes epoch 3, opens and works. B goes on:

- **Log owner (same host).** B writes owner = 2. Each `log_append` of C, the
  newest Writer, gives CasConflict. The old B can append and fsync with Ok. The
  next open replays the records of B on top of the commits of C.
- **Doomed list (also two hosts).** `take_doomed` swaps with no look at the
  epoch. C has an old version now, so each GC of C that removes a pack gives
  CasConflict until a new open.
- **Index files (same host).** `clean` removes all `run-*` and `live-*` files,
  also those of C. Puts and gets of C fail with NotFound. While C still opens,
  `load` takes this NotFound for "the pack went away" (`host.rs:245`), so C
  opens with packs left out. That leads to finding 1.
- **Uploads (also two hosts).** `abort_all` drops the GC uploads of C.

**Suspected, worse:** scratch names are `run-00000000` and so on, and the
counter is per process (`index.rs:27`). A block has a hash, but not the name of
its file. If two processes share the local directory, a paused old process can
write its blocks into a file that the new process made with the same name. The
hash is right, the index is wrong, live objects look absent, and a GC removes
their packs. Closing the old one also removes the new file (`index.rs:80`).
LocalWorld allows one process per directory, so the lab cannot reach this
today. A random name per session closes it.

**Fix:** each Writer uses its own scratch prefix and owner file, and removes
only files and uploads of lower epochs. Never write a lower epoch over a higher
one. Check the epoch again at the end of the open.

### 7. One damaged pack table stops every open

`host.rs:242-248`. **Proven.**

1. One byte of the table or of the tail of any pack is damaged.
2. `read_table` gives Corrupt, and `load` passes it on.
3. No Writer and no Reader can open. All other packs are good and cannot be
   reached. No call exists that skips the pack.

A pack with no live object does this too. The GC does skip such a pack
(`gc.rs:368`), so a session that is open sees nothing, and the next start fails.
The same holds for a damaged `doomed` value (`root.rs:178`).

**Fix:** open without the pack, keep it, count and report it, let no GC remove
it, and refuse a GC while a table is not readable.

### 8. A Reader says "does not exist" for live objects

All four are **proven**. `None` and NotFound mean "certain" in the contract.

- **a. An open beside a GC** (`host.rs:242-246`). The Reader lists P1. The
  Writer finishes copy G after the page of the list, publishes, and deletes P1.
  The Reader reads the table of P1, gets NotFound, and skips it. It never saw G.
  Nothing triggers a new load, so X stays absent. The window is the time to read
  all tables.
- **b. A reload that fails** (`host.rs:518-526`). `forget` empties the index and
  then loads. After a Transient error the index stays empty or half full. Later
  gets give `None`, and no reload follows.
- **c. Two threads** (`host.rs:520-525`). While one thread reloads, the index is
  empty. A get of another thread gives `None`.
- **d. A newer commit** (`host.rs:453`). `head()` reads the newest head. The
  index is from the open. So the root of the head that the Reader just read
  gives `None`. An index miss never reloads.

**Fix:** build the new index aside and swap it in. After a miss, load once more
when the head or the doomed list changed. At open, if a pack goes away, list
again.

### 9. After a failed sync, a new session trusts the lost bytes

`host.rs:224-249` (an open takes every visible pack), `host.rs:608-617` (a dedup
hit looks only at the index).

**Proven for the facade contract (DirtyWindow).**

1. Session 1 puts X. `barrier` gives Io: the sync failed. The engine is broken.
2. The service restarts the process. The machine does not restart.
3. Session 2 opens and takes in the pack of X. It reads well.
4. Session 2 puts X and gets a dedup hit. `commit` syncs and gives Ok.
5. Power fails. X is gone, and the head needs it.

The text of the error says "open again after a restart", but nothing makes sure
of it. A restart of the process is exactly what a service manager does. In the
same way, log records that a failed fsync lost are replayed, and a new `fsync`
says Ok for them. The property `fault_matrix` always crashes the world first,
so it cannot see this. LocalWorld poisons the directory, but only until the
process ends. There the bytes of a blob are synced earlier, so only its name is
at risk.

**Fix:** record "a sync failed" in a way that a new process sees, and refuse to
open or write all packs since the last good barrier again.

### 10. R8: the missing pack cannot come back

`gc.rs:322` (the second list is read only in `gc_finish`).

**Proven.** RULES.md says the objects are missing "until the next GC". To run a
GC, the caller walks the tree from the head to make the live set. If a tree
node is in the missing pack, the walk gets NotFound and the GC does not start.
Nothing reads a list before `gc_finish`. So the store cannot heal in this
session. A caller that takes NotFound for "no children" feeds a live set that is
too small, and the GC then removes live objects.

The test passes because it knows all ids by heart.

**Fix:** read the list in `gc_begin`, or after an index miss.

## Medium

### 11. A swap that worked can be reported as CasConflict

`root.rs:121-136`. CasConflict means "nothing changed".

- **a. Proven.** The swap of A works and its answer is lost. Before A reads
  again, B takes an epoch on top. The value is now different, so A gets
  CasConflict. But the head of A is published, and B keeps it.
- **b. Needs a late request on real S3.** The first swap has no answer and is
  still on its way. The read shows the old value. A sends the swap again. The
  server does the first one, then refuses the second one. Line 124 returns that
  CasConflict with no second read.

A caller that now treats its objects as not committed can drop them from its
live set. For the doomed list, way b makes `unsure` false with an old version
(`root.rs:225`), so each later GC that removes a pack fails until a new open.

**Fix:** after one Ambiguous, read again after a CasConflict too. If the value
is not ours, give Ambiguous unless it is certain.

### 12. An open deletes a pack whose length is wrong

`host.rs:229-240`, `gc.rs:362`. **Proven.** The code takes each such pack for a
write that was cut before its barrier. A durable, committed pack that a file
system repair or a partial restore made shorter looks the same. It is deleted
for good, with no look at the head. Rescue is then not possible.

**Fix:** move it aside, or delete it only in a GC, when no live id is missing.

### 13. A commit can cover a record whose append has not returned

`session.rs:240-241`, `session.rs:275`, `session.rs:290`.

1. Thread 1 appends r5 and stops before it returns.
2. Thread 2 appends r6. `log_end` is 7. Thread 2 commits a head with r6 only.
3. `drop_before(7)` removes r5. Then thread 1 gets Ok, and its fsync gets Ok.
4. A crash before the next commit loses r5.

The order is proven. It is a loss only if the caller does not lock its appends
against its commits. The contract does not say that it must.

**Fix:** cover only up to the lowest append that still runs.

### 14. RAM is not bounded

All **proven**.

- **Reader:** `roll` does nothing (`host.rs:350`), so the whole index is one map
  in RAM. A billion objects is in the order of 100 GB.
- **GC pins:** `touched`, `fresh`, the copy `ids` and `pinned` hold each id that
  is read or put while the GC runs (`gc.rs:43-45`, `gc.rs:396-421`). A long GC
  beside a full read holds all ids.
- **Writer:** about 1.8 bytes per object for the bloom filter and the block ids
  (`index.rs:5`). That is about 1.8 GB for a billion objects.
- **Packs:** each commit or barrier with new data makes a pack. The open holds
  all of them in two maps and reads each table.

### 15. Design C does not open on the S3 world

`lower.rs:151` asks for a local space; `s3-world/src/lib.rs:144` gives `None`.
**Proven:** the open gives Unsupported. So the ambiguous answers, the uploads
and the two-host paths of C ran only on the fault world, which cannot deliver a
request late.

### 16. An old live Writer loses its index files

`session.rs:94-100`. **Proven.** A new Writer on the same host removes the
`run-*` files of an older session that is still open. Reads are not forbidden
there. A `get` that needs the file gives NotFound, which means "certain", and an
open reader gives the same.

## Low

### 17. One missing pack stops every GC

`gc.rs:568-571`: `copy_pack` skips Corrupt but passes NotFound on. A lost pack
that should be copied makes each `gc_finish` of the session fail. The kind is
NotFound, which the contract uses for a dropped ticket. **Proven.**

### 18. `adopt` can replace a fresh copy

`host.rs:258-266`: the check and the insert are two steps. A put of X in between
gets its entry replaced by the older place. The next GC then removes the good
copy. It is a loss only if the older bytes are bad; `adopt` does not check them.
**Suspected.** Fix: check `st.mem` again under the lock.

### 19. Device answers are partly trusted

`host.rs:708-713` ("not there"), `host.rs:553-563` ("Good"), `host.rs:799-807`
(cut ids): one of eight is checked. A wrong cut id is dangerous when the caller
skips a put because that id exists. Only with `Exec::Device`. **Suspected.**

### 20. Lost uploads stay until the next open

`lower.rs:215`, `gc.rs:261`. A lost answer of `upload_begin` or a failed abort
leaves an upload. Only the next Writer open removes it. **Proven**, only space.

## What I tried to break and could not

- **Doomed list against a new Writer.** The new Writer swaps it before it lists.
  So an old GC either fails or is seen. Pack numbers are not used again.
- **Dedup hit against a GC in one session.** The pin comes before the index
  read, and running calls are taken over at `gc_begin`. Sound, except finding 5.
- **Commit order.** Packs, blob sync, head swap, ref sync, then the log cut.
- **Compare and swap of the head.** A new epoch changes the version, so an old
  commit with a known version fails. Only the report can be wrong (finding 11).
- **A pack that is being written at `gc_begin`.** It is not in `st.packs` until
  it is written, so it is no victim. Its objects are for the live set.
- **A late or repeated `packs.write`.** Same name, same bytes. The pack can come
  back after a removal, but its content is right and the next GC drops it.
- **Ambiguous `upload_complete`, repeated parts, partial deletes.** Right.
- **A stream that runs at `gc_begin`.** `gc_begin` waits. The suite says that
  the live set is then the job of the caller, so I do not count it.
