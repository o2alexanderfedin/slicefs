# Review A: prototype A, and two changed conformance rules

Commit 6fa4ee5. I read the code only. I ran no test, made no build, and changed no file except this one.

- **Proven** = I followed the steps line by line through the code at this commit. Nothing was run.
- **Suspected** = it also needs outside behavior that I did not confirm.
- **BLOCKER** = data loss, a false "Ok", or a gate that does not check its rule. **WARNING** = the rest.
- A and B are two Writer sessions. B opens later, so it is the new epoch and A is the old one.
- A "dedup hit" is a `put` of bytes that the store has already, so nothing is written.

Paths are below `labs/storage-lab/crates/`. "Facade" is `facade/src/session.rs`.

## Summary

| # | Severity | Finding | Sure |
|---|---|---|---|
| A1 | BLOCKER | An old GC deletes packs that the new writer needs | Proven |
| A2 | BLOCKER | A root number can be used twice: a false commit Ok, and an old writer that comes back | Proven |
| A3 | BLOCKER | An Idx file with no pack is trusted: later puts are lost | Proven |
| A4 | BLOCKER | On S3, an old local manifest brings dead objects back | Proven |
| A5 | BLOCKER | Two fsyncs at once: one returns Ok too early | Proven |
| A6 | BLOCKER | Reopen after a failed sync trusts bytes that are not on disk | Proven |
| P1 | BLOCKER | `gc_parked_writer` never checks "put runs at gc_begin" for A, and still says Pass | Proven |
| P2 | BLOCKER | `gc_parked_writer` never does "hit, then GC starts, then publish" | Proven |
| A7 | WARNING | An old writer can make the log impossible to open or replay | Proven |
| A8 | WARNING | On S3, an old local log is replayed over a newer head | Proven |
| A9 | WARNING | A put that ends inside `gc_begin` is not pinned | Proven |
| F1-F5 | WARNING | `fault_matrix` is looser than its own rule | Proven |
| A10 | WARNING | RAM grows with the number of packs | Proven |
| A11 | WARNING | On S3, "nothing changed" is reported when that is not certain | Part |
| A12 | WARNING | On S3, a 409 on completing an upload is reported as a lost race | Part |

**One root cause covers A1, A2, A3 and A7:** the fence is checked once, at the start of a call. The storage calls after it carry no epoch. `proto-a/RULES.md` R4 admits this, but says only that an old call "cannot write over a file of the newer session". It does not say that an old call can **delete** files that the newer session uses.

---

# Part 1: prototype A

## Proven

### A1. BLOCKER: an old GC deletes packs that the new writer needs
**Where:** `proto-a/src/gc.rs:209` (the only fence of `gc_finish`), `gc.rs:377-382` and `:395-398` (removal), `gc.rs:518-526` (orphans).

Case 1, live data is lost and no dedup hit is needed:
1. A calls `gc_finish`. The fence passes at line 209.
2. A copies the live objects of pack P to a new pack N. N is not sealed yet.
3. B opens and loads its index. It finds these objects in P. On S3, N is not visible yet.
4. A seals N, then removes P. No fence is checked.
5. B reads a committed object: P is gone, so `get` gives Corrupt.
6. B runs a GC. N has a lower number than B's boundary, and B does not know N, so B deletes pack N. The last copy is gone.

Case 2, a dedup hit is lost:
1. A is in `gc_finish`, after its fence. Object X is dead for A.
2. B opens, puts X (a dedup hit in P) and commits a head that needs X.
3. A removes P. B's committed X is lost.

**Window:** the rest of `gc_finish`, which can be minutes on S3. On one host it is smaller: B's open deletes A's spool files (`local.rs:305`). A can still continue with the pages it holds in RAM. With S3 and two hosts, nothing stops A.

**Contract:** Facade, `Candidate::open`: "the sessions of older epochs can change nothing from then on". S3-04 asks for retire-then-purge with a grace bound. Prototype A deletes at once and has no grace.

**Fix:** retire first, purge only after the grace bound, and check the epoch again before each delete.

### A2. BLOCKER: a root number can be used twice
**Where:** `proto-a/src/store.rs:325` (a commit removes the older root), `store.rs:606`, `root.rs:141` (create if free), `store.rs:596-607`.

