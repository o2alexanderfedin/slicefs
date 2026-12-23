# Many writers in one store

Many build jobs on many hosts publish into one store at the same time. Each
build has one name. Readers on other hosts look names up and read the content.
No writer stops another one. There is no shared clock.

This replaces the one-writer contract (one epoch, one head) for publishing.

Two kinds of entries point to content:

- A **tag** is made one time and never changes. A deleted tag leaves a
  tombstone; its name is free again after a grace time.
- A **branch** changes with each commit. It has one writer at a time.

## The one rule of coordination

Each object (chunk, file, directory, root, commit) is named by its hash. A tag or
a branch is only a pointer to a hash. So:

- **Content needs no coordination.** To write, to find or to read an object takes
  no lock, no lease, no compare and swap, and no wait for another writer. Two
  writers that store the same object only waste space; the collector drops the
  copy later. A reader checks the BLAKE3 hash of each object that it gets.
- Coordination is only for what a hash cannot say:
  1. **Move a branch**: one compare and swap of its record.
  2. **Make a tag**: one create-once.
  3. **Delete**: the collector must not delete an object that somebody is about
     to point to. Leases, condemn and rescue, and the check before a publish exist
     only for this.

| Operation | Requests that coordinate | Why |
|---|---|---|
| put an object | none | the pack has a name of this writer only (a create-once that never meets another writer: it only tells a lost answer from no answer) |
| find a copy (dedup) | none | the tables of the packs, read at the open |
| read an object | none | the hash is checked |
| open a writer | 1 create of its lease, 1 read of `gc/state` | 3 |
| renew (a writer: 15 s after the end of the last renewal) | 1 read of `gc/state`, 1 swap of the lease | 3 |
| commit to a branch | 1 swap of the branch record; 1 read for each pack that the collector moved | 1, and the check before publish (3) |
| publish a tag | 2 swaps of the lease, 1 create-once of the tag | 2, and 3: the collector sees the tag while it is not there yet |
| open a branch | 1 swap of its record | 1 |
| read a tag or a head | 1 read of its pointer; with a hold also 1 create of a lease, 1 second read, and 1 swap each 5 minutes | 3: a long read keeps its commit |
| collect | its own state, the leases, all pointers, and the doomed list | 3 |

## Words

