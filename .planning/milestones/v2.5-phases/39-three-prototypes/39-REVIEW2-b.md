# Second review of prototype B

Commit c68fe77. No product or lab code was changed. The temporary tests are
deleted. Paths are below `labs/storage-lab/crates/proto-b/src/`.

- **Reproduced**: a temporary test in the fault world showed it.
- **Read**: seen only in the code.
- Effort: S is under 1 hour, M is some hours, L is a day or more.

## Result

2 blockers, 4 high, 10 warnings. All blockers and all high ones are reproduced.

| # | Severity | Finding | How sure | Effort |
|---|---|---|---|---|
| N1 | blocker | A committed pack that got shorter is deleted, and its objects "do not exist" (B7 again) | reproduced | M |
| N2 | blocker | Two GCs in one session delete a pack before the head names it. A newer writer loses committed objects | reproduced | S |
| N3 | high | A Reader says for good that a live object does not exist, after a stream and a GC | reproduced | M |
| N4 | high | A Reader that loads beside a GC misses moved objects and says that they do not exist | reproduced | S |
| N5 | high | After a failed sync a new session reads the lost object, commits a head over it, and a crash takes it | reproduced | M |
| N6 | high | After a lost answer, `head()` shows a head that a crash takes back (W3 again) | reproduced | S |
| N7 | warning | A pack file that is gone gives "does not exist" | reproduced | L |
| N8 | warning | TimedOut at the removal of a doomed pack stops the open, after it fenced the live writer | reproduced | S |
| N9 | warning | `scan` of an old writer gives an old list with Ok | reproduced | S |
| N10 | warning | A damaged pack that heals during the last step of a GC is deleted while it is in use | read | S |
| N11 | warning | A GC can remove the good copy of an object before it copies the suspect one | read | S |
| N12 | warning | After 256 epochs with marks, old suspect packs count as synced | read | S |
| N13 | warning | A late change of this session itself can give CasConflict | read | S |
| N14 | warning | The pins grow with no limit between two commits (files and RAM) | read | S |
| N15 | warning | An error in the middle of `note_blob` leaves a pack that no GC of this session sees | read | S |
| N16 | warning | `head()` beside a commit that runs does not sync an open head change | read | S |

## The change of the coordinator (1968876)

**Right.** `backend.rs:253-259` and `274-280` skip the sync only when the space
itself says `AckDurable`. The local world is `DirtyWindow` for all spaces, and
the S3 world is `AckDurable` only for blobs and refs. The check for an earlier
failed sync comes before these calls and is still made.

- `failed_sync` passes under both models. Under AckDurable only 5 cases run:
  four for the log sync of a new session, and `Fsync beside Fsync`. That is the
  right set, because only the log makes a sync that can fail there.
- `39-FIX-B.md` is now wrong in two places. It says that B calls `sync` in an
  AckDurable space, and that the rule of `failed_sync` is open.
- The log barrier still always calls `sync`. That is also right: the log is
  always DirtyWindow.

## Tests that were run

- `cargo +1.100.0 test -p lab-proto-b --no-fail-fast`: all tests that are not
  ignored passed. `whole_suite` passes in 42 s.
- `failed_sync` alone, with each case printed: pass under both models.
- Not run: the ignored tests, clippy, fmt, the claim "21 changes broken on
  purpose", a real S3 server, Linux, the local world, full scale.

---

## Blockers

### N1. A committed pack that got shorter is deleted (B7 is not fixed)

**Where:** `store.rs:485` (the choice), `store.rs:411-414` (the delete),
`store.rs:1025-1032` (the mark), `stream.rs:106-108` (the mark that stays).

**Cause.** A short pack is deleted when the head does not call it synced. The
head has one number per epoch, the mark. The mark stops at the lowest pack that
a stream has not ended. A commit also covers packs above the mark. A pack of an
earlier session that only had a `barrier` has no mark at all.

In each case below, "harm" means: the first half of the pack file is kept.