The compare-and-swap is "create the next root number if it is free". But older root files are removed, so a used number becomes free again.

1. The root is 5. A calls `commit`. The fence passes, and A waits in `barrier`.
2. B opens: it publishes 6 and removes 5.
3. B commits: it publishes 7 and removes 6.
4. A creates root 6. The name is free, so it works. **A's commit returns Ok, but the head is B's 7.** A's commit is lost.
5. A's `fence` now looks for file 6, which exists. **A is no longer fenced.** It can put, and it can run a GC that deletes B's packs.

Same hole in `take_over`: C lists root 5. D opens (6) and commits (7, removes 6). C then creates 6. C and D now have the **same epoch**, so also the same file numbers. On S3, `write_idx` overwrites with no condition, so one can replace the Idx file of the other.

**Tests:** `fencing` calls the sessions one after the other. `head_cas_race` uses one session.

**Fix:** use one head key with `IfMatch`. Or never free a number, and check after a publish that it is still the highest.

### A3. BLOCKER: an Idx file with no pack is trusted
**Where:** `gc.rs:518-526` (removes only the pack), `store.rs:162-173` (loads each Idx and does not check its pack), `lib.rs:228` with `store.rs:402` (`barrier` has no fence).

1. S3. A has staged objects, X among them, in pack Pa. Nothing is uploaded.
2. A is in `commit` after its fence, or calls `barrier` later. `barrier` has no fence.
3. B opens and loads. Pa is not on S3 yet.
4. A uploads Pa and Idx Pa. A's commit then fails, correctly. Both files stay.
5. B's GC finds pack Pa unknown and deletes it. **It leaves Idx Pa.**
6. C opens. Idx Pa is loaded in front of the other runs.

Results in C:
- X is nowhere else: `put(X)` is a dedup hit, writes nothing, and the commit returns Ok. **X is lost.**
- X was stored again in pack Pb, and the manifest covers Pb: the false entry hides the good one, so `get` gives Corrupt. The next GC treats the Pb copy as the older one and **deletes the good copy** (`gc.rs:262-268`).

Case "late `barrier`" needs two hosts, because on one host B's open deletes A's staging files. Case "commit in flight" needs only that A read its staged bytes before B's open.

**Fix:** remove Idx with the pack in `sweep_orphans`. At load, ignore an Idx whose pack is missing. Fence `barrier` where it publishes files.

### A4. BLOCKER: on S3, an old local manifest brings dead objects back
**Where:** `store.rs:157-171`, `index.rs:55-74`. Run and Manifest are on the host disk only (`files.rs:59-63`).

1. Host 1 has a manifest. Its run lists X in pack P. Host 1 closes.
2. Host 2 opens the same S3 store. Its GC removes X and P. Host 2 closes.
3. Host 1 opens. The manifest has a good checksum, so it is used. No code compares its packs with the packs on S3.
4. `put(X)` is a dedup hit. The commit returns Ok. **X is lost.**

**Tests:** `the_store_comes_back_when_the_host_disk_is_lost` deletes the local files. No test keeps them and lets them get old. A fault world has only one local space.

**Fix:** put the epoch in the manifest, and drop it when another epoch opened the store since.

### A5. BLOCKER: two fsyncs at once, one returns Ok too early
**Where:** `proto-a/src/local.rs:139-148`.

`sync_names` clears `dir_dirty` **before** it calls `sync_dir`.

1. Thread 1 appends the first record of a new log segment. `dir_dirty` is true.
2. Thread 1 calls `fsync`. It syncs the file, clears the flag, and starts `sync_dir`, which is slow.
3. Thread 2 appends a record and calls `fsync`. It syncs the file, sees the flag is false, and **returns Ok**.
4. Power fails before `sync_dir` of thread 1 ends. The file name is lost, so thread 2's record is lost.

The same holds when thread 1's `sync_dir` fails. `Session::barrier` has the same hole for a new pack. `commit` is safe in the fault world, because its publish does its own directory sync.

**Window:** each new segment. A commit that covers the whole log drops its segments, so a new one starts after each such commit. That is the pattern of W3.

