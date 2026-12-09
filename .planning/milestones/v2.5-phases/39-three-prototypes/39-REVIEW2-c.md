# Second review of prototype C (proto-c), commit c68fe77

Scope: all of `labs/storage-lab/crates/proto-c/src`, the fix claims in
`39-FIX-C.md`, and the barrier change in commit 1968876.

- **Reproduced** = a small temporary test in the fault world showed the bad
  result. The test is deleted.
- **Read** = I found it in the code and did not run it.

File names without a path are in `proto-c/src`. The advisor was asked once and
did not answer.

## Result

| # | Severity | Finding | Proof |
|---|---|---|---|
| N1 | Blocker | A damaged pack that heals during a GC is deleted with its live objects | Reproduced, both crash models |
| N2 | Blocker | A failed sync of an old session loses data of the new Writer, which got Ok | Reproduced: blobs and log |
| N3 | Blocker | The same fault on the ref gives one epoch twice, and then a committed object is hidden | Reproduced |
| N4 | High | One wrong read at open undoes the fix of findings 3 and 9 | Reproduced, two ways |
| N5 | High | An error while a late pack is copied leaves that pack trusted | Reproduced for a get; read for `gc_begin` |
| N6 | Warning | `log_append` gives Transient but the record stays | Reproduced |
| N7 | Warning | Each Writer open with no commit adds one more copy of the data | Reproduced |
| N8 | Warning | A lost doomed-list answer that lands late blocks every later GC | Read |
| N9 | Warning | A Reader can stay blind to a pack, or reload without end | Read |
| N10 | Warning | Scratch files can be in RAM when `/tmp` is a RAM disk | Read |
| N11 | Warning | An unknown commit can be reported as Corrupt | Read |

3 blockers, 2 high, 6 warnings. N1 and N5 are bugs of the fix code (`heal`,
`take_in` and `renew` are new). N4 is a hole in a fix. N2 and N3 are the part of
finding 9 that the fix does not reach.

## Blockers

### N1. A pack that heals during a GC is deleted

`host.rs:430-451` (`heal` takes no GC lock), `host.rs:477-478` (each miss in a
Writer calls it), `gc.rs:474-482` (the sweep copies the index),
`gc.rs:613-631` (`victims` reads the packs later).

1. Objects X are committed in pack D.
2. A Writer opens. The table of D reads wrong, so D counts as damaged.
3. `gc_begin` tries D again. It still reads wrong.
4. `gc_feed` gets X. They are live.
5. `gc_finish` takes its copy of the index. X is not in it.
6. Another thread gets an object that is not in the index. This calls `heal`.
   D reads well now, so D joins the pack list and X can be read again.
7. `gc_finish` reads the pack list. D is there, but the sweep counted no live
   byte in it. So D is deleted, and `gc_finish` gives Ok.
8. All 1,400 committed, live objects of the test are gone.

Extra facts: the damage was only temporary, and no crash is needed. The sweep
knew that live ids are missing (`missing` is true), but `victims` does not look
at that flag. A second form is read only: `heal` reads the table, the GC then
deletes D, and `heal` then adds entries that point to nothing. A later put of
such an object counts as a duplicate and its data is lost.

**Fix, small:** take the GC lock (`doomed`) in `heal` when it is called from a
miss (`begin` already has it). Read the list of packs to delete from the same
moment as the copy of the index. Remove nothing from `victims` that came later.

### N2. A failed sync of an old session loses data of the new Writer

`host.rs:176-180` (the sync locks are for one session only),
`session.rs:145-154` (a commit with a known version syncs before any epoch
check), `session.rs:277-287` (`fsync` has no epoch check).

A failed sync loses the unsaved changes of everyone, and only the caller sees
the error. The old session sees it. The new Writer does not.

Log (reproduced with both crash models, one fault):

1. Writer A is open. Writer B opens and takes over.
2. B appends a record.
3. A calls `fsync`. The sync fails. A gets Io.
4. B calls `fsync` and gets Ok.
5. Power loss. The record of B is gone.

Blobs (reproduced, DirtyWindow):

1. A commits. B opens and puts 12 objects, and some packs are written.
2. A calls `commit` with its last version. It syncs first, and the sync fails.
   A gets CasConflict, which means "nothing changed".
3. B commits and gets Ok.
4. Power loss. 8 of the 12 committed objects are gone.

The property `failed_sync` does not see this. It opens the new session after
the failed sync, or uses two threads of one session.

**Fix, medium:** check the epoch before each sync. This makes it rare, but a
race stays. To close it, sync state must be shared by the sessions of a host:
a lock and a "sync failed" mark, also between processes.

### N3. One epoch is given twice, and a committed object is hidden

`root.rs:327-345`, `session.rs:64-67`, `host.rs:248`, `host.rs:361`.