Case 1, a stream was running. No fault is needed:
1. A long `write_stream` starts. It takes pack number 0.
2. While it runs: `put(X)` (pack 1) and `commit`, Ok. The mark is 0.
3. The process dies before the stream ends.
4. Harm pack 1. Open a Writer. `get(X)` gives `None`, and the file is gone. A
   Reader gives `None` too.

Case 2, one short fault:
1. `upload_complete` gives Transient one time. `write_stream` gives that error.
   The pack number stays in `unsure` for the whole session, although Transient
   means that nothing changed.
2. `put(X)`, `commit`, Ok. Every later pack of this session is above the mark.
3. Harm the pack of X. The next open deletes it. `get(X)` gives `None`.
   Reproduced under DirtyWindow and under AckDurable.

Case 3, the normal write log flow:
1. `put(X)`, `barrier` Ok, a log record that names X, `fsync` Ok. The process
   dies. The head got no mark, because `barrier` does not change the head.
2. A new session replays the record, reads X, and commits a head that needs X.
   This is right: `barrier` promised that X is durable.
3. Harm the pack of X. The next open deletes it. `get(X)` gives `None`.

The control case (no stream, no fault) gives Corrupt, as it should.

A second cost: a stuck mark makes every later pack suspect in the next session.
They give no dedup hit, and a GC writes them all again.

`damaged_store` passes because its stream ends well and nothing dies.

**Fix.** Never delete a short pack at an open: set it aside as Corrupt, and let
a GC remove it when all live objects are elsewhere (the code for that exists).
Then a torn put of an unfinished session costs one `bad` entry until the next
GC. If that is too strict, write the exact list of packs that are not synced
into the head. Also drop the number from `unsure` after an error that says
"nothing changed".

### N2. Two GCs in one session: a blob goes before the head names it

**Where:** `gc.rs:306-316` and `store.rs:1112-1118`.

**Cause.** `remove` adds the names to the shared `doomed` list first, and then
changes the head. `delete_doomed` reads this list with no head lock. So another
GC of the session deletes blobs whose names are not in the head. The fence of
design B is that the head names them first.

**Steps** (AckDurable, 8 of 8 runs):
1. Session S: `put(live)`, `put(dead)`, `commit`. They are in pack P.
2. Thread A: `gc_finish(t1)`. It has swept P and is inside its barrier.
3. The session calls `gc_begin`, which gives t2 and drops t1. Feed `live`.
4. Thread B: `gc_finish(t2)`. It waits for the lock of A.
5. A goes on, adds P to `doomed`, and stops before its compare and swap.
6. B finds nothing more to sweep. It calls `delete_doomed` and sends the delete
   of P. The delete is slow.
7. A new Writer opens. The head does not name P, so it loads P. It puts `dead`:
   a dedup hit on P. It commits, Ok.
8. The delete of P lands. A gets CasConflict, B gets Ok.
9. Crash, open: 0 of 3 committed objects of the new writer are there.