| Word | Meaning |
|---|---|
| object | bytes, named by their BLAKE3 hash |
| pack | a file of objects with a table at its end; it never changes |
| writer | one build session with a random 128-bit id |
| lease | a small value of one writer or reader; its owner renews it |
| tag | an entry that points to a root object for ever |
| branch | an entry whose root object changes with each commit |
| commit | one swap of a branch to a new root |
| hold | a root in a lease that the collector must keep |
| tombstone | what stays in place of a deleted name |
| collector | the process that deletes what nobody needs |
| condemned | a pack that the collector wants to delete; it still can be saved |
| doomed | a pack that will be deleted for sure; nobody may use it again |
| pack key (format 11) | the 33-byte hash of the store over all bytes of a pack; the key of the pack in the store |
| snapshot object (format 11) | one object with the nodes and the location table of a snapshot; `seed`, `slicefs import`, a tag, `slicefs root clone --kind tag` and `slicefs root commit --snapshot` write one |
| pack-list object (format 11) | the paged list of the packs of a plain commit, in the form of a snapshot object; the commit record names it (field `list`) and holds no pack list (#515) |
| location table (format 11) | the list in a snapshot object that gives the pack, the offset and the length of each packed object |
| origin (format 11) | the writer id and the number in the tail of a pack or of a snapshot object |
| kept snapshot (format 11) | a snapshot object that a live commit names |

## What is in the store

| Key | Value | Who changes it |
|---|---|---|
| `pack/<h2>/<hex>` | a pack, under the hash of its bytes (the pack key) | its writer creates it one time; the collector deletes it |
| `lease/<id>` | the lease of a writer of tags, or of a reader | its owner; the collector can end it |
| `name/<tag>` | a tag, or a tombstone | created once; deleted by swapping in a tombstone |
| `branch/<branch>` | the head, and the lease of the writer of this branch | its writer; a new writer or the collector can end the lease part |
| `snap/<h2>/<hex>` | a snapshot object or a pack-list object, under the hash of its bytes | its writer creates it one time; the collector deletes it |
| `moved/<hex>` | the packs that hold the objects of a deleted pack now | the collector |
| `gc/state` | collector, round, condemned and doomed packs, condemned and doomed snapshot objects | the collector |

A store has one hash, SHA-256 or BLAKE3. The first byte of an object id names
it. A reader checks each object with the hash of the store; an id of another
hash is damage.

Each pack has one writer and one number, so writers share no counter. Two
branches share no value, so their writers never wait for each other. The write
log of a machine is not in the store.

A pack is written with one request, so there are no unfinished uploads.

**Format 11.** A pack is at `pack/<h2>/<hex>` (see
[the layout of format 11](store-format.md#store-layout-format-11)). This build
writes packs there. The tail of a pack holds its writer and its number. The key
does not hold them. A snapshot object is at `snap/<h2>/<hex>`. The engine
writes one for a tag (also the tag of `seed` and of `slicefs import`), and
for `slicefs root commit --snapshot` (`snap_make`).
A pack-list object of a plain commit is at `snap/<h2>/<hex>` too (see
[the pack-list object](store-format.md#pack-list-object)). The byte tables
of packs, snapshot objects, pack-list objects and records are in
[store-format.md](store-format.md#records).

## What the backend gives

1. **Create** and **swap** are atomic. Exactly one of many wins.
2. A version is never used again, also when the bytes are the same.
3. A read and a list see each change that ended before they started. A list that
   runs beside a change can show it or not.
4. A change is durable when its call returns Ok.
5. **A pack id is sent one time only.** When the answer is lost and the pack is
   not there, the writer uses a new number. So a pack that was deleted can never
   come back, however late a request lands.
6. After a lost answer of a swap the caller reads the value. Its own bytes say
   that the swap worked. When the old value is still there, it swaps again on the
   same version. Then the first request can never match later, so the result is
   certain. A lost answer is never called "somebody else".

No rule here says how long a request can take.

**Format 11.** The writer writes each pack and each snapshot object one time,
with `If-None-Match: *`. After an unclear answer, the writer reads its own
mark back, as today. When it finds its own mark, its own request landed, and
the write is complete. Any other 412 on a pack key or a snapshot key is an
error. (A 412 is the HTTP answer "precondition failed": the key is already
there.) This error cannot occur unless somebody wrote our bytes or the hash
is broken. A 412 never means "the same bytes are there". The values
(`name/`, `branch/`, `lease/`, `gc/`) keep the mark rule and the read-back
rule of rule 6. Rule 5 stays true: a retry takes a new number, thus new bytes
and a new key.

## Tags

- `create_once(name, value)`: the value has a random 128-bit mark. When the name
  is there, the mark says who made it.
- A delete swaps in a **tombstone**, which keeps the mark. While it is there a
  late create cannot bring the deleted name back, and a writer that wakes up late
  still learns that its publish did work.
- **The collector removes a tombstone** (owner decision, 2026-12-03) when:
  1. each writer whose lease was there when a collector first saw the tombstone
     has ended or was expired, and
  2. a grace time has passed since then, on the clock of one collector process
     (default 24 hours). A collector in another process starts to count again.
     So a short `gc` never frees a name; `gc --for` runs long enough.
  3. The removal is of the version of the tombstone only. A create in between
     wins, and nothing is removed. RustFS 1.0.7 takes the version of a delete
     only with no quotes, so a refusal is tried again with no quotes. A server
     that refuses a condition that holds keeps its tombstones: there a deleted
     name stays taken.
- Then the name is free again. A writer that stalled before the delete cannot
  make it: its lease ended, so its swap to `Committing` fails.
- **The risk that stays:** a create request that left before the delete and lands
  after the grace brings the old tag back, and its data can be gone. Then a read
  of it says "damaged". The grace bounds how late a request can be; 24 hours is
  far longer than the 2 minutes that the client gives one request.
- A list shows live names only. A tombstone is shorter than each live value, and
  a list gives the lengths. Cost: one small object for each deleted name.
- Adopt: a tag can name a commit that a reader holds, with the packs of that commit.
  The reader needs a live hold, and the root must be in those packs. The tag is
  create-once as any other.

## Leases

A lease has:

- the id of its owner, and a counter that each renewal raises,
- the last round of the collector that the owner saw, and the packs that it saves,
- the first pack number that has unpublished data (the **floor**),
- held roots,
- a tag that is being published (`Committing`), or nothing (`Active`).

Each change is a swap. A lease of a reader has only the counter and held roots.

**Publish a tag**

1. All packs of the writer are durable.
2. Swap the lease from `Active` to `Committing(name, value)`. From here on the
   collector counts the build as alive.
3. Create the tag.
4. Swap the lease back to `Active`.

A lease ends when it is removed.

**Expire.** The collector looks at a lease again and again. When it does not
change for a set time on the collector's own clock, the writer counts as dead.
The collector first finishes a `Committing` lease: it creates the name with the
same mark. Then it swaps the lease to `Ended` and removes it. The swap fails when the
writer made any move. So a writer that only sleeps goes on when it wakes in time. One
that wakes too late gets the error `LeaseLost` and publishes nothing.

A clock that runs wrong can only expire a live writer too early. That writer
gets a clear error. No data is lost.

**Hold a root** (a reader with a long read, or a writer that goes on from an old
build): swap the root into the lease. **Then** read the tag or the branch again.
When it is still the same, the root is safe until the lease ends. Else it is an
error. The collector reads the leases also after the tags and branches.

## Branches

A branch record has the head (root and commit number), and the lease of its
writer **in the same record**. So one swap decides about both:

- **Open**: swap in a new writer id. When another writer is there, it gets the
  error `BranchBusy`. When that record does not change for the set time, the new
  one takes over. (It first finishes a `Committing` tag of the old one.)
- **Commit**: make all packs durable, then one swap with the new head.
- **Renew**: one swap. It also says which round the writer saw.
- **Close**: swap the lease part out. The branch is free at once.
- **Expire** by the collector: the same swap as close.
- Fork: a new branch can start at a commit that a reader holds; its first head takes
  the packs of that commit. The reader needs a live hold, the root must be in those
  packs, and the name must be free: the head and the lease are made in one swap.

An old writer that wakes up has an old version. Its swap fails, and it gets
`LeaseLost`. A commit can use all objects of the head that it replaces.

**A writer that lives for days.** Data is safe when it is in the head, or when the
lease protects it. So a commit can let go of the protection of older data:

- Each put belongs to a generation. A commit starts a new one.
- After the commit, hits and own packs of the older generations have no protection
  of their own any more. The floor goes up.
- A stream that started before the commit and still runs keeps its generation.

So dead data of a long writer is collected while it runs. It answers each round in
its renewal, so it never stops a collector. When it hangs, it is expired.

## The journal of a machine

Each branch has a journal on the local disk of its machine. `fsync` is durable
there. When that disk is lost, the branch is at its last commit.

The record of a branch has the id of its last writer, also when it is closed. A
journal has the ids of all writers that used it. Before a writer opens the branch,
it writes its own new id into the journal and syncs it.

- The last writer of the branch is in the journal: nobody else was there in
  between. The records that no commit covers are replayed.
- It is not: another machine took over. The records must not go onto the branch.
  The journal is set aside under another name, and the caller is told where.

### Takeover of the own branch after a crash

A machine can be killed. It then leaves its lease in the record. The lease also keeps a proof of liveness. The proof shows that the old writer is dead. So the next open of the branch does not wait for `expire`.

**The proof.** The lease has up to three digests. Each digest is a keyed BLAKE3 digest (`derive_key` mode). Each digest has its own context text. All context texts start with `slicefs 2026 lease liveness v1`. Each input has its length in front. Each digest is salted with the id of the store (the `node` line of the header) and the name of the branch. So a digest says nothing about another store or another branch.

| Digest | Inputs |
|---|---|
| `kernel_file` | boot id, device and inode of the lock file, store id, branch |
| `kernel` | boot id, store id, branch |
| `machine` | machine id, store id, branch |

The opener holds the flock of the journal lock file. It makes the digests again from its own ids. Then it compares them with the old lease:

| Row | Condition | Result |
|---|---|---|
| 1 | `kernel_file` is equal. The kernel is the same, the lock file is the same, and this process holds its flock. | The old writer is dead. Take the branch at once. No machine id is necessary. |
| 2 | `machine` is present and equal on both sides. `kernel` is not equal. The machine is the same, and the boot is another. | Watch the record of the branch for one `renew` and one `poll`. If the record does not change, all processes of the old kernel are dead. Take the branch. If the record changes, a live writer holds the branch (for example a clone with the same machine id). The open gives BranchBusy and takes nothing. |
| 3 | Anything else: another machine, a copied journal folder, no boot id, no store id, a machine id on one side only, a lease with no digests. | Wait for `expire`, or use force. |

A boot id and a store id must be present. If one is missing, the lease has no digest. With a boot id and no machine id, the lease has `kernel_file` and `kernel`. Then only row 1 can apply. The `kernel` digest is necessary because `kernel_file` and `machine` cannot show the difference between two cases. These cases are "another boot" and "the same boot, another lock file". A journal folder that is copied on the same machine has another lock file. It must not look like a restart.

**The sources of the ids.** If an id is missing, its row does not apply. The code never guesses.

- Boot id: on Linux, `/proc/sys/kernel/random/boot_id`. On macOS, `kern.bootsessionuuid`. Another system gives none.
- Machine id: first the system. On Linux it is `/etc/machine-id` (or else `/var/lib/dbus/machine-id`). On macOS it is the platform UUID. If the system gives none, the file that `--machine-id-file` names is used. If that option is not set, the file that the variable `SLICEFS_MACHINE_ID_FILE` names is used. The file must hold 32 hex digits. It must be outside the store and outside the journal folder (canonical paths). A file that breaks one of these rules stops the command with an error. SliceFS never makes this file. So a copy of the store or of the journal folder never carries the id. See [the machine id](../user/machine-id.md).
- Only the CLI reads the variable. The engine gets the ids as a value.

**The lock lives as long as the writer.** The flock is the proof that no live process of this kernel uses the lock file. So the writer keeps the lock token for as long as it lives. It keeps the token also when the journal object is dropped. A writer that is dropped with no close can no longer renew. So row 1 is correct for it.

**The delete paths.** The expiry sweep, `root keep` and `root delete` use the same rule and the same watch. One call makes one watch. These paths take the journal lock first. Row 1 can show that a lease is dead. Row 2 can show it after the watch. Then the lease is ended. A tag that the dead writer started is finished first. Then the lease is cleared with a compare-and-swap on the version that was judged. Any other lease counts as live. The collector uses only row 1. It does not use the watch of row 2. It ends all other leases after `expire`. Before its rounds, `slicefs gc` ends the leases of dead branch writers. It also uses only row 1, with no watch. A writer that does not renew (the target of `rehash`) can live on a clone with the same machine id. A `seed` and an import renew their lease from a thread (`RenewThread`). Thus a seed that runs longer than `expire` keeps its packs against a collector. A `seed` or an import whose name is a live tag takes no lease: it builds the tree on hash-only fronts and writes nothing (see [the hash-only front](chunk-store.md#the-hash-only-front)). The watch can end the lease of such a writer. `root list` only reads the record. So its `mounted` column can show a dead writer until one of these calls ends the lease.

### Leases with no journal

Some leases have a lease record but no journal:

- the hold of a reader,
- a writer of tags (the collector is one),
- a branch writer with no journal lock (`root create`, `root clone`, `pin add`).

Before this change, these leases had no proof. A process that was killed left its record. A collector waited `expire` (15 min) for that record in step 2 and in step 7. Thus the first `slicefs gc` after a crash waited 15 min (nightly crash test, run 47735520841).

Now each of these leases has its own lock file on this machine. The file is `lease+<id>.lock` in the journal folder of the store. No branch key has the character `+`. Thus this name is never the name of a journal lock. The file is in the journal folder itself, not in a new folder. Thus a command that only reads a store adds no new entry to that store. For example, `rehash --dry-run` adds no new entry to its source store.

The owner is the process of the lease:

- The owner makes the file and takes its flock before it writes the record.
- The owner keeps the flock while it lives.
- The owner removes the file after it removes the record.

The proof has the same three digests. The lease id is in place of the branch name. This lock file is in place of the journal lock.

When a lease does not change, the collector does these steps:

1. It opens the lock file of the lease.
2. It tries to take the flock of the file.
3. It makes the digests again and compares them with the table above.

| Row | Result |
|---|---|
| 1 | The owner is dead. The collector ends the lease at once. |
| 2, 3, a flock that is held, or no lock file | The collector waits for `expire`. |

Row 2 is not a proof for the collector. A clone of a machine (for example a VM from one image) has the same machine id and another boot id. A hold and a follow view renew their lease about every 5 minutes (`Tuning::hold_renew_every`), not in each `renew`. The watch of one `renew` and one `poll` looks only at the lease of a branch writer, never at a hold. So the collector ends a hold in only two cases: the record does not change for `expire`, or row 1 proves that the owner is dead. After `expire`, the collector ends the lease and removes its lock file.

After the collector ends a lease, it removes the lock file. For a branch lease, it also removes the marker of the writer.

The state of the collector names the lease of its owner. Thus the next collector takes over from a killed collector at once (row 1 only). Step 2 of its round then ends the lease of the dead collector.

Limit: a collector on another machine can end a lease after `expire`. Then the lock file of that lease stays on this machine. The file is small.

**The journal home must be on a local file system.** The journal lock is a flock. A flock over NFS or SMB is not reliable.

If the kernel is the same, the new writer takes over at once. After a restart with a machine id, it takes over after about `renew` plus one poll (32 s with the default values). In all other cases it waits for `expire`, or it gets BranchBusy at once when the lock is held. While it waits, it tells the holder, the time waited and the most time after each poll.

Force: the caller takes over with no wait. It is a flag of one open. It is not a value of the store, so the collector still uses the same `expire`. The old writer gets LeaseLost at its next renew or commit. It loses only data that no commit has. The swap of the branch stays a compare-and-swap, so there is no second commit.

## Collect

One collector at a time. `gc/state` has its id and a counter that it raises.
Another one takes over with a swap when the value does not change for the set
time. A new collector drops the condemned list and deletes the doomed packs.

1. Become the collector.
2. Expire dead writers and readers.
3. List packs. **After that** list leases (and branches). A pack of a live writer
   is not looked at when its number is at the floor or higher. (A lease is there
   before the first pack of its writer.)
4. Find all live objects: from all `Committing` tags and holds, **then** from all
   tags and branch heads. Follow the references.
5. Pick packs: no live object, or few live bytes, or very small. Copy the live
   objects of the last two into new packs. The collector is a writer for this,
   with its own lease. When an object is in many packs, it counts for one only.
6. **Condemn**: swap the list into `gc/state` with a new round number.
7. List the writer leases that are there now. Wait until each of them is gone, is
   ended, or says that it saw this round.
8. Read all leases (saved packs, `Committing`, holds), **then** all tags and branch
   heads, **then** all leases again. Follow only what step 4 did not have.
   Then read the live names again. When they are not the same as in this step
   (a name was made or changed), doom nothing in this round: step 10 swaps an
   empty doomed list, and the next round tries again. The round counts as
   `skipped`.
9. A condemned pack stays when a lease saved it, or when it has a live object
   that no other good copy has. A good copy is in a pack that is not condemned
   and whose table reads, and its bytes match its object ID. Before the
   collector dooms a copy of a live object, it reads the copy that stays and
   compares it with the object ID (#719). It does not read a copy that step 5
   of this round made, because step 5 checked those bytes. When the copy that
   stays is bad, the collector records it and checks the next copy that stays.
   When no copy that stays is good, a good condemned copy stays, and its pack
   is not doomed. A copy that the round knows is bad is never the copy that
   stays. It is also never the copy that a live object counts for in step 5.
   The collector does not delete a copy only because it is bad. Its pack goes
   only by the normal rules. The collector reads only duplicates: live objects
   that have one copy in a doomed pack and one copy in a pack that stays. Such
   duplicates are rare. When more than 65536 copies in one round are bad, the
   round dooms nothing.
10. **Doom** the rest: swap. From here there is no way back.
11. Delete the doomed packs. Then swap the doomed list to empty.

**The store index.** In step 3, the collector lists the keys of the store index (`sindex/`) before the LIST of the packs. The objects that the keys name stay, and they pin no pack. In step 8, the keys are not live names. After step 10 and before the deletes of step 11, the collector builds a new base in these conditions:

- The store has no base.
- The collector dooms a pack.
- The deltas pass a limit.
- A listed pack has an object that the base and the deltas do not name.

The collector writes the manifest key last. Then it removes the keys of the merged deltas and of the older base, and then their objects. See [store-index.md](store-index.md#gc-rules).

Step 2 waits for each writer lease. The wait ends when the lease changes or counts as dead. Step 2 never waits for a hold (the lease of a reader). A hold keeps its commit while its record is there. Thus a round does not need the hold to change. The collector ends a dead hold in one of two ways. The proof of the same kernel (row 1) ends it at once. Otherwise the collector ends it when its own process saw the record unchanged for `expire`, over several rounds. The collector keeps this data in memory only, on its own clock. A new process starts with nothing. A collector that runs one round (a single `slicefs gc`) sees each hold for the first time. So it does not end a hold, unless row 1 proves that the owner is dead. A mount with `--gc-interval` and `slicefs gc --for` keep what they saw from one round to the next.

An object of a live tag, branch head or tag that is being published that does not
read stops all deletes: nobody knows what it points to. The collector says which
object it is, and tries again in each round. It goes on when the object reads
again, or when its name is deleted. A hold of a reader that points to a commit
that is gone stops nothing: its owner finds that out by itself.

A pack is damaged when its table does not read. The collector gets the writer of
a pack only from the pack tail. Thus the collector does not know the writer of a
damaged pack, and it keeps the pack. The collector never condemns or dooms a
damaged pack. Each round counts it as damaged. Damage never stops the deletion of
packs that read correctly.

**A writer that sees a round** (in its renewal, under its own lock):

1. It reads `gc/state`. Condemned and doomed packs give no dedup hit any more, also
   when they are on no list later. Only a new list of all packs ends this.
2. It looks for condemned packs that it had hits in, or that it wrote itself.
3. It swaps its lease: "saw round n, saves these packs".

A hit notes its pack under the same lock, so no hit falls between 1 and 2.

A mount of a store in a folder reads `gc/state` at each `poll` (2 s). When a round runs and the counter changes, the mount renews its lease at its next two reads. Thus steps 2 and 7 of a round beside the mount end in approximately two `poll`. They do not wait for the next fixed renewal (up to 15 s). When the counter does not change (the collector waits or died), the mount does no more extra renewals. A mount of a store at a URL does not read `gc/state` in this way, because each read is a paid request.

**A new writer** creates its lease first, then reads `gc/state`, then lists packs.

**A lazy writer** is a branch writer on a store with a store index. It creates its lease. It reads `gc/state`, the manifest key of the index and the delta keys. It lists no packs, and it reads no pack table at its open. A lookup finds the pack of an object through the deltas and the base. Then the writer reads the table of that pack one time before it uses the hit. A miss on a read, a `pin` or a `relocate` lists all packs one time. Each commit writes a delta of its new packs before the swap that names the commit. See [store-index.md](store-index.md#read-path).

**A lean writer** (`Writer::open_lean`) lists no packs and reads no table of
a pack at its open. Its order is:

1. It creates its lease.
2. It reads `gc/state`. Condemned and doomed packs give no hit, as for each
   writer.
3. It reads the location tables of the first `Tuning::dedup_snapshots`
   snapshot objects that its caller gives (newest first). It makes an
   advisory dedup map (a hint only) of the objects below
   `Tuning::small_object_max`. The map has at most
   `Tuning::dedup_map_bytes` of RAM. An entry that does not fit is dropped.
   The map and the base lookup of step 5 share one reader for each snapshot
   object.
4. A put that its index does not find asks the map. At the first hit in a
   pack, the writer reads the table of that pack one time, with no lock
   held, and adds it to its index. The lease is there before this read.
   Thus, when the writer can read the table, the pack is there, and a later
   condemn of the pack waits for this lease (A7). A pack that is gone or
   damaged gives no hit, and the put stores the object. Then the hit has the
   rules of each hit: a pack that the collector condemned or doomed gives no
   hit unless this writer noted it.

5. A put that the map does not find looks up the object in the location
   tables of the same snapshot objects (`BaseLookup`,
   `decision seed-dedup = base-snapshot-lookup`). It reads one page at a
   time through a page cache of at most `Tuning::base_page_cache_bytes`
   (32 MiB). This finds objects of all sizes, also chunks of 1 MiB and more.
   A hit has the same rules as a hit through the map: the table read of the
   pack decides.

When neither the map nor the base lookup finds an object, the put stores the
object. No data is lost. A `seed` and `slicefs import` open a lean writer
when the name of the tag is free. A repeat with the name of a live tag opens
no writer. `--dedup-from REF` (one
or more refs, newest first) gives its snapshot objects. A ref with no
snapshot object is refused before anything is written. The command prints
the counts of the lookups on stderr:
`dedup-from: N objects found in the base snapshots (R reads, U bases not read)`.

**Format 11.** The collector lists the packs and the snapshot objects. A hash
key does not name a writer. Thus the collector reads the writer id and the
number of each object from its tail (its origin). In step 3 it uses these
values to find the objects of a live writer at its floor or above. A
snapshot object that a live commit names is a kept snapshot. A kept snapshot keeps itself and each pack
that its pack dictionary names. Step 5 never picks such a pack (see
[the retention rule](store-format.md#retention)). A snapshot object that
nothing names goes through condemn, doom and delete, as a pack does.

The collector does not walk the nodes of a commit that has a snapshot object.
Each object of this commit is in a pack of its dictionary (the list of packs
in the snapshot object), and these packs stay. Sometimes a pack of the
dictionary is not in the list of step 3, because it was moved before or it
came later. Then the collector walks the commit as it walks any other commit.

A snapshot object that nothing names stays while its origin is of a live
writer at its floor or above. The origin is the writer id and the number in
the tail of the object. Such a writer builds the object now. A snapshot object
whose tail does not read stays, and each round counts it.

**Pack-list objects (D-10, #515).** A plain commit names a pack-list object
(see [the pack-list object](store-format.md#pack-list-object)). The
collector treats these objects as it treats snapshot objects:

- The list objects of a live commit (its index and each page that the index
  names) are kept, as a kept snapshot is. The collector finds them in steps
  4 and 8.
- Two consecutive commits share the pages that did not change. A shared page
  stays while one live commit names it.
- A list object that no live commit names goes through condemn, doom and
  delete. The origin floor keeps the objects of a list that a writer makes
  now, also when the writer stops between its list write and its swap.
- The collector reads a list one page at a time. It puts the packs that live
  commits name into an external sort (sorted runs in the scratch folder).
  Then it joins the sort with the stored packs in one merge walk. Thus no
  set of named packs stays in RAM.
- A read of the list of a live commit that gives damage is counted
  (`lists_damaged`). The list objects stay, and the collector walks that
  commit as any other commit.

The list of all stored packs that a round makes, and the slot table of the
packs of a plain reader, still get larger with the count of packs (#569).
A snapshot build also keeps all packs of its dictionary in RAM (#557).

Step 5 merges small packs. A pack is small when it is below one eighth of the
pack size and below half of the limit of small packs. Some packs are never
small:

- a pack with one entry of a large object
- a pack with the maximum number of entries that a pack can have

A merge of such packs gives the same number of packs as before.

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

**Format 11.** The key of a pack or of a snapshot object is the hash of its
bytes. These bytes include the writer id and the number. A retry takes a new
number. Thus the writer still sends a key one time only, and a doomed key
never comes back: the fixes of A2 and A3 stay correct. The test "a pack of a
live writer" in step 3 reads the writer and the number from the tail. A kept
snapshot only adds packs that stay. It removes no step of the proof.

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
| A20 | A writer uses an object that it did not put, from an old build. | Safe only with a hold on that build, or with `pin`, which counts as a hit. The head that a commit replaces needs none. |
| A21 | A writer had a hit in a pack of another writer that is not published. That one dies. | Safe: its pack is condemned like any other, and the first writer saves it. |
| A22 | A round ends, and a writer that saved P is still open. The next round condemns P again. | Safe: the writer must answer each round, and its hits stay noted until it publishes. |

| A23 | A round ends and the doomed list is empty again. A writer trusts the deleted pack, because it is on no list. | **Hole.** Fixed: a pack that was seen on a list gives no hits until the writer lists all packs again. |
| A24 | A swap has an unclear answer, the old value is still there, and the request lands later. | **Hole.** Fixed: swap again on the same version. |
| B1 | The writer lease and the branch are two values. The collector ends the lease and deletes the data. The writer wakes, and its branch swap still works. | **Hole.** Fixed: one record for both. |
| B2 | Machine 2 takes over. Machine 1 wakes and commits. | Its version is old. The swap fails. |
| B3 | Machine 1 sent its commit, the answer is lost, and machine 2 took over. | Machine 1 reads the record. The marks of the last 16 commits are in it, so it learns if its commit is there. |
| B4 | A writer commits and lets go of its saved packs. The collector read the saved list before, or reads it after. | Safe: head and saved list change in one swap. A reader of the record sees the old pair or the new pair. |
| B5 | A big file is being written while another thread commits. Its chunks are in an older generation. | **Hole.** Fixed: a running stream keeps its generation. |
| B6 | A commit reuses a part of the head before. The collector runs at that time. | Safe: that part is live in the old head and in the new one, and the record has one of them at each moment. |
| B7 | A reader reads a tag, and it is deleted before the reader has its hold. | The second look at the tag fails, so the reader gets "not found". |
| B8 | A reader makes its hold after the collector read the leases, and the tag is deleted before the collector reads the tags. | **Hole.** Fixed: the collector reads the leases again after the tags. |
| B9 | Machine 1 writes to its journal, machine 2 takes over and commits, machine 1 comes back. | The last writer of the branch is not in the journal. It is set aside. |
| B10 | Machine 1 takes its own branch and dies before it writes anything to its journal. | Its new id is in the journal before the swap, so the journal still fits. |
| B11 | A takeover drops a tag that was `Committing` in the record. | **Hole.** Fixed: the new writer finishes it first. |
| B12 | Two writers of one branch race to open it. | One swap wins. The other one sees a live writer. |
| B13 | A branch is deleted and made again. | A deleted branch leaves a tombstone, as a tag does, and is free again after the grace. |
| B14 | A tombstone is removed while a create runs. | The removal is of its version only, so the create wins. |
| B15 | A journal folder is copied to a second place or host while its writer lives. | The copy has another lock file, so it is row 3 (the digest `kernel_file` is not equal). The open waits, sees the renewal, and gives BranchBusy. Force evicts the live writer. The next swap of that writer fails (LeaseLost), so there is no double commit. |
| B16 | A journal folder is copied while its writer is dead. | This is row 3 again. The copy has another lock file, so it never takes the branch at once. It waits for `expire`. |
| B17 | A fork or an adopt occurs after the collector read the names, and the source is deleted. | The hold of the reader is in a lease. The collector reads the leases again after the names (B8). Thus the packs stay. This is true while the reader keeps its hold: the caller closes the reader after the call. A hold can end before the second read of the leases, with a name that came after the read of the names. The collector reads the live names again after step 8. A new or changed name then makes the round doom nothing (#325). A pin, a tag or a temporary branch of an older commit (not the head of the source) has no hold of its root. The writer of the new ref pins each object of the closure of that commit. Thus each object is a hit (A20). A pack that a round condemned or doomed gives no hit. Then the call is refused. |
| B18 | A writer hangs (`SIGSTOP`). It is not dead. | It holds its flock. So an open of the same home gives BranchBusy, also after `expire`. The sweep, `root keep` and `root delete` keep its branch. Force is the explicit way out. |
| B19 | The machine restarts, and a mount lived there. | This is row 2: the machine id is the same and the boot id is another. The open watches for one `renew` and one `poll`. Then it takes the branch. |
| B20 | The machine id is cloned (a golden image, a VM template, or one configured file on two hosts), and the clone lives. | The watch of row 2 sees the renewal of the live clone. A live writer starts a renewal half a `renew` after the end of the last renewal. No tag call holds the lock of its lease record. Thus its record changes in each watch, also when a renewal takes seconds. So the open gives BranchBusy, and the delete paths keep the branch. A clone that is paused for more than one `renew` can be evicted. Its next swap fails with LeaseLost, so there is no second commit. Each machine needs its own id. |
| B21 | A mount of a temp branch is killed. | Row 1 shows that it is dead. The expiry sweep ends its lease and removes the branch after its end time. It does not wait. A mount that lives keeps its branch. |
| B22 | A reader of the store looks for the ids of a host. | The store has only keyed digests, salted with the store id and the branch. It has no raw machine id, boot id, device or inode. It also has no raw id from a configured file. |

## A local directory

Many processes can use one directory.

- **Values.** Each swap holds a file lock, syncs the file and then its directory.
  The lock is free again when its process is killed.
- **Packs.** All writers use the same 256 directories `pack/<h2>`. A writer
  first writes a pack into `temp/` and syncs the file. Then the writer gets the
  lock `lock-pack`. While it has the lock, it does three steps: it makes sure
  that no pack has the key, it moves the file to its name with `.new` at the
  end, and it syncs the directory. Then the name loses its `.new`. When a pack
  has the key already, the write gives an error. No write replaces a pack. Only
  a pack without `.new` gives dedup hits. Thus each hit is durable. After a
  power loss, a pack can have its `.new` name. Readers read it like the other
  packs, but it gives no hits.

**Why the failed-sync marks of design C are not necessary here.** A failed sync
can lose the changes of other processes in the same directory. Here, two live
processes never sync one directory at the same time. A writer moves a pack into
a `pack/<h2>` directory and syncs it only while it has `lock-pack`. Each value
directory has its own lock. A failed sync breaks only the handle that got the
failure. Such a sync can lose a pack or a value. Readers can see that pack or
value, but no caller got Ok for it. The writer writes the pack again under a
new number, thus under a new key. Each later change of a value writes the full
value again.

## Costs

| Action | Requests |
|---|---|
| open a writer | 2 values, the list of packs, one or two small reads for each pack (many at once) |
| open a reader of one tag | 1 value, then the tables of the packs that the tag lists |
| publish a tag | 2 swaps and 1 create |
| commit to a branch | 1 swap |
| renew | 1 read and 1 swap for each period |
| collect | the lists, all tables, and all nodes (not the file data) |

A pack has up to 32 MiB (up to 64 MiB for a profile with big chunks: see below),
so 1 TB of data is about 32,000 packs. An open reads all
tables, 16 at a time: about 1 minute when a read takes 30 ms. The collector puts
small packs together, so many small builds do not make the open slow for ever.

Sizes follow the chunk profile: `Tuning::for_chunk_max(max_chunk)` gives an object
of at most `max(1 MiB, max_chunk)` and a pack of `max(32 MiB, 4 x max_chunk)`, at
most 64 MiB (the most of a backend). No object is above 16 MiB
(`Tuning::MAX_OBJECT_LIMIT`). The first put of a writer refuses a `Tuning` that
cannot hold its largest object (`BadInput`). With 16 MiB chunks the packs in RAM are
the open one and 2 in flight, 64 MiB each, and a test checks that the peak stays under 512 MiB.

RAM: two packs, a fixed number of index entries, 10 bits per object, and
about 100 bytes per pack. The rest of the index is in temporary files.

**Format 11.** With the default profile (4/8/32 KiB), 1 GiB of data gives
about 32 ordinary packs of 32 MiB. Small objects go into small packs of about
8 MiB. Each chunk of at least `large_object_min` (default 1 MiB) is one
one-entry pack. Thus 1 GiB gives at most 1,024 one-entry packs. The largest
chunk of the default profile is 32 KiB. Thus this profile makes no one-entry
packs.

## Lists

Rule 3 says that a list shows each key that was there before it started. S3 gives
this, and the local directory too (its lists take the lock of the swaps). Beside
this the collector defends itself against a list that leaves a key out:

- **Leases.** For each writer of a listed pack, the collector reads
  `lease/<writer>` directly. A writer of a branch has a marker there that names
  its branch. Thus a lease that no list shows still counts. If the branch of a
  marker does not name its writer any more, the marker is of a dead writer. The
  collector ends that marker as a lease: by its proof, or else after `expire`.
  When the collector ends the lease of a branch, it also removes the marker. A
  writer that takes a branch from a dead writer removes the marker of that
  writer. A command that ends the lease of a dead writer by its proof
  (`end_dead`) also removes it. The collector then does not wait. A takeover by
  force leaves the marker, because that writer can be alive.
- **Tags and branches.** A round lists them two times (steps 4 and 8). A name that
  one of the two lists shows stays alive.

Not defended: a tag or a branch that **no** list of a round shows. Then its data
can be deleted. A defense needs a set of names that a list cannot make smaller,
kept by the collector, and the new tags of each writer in its lease until a round
has taken them in. That is an open decision of the owner.

## Where objects are found

A reader never lists the store. A commit names all packs that have its objects:
a plain commit through its pack-list object, a snapshot commit through the
pack dictionary of its snapshot object. A
pack that the collector deletes after it copied its live objects leaves a record
`moved/<pack>` with the packs that have them now. The collector removes the record
when no live commit leads to it.

Order of a publish: packs with their tables, then the proof that each referenced
object is there (`put_node` and `pin` look for each one), then the one swap. Only
the swap makes anything visible. A reader stays at its commit. An object of a
commit that cannot be read is an error "damaged", never "does not exist".

**Format 11.** A reader of a published snapshot finds an object through the
location table of the snapshot. It checks the bytes by their hash. The index
of the engine of a writer stays the source of dedup for that writer. An
advisory dedup map (a hint only) is made from the location tables of the
snapshots that its caller gives, newest first (see "A lean writer" in
"Collect" above). `--dedup-from` of `seed` and `slicefs import` gives these
snapshots.

A reader of a snapshot commit (a tag mount, for example) copies a small
snapshot object whole into a local scratch file with one GET. A small object
has at most `Tuning::snapshot_whole_max` bytes (64 MiB by default). The
reader opens a large object with one ranged GET. It reads no pack table of
the commit (`decision one-get = snapshot-object`). It keeps the pages that
it read in a page cache of `Tuning::snapshot_cache` bytes (64 MiB by
default). It holds no lock over a backend read. When the cache is full, it removes the page
that was used least recently (LRU). Thus a page that each lookup uses, such as
the dictionary page, stays in the cache (#573).

A snapshot tag that `publish_from_with_snapshot` makes from a held plain
commit (a commit with no snapshot object) obeys the same rule.
The writer holds the packs of the dictionary until the swap of the tag. A
round can condemn a pack (mark it for delete) before the hold, and the pack
can have no `moved/` record. For such a pack, the build copies the objects
that it needs to new packs of the writer. The build does not wait for the
round. Thus a reader of a snapshot never reads a `moved/` record (see
[the retention rule](store-format.md#retention)).

## Times

| Setting | Value | Why |
|---|---|---|
| `renew` | 30 s | the watch of a restarted machine waits `renew` and one `poll` for a change of the record |
| renewal of a writer | 15 s after the end of the last one (`renew_every`, half of `renew`) | a renewal also answers the collector; a renewal that takes up to half of `renew` still lands in the watch |
| renewal of a hold | 5 min, or a third of `expire` when that is less (`hold_renew_every`) | nobody watches a hold for a takeover; each renewal is paid requests on S3 |
| `poll` | 2 s | the time between two looks of somebody who waits |
| `expire` | 15 min | must be longer than a request can take (2 min, and 4 tries) |
| `grace` | 0 | more than 0 only helps readers with no hold |
| tombstone grace | 24 h | `--name-grace` of `slicefs gc` |

All users of a store take the same `expire`. A collector that takes a shorter one
ends writers that are only slow. They get a clear error, and no data is lost.

A collection waits for a sign of life of each writer. When all writers live, it
takes about one renewal period of a writer. When one writer is dead, the time depends on its proof:

- row 1: no wait,
- row 2 and no proof: one `expire`.

## The mount and the lease

A writable mount (`slicefs mount`) renews the lease of its branch every
`renew_every` (15 s) from a thread that holds no SliceFS lock
(`slicefs::lease::RenewThread`). A reader with a hold (a mount of a tag or a
pin, a `--read-only` mount, a read-only mount of a store that this release can
only read) renews every `hold_renew_every` (5 min). The thread stops at the
unmount, before the writer gives the lease back.

- **Lease lost.** Another writer took the branch (a `--force-takeover`, or a stall
  longer than `expire`). The next renew gets `LeaseLost`; the front is failed, and
  the daemon prints `lease of branch B lost: another writer took it; new writes
  fail with EIO; unmount this mount`. Each later change (create, write, mkdir,
  commit, ...) is EIO; reads of committed data go on. The new writer holds the
  commits, so the compare-and-swap of the head keeps the old writer from changing
  it.
- **Busy.** A live writer holds the branch: the open ends with `branch B is held by
  a live writer; use --branch to mount another branch, or stop that mount`.
- **Dead writer.** The proof in the lease (see the takeover above) can show that a writer of this kernel is dead. Then the open takes the branch at once. It prints `branch B was held by writer W, a process of this kernel that ended (same boot, same journal lock); taking it at once` (issue #313). After a restart, the text says that the machine restarted and that no renew came in the time that was watched.
- **Wait.** A holder with no proof that does not renew is waited for. A writer of another home or a copy is waited for until `expire`. The watch of row 2 takes one `renew` and one `poll`. The mount prints one line at most every 10 s: `branch B is held by writer W; waiting up to M for it to renew (waited T); if that process is dead, use --force-takeover`.
- **Force.** `--force-takeover` takes the branch at once and prints `--force-takeover:
  taking branch B from writer W; that writer loses the data that no commit has`. It
  is a flag of that one open; no store value changes.

## Tests

| Test | What it does |
|---|---|
| `crates/storage-engine/tests/each_step.rs` | one fault at each single call of one actor: killed before, killed after, killed while the request is on its way, no answer, late, short sleep, long sleep |
| `crates/storage-engine/tests/model.rs` | 4 tag writers, 3 branch writers, 2 collectors, 2 readers, 1 deleter, faults from a seed |
| `crates/storage-cli/tests/processes.rs` | real processes, and some are killed |
| `crates/storage-engine/tests/takeover.rs` | the three rows of the takeover of the own branch, the delete paths, force, and the progress of a wait, on a clock that no test waits for |
| `crates/storage-engine/tests/branch_log_faults.rs` | faults of the journal (torn tail, failed sync, another machine had the branch) on a journal in RAM |
| `crates/slicefs-cli/tests/lease_tests.rs` | the mount: the renew thread keeps the lease, a lost lease turns changes into EIO and keeps reads, the busy, wait and force messages, a killed writer (a child process) and the remount on the same home, with and without force |

After each run a checker looks at the store: each tag and each head reads back
whole, each tag has one winner, no commit with Ok is lost, and in the end only
live objects are left.

By hand, longer: `MODEL_RUNS=2000`, `EACH_STEP_SEEDS=4`, `PROCESS_SECONDS=120`.
`MODEL_SEED=n` runs one seed again and prints each call.