1. Writer A commits. Its ref swap is done, and it waits in the ref sync.
2. Writer B opens and takes epoch 2.
3. The sync of A fails. This loses the epoch swap of B too.
4. The ref sync of B gives Ok. B has epoch 2, but this is not durable.
5. B puts objects and calls `barrier`. It gives Ok. Its pack has number
   `2 << 32`.
6. Power loss. The epoch falls back. The next Writer C gets epoch 2 again.
7. C puts Y and commits. Its pack has the same number `2 << 32`.
8. The next open keeps one pack for each number. It picks the one of B. Y was
   committed, and now a get says "does not exist".

Steps 1 to 8 were run: 0 of 1 found, with no error. From step 6 on there is no
fault. So the rule "a pack number is never used again" (`lower.rs:28`) does not
hold after a failed ref sync.

**Fix, small to medium:** at an open, start above the highest epoch in any pack
name, and above the epoch in the doomed list. Never put two packs under one
number: keep them by number and length, or refuse to open. The full cure is N2.

## High

### N4. One wrong read at open undoes the fix for lost syncs

`host.rs:426` (`renew` drops the list of packs that were copied whole),
`gc.rs:701-712` (a data read is made once; a table read is made three times),
`host.rs:369` (at open the newer pack wins, also when only the older one is
known to be durable).

Form a, reproduced:

1. Session 1 puts 3 objects. `barrier` fails.
2. Session 2 opens. It should copy them. One read gives one wrong byte. That
   object is skipped, and the open gives Ok.
3. Session 2 puts the same objects (a hit) and commits. Ok.
4. Power loss. 2 of 3 objects are left.

Form b, reproduced. This loses an object that was durable before:

1. X is committed in pack P. A GC copies X to pack G, and the sync fails.
2. A new session opens. G wins over P. One wrong read, so G is not copied.
3. Its next GC sees nothing live in P and deletes P. Then a commit gives Ok.
4. Power loss. G is gone and P is gone. 0 of 1 found.

**Fix, small:** read again after a wrong read. If the copy still fails, use the
place in the proven pack, or fail the open. Never call a hit on an unproven
pack a duplicate, and never delete a pack because of an unproven copy.

### N5. A pack is trusted before its copy, and for good after an error

`host.rs:437-448` (`adopt`, remove from `damaged`, then `renew`),
`gc.rs:431-454` (the same order in `take_in`).

1. Session 1 puts objects. `barrier` fails. The pack is G.
2. Session 2 opens while G reads wrong, so G is not copied.
3. A get calls `heal`. G joins the index. Then the copy fails with Transient.
4. G is now a known pack. Nothing tries the copy again in this session.
5. A put of the same objects is a hit. `commit` gives Ok.
6. Power loss. 0 of 1,400 found.

`take_in` has the same hole when a list at open left G out. Also with no error,
a put between `adopt` and the end of `renew` is a hit on unproven data.

**Fix, small:** copy first, or keep a list of packs that still need a copy and
refuse hits and commits until it is empty.

## Warnings

### N6. `log_append` gives Transient, but the record stays

`log.rs:287-294`, `log.rs:309`. Two appends run at once. The second one must
read the log to see if a new Writer came. That read fails three times, and
`log_append` gives Transient. The contract says that nothing changed. But
`replay` gives both records (reproduced). A caller that tries again has the
record twice. **Fix, tiny:** give Ambiguous for any error after the append.

### N7. Opens with no commit fill the disk

`host.rs:310-313`. DirtyWindow only. The fresh copy is durable, but no one
writes this down before a commit or a GC. So the next open copies it again. Six
opens gave 2, 3, 4, 5, 6 and 7 packs (reproduced). A service that restarts in a
loop fills the disk with the size of its uncommitted data each time. **Fix,
small:** publish the proven packs at the end of an open.

### N8. A late answer for the doomed list blocks the GC

`root.rs:381-390`, `root.rs:408-411`. After 16 tries with no answer, `publish`
gives Ambiguous. The next `gc_finish` reads the old value. Then the late request
lands, and the new swap fails. The code calls this "a newer Writer" and gives
CasConflict, but this is the newest Writer. The version stays old, so each later
GC that removes a pack also fails until a new open. This is the second half of
old finding 11b. **Fix, small:** after CasConflict, look at the epoch in the
value. If it is ours, read again.

### N9. A Reader with a short list, or with a busy Writer

`host.rs:467-473`. If the list left a pack out, the Reader says "does not exist"
for live objects until the head or the doomed list changes. `sweep_tolerance`
allows this until the next `gc_begin`, but a Reader has no `gc_begin`. Also each
miss after a head change reads the tables of all packs. If the head changes
during that time, it does it again, with no end. **Fix, medium:** list once
more on a miss, read only new packs, and limit the tries.

### N10. Scratch files can be in RAM

`lower.rs:462-465`. A Reader on a local directory uses the system temp folder.
On many Linux systems this is a RAM disk. Then the index is in RAM again.
**Fix, tiny:** use a folder next to the store.

### N11. Corrupt for a commit that can have worked

