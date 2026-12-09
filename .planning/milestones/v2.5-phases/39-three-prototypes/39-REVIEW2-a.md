# Review 2 of prototype A

Commit c68fe77. Paths are below `labs/storage-lab/crates/proto-a/`.

**Result: 3 blockers, 4 high, 6 warnings.** Most old fixes are real. A5 and A6
are fixed only in part. A6 is the important one.

- **Reproduced** = a small temporary test showed it in the fault world. The test
  was deleted. "10 objects" means 10 random objects in one pack.
- **Read** = found in the code only.
- **Blocker** = committed or fsynced data is lost. **High** = data is lost in a
  rarer case, or is hidden. **Warning** = the rest.

I also ran the existing tests `properties` (82), `store` (14), `gc_retry` (1)
and the unit tests (3). All passed. So no existing test finds what is below.

| # | Severity | Finding | Sure |
|---|---|---|---|
| N1 | Blocker | One wrong byte in an open pack or log: the open deletes good data after it | Reproduced |
| N2 | Blocker | The repair of a damaged Idx file makes the next GC delete live objects | Reproduced, local and S3 layout |
| N3 | Blocker | An Idx name that a failed sync lost is trusted, and then live objects are lost | Reproduced |
| N4 | High | A failed directory sync of the old session loses a commit of the new one | Reproduced |
| N5 | High | Some real sync errors do not stop the session | Read |
| N6 | High | A Reader's `replay` gives Ok with records missing | Reproduced |
| N7 | High | One wrong byte in a local index copy makes the store unusable for good | Reproduced |
| N8 | Warning | Two `gc_begin` at once: a read object is not kept | Read |
| N9 | Warning | RAM of a GC grows with the number of dead objects | Read |
| N10 | Warning | A wrong list drops dead places from the Dead file | Read |
| N11 | Warning | Two GCs after an error, then a crash: space is never freed | Read |
| N12 | Warning | `open` says Transient, but its request can arrive later | Read |
| N13 | Warning | The parent of the store directory is never synced | Read |

## Blockers

### N1. One wrong byte in an open pack or log deletes good data
**Where:** `src/pack.rs:130-135` (the scan takes a wrong frame as the end),
`src/store.rs:398-426` (copies what is before it, then removes the old pack),
`src/journal.rs:94-103` and `:176-177` (the same for the log).

An open pack is the normal case: a local commit does not seal it.

Steps, local files:
1. Put 10 objects and commit. All is durable. End the session.
2. Flip one byte in the first record of the pack.
3. Open a Reader: all 10 objects "do not exist". No error.
4. Open a Writer: all 10 are missing, and **the pack file is removed**. Nine of
   them were good.

It is the same with and without a crash before step 2.

Log: append 5 records, `fsync`, crash, flip one byte of the segment header or of
record 0, open. `replay` gives Ok with **0 of 5** records, and the segment is
removed. A bad header also loses the number of the log.

**Contract:** "Damage never shows as does not exist." For records: `fsync`.
39-FIX-A lists this as open point 4, as "drops the records after it". It does
not say that committed objects are then reported as missing and deleted.
`damaged_store` passes because it opens the store again before it does the
damage. That open seals every pack, so no open pack is ever damaged.

**Fix:** look for a whole frame after the wrong one; if there is one, give
Corrupt. Or store the durable length at each barrier. Never remove the old file
when it has bytes that were not copied. Effort: about 1 day.

### N2. The repair of a damaged Idx file makes the next GC delete live objects
**Where:** `src/store.rs:316-319` and `:365-367`, `:382` (the new Idx has no dead
entries), `src/gc.rs:704` (a pack goes when the two counts are equal).

The GC removes a pack when "entries in the Idx" equals "dead places of the
pack". The repair writes an Idx **without** the dead entries. The Dead file
still has them. So the counts are equal too early.

Steps:
1. Put 10 objects and commit. GC with 6 live. The pack stays with 4 dead places.
2. Cut or damage the length of its Idx file.
3. Open where no local manifest is there: another S3 host, or a lost host disk.
   The repair writes an Idx with 6 entries. All 6 objects are good.
4. Commit. GC with 4 live. Dead places: 4 + 2 = 6. Idx entries: 6. **The pack is
   removed.** The 4 live objects give Corrupt, and no pack is left.

Both layouts did this (local files; blobs with AckDurable). The same code runs
for an S3 pack with no Idx file. The header of `gc.rs` says "an Idx file never
changes"; this repair breaks that.

**Fix:** put every entry of the pack in the repaired Idx, dead ones too. Compare
places, not counts. Effort: 1 to 2 hours.

