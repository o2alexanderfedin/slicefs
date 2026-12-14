# Review of prototype B (labs/storage-lab/crates/proto-b)

Commit 6fa4ee5. Read only. No test was run and no code was changed.

- **Proven** means that the code was followed line by line and the steps below lead to the bad result. Nothing was reproduced by a test.
- **Suspected** means that a fact outside the code decides.
- BLOCKER: wrong behavior or data loss. WARNING: should be fixed.
- Paths are below `crates/`. A name with no folder is in `proto-b/src/`.

## Result

| # | Class | Finding | Sure |
|---|---|---|---|
| B1 | BLOCKER | GC deletes the pack of a stream that just ended | high |
| B2 | BLOCKER | A commit that runs beside a failed sync says Ok; a GC then deletes originals | high |
| B3 | BLOCKER | Log positions of one host are used to delete the log of another host | high |
| B4 | BLOCKER | `log_append` works in an old session on another host | high |
| B5 | BLOCKER | Two opens at once on one host: the older one gets the log | high |
| B6 | BLOCKER | A commit can name an object of a late pack that was never synced | high |
| B7 | BLOCKER | A pack that got shorter is deleted with no error | high |
| W1 | WARNING | One damaged file stops every open, and the failed open stops the live writer | high |
| W2 | WARNING | A late log record is lost or replayed over a newer head | high |
| W3 | WARNING | After Ambiguous, `head()` shows a head that a crash can take back | high |
| W4 | WARNING | An old Writer gets false Corrupt or false NotFound for live objects | high |
| W5 | WARNING | S3 answer 409 looks like "another writer took over" | medium-high |
| W6 | WARNING | Failed sync, then a new session with no crash (documented) | high |
| W7 | WARNING | Uploads and packs stay behind until the next Writer open | high |
| W8 | WARNING | `gc_feed` cannot be tried again after an error | high |
| S1-S3 | | Suspected, at the end | low-medium |

## Answer to the question about log_append

**Does the facade permit it? No.**

- `facade/src/session.rs:41-44`: `log_append` is a changing call. In an older writer session it must give CasConflict and change nothing.
- `facade/src/session.rs:211-212`: sessions of older epochs can change nothing from then on.
- D1/D2 says where the log is (on the host). It does not say that an old writer may add to it. D2 relaxes nothing in the facade.
- `39-B-SUMMARY.md` (deviation 6) admits this: "The text of the facade is stricter."

**What can go wrong?** See B4 (an old writer gets Ok for writes that are then lost or come back as old data), and B3 (this happens with no old writer too). "It cannot commit" is true, but it does not protect the log.

**Why no test finds it:** `conformance/src/props/fencing.rs` uses one world. All sessions share one log and one scratch directory, so the claim file is always seen.

**Choice for the owner:** either B reads the head in `log_append` (one read per append on S3), or the facade text changes to say that the log is fenced per host. In both cases B3 must be fixed.

---

## Proven: BLOCKER

### B1. GC deletes the pack of a stream that just ended

**Where:** `stream.rs:95-103`, `store.rs:672-675`, `gc.rs:97-101`, `gc.rs:163-166`, `gc.rs:176`

**Cause:** `end()` puts the pack into `core.packs` (`note_blob`). It adds the objects to the index later, under a new lock. Between the two, GC sees a pack with no index entries, and takes that for "nothing in here counts".

**Steps:**
1. Call `gc_begin`.
2. Thread S starts `write_stream`. It is newer than `gc_begin`, so `gc_begin` does not wait for it.
3. S completes pack P. `note_blob` adds P to `core.packs`. S has not yet taken the core lock again.
4. Thread G runs `gc_finish`. It lists the packs, P too, and reads the table of P.
5. `core.index.get(oid) != Some(loc)` for each object of P. All are skipped, and `keep` is empty.
6. `keep.len() != table.len()`, so `sweep` returns true. P is doomed and deleted.
7. S goes on, adds index entries that point at P, and returns Ok.
8. The stream is gone. Reads give Corrupt. The same data put again is a dedup hit on the dead entry, so it is not stored again in this session.

A part of the pack is enough: the check is made per 256 objects, so S may get the lock between two checks.

**How wide:** small. S must be stopped while G reads the table and looks up the live set. A busy host does that. Other threads also hold the core lock during scratch reads.

**Test gap:** `tests/busy.rs` writes new 40,000 byte streams beside a GC, but never reads them back.

**Fix:** add P to `core.packs` and add its index entries under one lock.

### B2. A failed sync does not stop calls that already run