`root.rs:305`. After a lost answer, a value that does not read gives Corrupt.
The commit may be there, so the kind must be Ambiguous. **Fix, tiny.**

## The barrier change (commit 1968876)

Good. `Packs::barrier` and `Roots::barrier` skip the sync when blobs are durable
at once (`lower.rs:304`, `lower.rs:328`).

- All three worlds give the same crash model to blobs and refs (fault world,
  S3 world, local world). So one flag is safe there.
- The log is not part of it. `Journal::sync` always syncs, also on S3.
- **Small risk:** the ref barrier asks about the blob space. In a world with S3
  blobs and local refs, a commit would give Ok with no ref sync. The facade text
  says that blobs and refs share one model, so this is no break today. Ask for
  `Space::Ref` there. One line.
- `39-FIX-C.md` still says "a barrier always calls `sync`". This is old now.

## Memory on the S3 server: what holds it

**Not the design.** The HTTP client and the small test server do.

I ran the server in its own process, so its memory does not count. Streams of
a few sizes, peak RSS, small runs only (a check, not a measurement):

| Stream | Design on the fault world | Plain `put` calls on the S3 world, no design | Design on the S3 world |
|---|---|---|---|
| 16 MiB | 19 MiB | 29 MiB | 36 MiB |
| 64 MiB | 22 MiB | 72 MiB | 67 MiB |
| 128 MiB | 23 MiB | 101 MiB | 112 MiB |
| 256 MiB | 25 MiB | 143 MiB | 126 MiB |

- The design holds a constant amount: two pack buffers of 8 MiB and the index.
- The S3 client path grows with the bytes sent, also with no design at all. The
  code copies each body (`s3-world/src/blob.rs:80`). Why the copies add up is
  open: buffers in the client, or freed memory that the system keeps.
- The server in the process adds the rest. It keeps all blobs as vectors.
- `bounded_memory` itself: 212 MB with the server inside, 121 MB with the
  server outside. The limit is 67 MB, so both Fail.

So `bounded_memory` on S3 says nothing about C until the S3 world is fixed. The
fix is in `s3-world`, not in proto-c.

## Tests that pass with less than a full fix

- `failed_sync`: no case with an older session that is still open (N2, N3).
- `damaged_store` and `a_lost_or_damaged_pack_does_not_stop_the_rest`: damage
  is for good, so no test has a pack that heals (N1, N5).
- `killed_process` and `failed_sync`: no fault at the read of the copy (N4).
- `an_append_that_runs_is_not_covered`: it writes into the private state of the
  log. No run has a real second thread. The code is right as far as I can see.
- Findings 11b and 18 have no test at all. The report says so.

I found no code that looks at test names, scale or world type.

## Old findings

| # | Claimed | My verdict |
|---|---|---|
| 1 | Fixed | Fixed. `gc_begin` lists again, and the open pack is flushed before a removal |
| 2 | Fixed | Fixed. Each log has its own name and position |
| 3 | Fixed | **Partly.** N4 form b loses the object with one wrong read |
| 4 | Fixed | Fixed for lost and late records. But see N2 (fsync of an old session) and N6 |
| 5 | Fixed | Fixed. `gc_begin` waits for a GC that ends |
| 6 | Fixed | Fixed. No step of a slow opener harms a newer Writer |
| 7 | Partly | Partly, as claimed. The fix brought N1. A wrong `head` or `doomed` still stops the open |
| 8a | Fixed | Fixed for a pack that goes away. Not for a short list (N9) |
| 8b, 8c | Fixed | Fixed |
| 8d | Fixed | Fixed, at a high cost (N9) |
| 9 | Fixed | **Not fixed in full.** N2, N3, N4 and N5 |
| 10 | Fixed for the GC | As claimed. Open before the next `gc_begin` |
| 11a | Fixed | Fixed |
| 11b | Fixed in code, no test | **Partly.** Right inside one call and for commits. N8 is open |
| 12 | Fixed | Fixed for proven packs. A pack with a barrier but no commit is still seen as cut (stated limit) |
| 13 | Fixed | Fixed |
| 14 | Partly | Partly, as claimed. `fresh` in the GC grows with the ids of one sweep (`gc.rs:51`) |
| 15 | Fixed | Fixed. It opens on S3 |
| 16 | Fixed | Fixed |
| 17 | Fixed | Fixed |
| 18 | Fixed in code, no test | Fixed |
| 19 | Partly | Partly, as claimed. "Good" and cut ids are samples |
| 20 | Open | Open, only space |

## What stays open

From before: 7 (a wrong ref stops the open), 9, 3, 10 (before `gc_begin`), 11b
(N8), 14 (Writer filter, pack map, ids of one sweep), 19, 20. The stated limits
of `39-FIX-C.md`. New: N1 to N11.

## Not done

No Docker, no mount, no 1 GiB run, no full scale. I did not run the 28
properties again. I ran `bounded_memory` on the tiny server two times.
