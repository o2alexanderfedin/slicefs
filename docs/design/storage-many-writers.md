# Many writers in one store

Many build jobs on many hosts publish into one store at the same time. Each
build has one name. Readers on other hosts look names up and read the content.
No writer stops another one. There is no shared clock.

This replaces the one-writer contract (one epoch, one head) for publishing.

## Words

| Word | Meaning |
|---|---|
| object | bytes, named by their BLAKE3 hash |
| pack | a file of objects with a table at its end; it never changes |
| writer | one build session with a random 128-bit id |
| lease | a small value of one writer; its owner renews it |
| name | an entry that points to the root object of a build |
| tombstone | what stays in place of a deleted name |
| collector | the process that deletes what nobody needs |
| condemned | a pack that the collector wants to delete; it still can be saved |
| doomed | a pack that will be deleted for sure; nobody may use it again |

## What is in the store

| Key | Value | Who changes it |
|---|---|---|
| `pack/<writer>/<number>-<length>` | a pack | created once by its writer, deleted by the collector |
| `lease/<writer>` | the lease | its writer; the collector can end it |
| `name/<name>` | a build, or a tombstone | created once; deleted by swapping in a tombstone |
| `gc/state` | collector, round, condemned and doomed packs | the collector |

Each pack has one writer and one number, so writers share no counter. The write
log of a host is not in the store.

## What the backend gives

1. **Create** and **swap** are atomic. Exactly one of many wins.
2. A version is never used again, also when the bytes are the same.
3. A read and a list see each change that ended before they started. A list that
   runs beside a change can show it or not.
4. A change is durable when its call returns Ok.
5. **A pack id is sent one time only.** When the answer is lost and the pack is
   not there, the writer uses a new number. So a pack that was deleted can never
   come back, however late a request lands. A pack in parts is safe in another
   way: its upload is gone after it ends.
6. After a lost answer of a swap the caller reads the value. Its own mark says
   that the swap worked. A lost answer is never called "somebody else".

No rule here says how long a request can take.

## Names

- `create_once(name, value)`: the value has a random 128-bit mark. When the name
  is there, the mark says who made it.
- A name is **never free again**. A delete swaps in a tombstone, which keeps the
  mark. So a late create can never bring a deleted name back, and a writer that
  wakes up late still learns that its publish did work.
- A list shows live names only. A tombstone is shorter than each live value, and
  a list gives the lengths. Cost: one small object for each deleted name.

## Leases

A lease is `Active`, `Committing(name, value)` or `Ended`. Each change is a swap.

**Publish**

1. All packs of the writer are durable.
2. Swap the lease from `Active` to `Committing(name, value)`. From here on the
   collector counts the build as alive.
3. Create the name.
4. Swap the lease back to `Active`, or to `Ended`.

**Expire.** The collector looks at a lease again and again. When it does not
change for a set time on the collector's own clock, the writer counts as dead.
The collector first finishes a `Committing` lease: it creates the name with the
same mark. Then it swaps the lease to `Ended`. The swap fails when the writer
made any move. So a writer that only sleeps goes on when it wakes in time. One
that wakes too late gets the error `LeaseLost` and publishes nothing.

A clock that runs wrong can only expire a live writer too early. That writer
gets a clear error. No data is lost.

## Collect

One collector at a time. `gc/state` has its id and a counter that it raises.
Another one takes over with a swap when the value does not change for the set
time. A new collector drops the condemned list and deletes the doomed packs.

1. Become the collector.
2. Expire dead writers. Drop their unfinished uploads.
3. List packs. **After that** list leases. A pack of a writer with a live lease
   is not looked at. (A lease is there before the first pack of its writer.)
4. Find all live objects: from all `Committing` leases, **then** from all names.
   Follow the references.
5. Pick packs: no live object, or few live bytes, or very small. Copy the live
   objects of the last two into new packs. The collector is a writer for this,
   with its own lease. When an object is in many packs, it counts for one only.
6. **Condemn**: swap the list into `gc/state` with a new round number.
7. List the leases that are there now. Wait until each of them is gone, is
   `Ended`, or says that it saw this round.
8. Read the saved packs in all leases, then the `Committing` leases, then all
   names **again**. Follow only the new ones.
9. A condemned pack stays when a lease saved it, or when it has a live object
   that no other good pack has. "Good" means: not condemned, and its table reads.
10. **Doom** the rest: swap. From here there is no way back.
11. Delete the doomed packs. Then swap the doomed list to empty.
12. Remove an `Ended` lease when its writer has no pack and no upload.

A pack whose table does not read is damaged. It goes only when no live object is
missing. Damage never stops the deletion of packs that read well.

**A writer that sees a round** (in its renewal, under its own lock):

1. It reads `gc/state`. From now on condemned and doomed packs give no dedup hit.
2. It looks for condemned packs that it had hits in, or that it wrote itself.
3. It swaps its lease: "saw round n, saves these packs".

A hit notes its pack under the same lock, so no hit falls between 1 and 2.

**A new writer** creates its lease first, then reads `gc/state`, then lists packs.

## Why this is safe

Let P be a pack that is deleted. Let X be an object in P that a published build
needs, with no other copy. The build was published by writer W.