### N3. An Idx name that a failed sync lost is trusted
**Where:** `src/store.rs:312-327` (an Idx that is there is trusted),
`src/local.rs:269-285`, `src/gc.rs:708-723` (punch), `src/store.rs:398`.

The A6 fix writes open packs again, but not Idx files.

Steps, local files:
1. Put 10 objects of 20 KB and commit. `gc_begin` seals the pack and writes its
   Idx. The directory sync after the Idx rename fails. The session stops.
2. Open B, **with no crash**. The Idx name is visible, so B trusts it. A later
   directory sync says Ok but does not save that name.
3. B runs a GC with object 3 dead. The GC punches object 3 in the pack.
   It stops before the manifest is saved (the test made the rename fail; a crash
   there is the same).
4. The system writes the punched bytes to disk (the test calls `sync`).
5. Power loss. The pack has a hole and no Idx.
6. Open C. `write_again` scans to the hole, stops, and removes the pack.
   **Objects 4 to 9 are live and lost.**

Without the failed manifest save the objects survived, because the manifest
still named a good index copy.

**Contract:** bytes that a failed sync did not save "are not saved for a later
session either".

**Fix:** at an open, write each Idx file that may not be durable to a new name.
Never use `write_again` for a pack that the Dead file names. The N1 fix
also helps. Effort: half a day.

## High

### N4. A failed sync of the old session loses a commit of the new one
**Where:** `src/local.rs:49-60` (the "broken" flag is per session), `lib.rs:256`
(`fsync` has no fence).

1. A puts an object. B opens on the same host and puts 4 objects.
2. A calls `fsync`. Its directory sync fails. A gets CasConflict.
3. That failed sync also marked **B's** new file names as clean.
4. B commits: its own directory sync says Ok, the commit says Ok.
5. Power loss. The head is B's head 1. **All 4 objects are missing.**

It needs an old session that still lives and a failed sync, so it is not a
blocker. On Linux the same is possible: the error goes to A's call only.
`failed_sync` uses two threads of one session, so it misses this.

**Fix:** check the fence before each sync, and leave a shared "sync failed" mark
that the newer session reads. The fence alone leaves a small window. Effort: half
a day.

### N5. Some real sync errors do not stop the session
**Where:** `src/dir.rs:19-25`, `src/local.rs:118-121`, `src/files.rs:157-164`.

Only the kind Io stops the session. But a real `fsync` can give "no space" or
"timed out". The code maps these to NoSpace and TimedOut. For TimedOut it calls
`fsync` again at once, up to 3 times. The second call can give Ok with the bytes
already dropped. NoSpace reaches the caller, whose next try can do the same. Then
`commit` gives Ok for bytes that are not on disk.

Not reproduced: the fault world defines these kinds as "nothing changed".

**Fix:** in `sync` and `sync_dir` of `DirHome`, map every error to Io.
Effort: 15 minutes.

### N6. A Reader's `replay` gives Ok with records missing
**Where:** `src/journal.rs:280-303`, `src/pack.rs:92-94` and `:120-123`.

1. Five records are fsynced. A Reader is open.
2. A thread opens Writers again and again. Each open renames the segments.
3. The Reader lists the old names. The files are gone when it reads them. A
   missing file counts as an empty one, and a Reader has no end check.

Result: 1388 right replays and **304 that gave Ok with fewer than 5 records**.

A commit that drops a full segment during a `replay` can give a false Corrupt in
the same way (read only; it needs more than one 16 MiB segment).

**Fix:** a listed file that is gone means "list again". Effort: 2 hours.

### N7. One wrong byte in a local index copy makes the store unusable
**Where:** `src/index.rs:88-95` (checks only the length of a run),
`src/store.rs:226`.

1. Put, commit, GC, commit, close.
2. Flip one byte of the `run-` file. This file is only a cache.
3. Open three times: each open works, but each `get` and each `put` gives
   Corrupt. No open makes the cache again.

This happens with local files and with the S3 layout. No data is lost, but
nobody can reach it until a person deletes the manifest by hand. The suite
permits Corrupt, so it passes.

**Fix:** on Corrupt in a run, drop it and rebuild from the Idx files. Effort:
half a day.

## Warnings (all read only)

- **N8. Two `gc_begin` at once.** `src/gc.rs:292`, `:299`, `:323`. Both calls use
  one `reads` set. The first one to finish takes it. A `get` that ran at the
  second call and ended before its step 2 is then kept by nobody. Writes are
  safe (they are held until a commit). Fix: one set per call. Effort: 1 hour.