**Fix:** hold a lock over "check flag, sync, clear flag".

### A6. BLOCKER: reopen after a failed sync trusts bytes that are not on disk
**Where:** `store.rs:180-206` (seal, scan, write Idx), `local.rs:242-252`, `journal.rs:50-51`.

Trace in the fault world, local files:
1. `put(X)`, then `barrier`. The sync fails. The session is broken, as intended.
2. The daemon restarts. There is **no power loss**.
3. Open: `seal` syncs the pack again and gets Ok, because the failed sync marked the bytes clean (`world/src/local.rs:152-160`).
4. The scan reads X (the bytes are still in the cache) and writes a durable Idx entry.
5. `put(X)` is a dedup hit. `commit` returns Ok.
6. Power fails. The pack is zeros. **The head needs X, and X is lost.** The Idx still lists X, so a later `put(X)` does not repair it.

38-03-SUMMARY says "the process must stop there". But a process restart is exactly this case, and no conformance test reopens without a crash after `SyncFails` (see F3).

**Fix:** write the bytes of an unsealed pack again to a new file at open, then sync that file.

### A7. WARNING: an old writer can make the log impossible to open or replay
**Where:** `store.rs:573-576`, `journal.rs:57-60`, `journal.rs:156-160`.

1. A's `log_append` passes its fence at position n.
2. B opens on the same host. It also takes n as its next position.
3. A writes record n and returns Ok. B writes its own record n.
4. The next open finds n twice. If n is above the covered position, the open fails with "journal: gap". If n is equal to it, the open works but `replay` fails with "replay: gap".

The window is short: between the fence and the write. The damage stays until the files are repaired by hand or a commit covers these records.

### A8. WARNING: on S3, an old local log is replayed over a newer head
**Where:** `store.rs:585-589`, `journal.rs:45-77`.

1. Host 1 has fsynced records 10 to 14. The head covers everything below 10.
2. Host 2 opens, has no log, starts at 10, writes two records and commits. The head covers everything below 12.
3. Host 1 opens. `replay` gives its own old records 12, 13 and 14 as if they came after host 2's commit. 10 and 11 are missing.

D1 says "the store rolls back to the last commit" for a lost disk. It does not allow half of an old log on top of a newer head. Segments carry no epoch that replay checks.

### A9. WARNING: a put that ends inside `gc_begin` is not pinned
**Where:** `gc.rs:145-172`. The list of running calls is read at line 162, after the wait for streams (149), after the GC lock (150) and after `seal_for_gc` (154), which uploads on S3.

1. A put with a dedup hit runs. `gc_begin` is called.
2. `gc_begin` is in `seal_for_gc`. The put returns.
3. Line 162 does not see the put. Nothing pins its object.
4. A caller that took its live set before `gc_begin` returned loses the object.

Facade, `gc_begin`: each object of a put "that was running at `gc_begin`" survives. The builder's reading ("a put that ends before gc_begin returns counts as put earlier") is needed to call this correct. A stream has the same gap: `gc_begin` waits for it and then does not pin its objects.

**Fix:** read the running calls first, or pin them until the GC ends.

### A10. WARNING: RAM grows with the number of packs
- **Manifest list:** `gc.rs:287-292` joins the pack lists of all old runs and never drops removed packs. It grows with all packs ever made. `RULES.md` says it grows with the data. On S3 each commit with new data makes a pack.
- **Rebuild:** `index.rs:234-237` opens one cursor per run, with one page of about 3.6 KB each. After a lost manifest there is one run per Idx file. 1,000,000 packs need about 3.6 GB.
- **Disk space:** `gc.rs:375-382` copies all half-dead packs before it removes the first one. On a nearly full disk the GC cannot free space.

No one-constant bound exists, as `RULES.md` partly says. G2 does not test any of this, because it uses one stream in a new store.

## Suspected (the code part is proven, the outside part is not)

### A11. WARNING: S3 says "nothing changed" when that is not certain
**Where:** `blob.rs:199-207`, `store.rs:317-319`, `store.rs:293-302`.