**Where:** `store.rs:438-446`, `store.rs:661-669`, `store.rs:568-570`, `gc.rs:231-252`

**Cause:** `broken` is read only at the start of a call. `barrier`, `fsync` and `remove` do not read it again after they get the lock. A failed sync leaves `*changed` true, so the next barrier syncs again and gets Ok. But the facade says that the lost bytes stay lost (`facade/src/spaces.rs:91-94`).

**Steps, commit:**
1. Threads T1 and T2 call `commit` or `barrier`. Both pass `can_write`. T1 holds the seal lock. T2 waits.
2. The sync of T1 fails with Io. The session is now `broken`.
3. T2 gets the lock. Its sync works. It swaps the head and returns Ok.
4. Crash. The pack of T1 is gone. The committed head names objects that are not there.

**Steps, GC (worse):**
1. GC has copied live objects into new pack N. N has no sync yet.
2. A commit on another thread runs the sync. It fails. N is lost at the next crash.
3. GC goes on: `remove` calls `barrier`, which now works. The head names the old packs. GC deletes them.
4. Crash. N is gone and the originals are gone. Data that was durable for a long time is lost.

**Steps, log:** two `fsync` calls at once. The first fails, the second returns Ok. After a crash the records of the second caller are not there.

**Limit:** `LocalWorld` blocks this, because its files refuse each sync after a failure (`local-world/src/disk.rs:187-202`). `FaultWorld` and the facade contract do not.

**Fix:** check `broken` again under the seal lock before each sync, before the head swap, and before each delete. Run `fsync` under a lock with the same check.

### B3. Log positions of one host are applied to the log of another host

**Where:** `head.rs:24-25`, `lib.rs:344` and `lib.rs:351`, `store.rs:311-316`, `lib.rs:314-317`

**Cause:** the head is shared. The log is per host. The head has one number, `log_from`, and no name of the host or log that the number belongs to.

**Steps, loss. No writer is stale here. This is a plain move between hosts:**
1. Host A opens (epoch 1), appends records 0 to 99, calls `fsync` (Ok), and dies before a commit.
2. Host B opens (epoch 2). Its log is empty. It appends 10 records and commits. `log_from` becomes 10.
3. Host A opens again (epoch 3). It runs `drop_before(10)` on its own log. Records 0 to 9 were synced, no commit covers them, and they are deleted for good.

**Steps, old data over new data:** in step 3, `replay` then gives records 10 to 99 of epoch 1. They go on top of the head that B made in epoch 2. The caller sees no error.

With a larger number from B, A loses all of its records.

**Contract:** breaks "After Ok, a crash keeps every record" (`facade/src/session.rs:279`). D1 only allows loss when the host disk is lost. Here the disk is fine. Multi-host is out of scope in the research notes, but S3 makes a move between hosts the normal case.

**Fix:** put a log id and its epoch in the head. Use `log_from` only for that log. When the local log has uncovered records and the head is from another log, the open must fail or ask.

### B4. An old writer on another host adds to its log and gets Ok

**Where:** `store.rs:534-554`, `store.rs:568-570`, `backend.rs:415-441`

**Steps:**
1. Host A is the writer (epoch 1). Its claim file is on its own disk.
2. Host B opens (epoch 2). `clean()` removes claim files on B only.
3. A does not call `put` or `commit`. It only appends. `claimed()` is true. `log_append` returns Ok, `fsync` returns Ok. This has no time limit.
4. A crashes or reopens. One of two things happens:
   - B committed a `log_from` above these records: A deletes them (B3). Writes that an application saw as synced are gone.
   - B did not: `replay` gives them on top of the head of B. Old writes overwrite newer ones.

**Same host too:** the claim is removed only in step two of an open. If the new writer dies between `take_epoch` and `clean` (`store.rs:307-309`), the old writer keeps its claim, and the epoch is already higher.

**Fix:** see "Choice for the owner". `fsync` needs the same check, because it is what makes the promise.

### B5. Two opens at once on one host: the older one keeps the log

**Where:** `store.rs:307-310`, `backend.rs:329-349`, `backend.rs:415-436`

**Cause:** `clean()` removes every claim but its own. It does not look at the epoch. Taking the epoch and taking the claim are two steps.

**Steps:**
1. A takes epoch 1 and pauses.
2. B takes epoch 2, cleans, and makes its claim.
3. A goes on: it cleans (this removes the claim of B and the index files of B) and makes its own claim.
4. A (old) can append and sync with Ok. B (new) gets CasConflict from each `log_append`, for good.
5. The records of A are not covered by a commit of B, so a later open replays them over the head of B. Or B appends after them and its commit covers them, and they are lost.