- **N9. RAM of a GC.** `src/gc.rs:497-504`, `:584`. Each 32768 dead entries make
  one file. All of these files are open in one merge, each with one page, and
  each step looks at all of them. So the RULES.md limit "at most 64 files in one
  merge" is not true. A billion dead entries is about 30000 files and 110 MB,
  and it is very slow. Fix: merge in rounds. Effort: 2 to 3 hours.
- **N10. A wrong list drops dead places.** `src/gc.rs:578`. Only places of known
  packs go to the new Dead file. Steps: an old GC waits before its delete of P;
  a new writer gets lists without P at open and at `gc_begin`, so its Dead file
  has no P; a later list shows P, and its objects count as live; a put hits one;
  the late delete removes it. It needs wrong lists, which real S3 should not
  give. Fix: drop places only of packs that this session removed. Effort: 1 hour.
- **N11. Space is never freed.** `src/gc.rs:386-394`, `:663`. A failed
  `gc_finish`, then a second GC: both sweeps are done, and the first cleanup
  saves a manifest that also lacks the dead entries of the second. After a crash
  there, the Dead file never gets them, so their packs stay. No live object is
  lost. Fix: sweep after the old cleanups. Effort: 1 hour.
- **N12. A late request of `open`.** `src/root.rs:316-318`. When all answers are
  lost and the head is still old, `open` gives Transient ("nothing changed"). A
  request can still arrive and stop the live writer. A unit test now requires
  this result. The fix brief forbids Ambiguous here, so the owner must decide.
- **N13. The store directory itself.** `src/dir.rs:33`, `:160`. `create_dir_all`
  makes the directory, and nothing syncs its parent. On some file systems a
  power loss after the first commit can remove the whole store. Fix: sync the
  parent. Effort: 15 minutes.

## Tests that pass without a full fix

- `damaged_store`: open packs and open segments are never damaged (N1). It does
  no GC, neither before nor after the damage, so N2 cannot show.
- `failed_sync`: a new session is tested, but with no GC and second crash after
  a lost Idx name (N3), and not with an old session beside it (N4).
- A4, A12 and the A11 test of a commit test the real cause. I found no code that
  looks at test names, scale or world type.

## Known points that stay open

1. The two NotRun rows: `sweep_tolerance` (DirtyWindow) and one pair of
   `failed_sync` (AckDurable). Later results count the second one as Pass. A
   NotRun is not a Pass.
2. GC needs free space for all its copies. Pack numbers stay in RAM (A10).
3. After a wrong list, `get` can say "does not exist" for a committed object.
   This breaks the facade text on damage if a list can really be wrong.
4. A wrong byte in an open pack or log: worse than it was stated, see N1.
5. `FileStore` calls carry no epoch (R4 is "part").
6. `DirHome`: a log write that meets a takeover can give Ambiguous.
7. Blobs with DirtyWindow fail `failed_sync`; two hosts on one local disk fail.
   The default uses neither.
8. An open copies all open packs and uncovered records, and needs the space.
9. `Location::Memory` with no local space gives Unsupported.
10. Each put and log append reads the head once.

## Old findings

| Old finding | Claimed | My verdict |
|---|---|---|
| A1 old GC deletes needed packs | fixed | Fixed (retire in the head, then remove). Rest: N10, only with wrong lists |
| A2 a root number comes twice | fixed | Fixed: one head with compare and swap |
| A3 Idx with no pack | fixed | Fixed: it is removed and not used |
| A4 old local manifest | fixed | Fixed: the GC number must match |
| A5 two fsyncs at once | fixed | Part: fixed in one session, open between two sessions (N4) |
| A6 reopen after a failed sync | fixed | **Part: packs and log are written again, Idx files are not (N3)** |
| A7 late log record | fixed | Fixed, by reading |
| A8 old log over a newer head | fixed | Fixed: one position per log |
| A9 put that ends inside `gc_begin` | fixed | Fixed for puts and streams. Reads with two `gc_begin`: N8 |
| A10 RAM grows with packs | part | Part, as said. One more limit is not true (N9) |
| A11 "nothing changed" too early | fixed for the head | Fixed for commit, open for `open` (N12). A late pack does no harm |
| A12 409 and a lost upload | fixed | Fixed, by reading and its tests |
| P1 to P4 | suite | The bugs of A behind them are fixed |
| F1 to F5 | suite | F3: part, through A6. The others: no bug found in A |
| Open point 4 | open, a limit | **Open, and a blocker (N1)** |

## Not done

No Docker, no mount, no measurement, no 1 GiB or full-scale run, no real S3, no
real power loss, no Linux. The existing suite ran only in the fault world.