The old code had this too. The first review missed it ("Two GCs at once: the old
one stops at its first dead object"). Here the old GC is already past that.

**Fix.** Put the new names only into the new head value. Add them to `doomed`
after the durable swap.

---

## High

### N3. A Reader hides a live object after a stream and a GC

**Where:** `store.rs:524-532` (a pack that is loaded later wins), `store.rs:480`
(a known pack is never read again), `store.rs:1206` (the answer "missing").

**Steps** (both models):
1. A long `write_stream` starts and takes pack 0. Its first leaf is X.
2. While it runs: `put(X)` goes to pack 1. `commit`, Ok. A Reader opens: X is in
   pack 1.
3. The stream ends. Pack 0 can be seen, and it has X too. `commit`.
4. The Reader calls `head()`. It loads pack 0, and X now points there.
5. The writer runs a GC with X live. X of the writer is in pack 1. So pack 0 is
   removed.
6. The Reader: `get(X)` gives `None`, also after `head()`, until it is opened
   again. The writer and a new Reader find X.

A late pack of an older writer does the same.

**Fix.** When a pack is gone, the Reader must forget it and read the tables of
the packs that it knows again. It should also not let an older pack name win.

### N4. A Reader that loads beside a GC

**Where:** `store.rs:484` (`Found::Missing` is ignored), `store.rs:586-592` (the
head counts as loaded), `store.rs:1175-1184` (a Reader says Missing with no
second look).

**Steps** (AckDurable), at the open:
1. The Reader lists the packs, and stops before it reads the table of P.
2. A GC moves the live objects of P to pack N and removes P.
3. The Reader goes on. P is missing, and N is not in its list.
4. `get` of the live objects gives `None`.

The same happens inside `head()`: it gives head 2, and the objects of head 2
then give `None`, again and again, until a new head is there.

`stale_reads` does not see it. It calls `head()` before its reads, which loads
again, and it does not stop a Reader inside `head()`. The suite needs a case.

**Fix.** When a listed pack is missing, read the head and the list again.

### N5. A head over an object that a failed sync lost

**Where:** `store.rs:519-523`, `store.rs:1141-1208`.

**Steps** (DirtyWindow):
1. Session 1: `put(X)`. `barrier`: the sync fails with Io. The session ends. No
   crash.
2. Session 2 opens. `get(X)` gives the bytes, and `exists` is made of the same
   index. `barrier` gives Ok. `commit` gives Ok.
3. Crash. X is gone: 0 of 4 objects.

A caller that replays its log and asks for X sees that X is there, and commits
over it. The facade says: such bytes are written again, "or it does not open".
The log does this now. The packs do it only at a put or in a GC.
`failed_sync` does not test it, because its new session always puts again.

**Fix.** At the open of a DirtyWindow store, write the records of suspect packs
again (as the log does), or do not show them, or make the commit do it.

### N6. `head()` after a lost answer (W3)

**Where:** `store.rs:721-725`, `store.rs:768-774`, `store.rs:602`.

**Steps** (DirtyWindow):
1. `commit` of head 2. The swap works, but its answer is lost. The read after it
   gives Transient three times. `commit` gives Ambiguous.
2. `swap_raw` sets `dirty` back to false, because the swap "failed".
3. `head()` shows head 2. It makes no sync. So the caller takes head 2 as done.
   `barrier` gives Ok and syncs no ref.
4. Crash. The head is 1.

**Fix.** Set `dirty` whenever the end of a swap is not known.

---

## Warnings

- **N7. A pack that is gone (reproduced).** `store.rs:484`, `store.rs:554`.
  Delete one committed pack file, for example with a restore that missed it.
  The open works, and `get` gives `None`. Nothing in the head lists the packs.
  The rule of `damaged_store` only speaks of shorter and wrong files, but the
  facade says that damage never shows as "does not exist". Owner decision.
- **N8. TimedOut at an open (reproduced).** `store.rs:425-428` permits only
  Transient. TimedOut also means that nothing changed. Steps: a GC whose delete
  gets TimedOut; then an open whose delete gets TimedOut. The open gives
  TimedOut, and the live writer gets CasConflict. `again` (`backend.rs:86`) has
  the same gap for reads.
- **N9. `scan` of an old writer (reproduced).** `lib.rs:288-293` reads the head
  only when a pack is damaged. Steps: old writer, then a new writer puts 4
  objects and commits; `scan` of the old writer gives 0 ids and Ok. `get` gives
  CasConflict in the same state.
- **N10. Heal beside a GC (read).** `gc.rs:156-159`. The GC takes the names of
  the damaged packs. Before they go, a `get` that finds nothing reads the pack
  again, and now it is good. The objects are in the index and pinned. Then the
  GC removes the pack. An object that was read after `gc_begin` is gone. Put the
  check and the removal from `bad` under one lock.
- **N11. The good copy goes first (read).** `store.rs:524-529`, `gc.rs:144-151`.
  X has a suspect copy in S and a synced copy in Q. Q is found only at
  `gc_begin` (it was damaged for a short time at the open, or the list skipped
  it). `adopt` keeps S. The sweep dooms Q, and after 64 old packs `remove`
  deletes it. S is not copied yet. Crash: X is gone. `adopt` must prefer a
  synced copy.
- **N12. The floor (read).** `head.rs:202-205`. The 257th epoch with a commit
  drops the oldest mark. Then each pack of that epoch counts as synced, also one
  that a failed sync lost and that no GC wrote again. The comment says that
  later syncs saved it. The facade says that they do not.
- **N13. False CasConflict (read).** `store.rs:739-766`. A swap of this session
  is lost and is still on its way (S3). The session reads the old head and tries
  again. The late request lands just before the new swap. The session finds a
  head that it does not know and says CasConflict, although the writer in that
  head is this session and the version of the caller is not old. It should look
  at `writer` and the version, and try again.
- **N14. Pins (read).** `run.rs:205-217`, `pins.rs:53-62`. Each 8,192 ids make
  one more run. Runs are never merged. Each has one open cached page, and a GC
  looks in each of them. 100 million puts with no commit make about 12,000
  files. Merge them as the index does.
- **N15. `note_blob` (read).** `store.rs:1094-1101`. A scratch error in the loop
  leaves index entries of a pack that is not in `packs`. It can be read, but no
  GC of this session sees it.
- **N16. `head()` beside a commit (read).** `store.rs:601`. When another thread
  holds the head lock, `head()` skips the sync and shows the value. If that
  commit then fails before its swap, nobody synced what the caller saw.

## Known findings that stay open

- W1, second part: a wrong head or log record stops each open. A failure after
  the epoch is taken still fences the live writer (N8 is one way).
- W3 after a sync that failed with Io: `head()` shows a head that a crash takes
  back. Stated in `39-FIX-B.md`. N6 is a second way, not stated.
- W7: a pack whose `complete` had no answer and that lands later stays until the
  next Writer.
- B5, log file lock on S3: in the closed S3 world.
- S1, S2: need a real S3 server. S3: a dedup hit on a damaged copy.
- A wrong record keeps its pack for good. Log names in the head are never
  removed. One map entry per pack is in RAM. "No space, no open".
- An append that runs when another host opens can give Ok. The rule permits it.

## Old findings

| Old finding | Claimed | Verdict |
|---|---|---|
| B1 GC deletes a new stream pack | fixed | Fixed (read). Pack and objects get known under one lock. No test shows the old bug |
| B2 failed sync beside running calls | fixed | Fixed. Each sync, swap and removal checks again under the lock |
| B3 log position of another host | fixed | Fixed. One position per log name |
| B4 old writer on another host appends | fixed, one window | Fixed. The window is in the rule |
| B5 two opens at once | fixed | Fixed. The log lock on S3 is open |
| B6 late pack with no sync | fixed | Fixed for a put and a dedup hit. N5 is the case with no put |
| B7 shorter pack is deleted | fixed | **Not fixed** in three cases: N1 |
| W1 one file stops every open | mostly fixed | Agree. N8 is one more way |
| W2 late log record | fixed | Fixed. No bad order was found |
| W3 head after Ambiguous | partly fixed | **Partly.** N6 and N16 are not in the claim |
| W4 old writer: false Corrupt | fixed | Fixed for reads by id. `scan`: N9 |
| W5 409 | fixed | Fixed for 409. A late request: N13 |
| W6 failed sync, then a new session | fixed | **Partly.** Right for puts, GC and the log. Not for a commit with no put: N5 |
| W7 rests until the next open | partly | Agree |
| W8 `gc_feed` again | fixed | Fixed |
| S1, S2, S3 | open | Open |
| 412 at a put counts as stored | fixed | Fixed (read): the code reads the length |
| A lost answer becomes CasConflict | fixed | Fixed for the case where the head was published. N13 is another case |
| "No problem": two GCs at once (first review) | - | **Wrong**: N2 |

No code was found that looks at test names, scale or world type to pass a test.
