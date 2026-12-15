

===== CRITIQUE
**Verdict.** The headline claim holds: every write payload is journaled in full. Three of the five whys are wrong, though. Most important: a pack is written and fsynced on the write request itself, so the indirect-record design (P1) conflicts with write-once packs.

**Confirmed**
- **Full-payload journal record.** `Op::Write{data: data.to_vec()}` is at crates/slicefs/src/filesystem.rs:3503. It is encoded as tag 12 at crates/slicefs/src/oplog.rs:157 and written out before the reply at crates/slicefs/src/handlers.rs:506-507. PerOp is the default (crates/slicefs/src/mount.rs:548-553).
- **FUSE config claims.**
  - init asks only for ATOMIC_O_TRUNC and BIG_WRITES (crates/slicefs/src/fuse_callbacks.rs:329-332).
  - The pool copies the payload with `data.to_vec()` (fuse_callbacks.rs:829). With one worker the borrowed payload is used, no copy (fuse_callbacks.rs:822-826).
  - n_threads defaults to 1 (vendor/fuser/src/session.rs:310).
  - Live mounts get empty FOPEN flags (filesystem.rs:1893-1900).

**Refuted or wrong mechanism**
1. **Why 4 is false.** It says chunking, hashing and pack writes happen later, at flush. In order streaming writes run `stream_step` inside the write request (filesystem.rs:3626 calls stream_step_in at :2835-2864). That calls FileWriter::write → cut → `store.put` per chunk (crates/chunk-store/src/file.rs:202-212, 297-321). So CDC, hashing, zstd and the pack buffer append are all on the request path before the reply. The data is in an open pack Vec in RAM, not durable. It is not "only in dirty buffers".
2. **"dd conv=fsync must sync both copies" is wrong on mechanism.**
   - fsync = flush + `flush_wal` (handlers.rs:339-358 → crates/metadata/src/store.rs:528-536). That syncs only the journal, with fdatasync (crates/storage/src/journal.rs:229-231, crates/storage/src/local.rs:46).
   - Packs are synced when a pack is full and is sealed. The put that fills the pack does that upload inline, on its own thread (crates/storage-engine/src/writer.rs:1271 `self.upload(j)`). The upload is a whole-pack pwrite, `sync_all`, rename, then a directory sync (crates/storage/src/shared_dir.rs:310-341).
   - Default pack_bytes is 32 MiB (crates/storage-engine/src/store.rs:313). A 64 MiB dd therefore pays 2 inline 32 MiB write+fsync+dirsync stalls inside individual write requests, plus 64 MiB of journal pwrite and 1 fdatasync at the end.
   - The bytes are still written twice, but the stall pattern differs from the one they describe. The pack-seal stall is a separate root cause, and they missed it.
3. **The CPU budget leaves out zstd.** Every chunk is compressed with zstd level 1 before it goes to the pack (writer.rs:965, crates/storage-engine/src/pack.rs:145-160, level at store.rs:330). From memory that is about 1-3 ms/MiB, and each chunk gets a fresh output Vec. Their "≤4 ms CPU" is low: count about 3-6 ms/MiB.
4. **The copy count is low.** Per MiB in the journal path there are 5 copies, not about 4:
   - pool to_vec (fuse_callbacks.rs:829)
   - Op to_vec (filesystem.rs:3503)
   - encode (oplog.rs:157)
   - `[&[RECORD], rec].concat()` (crates/storage-engine/src/branch_log.rs:436), which they missed
   - the kernel copy in pwrite (journal.rs:217)

   The journal also makes a full CRC32C pass (journal.rs:68) and 2 pwrite syscalls per record (journal.rs:216-217). The pack path adds more copies:
   - block append (file.rs:227-235)
   - window copy when a chunk spans blocks (file.rs:309-317)
   - zstd output
   - pack-buffer `extend_from_slice` (writer.rs:1262)
   - pack pwrite (shared_dir.rs:317)

   Total is about 9-10 copies per MiB.
5. **Lock round trips are missing from the cost table.** Each chunk goes through `put` (about 128 puts per MiB at 8 KiB average). Each put takes `state()` up to twice, `open` once, and `flight` when the pack is full, and does a `map_hit` lookup (writer.rs:960, 1200-1203, 1267). That is roughly 400-600 mutex acquisitions per MiB on the request thread.

**Proposal critiques**
- **P1, indirect records.**
  - **Overstated and partly infeasible.** Packs are write-once whole files ("Writes a pack once", shared_dir.rs:308-309), held in RAM until sealed. A pack backend (S3) cannot append. So "an offset into an append-only staging region of a pack" breaks the pack model.
  - **The only workable form is costly.** fsync would have to seal and upload the open pack early. Each small-file fsync would then produce a small pack with sync_all and a directory sync, so the number of packs grows fast, GC and open-pack cache load grow (OPEN_PACKS=64 at shared_dir.rs:59), and the run is slower than one sequential fdatasync of the journal.
  - **Crash risk.** A reference record that points to a pack still in a `.new` or `.part` state (shared_dir.rs:330-341) needs replay rules. GC must also honor references in the journal.
  - **Format.** The tag 12 read path is enough for replay, but a new tag is a one-way door under the format-11 rule. It needs an owner call.
  - **The 1.5-2x gain is unproven.** Measure with `--wal no-wal` first.