`create` reads after an unknown answer. When the blob is absent after the last try, it returns `Transient` ("it is certain that nothing is there"). But `s3-world/src/error.rs:41` gives Ambiguous for a client timeout, so the request can still arrive later.

1. All tries to publish root 6 end with an unknown answer. Each read finds nothing. `commit` returns Transient, and `unknown` stays false.
2. The first request arrives late. Root 6 exists.
3. The caller's retry creates root 6 again with another nonce and gets CasConflict, every time. `head()` keeps giving the old head, because its file still exists. Only a reopen helps.

The caller was told that the commit changed nothing, but it did. Sure: logic proven; late arrival depends on the S3 server.

### A12. WARNING: a 409 on completing an upload looks like a lost race
**Where:** `blob.rs:270-288`.

Three 409 answers make `barrier` and `commit` return CasConflict. The facade meaning of CasConflict is "the compare failed or the epoch is old", so the caller thinks that it lost. A 404 (the upload is gone) is also tried again with the same dead upload. The pack then never seals in this session.

Sure: the code path is proven. Whether a real server gives these answers in a row is not. No conformance property injects 409, 412 or 404, though the world supports them.

## Checked, and no bug found
- A GC against a put in the **same** session: the swap check in `store.rs:456` and the pin are under one lock.
- A copied object is durable in its new pack before the old pack goes, in one session.
- A crash at any step of one GC in one session: the Idx is replaced durably before a punch.
- A lost answer of a part upload or of a delete. Wrong reads of staging files: each block has a hash.
- Abandoned uploads are removed at the next Writer open. Until then, a lost answer of `upload_begin` leaves one behind.
- Payload per call: 8 MiB parts, 4 MiB batches.

---

# Part 2: the two changed rules

Git has only the final form of both files (commit `db446fd`). I cannot show the old text. I compare with the written rules.

## Rule 9: `gc_parked_writer.rs`

| Question | Answer |
|---|---|
| Weaker than the facade? | **Yes** (P1). |
| Weaker than S3-04? | **Yes** (P2, P3). ROADMAP line 371 is clear on the order: "parks a writer between a dedup hit and the root publish, **runs the GC**". |
| Weaker than PREREG G3? | **Yes** (P1, P2). G3: "a writer is parked between a dedup hit and the root publish, and no object is lost". |

### P1. BLOCKER: the case "the put runs at `gc_begin`" is skipped, and the result is still Pass
**Where:** `gc_parked_writer.rs:234-242`, `:253-258`.

Two parts make the hole:
- The case counts only if `gc_begin` returned while the writer was parked. Otherwise line 241 returns before `store.check`, so **lost objects are not even looked for**. A `gc_begin` that is slow (over 2 s), or that waits, skips the check.
- `PutThenBegin` and `BeginThenPut` share one counter (index 0). So zero runs of `PutThenBegin` still give Pass.

For prototype A the case is **never** checked:
- Local files: the put's only space call is `len` (its fence). `gc_begin` starts with the same fence call, so it parks at the same place.
- S3: the put calls `head` and local `read_at`. `gc_begin` calls `head` in its fence and `read_at` at line 168 of `gc.rs`. It parks at both.

**Bugs that now pass:**
1. In prototype A, delete `gc.rs:162-172` (the pins of running calls). Nothing in `gc_parked_writer` would notice. `gc_pin` has no concurrent put.
2. Any design whose `gc_begin` waits for running puts and then does not pin them. Today prototype A does this for streams.
3. Any design that loses these objects only when `gc_begin` is slow.

No broken stub fails in the order `PutThenBegin`, so this order has never been shown to find anything.

### P2. BLOCKER: the order "hit, then GC starts, then publish" does not exist
**Where:** `gc_parked_writer.rs:131` (`gc_begin` comes before the put), `:193-199`.

All checked orders start the GC before the dedup hit. `PutThenBegin` parks inside the put, so it does not cover a put that returned. The missing order is: put returns, writer parks, GC starts and ends, writer commits.

The facade allows this loss: "the live set must hold the objects that the caller put earlier and has not committed yet". S3-04 and G3 have no such exception. **The owner must decide**, because the facade and S3-04 disagree.