- W got X by a put that was a hit in P, or that stored P itself.
- **W had its lease before condemn** (seen in step 7). Then the collector waited.
  - W published before it saw the round. Its name is there before step 8, or its
    lease is still `Committing` in step 8. Both are read. X is live. P stays.
  - W saw the round first. Then P is in its saved packs, and those are read
    before the names. Or W had ended by then, and its name is there. P stays.
  - W was expired. Then its publish swap failed, or the collector made the name
    before step 8.
- **W made its lease after condemn.** Then it read the condemned list before it
  listed packs, so it had no hit in P.

So there is no such P.

## Attacks on the first proposal, and what changed

| # | Attack | Result |
|---|---|---|
| A1 | A writer sleeps between its lease swap and the create of the name. The collector finishes, somebody deletes the name, and then the old create lands. | **Hole.** The deleted build came back with its data gone. Fixed: names leave a tombstone and are never free again. |
| A2 | A collector sleeps just before a delete. A second one takes over and lets the pack live. A writer uses it. The first one wakes and deletes it. S3 cannot stop an old delete. | **Hole.** Fixed: the doomed list. Only doomed packs are deleted, and doomed is for ever. The old collector can only delete packs that nobody may use. Its swap to doomed fails after a takeover. |
| A3 | A put of a pack is sent two times. The first one lands after the pack was doomed, deleted and taken off the list. A sleeping collector then deletes it again while somebody uses it. | **Hole.** Fixed: a pack id is sent one time only. |
| A4 | The scan reads names first and leases second. A publish goes from lease to name between the two. | **Hole.** Fixed: leases first, names second, both times. |
| A5 | Saved packs are read after the names. A writer publishes and ends between the two. | **Hole.** Fixed: saved packs first, then names. |
| A6 | The collector lists leases first and packs second. A new writer comes between. Its pack looks like one of a dead writer. | **Hole.** Fixed: packs first. A writer also saves its own packs when it sees them condemned. |
| A7 | A writer lists packs before it creates its lease. The collector does not wait for it, and it uses deleted packs. | **Hole.** Fixed: lease, then `gc/state`, then packs. |
| A8 | A hit comes while the writer answers a round. | Safe: one lock for both. |
| A9 | A pack has few live objects and is copied. The copy is lost, or the round is dropped. | Safe: step 9 asks for a good copy in a pack that stays. |
| A10 | Two condemned packs have the only two copies of one object. Each one counts on the other. | **Hole.** Fixed: a pack that stays counts for the packs after it, and a condemned one does not count. |
| A11 | A collector dies in any step. | Before doom nothing is deleted. After doom the next one goes on with the same list. |
| A12 | A writer dies in any step. | Before `Committing` nothing is published. After it the collector makes the name. |
| A13 | Two writers want one name, and both answers are lost. | The mark says who won. |
| A14 | The collector makes the name for a dead writer, which then wakes up. | Same mark, so the writer learns that it did publish. |
| A15 | The create of a lease is sent two times. The second one lands after the lease was ended and removed. | A ghost lease. It never renews, so it is expired again. It costs time, not data. |
| A16 | A pack of a dead writer lands late, after its lease is gone. | It is a whole, good pack. It is used or collected like any other. |
| A17 | A live writer renews but never answers a round. | Not possible in this code: a renewal answers. A writer that hangs does not renew and is expired. |
| A18 | A reader reads a build that is deleted at that time. | It never gets wrong data. At some point it gets "not found". The collector waits a grace time between condemn and doom, on its own clock. |
| A19 | A reader has an old place of an object that a collector copied. | The read gives "not found". The reader lists the packs again and goes on. |
| A20 | A writer uses an object that it did not put, from a build that it only read. | Not safe by itself, so the API has no such call. All references of a build come from puts of that session. |
| A21 | A writer had a hit in a pack of another writer that is not published. That one dies. | Safe: its pack is condemned like any other, and the first writer saves it. |
| A22 | A round ends, and a writer that saved P is still open. The next round condemns P again. | Safe: the writer must answer each round, and its hits stay noted until it publishes. |

## A local directory

Many processes can use one directory.

- **Values.** Each swap holds a file lock, syncs the file and then its directory.
  The lock is free again when its process is killed.
- **Packs.** Each writer has a directory of its own. A pack first gets a name that
  ends in `.new`, the directory is synced, and then the name loses its `.new`.
  Only a pack without `.new` gives dedup hits, so a hit is always durable. After
  a power loss a pack can have its `.new` name. It is read like the others, but it
  gives no hits.

**Why the failed-sync marks of design C are not needed here.** A failed sync can
lose what others wrote into the same directory. Here no two live processes sync
one directory at the same time: a pack directory has one owner, and a value
directory has the lock. A failed sync breaks only the handle that saw it. A value
that such a sync may have lost can be seen, but nobody got an Ok for it. Each
later change of that value writes it again as a whole.

## Costs

| Action | Requests |
|---|---|
| open a writer | 2 values, the list of packs, one or two small reads for each pack (many at once) |
| open a reader of one name | 1 value, then the tables of the packs that the name lists |
| publish | 2 swaps and 1 create |
| renew | 1 read and 1 swap for each period |
| collect | the lists, all tables, and all nodes (not the file data) |

A pack has up to 128 MiB, so 1 TB of data is about 8,000 packs. The collector puts
small packs together, so many small builds do not make the open slow for ever.

RAM: one part of a pack, a fixed number of index entries, 10 bits per object, and
about 100 bytes per pack. The rest of the index is in temporary files.