**On S3, two processes:** the log file lock adds a second bad result. A touches the log first, so the open of B fails with "the log is in use". Now B holds the epoch and A holds the log. No one can write until A ends.

**Fix:** put the epoch in the claim name. Remove only claims with a lower epoch. Read the head again after the claim, and fail if it changed.

### B6. A commit can name an object of a pack that was never synced

**Where:** `store.rs:370-409`, `gc.rs:94-96`, `store.rs:664`

**Cause:** `load(.., adopt = true)` takes late packs of an older writer into the index. It does not set the flag `changed`. So the next barrier does no sync.

**Steps (a store that needs a sync, two sessions):**
1. The old writer (epoch 1) hangs in the put of pack Q. The new writer (epoch 2) opens and commits. `changed` is now false.
2. The put of Q ends. Q can be seen but is not synced.
3. The new writer runs a GC. `load` adopts Q. Then `gc_finish` gives an error, for example Transient, or Corrupt from a damaged table. Q stays in the index.
4. `put(X)`, and X is in Q. Dedup hit. Nothing is staged.
5. `commit`: nothing to seal, `changed` is false, so there is no blob sync. The head is made durable. Ok.
6. Crash. Q is gone. The head names X, and X is not there.

It also works with no error in step 3, when the put comes between `load` and the sweep of Q, and all objects of Q are kept.

**Fix:** set `changed` to true when `load` adopts a pack.

### B7. A pack that got shorter is deleted with no error

**Where:** `pack.rs:199-214`, `store.rs:386`, `store.rs:404-407`

**Cause:** a pack that is shorter than its header says is called `Cut`: "a put that had no barrier". Nothing checks if a commit already covers this pack.

**Steps:**
1. A pack was sealed, synced and committed. It has 1000 objects.
2. Later the file loses its end (file system repair, bad copy, bad restore). Or it has fewer than 32 bytes.
3. A Writer opens. The result is `Cut`. The pack is deleted. The error of the delete is ignored too.
4. `get` gives `None`, which means "does not exist" and is certain. The contract wants Corrupt. The objects before the cut were still good, and now they are gone too.

This applies to packs from `put`. A stream pack that got shorter gives Corrupt, which is right for reads but stops the open (W1).

**Fix:** only call it `Cut` when the epoch and number are above a durable mark in the head. Never delete at open. Move it aside.

---

## Proven: WARNING

### W1. One damaged file stops every open, and the open stops the live writer first

**Where:** `store.rs:305-333`, `store.rs:384`, `store.rs:524-532`, `gc.rs:148-153`

`RULES.md` admits the first part. It does not say this:

1. `take_epoch` runs first. All checks come after it. So an open that fails still fences a healthy writer that is live. Each new try does it again.
2. A pack with only dead objects, or a late pack that nothing uses, has the same effect. A Reader cannot open either.
3. GC cannot remove the bad pack. `gc_finish` also stops at it, each time.
4. A Transient answer for one pack table fails the whole open. There is no retry. With many packs on S3, an open may never end well.
5. A failed delete of one doomed pack also fails the open (`store.rs:327-330`).

Files that stop it: the head (there is no older copy), any pack table, any log record from position 0 on, the start of the log.

**Fix:** check first, take the epoch last. Set a bad pack aside, report its ids as Corrupt, and go on. Retry Transient.

### W2. A log record that comes late is lost or comes back

**Where:** `store.rs:537-541`, `store.rs:572-585`, `lib.rs:331` and `lib.rs:344`

1. The old writer passes `claimed()` and is paused.
2. A new writer opens on the same host and replays. The record is not there yet.
3. The record lands. The old writer gets Ok, and `fsync` gives Ok.
   - If the new writer already appended, `read_log` skips the record, or a commit covers it. It is lost.
   - If not, no commit covers it. The next open replays it over a newer head.

`RULES.md` says "It is then replayed". That is right only in the second case. `newest` starts at 0 for each replay, so an old record that comes first in the replay is not found to be old.

**Fix:** put the epoch of the last commit in the head, and skip older records above the covered position. Check the claim again after the append.

### W3. After Ambiguous, `head()` shows a head that is not durable

**Where:** `store.rs:513-519`, `lib.rs:319-325`

1. The swap works. The sync of the ref gives Transient. `commit` gives Ambiguous.
2. The caller does what the facade says: it reads again. `head()` shows the new head. The caller takes the commit as done.
3. Nothing syncs the ref again before the next commit. `barrier` and `fsync` do not touch it.
4. Crash. The old head is back.