**Bug that now passes:** a GC with no grace and no memory of recent hits. It deletes the hit object as soon as the put has returned, and the commit publishes a root that points to nothing.

### P3. The grace bound and a second session are not tested
**Bugs that now pass:**
- A GC that deletes at once, with no retire step. Prototype A does that.
- A GC of an old epoch that runs on beside a new writer (A1). Every property uses one session at a time or one session with threads.

### P4. The parked cases are weaker than the file says
**Where:** `gc_parked_writer.rs:12-13`, `:200-210`, `:228`.

The text says "at each space call". The code holds each **name** of a call and parks only its first use. The hold ends when the GC is parked at the same name.

For prototype A, no hold lets a GC finish while the writer is between the hit and the publish. Only `between_calls` does that, with the order of P2. Examples: at `len` and `head` the GC parks at its own fence, so it did nothing at all. The case still counts as "parked".

**Bug that now passes:** one that shows only at the second use of a call, or only when the GC finishes inside the put. I did not find one in prototype A.

## Rule 12: `fault_matrix.rs`

| Question | Answer |
|---|---|
| Weaker than the facade? | **Yes**, F1 and F2. |
| Weaker than its own rule? | **Yes**, F3 and F4. |
| Weaker than S3-04? | Not related. |
| Weaker than PREREG? | PREREG has no text about fault kinds. G1 asks only that the property passes. So the property text is the only bar, and F1 to F5 lower it. |

### F1. Ambiguous is right for every fault and every call
**Where:** `fault_matrix.rs:25-40`, `:99-104`.

Facade: "The kinds are never folded into each other". `NoSpace`, `Transient` and `TimedOut` mean that nothing changed.
**Bugs that now pass:**
- A `get` that gives Ambiguous for a wrong read, or a `put` that gives Ambiguous when the disk is full.
- A commit that fails cleanly with NoSpace but says Ambiguous. It also skips `commit_changed_nothing` (line 106).

### F2. `Bad` is a right answer of `verify` after one wrong read
**Where:** `workload.rs:289-292`.

Facade: `Bad` means "the bytes do not match the id". One wrong read does not prove that.
**Bug that now passes:** a `verify` that never reads again and says `Bad` for a good object. It may say `Bad` for every object. A scrub that trusts it can remove good data. `get` and `exists` are still checked.

### F3. After a failed sync, almost all checks stop
**Where:** `fault_matrix.rs:68-69`, `:89-92`, `:101-103`, `:111`.

- The second failure ends the run with Ok. **Its error kind is not checked.**
- The last reads are skipped.
- A failed open is repeated only after a power loss.
**Bugs that now pass:**
- A session that loses its index in RAM after a failed sync, so objects that were put cannot be read.
- A reopen with no power loss that trusts bytes that were never saved. **Prototype A has this bug (A6).**

"The session may stop" is fair by the facade. "No reopen without a crash" is not: a daemon restart does exactly that.

### F4. Each later step may fail once more, after the fault has ended
**Where:** `fault_matrix.rs:82-98`.

The fault is cleared after the first error. But only a second failure **at the same step** is a Fail. Another step may fail once with the right kind, and each of the later steps too.
**Bug that now passes:** a store that fails the first try of every later call after one fault. The rule says "the store works after the fault ends". `LONG` does not help: the fault ends at the first error that the caller sees.

### F5. The conditional-write faults are missing
412, 409 and 404 are in `facade/src/faults.rs`. No property injects them, and `fault_matrix.rs:25` lists five other faults.
**Bug that now passes:** a retry loop that treats 409 as a lost race, or that never ends (A12).

## What I suggest to change first
1. `gc_parked_writer`: give `PutThenBegin` its own counter, give NotRun when it is zero, and always run `store.check`.
2. Add the order of P2, after the owner decides between the facade and S3-04.
3. Add a property with two live sessions: an old GC and an old commit, each parked after its fence, while a new Writer opens, hits and commits. It should find A1 and A2. A7 needs a parked `log_append`.
4. Add a world with two local disks and one S3. It should find A3, A4 and A8.
5. `fault_matrix`: reopen without a crash after `SyncFails`, and allow Ambiguous only for calls that change something and only for faults whose end is unknown.