- **Missed P0: take the pack upload off the request thread.** Hand `upload(job)` (writer.rs:1251, 1271) to a background uploader. The seals_in_flight=2 slots already exist (store.rs:325), and slot backpressure already bounds memory. This removes the inline 32 MiB write+fsync stalls from single-writer latency. There is no format change. Risk: a get must still find sealed packs that are not yet uploaded. It already does this through `fl.packs` (writer.rs:1312-1319).
- **Missed: pipeline the streaming step.** Each write waits for the previous step (filesystem.rs:3530-3534). This, plus the Overlay path deferring its step, is the likely reason random writes (61-101 MiB/s) beat sequential (38). Their open question 7 is right. Promote it to a finding.
- **P2, copies.** Agreed. Add the `concat` at branch_log.rs:436: use one pwritev of head, tag and payload in FileJournal::append. Gain is small, about 0.5 ms/MiB.
- **P3, max_write.** `vec![0; BUFFER_SIZE]` (crates/fuser read_buf.rs:25) is lazily zeroed by calloc. The 16 MiB is virtual, so the RSS risk applies only when the kernel really sends 16 MiB requests. It is low priority.
- **P4, writeback cache.** Writeback flush writes break the PerOp guarantee that a completed request survives a daemon crash (crates/metadata/src/wal/per_op.rs:1-5). They also arrive out of order, so streaming falls to `pending` or REORDER_WINDOW and gaps are filled with zeros (filesystem.rs:3609-3625). The memory cap (#98 hard cap, filesystem.rs:3561-3577) stops acting as backpressure. Risk is high. The gain for 1 MiB writers is only overlap.
- **P5, clone_fd.** This loses the pool's byte weighting and the drain_and_join shutdown. The "−1 memcpy" already exists without a pool (fuse_callbacks.rs:822-826). A 10-30% gain is a guess with no measurement.
- **P6, KEEP_CACHE.** Correct (filesystem.rs:1893-1900). It does not move the target metrics.
- **P7, dedup index.** This is not the right next target. The per-chunk cost is local mutexes and the `map_hit` table read (writer.rs:985-1010), not random index I/O. A Bloom filter at 1-2 bytes per chunk conflicts with the "no whole map in RAM" rule.

**Recommended measurement order**
1. `--wal no-wal`: the upper bound of the journal double write.
2. Count `slot_waits` (writer.rs:941-943) and time `upload` per 32 MiB pack.
3. perf: zstd vs FastCDC vs hash vs memcpy share.
4. Raw `dd conv=fsync` on the store's filesystem, as the 10-20% baseline.


===== CRITIQUE
**Critique of the meta-lane findings.** I read the code only. Nothing was built, run or measured.

**Confirmed (the code agrees)**
- **Per-op is the default.** `crates/slicefs-cli/src/cmd/mount.rs:548-554` maps any value it does not know to `PerOp`.
- **Every applied WRITE logs its whole payload.**
  - `filesystem.rs:3502-3507` builds `Op::Write { data: data.to_vec() }`.
  - It is called for the in-order push (3639), a pending write (3655) and an overlay write (3583).
- **The 5 user-space copies of each 1 MiB are real.** They are at:
  - `fuse_callbacks.rs:829` (pool)
  - `filesystem.rs:3504`
  - `oplog.rs:98` (via `Enc::bytes`, used at 158)
  - `wal/mod.rs:85-88` (called at `wal/journal.rs:91`)
  - `branch_log.rs:436` (concat)
- **The CRC and the 2 pwrites per record are real.** CRC32C is at `storage/src/journal.rs:62-69` and the two `write_all_at` calls at 213-217. `MAX_RECORD` is 16 MiB (`journal.rs:30`), so 1 MiB records fit.
- **fsync makes only the journal durable.** The chain is `handlers.rs:340-358` → `store.rs:528-539` → `per_op.rs:67-69` → `journal.rs:229-236` → `local.rs:44-48` (`sync_data`). fsync does not sync the packs.
- **Writes through an open handle do not move the commit counter.** `log_append` (`store.rs:595-604`) does not bump `changes`. The timer skips a pass when the counter did not move (`commit_timer.rs:152`, `store.rs:1413`). `has_open_writes` (`filesystem.rs:2189`) is not used by the timer. Other uses of `held_bytes` were not checked; the grep was limited to `crates/` outside test files.
- **The relog runs inside the exclusive gate.** See `commit_timer.rs:113-118` and `filesystem.rs:4264-4384`. `flush_cell(FlushIo::Locked)` also runs for every cell under the gate (4268-4277).
- **Init and TTL claims are true.** Only `ATOMIC_O_TRUNC` and `BIG_WRITES` are added (`fuse_callbacks.rs:321-335`). fuser adds `ASYNC_READ`, `BIG_WRITES` and `MAX_PAGES` on Linux (`vendor/fuser/src/lib.rs:113`, 129-134). `create` replies with the const `TTL` (`fuse_callbacks.rs:864`, `filesystem.rs:2592`).
- **2 workers on 4 CPUs.** `pool.rs:266-267`.

**Refuted or overstated**
1. **"The other commit work is outside the gate, so it is negligible" is wrong.** `drop_before` (`storage/src/journal.rs:271-296`) holds the journal state mutex (`change`, 193-199) while it does all of this:
   - It reads back every dropped record and checks its CRC again. `record()` at 74-92 resizes the buffer to the record length, then calls `read_exact_at` and `head()`, so all record bytes are read, not only the headers.
   - It copies the remaining tail in 64 KiB windows (`install`, 98-118).
   - It runs `sync_all`, a rename and a directory `sync_all`.

   Because the journal is a full-data journal, the dropped prefix is about as large as all data written since the last commit, which can be GBs. Meanwhile every request's `write_out` blocks: `drain_held` holds the `writer` mutex (`wal/journal.rs:139`) and waits on the state mutex inside `log.append`. **Effect:** a mutating-request stall after each commit that grows with the journal size. This is not the "about 7 fsyncs, negligible" that lane meta reports.
   - **Fix:** keep an LSN-to-offset map (or record only the cut offset) so `drop_before` does not scan the file.
   - **Better:** drop by starting a new journal file at the cut, with no copy of the tail.
2. **A journal fsync also blocks every other request's log write.** `FileJournal::sync` holds the state mutex across `fdatasync` (`journal.rs:229-236`). With 2 or more writers and frequent fsyncs, all journal appends are serialized behind the disk flush. Lane meta missed this.
3. **Proposal 2 (commit on journal size) is unsafe without fixing item 1.** Each extra commit pays the `drop_before` scan of N bytes under the journal mutex, plus the relog and the stream ends under the gate. Do it after the `drop_before` fix.
4. **Proposal 4 is overstated. "+10-30% on metadata benchmarks" does not hold for create workloads.**
   - (a) A negative entry does not help when every name is new. The LOOKUP before CREATE comes from `atomic_open`, because the dentry is not in the cache, so a negative entry gives about 0 for a files/s test. It helps only for repeated misses.
   - (b) `PARALLEL_DIROPS` does not parallelize create. The VFS holds the parent `i_rwsem` exclusive for `O_CREAT`, so it helps only concurrent lookups and readdir.
   - Only (c) READDIRPLUS helps a real workload (`ls -l`, `find`).
5. **"No writeback cache, so FLUSH and RELEASE are separate synchronous requests" is wrong.** Writeback cache does not remove FLUSH. RELEASE is sent in the background on normal (non-fuseblk) mounts, so it uses worker time but does not add close() latency. The 100-120 µs per-file estimate counts RELEASE as latency.
6. **The GETXATTR cost is per WRITE, not per file.** FUSE does not set `SB_NOSEC`, so `file_remove_privs` asks for `security.capability` on every write. The ENODATA answer (`fuse_callbacks.rs:702-705`) is not cached. So a 1 MiB dd may pay one extra round trip per MiB through the pool and the gate. This is still unverified: confirm with `SLICEFS_FUSE_TRACE` before counting it.
7. **"No batching" is partly wrong.** `drain_held` drains every queued record, including other threads' records, under one `writer` hold (`wal/journal.rs:111-133`), so there is group drain. There is one pwrite pair per record, not per batch. pwritev batching in proposal 1 is valid.
8. **The extra memcpys mostly happen under the cell lock.** The `log` closure runs "in the hold that applies the write" (`filesystem.rs:3501`). `data.to_vec`, `Record::encode` and `WalEntry::encode` (`wal/journal.rs:91`) are about 3 MiB of copy per write with the cell locked. The 1 MiB journal pwrite also runs under the global `writer` mutex. That mutex serializes all writers' journal I/O across files, which is relevant to the 2-worker 40-55 MiB/s result. Proposal 1's throughput gain (about 1-2%) is plausible. The contention gain could be larger, but the gate also matters.

**Risks the proposals did not flag**
- **Proposal 3 (log a reference, not the data):**
  - **GC can delete the chunks.** A record that names a manifest or stream root that is not yet in a committed root must keep those chunks alive until the next commit. This needs a check against the GC/refcount liveness rules.
  - **The ordering rule is weaker than stated.** "Content durable before the record" is not enough on its own. Replay must also check that the key exists and fail closed if it does not.
  - **Daemon-crash durability gets worse.** Today a completed WRITE is in the page cache through the journal pwrite. The chunk store keeps unsynced bytes in RAM (`filesystem.rs:4225-4227`), so under ordered mode a daemon crash loses completed but unfsynced writes, not only a power loss. This is a one-way door; the owner must decide.
  - **Each fsync becomes a pack sync.** For fsync-heavy small files this can be slower than today's single journal `fdatasync`.
  - **Format 11.** The journal lives in the store. A new `Op` variant needs a decode path, and older binaries must reject it, not treat it as a cut. Check `Record::decode` returning `None`: does replay stop silently there?
- **Proposal 5 (skip the Release record):**
  - The `finish()` cleanup at the end of replay does not cover a re-open of the same inode in the middle of replay.
  - A released handle's cell state (retired, `last_committed_root`) affects later replay steps.
  - This needs a proof, not "analysis".
- **Proposal 6 (relog outside the gate):** holding `writer` until the relog is done blocks all requests that log, so the stall moves to another lock. The gain shows only for requests that do not log (reads, getattr).

**Missed, ranked by likely size**
1. The `drop_before` full-prefix read plus tail copy under the journal mutex (above). This is the largest hidden stall, and it grows with each byte written since the last commit.
2. The global `writer` mutex is held across 1 MiB pwrites, which serializes journal I/O for all files.
3. The journal state mutex is held across `fdatasync`.
4. Replay cost: a long dd with no commit leaves a journal as large as the file. Replay pushes every byte back through the write path (`oplog.rs:221-241`) and re-hashes it, and `drop_before` will scan it again at the first commit. A size-based commit trigger needs fix 1 first.

**Suggested order:** the `drop_before` fix, then the commit-on-journal-size trigger, then proposal 1 (one buffer, one pwrite, encoded outside the cell lock). Move the journal fdatasync out from under the state mutex: sync on a cloned `Arc<File>`, and track a synced offset. Only then, ordered-mode logging, with the owner's decision.


===== CRITIQUE
**Critic verdict on the read-lane findings: the core path is right, but proposal 7 does nothing, proposal 1's gains are overstated, and three costs were missed. Verified by reading the code only; nothing was built or run.**

**Confirmed (file:line checked):**
- One id per fetch: `store.read(&id)` at `crates/chunk-store/src/file.rs:472`. `Writer::get` wraps `get_many` with a single id (`crates/storage-engine/src/writer.rs:1108-1111`).
- `get_manifest` runs on every read when no cell exists: `crates/slicefs/src/filesystem.rs:4151-4156`. It is a prolly read plus an uncached page read: `crates/metadata/src/store.rs:1748-1751`, `crates/metadata/src/manifest_pages.rs:170`, `crates/metadata/src/store_io.rs:113-114`.
- `read_root` clears the readers map at 64 entries and opens a cold reader when `try_lock` fails: `filesystem.rs:3190-3199`. The node cache holds 16 entries and is cleared whole; one chunk is cached: `file.rs:400, 425-428, 471-477`.
- `Writer::place` runs `index.find` under the state mutex: `writer.rs:267-270`. `FileRun::block` does an uncached pread, a hash check and a decode: `crates/storage-engine/src/index.rs:412-436`.
- `pack::check` copies kind 0 with `to_vec`, calls `bulk::decompress` for kind 1, then hashes the whole object: `crates/storage-engine/src/pack.rs:165-180`.
- The read buffer is zeroed per read: `crates/storage-engine/src/reader.rs:584`.
- No `FOPEN_KEEP_CACHE` on writable mounts: `filesystem.rs:1893-1901`.
- `MMAP_THRESHOLD` is 128 KiB: `crates/slicefs/src/alloc_tune.rs:10, 29-35`.
- Default workers: 1 on macOS, cpus/2 elsewhere: `crates/slicefs/src/pool.rs:270-278`.
- Sealed packs are cloned as `Arc`s, not as data copies: `writer.rs:148-151, 1131-1135`.

**Citation fix:** `pack_file` is in `crates/storage/src/shared_dir.rs:184-224`, not in `storage-engine`. One detail is missing from their account: `close_removed` (64 fstats under the `open` mutex) also runs after every cache miss (`shared_dir.rs:204`), not only on every 64th call. During that time all pack reads of the store are blocked.

**Refuted or overstated:**
1. **Proposal 7 ("request bigger FUSE reads") does nothing.** `set_max_readahead` rejects any value above `max_max_readahead`, which is the kernel's own offer (`vendor/fuser/src/lib.rs:412-413, 535-541`). The daemon can only lower it. `max_pages` is already derived from `max_write` = 16 MiB (`lib.rs:622-624`, `vendor/fuser/src/session.rs:59`), and the kernel caps it at 256 pages (1 MiB). R is set by the FUSE bdi `read_ahead_kb` in sysfs, which is an operator/root setting. Drop the proposal, or reduce it to "document read_ahead_kb".
2. **Proposal 1 lock count (950 -> 100 per MiB) is wrong.** `read_located` still calls `from.place()` once per id (`reader.rs:532-536`), so the state mutex and the PageCache mutexes are still taken per object. The real saving is the slot, open, flight and pack-file locks plus the preads: about 950 -> 300 per MiB.
   - The per-byte work stays: BLAKE3, the `to_vec` or decompress, `extend_from_slice`. By their own model that is about 0.7-0.9 of the 1.5-2.5 ms/MiB. So 20-35% is an upper bound, and nearer 15-25% is likely.
3. **New cost in proposal 1.** One coalesced buffer of 128 KiB or more is `vec![0; R]` at `reader.rs:584`. Under the 128 KiB threshold that is an mmap/munmap pair plus R/4 KiB faults per request. Today the same buffers are about 8 KiB heap allocations. This must be combined with proposal 3 (reused buffers), or the faults move rather than disappear.
4. **Proposal 1 memory risk.** `read_bytes` = 8 MiB and `read_gap` = 64 KiB (`crates/storage-engine/src/store.rs:319-320`). A coalesced read can pull in other files' objects that sit between ours. `get_many` also returns `Vec<Vec<u8>>` holding every chunk of the request at once, next to the pack buffer. That is up to 8+ MiB per worker, so 64+ MiB with 8 workers. Clamp to R + 1 max chunk per call.
   - "Objects of one file are mostly next to each other" is true only for fresh, single-writer, sequential data. It does not hold for deduplicated or spliced content, or for writes from parallel writers.
5. **Proposal 2 (root cache) as designed is risky and also weak.** `generation()` is one value for the whole tree: any write to any inode bumps it, so under writes the hit rate is about 0. Overlay edits are returned before the generation matters (`crates/metadata/src/pmap.rs:384-386`), so keying on it is subtle.
   - **Safer variant they missed:** cache digest -> `manifest[0]`. The digest that the cached prolly lookup returns (`store.rs:1749`) is content-addressed and never changes, so the cache needs no invalidation and cannot serve stale data.
   - It removes the page fetch only, not the prolly lookup, which is already cached. Memory is bounded by the map size.
6. **Streaming read-while-writing (proposal 11): "O(tree) puts" is overstated, and a worse effect was missed.** `finish()` (`file.rs:363-386`) calls `cut(store, true)`, which hashes, compresses and **puts** the held tail (up to 1 max chunk). It then puts one partial node per level. That is O(depth), not O(tree).
   - **Missed:** every such read writes new, unreferenced objects into the open pack (`filesystem.rs:4128-4130`). Reads therefore cause store writes: pack growth, more index entries, more GC work, and RSS from open-pack buffers. Repeated reads during a long write (for example `tail -f`) make garbage that grows with the number of reads.
7. **Proposal 5 (index without the state mutex).** `Index.mem` is a `BTreeMap` that is not in an `Arc` (`index.rs:546`). It cannot be snapshotted cheaply: about 32Ki entries x 96 B = about 3 MiB. Look up `mem` under the lock and only the runs outside it.
   - Old runs' scratch files must stay alive while an `Arc<Run>` is held. `settle` rewrites the runs (`index.rs:556-558`), so file lifetime must follow the `Arc`, or a lookup reads a deleted or reused scratch file.
   - Gain in the benchmark is about 0: 64 MiB / 8 KiB = 8Ki chunks, below the 32Ki `index_in_ram` (`store.rs:316`).
8. **Proposal 9 (`--verify-reads=first`).** A per-object "already checked" set is unbounded memory. That breaks the 1B+ files / no-whole-map-in-RAM rule. It also weakens integrity in the decentralized design. If the owner wants it at all, limit it to "always" or a per-pack flag.

**Missed:**
- **zstd context per object (plausible, not checked):** `zstd::bulk::decompress` creates a DCtx on each call (`pack.rs:176`). I believe zstd 1.5.x has a DCtx of about 160 KiB, which is at or above the 128 KiB threshold. If so, every compressible object read is an mmap/munmap pair plus faults: about 128 per MiB, much more than the 8 per MiB they counted for reply buffers. A per-thread `Decompressor` fixes it. Check the DCtx size of the linked zstd.
- **KEEP_CACHE also covers read-after-write, not only re-reads.** Linux FUSE writes without writeback cache still fill the page cache. The benchmark's read opens a new fd, so today the cache is dropped at that open (`filesystem.rs:1893-1901`). With KEEP_CACHE and invalidation, the benchmark's read phase would come from the page cache.
  - Invalidation points beyond the ones they listed: writes by other processes or hosts to a shared store (multi-mount), and the overlay/splice installs that a closed-file setattr performs (`filesystem.rs:4083-4086`). The kernel already handles its own truncate.
  - FUSE-T on macOS uses an NFS/SMB-style frontend, so this must be checked there separately.
- **Tree walk from the root for every chunk:** `file.rs:442-444`. About 128 x depth HashMap lookups per MiB. Small, but a cursor that keeps the current leaf would remove both this and the node-cache misses.
- **Gate and `try_lock` fallback:** the cold-Reader fallback never happens on macOS (1 worker). It is a Linux-only issue.

**Format 11 and crash safety:** none of the proposals touch the on-disk format; index scratch files are rebuilt at open. KEEP_CACHE, proposal 2 (generation variant) and proposal 5 can serve stale data or a wrong place; they do not lose data. The Streaming-read garbage objects are a store-growth problem today, not a data-loss one.

**Suggested order:** KEEP_CACHE with invalidation, then the digest->root cache, then reused buffers plus a per-thread zstd Decompressor, then batched reads clamped to R. Drop proposal 7.


===== CRITIQUE
**Critic verdict on the "lane write" findings.** Read-only review: nothing was built or run. Every root cause and proposal below was checked against the code.

**Root causes**

1. **RC1, a serial synchronous pipeline: confirmed.**
   - Init asks only for ATOMIC_O_TRUNC and BIG_WRITES (fuse_callbacks.rs:321-334).
   - The pool copies the payload with `data.to_vec()` (fuse_callbacks.rs:829). With one worker the payload is borrowed and not copied (fuse_callbacks.rs:822-826).
   - The pack upload runs on the request thread: `job.map_or(Ok(()), |j| self.upload(j))` (writer.rs:1271).
   - The pack write does a pwrite, `sync_all`, a lock, stat, rename and dir sync under `self.packs` (shared_dir.rs:311-334, sync_all at :151/:686).
   - fsync does `flush_cell`, which builds the manifest with `end_padded` and `prepare_manifest` and never calls `Writer::flush` (filesystem.rs:4440-4489). Then `flush_wal` syncs the journal (handlers.rs:340-358). So "fsync syncs only the journal" is confirmed.
   - Correction: the gate sleep-poll is not a cost per request. It pauses only when `try_read` fails (filesystem.rs:2390-2402), that is, during a commit cut.

2. **RC2, 2x disk from data journaling: confirmed for this benchmark.**
   - The record holds the full payload (filesystem.rs:3504, oplog.rs:157).
   - The journal write uses 2 pwrites: a 16 B head, then the record (storage/src/journal.rs:214-216).
   - `conv=fsync` forces a fdatasync of the 64 MiB journal per file, so the journal bytes do reach disk.
   - Overstated: "the journal append serializes writers". `drain_held` batches the records of all threads into one write-out under `writer` (metadata/src/wal/journal.rs:111-131), and it is a page-cache pwrite. The real serializer is `SharedDir.packs`, held across the 32 MiB pwrite and its fsync (shared_dir.rs:311).

3. **RC3, copies and mmap churn: mostly confirmed, with corrections.**
   - Four 1 MiB copies on the WAL path are real: filesystem.rs:3504, oplog.rs:131/157, wal/mod.rs:85-88, branch_log.rs:436. The FileWriter block adds one more (file.rs:236-243).
   - Wrong: "the pack copy is a fresh 1 MiB+ allocation". The pack buffer is reused through `fl.spare` (writer.rs:1381-1384, 1278). So there are about 5 mmap allocations of 1 MiB or more per MiB, not 6. Faults are about 1,280 per MiB, not 1,500.
   - zstd output for chunks of 32 KiB or less stays below the 128 KiB threshold.

4. **RC4, CPU spent on hashing and compression: confirmed, and stronger than stated.**
   - Open question 2 is answered in the repo: the source is `/dev/urandom` (scripts/docker-linux-test/pool-bench.sh:57, used at :193). There are no dedup hits, and every zstd call is wasted because the result fails the 1/16 test (pack.rs:147-150).
   - The hasher really is BLAKE3: `DEFAULT_HASHER = &Blake3_256` (object-core/src/hash.rs:158). A SHA-256 store would make both hash passes slower.
   - Wrong: "FastCDC::new per chunk is a fixed cost". `first_len` (object-core/src/lib.rs:146-148) only sets parameters, and the gear table is static. It scans at most 32 KiB per chunk, so it is negligible.

**Proposals**

- **P1, background pack upload.**
  - Gain is plausible but conditional. Per 32 MiB the stall is a BLAKE3 pass, a 32 MiB pwrite, `sync_all` and a dir sync, about 200-350 ms out of about 840 ms. But it overlaps only with CPU work. The disk is shared with the journal fdatasync of the final `conv=fsync`, so the gain is +10-25% at most, not a sure +15-30%.
  - Memory is understated. "No change to bound" is technically true, but the Flight doc says the bound is `2 + seals_in_flight` buffers (writer.rs:164-166). That is 4 × 32 MiB = 128 MiB, plus one copy per retry (writer.rs:1517-1518). Today the request thread blocks and the spare is reused, which is why peak RSS is about 50 MiB. Async upload makes 64-96 MiB of live pack buffers normal.
  - The owner says to keep memory low, so set `seals_in_flight = 1` for async mode, or say that RSS goes up.

- **P2, zero-copy WAL record.**
  - Gain is overstated. 4 memcpy of 1 MiB is about 0.3-0.5 ms, and about 1,000 faults is about 1-2 ms on a VM. That is about 1.5-2.5 ms of 26 ms, or 6-10%, not 10-20%.
  - Note: `drain_held` of another thread writes the record (journal.rs:121-131), so the payload must be owned or an `Arc`, never a borrowed slice.
  - The journal bytes stay identical, so there is no format effect. Confirmed.

- **P3, raise the mmap threshold.**
  - The "free spike" is refuted. `tune_at_start` calls `mallopt(M_MMAP_THRESHOLD, 128 KiB)` unconditionally at mount (mount.rs:1344, alloc_tune.rs:33). That overrides `MALLOC_MMAP_THRESHOLD_`, so the env spike measures nothing unless the code is patched.
  - The threshold exists to fix the Phase 21 per-arena RSS growth (alloc_tune.rs:3-7). Raising it undoes that fix, so the risk is not "low".
  - Keep only the bounded buffer-pool variant.

- **P4, reuse zstd context and skip incompressible data.**
  - Confirmed and well aimed for the urandom benchmark. Skipping saves the whole zstd pass, about 1-2 ms per MiB.
  - No format effect: kind 0 is valid and the ID is computed on raw bytes (writer.rs:958, 967-970).

- **P5, pipeline the content stage behind the WAL.**
  - 1.5-2x is overstated, because their own model puts about 50% of the time on disk. Realistic is ≤1.3-1.5x.
  - Missed risk: content-store errors (EIO, Busy from slot_wait, writer.rs:1227) can no longer fail the `write()` that caused them. They become deferred errors at flush or close, which is a POSIX-visible change.
  - The queue memory must be counted globally, not per file, because many files can be open.

- **P6, FUSE writeback cache.**
  - Gain is refuted for this benchmark. Writes to one file are serialized per file: one cell, and a concurrent `stream_step` is dropped when the generation changes (filesystem.rs:2856-2858). The `conv=fsync` end still waits for the daemon at about 26 ms per MiB, so throughput stays about the same, roughly 0-10%. It is not "2x or more".
  - Data-loss risk: `append` ignores the request offset (filesystem.rs:3492). The kernel writes back pages with its own offsets.
  - Memory risk: writeback out of order fills `pending` up to `REORDER_WINDOW = 64 MiB` per handle (filesystem.rs:56, 3606-3611).

- **P7, ordered-mode journaling.**
  - "The Flush record already exists" is misleading. `Op::Flush { ino }` holds no digest (oplog.rs:159), so a new op type is needed. That is a format change and needs an owner decision.
  - Crash-safety regression: today the record is pwritten before the reply (handlers.rs:506-507), so an acknowledged write survives a daemon crash. `panic-replay.sh` suggests this is a tested promise. Ordered mode loses that for every write not yet fsynced.
  - Each fsync would seal a pack, with 2 fsyncs plus a small pack. That is worse than one journal fdatasync for fsync-heavy small writes, so a size threshold is needed.

- **P8a, incremental pack key.**
  - Confirmed feasible. `stream()` exists for both hashers (hash.rs:30, 43-80), and `seal` only appends the table and tail (pack.rs:195-212).
  - A retry rewrites the origin through `set_origin` (writer.rs:1519), so it needs a full rehash. They noted this.

- **P8b, move the read buffer into the pool job.** Fine. Gain is 1 copy and about 256 faults per MiB.

**Missed**

1. With urandom data and per-file seeds, the pack write is the full 1x. Disk work in the critical path is about 128 MiB per 64 MiB file: 2 pack fsyncs plus 1 journal fdatasync. At about 150 MB/s that is about 0.85 s of the 1.68 s per file. So disk really is about 50%, and no CPU-only proposal can more than roughly double throughput.
2. `consume` on a single block with `head > 0` drains or copies the rest after every chunk (file.rs:266-276). For writes under 1 MiB that is an O(block) memmove per chunk. Example: 128 KiB writes give about 16 chunks per write, so about 10 MiB of memmove per MiB. With 1 MiB writes it is negligible.
3. The pool `to_vec` runs on the single fuser reader thread (fuse_callbacks.rs:829). It is about 1 mmap, 256 faults and a 1 MiB copy per request, serialized for all writers. That is not the bottleneck today, but it is a ceiling for P5 and P6.
4. The pack temp file uses `sync_all`, not `sync_data` (shared_dir.rs:151/686), and is fsynced under the process-wide mutex. With 2 workers, a pack fsync in one worker blocks the other worker's pack seal: 2 packs per 64 MiB file, serialized.
5. The gains are not additive. P2, P3, P4 and P8 all cut the same CPU half, about 13 ms. Their summed estimates (10-20 + 5-15 + 5-10 + 2-5%) exceed that budget.

Not verified: zstd level-1 CCtx workspace size (it decides whether each `bulk::compress` is an mmap), and the stall of the 30 s commit cut.


===== CRITIQUE
**Critique of the radical-lane findings (static reads only; numbers marked "est." are estimates)**

**Verified (citations correct)**
- PerOp is the default WAL mode (mount.rs:548-553). Each write copies the payload into `Op::Write` (filesystem.rs:3504; oplog.rs:157). Encoding then copies it again at oplog.rs:99, wal/mod.rs:85-87 and branch_log.rs:436. The journal does 2 pwrites per write (storage/journal.rs:207-216).
- fsync = flush, then sync only the journal (handlers.rs:340-358). FileJournal holds its state mutex across `sync_data` (journal.rs:192-201, 229-236).
- When the open pack is full, the upload runs on the request thread (writer.rs:1253-1271 -> 1372 -> 1504). The upload hashes the whole pack again (writer.rs:1523). `SharedDir::write_pack` holds `_turn` across write + fsync + rename + dir sync (shared_dir.rs:310-341). Tuning: pack_bytes 32 MiB, seals_in_flight 2, read_gap 64 KiB, read_bytes 8 MiB (store.rs:312-327).
- `FileReader::read` reads one chunk per `store.read` (file.rs:471-472). So read_pack coalescing (reader.rs:569-578) never runs on this path. No KEEP_CACHE on a normal rw mount (filesystem.rs:1893-1901). Default chunk profile is 4/8/32 KiB (object-core lib.rs:63-65).

**Refuted or overstated**
1. **Copy-on-clone of a 1 MiB block: wrong for the default profile.** `write` appends and then cuts until less than 32 KiB is held (file.rs:202-213). `consume` trims a single partial block (file.rs:268-281). The block that is shared after `stream_step` clones (filesystem.rs:2847) holds less than 32 KiB. The extra copy is at most about 32 KiB per write, not 1 MiB. It reaches about 1 MiB only on large-chunk profiles. F's "1 MiB copy saved" claim drops with it.
2. **C "set max_write/max_pages to 1 MiB" does nothing.** fuser already defaults max_write to 16 MiB (vendor/fuser/src/lib.rs:424; session.rs:59) and derives max_pages from it (lib.rs:622-623). The kernel caps it at 1 MiB, so it is already 1 MiB.
3. **C "raise max_readahead": not possible from init.** fuser starts at the kernel's offered value and caps at it (lib.rs:419-420). To go higher you need the bdi read_ahead_kb setting.
4. **Lock count (about 640 per MiB) is noise for one writer.** The per-chunk locks are at writer.rs:960, 1200, 1202 and 1269 (plus engine.rs:417). Uncontended, that is tens of microseconds against 26 ms/MiB. F and the lock part of E matter only under contention (the 2-worker case).
5. **E's pwritev batching gives almost nothing.** It saves 1 syscall per 1 MiB write. In PerOp each write drains its own record (journal.rs:111-129), so a single writer has nothing to batch.
6. **"Cannot reach 10-20% by tuning" and B as the main fix: unproven.**
   - Request-path CPU (est.): FastCDC about 0.5-1 ms/MiB, BLAKE3 about 0.3-0.5, zstd-1 about 1-3, about 8 memcpys about 1. That is well under the 26 ms/MiB observed.
   - The overlay (random) path also logs the full payload (filesystem.rs:3581-3583) and still reaches 61-101 MiB/s. So the journal path costs at most about 10-16 ms/MiB.
   - Per 64 MiB file (est.): a 64 MiB journal sync, plus 2 × (32 MiB pack sync_all + dir sync), synced again at the end. That is 128 MiB synced per 64 MiB file, which points to disk-bound, not CPU-bound.
   - B only overlaps the CPU share. With conv=fsync, the final fsync must still drain the queue.
   - No direct-disk dd baseline was measured on the runner. That baseline is needed before any "x gain" claim.
7. **D "1.5-3x on reads" is not supported.**
   - 128 preads of 8 KiB is about 0.2-0.3 ms/MiB (est.). At 571-1280 MiB/s the whole read costs only 0.8-1.75 ms/MiB.
   - The per-object costs stay after batching: `check` allocates or decompresses and verifies each object (pack.rs:170-179).
   - Coalescing works only when chunks sit next to each other in one pack (reader.rs:571-575). Deduplicated files break that.
   - Realistic gain: about 1.2-1.5x (est.).
   - D(4) passthrough cache: doubles disk use, skips verify-on-read on later reads, and needs CAP_SYS_ADMIN. It also conflicts with the "keep memory/ops low" goal.
8. **Fsync costs are per file, not per MiB.** dd conv=fsync sends one fsync per 64 MiB file. A's "1 fdatasync + 1 small fsync" comparison and the lock-held-across-sync finding apply once per file.

**Missed by the radical lane**
1. **The commit's journal trim is a third pass over the data, done under the global journal lock.** `commit_with` calls `drop_before` (branch_log.rs:488). `drop_before` (journal.rs:258-281) runs inside `change()`, so the state mutex is held, and it:
   - preads every covered record and checks its CRC, one at a time, to find the cut offset (journal.rs:263-268, `record()` at 75-95). That is about 1.1 GiB per 30 s commit at 38 MiB/s (est.).
   - copies the surviving tail into journal.new, then sync_all + rename + dir sync (journal.rs:98-121).
   - blocks every write's append for the whole time.

   Fix: keep an in-RAM LSN-to-offset map. This needs no format change. It is cheap and probably part of the 2-worker plateau.
2. **zstd makes a new context for every chunk.** `pack::compress` uses `zstd::bulk::compress` (pack.rs:145). In zstd 0.13.6 that is `Compressor::new(level)?.compress(data)` (bulk/mod.rs:35-37). The read side `bulk::decompress` is `Decompressor::new()` per call (bulk/mod.rs:54-56; pack.rs:176). That is about 128 CCtx creations per MiB written and 128 DCtx per MiB read, plus a fresh output Vec each time. Fix: a thread-local reused Compressor/Decompressor. No format change.
3. **Manifest node puts are missing from the counts.** Each full level node is a `put_kind` with its own hash, zstd and lock round (file.rs:331-334, 356-358). A clone+finish at each flush or fsync stores tail chunks and nodes (filesystem.rs:4454-4458; file.rs:361-373). Those become garbage when the stream goes on.
4. **The index lookup runs under the writer state lock** (writer.rs:405, `index.find`). The claim of scratch-file I/O under that lock (index.rs:499-521) was not checked here.

**Risks in the proposals that the lane under-states**
- **A breaks PerOp.** per_op.rs:1-5 promises that a completed request survives a daemon crash. A logs `WriteRef` only at fsync. The uncut tail (up to max + 1 MiB) is only in RAM until then. Keeping the promise needs a per-write raw spill, which is 2x bytes again. Otherwise this is a contract change and the owner must decide.
- **A "link or rename" publish.** The staging file sits in the branch-log home. The shared store can be on another filesystem or host, where rename fails with EXDEV and becomes a full copy. S3 always copies.
- **A pack key.** The key uses `store.hasher`, which can be SHA-256, not BLAKE3 (writer.rs:1523). `stream()` exists for every hasher (object-core hash.rs:30), so the incremental hash is possible. But each upload retry rewrites the origin in the tail (writer.rs:1517-1521), so the hash state must be forked before the table and tail.
- **A downgrade.** An older binary that meets an unknown op tag fails replay loudly (oplog.rs:192, 300). It does not lose data silently, but the mount fails. An incompat flag or a clean-unmount truncate is still required, and that is an owner call.
- **A crash matrix.** Fsync order (staging, then journal), torn staging tail, and the interaction with end_dead_leases (branch_log.rs:331-339) and GC floors (collect.rs:730, 1297). 18 days is optimistic.
- **B** has the same PerOp issue (the lane flags it). B also loses the REORDER_WINDOW and generation-fence logic (filesystem.rs:3611-3657, 2876).
- **C writeback cache:**
  - It is the same PerOp contract change: write() returns before the daemon sees the data.
  - Out-of-order flushes push files into overlay mode (filesystem.rs:3658-3667).
  - It gives about nothing for synchronous 1 MiB dd writes.

**Recommended order, cheapest real gains first (no format change)**
1. LSN-to-offset index and no full re-read in `drop_before`; do not hold the state lock across sync or copy (E-variant).
2. Reuse zstd contexts, and skip zstd adaptively on incompressible data.
3. Move pack upload and `_turn` work off the request thread (shared_dir.rs:311-331; writer.rs:1271).
4. Batch get_many in FileReader.
5. Measure the direct-disk baseline and run perf before committing to A or B.

A is the only proposal that removes the 2x disk bytes, but it is a one-way door that touches PerOp and the format.