The log still has its records, so the loss is only for changes that were not in the log.

**Fix:** retry the ref sync when `head()` or `barrier` runs and a ref sync is open.

### W4. An old Writer session reports live objects as damaged or gone

**Where:** `store.rs:750-756`, `backend.rs:329-349`, `run.rs:108-119`

- A newer writer runs a GC and moves pack P. The old session still looks in P. `refresh` is only for a Reader. After 8 tries it gives Corrupt "a pack is missing". The object is live. The facade says: never Corrupt for a removed object (`facade/src/session.rs:195-197`).
- A newer writer on the same host runs `clean`, which removes the index files of the old session. With a local space, `get` then gives NotFound, "this is certain". It needs more than 64 Ki index entries.
- `DirScratch::read` (`backend.rs:404-409`) turns every read error into Corrupt.

**Fix:** refresh in a Writer too, or give CasConflict. Map scratch errors to Io.

### W5. S3 answer 409 looks like a lost epoch

**Where:** `store.rs:643-652`, `stream.rs:117-130`, `s3-world/src/error.rs:52`

1. The first put of a pack times out (Ambiguous), but the server still works on it.
2. The code puts again at once. AWS answers 409 while the first is in progress. The world maps that to CasConflict.
3. `put`, `barrier` or `commit` gives CasConflict. To the caller that means "another writer took over, nothing changed". A correct caller closes the session and drops its staged data.

The mapping is proven. That AWS answers 409 here is from its documentation, not from a test.

**Fix:** in `seal` and `complete`, treat CasConflict as "try again later", and check the head before saying that the epoch is old.

### W6. Failed sync, then a new session with no crash between

**Where:** `store.rs:456-464`. Documented in `RULES.md`.

Session 1 puts X, and the sync fails. Session 2 opens with no crash between, sees the pack, and gives a dedup hit for X. Its sync works and its commit gives Ok. Crash: X is gone. This breaks the promise of `commit`. It is rated here because the document calls it only a limit. `LocalWorld` protects against it inside one process.

### W7. Things that stay behind until the next Writer opens

**Where:** `stream.rs:120-127`, `stream.rs:151-154`, `backend.rs:155-173`, `store.rs:380-383`

- `upload_begin` with a lost answer, or a failed abort: the upload stays. A daemon that runs for months never cleans it.
- An old writer that starts an upload after `abort_older` ran: it stays until the next open.
- `complete` gives Ambiguous and the blob lands later: the pack has the epoch of this session, so `load` skips it. GC never finds it in this session.

Only space is lost.

### W8. `gc_feed` cannot be tried again

**Where:** `gc.rs:77-86`

A scratch write fails in the middle of a batch. `gc.last` is already moved. The same batch again gives Unsupported, "the ids go down". The GC must start again. No data is lost.

---

## Suspected

- **S1 (medium-low).** On S3, an upload part that is in flight during an abort can still be stored, as the S3 documentation says. `abort_older` does not list again after the abort. Only space is lost.
- **S2 (medium-low).** Some S3 servers (MinIO is one that I know of) list open uploads only for an exact key. Then `abort_older` finds nothing. `abandoned_uploads` on S3 was NOT RUN for this prototype.
- **S3 (medium).** A dedup hit does not check the stored bytes. When the stored copy is damaged, a put of good bytes is thrown away (`store.rs:609-611`). The code does this for certain. It is suspected only whether the project wants to accept it.

## Checked, no problem found

- **Crash order of commit:** packs, blob sync, head swap, ref sync, log drop. Right, apart from B2 and B6.
- **Compare and swap of the head:** lost answer, delayed first request, two requests in flight. A commit that lost never wins later.
- **GC fence:** the doomed list is in the durable head before a delete. A new writer reads it. Keys are never used again, so a delayed delete harms nothing. Restoring the list after an unclear swap is safe.
- **Dedup hit against GC:** the check and the pin are under one lock. `gc_begin` waits for older calls. Right, apart from B1.
- **Two GCs at once in one session:** the old one stops at its first dead object.
- **Torn put before a barrier, and torn log tail:** found. B7 is the case after a commit.
- **Memory:** a put, a read and a stream hold a fixed amount, with no growth by file size. One map entry per pack stays in RAM (documented). The whole head is read for each changing call.

## Not covered

The bench, the offload programs past the hash check, and any real S3 or Linux run. The team also did not run the local file system, S3 or Linux (`39-B-SUMMARY.md`).
