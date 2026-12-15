

===== CRITIQUE
**Verdict.** The effect enum and interpreter add about 0% speed. The design admits this. Every measurable gain in it is already a Tier 1 or Tier 2 item in the report, and each one can ship without the effect layer. The data-once stage (stage 6) has two holes that lose acknowledged writes, so it is unsafe as written. Its "1.03x disk" figure is true only for in-order streaming writes.

**Crash-safety holes (most severe first)**

1. **Another thread's drain loses acknowledged writes in stage 6.**
   - Records are queued while the cell lock is held (`filesystem.rs:3501-3506`). `drain_held` in any thread writes out the records of every thread (`metadata/src/wal/journal.rs:111-133`).
   - So thread B's drain can write A's WriteRef before A's AppendPart pwrite returns.
   - After a daemon crash: A's WriteRef points to stage bytes that are not there. I3 says "stop at the first bad record". That drops B's later record, and B's write was acknowledged. This breaks the promise.
   - `DataTok` is per request, and the queue is shared. The "compile-time check" does not cover this path.
   - Fix: the stage pwrite must finish before the record is queued. Do it inside the unlocked step where `st.push` runs today (`filesystem.rs:2858-2862`, then `log()` at :3633). With that fix, "stop at first bad" is safe again.

2. **Dup-only WriteRefs depend on GC liveness after a crash.**
   - The GC floor protects only the live writer's own packs at or above its floor (`collect.rs:1295-1297`). A dup hit in an older pack or another writer's pack is not covered by that floor.
   - After a crash the lease ends (`end_dead_leases`), so GC can collect the chunk before replay runs. Replay then finds the id missing and stops.
   - Today's tag-12 replay puts the bytes again, so it does not have this problem.
   - Until a pin that survives a crash is proven, dup writes must keep their bytes in the log. That removes the "dup 0 bytes" gain.

3. **Stage files are not covered by the temp cleanup.** `remove_dead` matches only `PART` (`shared_dir.rs:425, 544`). It needs a rule for stage files. Another host's cleanup or takeover must not delete a stage file that a crashed host's replay needs.

4. **Downgrade protection needs an extra sync.** The new start MAGIC "while tag 16 exists" means a rewrite of the start header plus fsync on the first tag-16 append. An old binary then refuses any dirty journal. This is acceptable but must be documented.

**What the stage-6 claim leaves out**

- **Only in-order streaming writes get data-once.**
  - Writes ahead of the stream wait in the reorder window: `pending.insert(offset, data.to_vec())`, up to 64 MiB (`filesystem.rs:3647-3655`).
  - Random writes switch to an overlay (`filesystem.rs:3582-3586`).
  - In both cases the data is not cut into chunks at write time, so there are no ids to reference, and the full tag-12 record stays.
  - Linux with 2 or more pool workers reorders writes, so it hits these paths more often than the design assumes.
- **The carry (bytes not yet cut into a chunk) is larger than 32 KiB on big-chunk stores.** With the owner's 16 MiB chunks, the carry is up to 16 MiB, so the log is near 2x again. At 128 KiB writes and 32 KiB chunks it is about 6-25%, not 3%.

**A hidden hop in both "today" and the design**

- At each commit, `drop_before` installs a new journal: it copies the whole live tail into `journal.new`, then fsync, rename and a directory fsync, all under the journal state mutex (`storage/src/journal.rs:98-119, 271-296`).
- The LSN-to-offset map removes only the scan, not the copy.
- The real fix is a new log segment at the cut. That is a journal layout change, so it needs a #156 read path.

**Overstated or wrong claims**

- **Read estimate.** The 550-750 MiB/s figure has no profile behind it. Read CPU is still 3.8 ms/MiB with no zstd and no mmap churn (report §2.2). Hash removal explains about 0.5 ms (566 vs 436 MiB/s). Where the other ~3.3 ms goes is unknown. A floor of about 1.0 ms/MiB is plausible under Verify=Always (hash 0.5, FUSE 0.2, preads and copies about 0.3), but the 1.3-1.8 ms/MiB estimate needs `perf` first.
- **`place_many` under one writer-state hold.** On file runs, `Run::File::find` can read index blocks from scratch (`index.rs:499-510`). One hold across about 128 finds means IO under the writer mutex, and a longer hold than today's per-id holds. This breaks the design's own "no IO under lock" rule. Look up `mem` under the lock and the runs outside it (critique #7).
- **Memory bound per worker.** "Request + 1 max chunk ≈ 1.1 MiB" is false on 16 MiB-chunk stores: it is about 17 MiB per worker.
  - A 128 KiB read there decodes and hashes a whole 16 MiB chunk each time, unless the one-chunk cache per handle stays (`file.rs:469-476`).
  - That cache conflicts with the zero-copy reply iov that points into a pooled extent buffer.
- **Stage-4 order is wrong.** "CDC, then `hit_many` on new ids, then HashCompress" cannot work, because the id is the hash (`writer.rs:958-960`). The order must be: hash (parallel), then `hit_many`, then compress the misses only.
- **CPU budget for the compute pool.** The pool already uses half the CPUs (`pool.rs:264-267`). A compute pool of cores-1 on a 4-vCPU runner over-subscribes. On macOS there is 1 worker.
- **KEEP_CACHE invalidation targets the wrong events.**
  - Overlay or splice installs only re-chunk the data; the bytes the user sees do not change.
  - Real sources: other mounts or hosts that commit to the same branch, replay, branch switch or restore, and truncate. A local plan checker cannot see writers on other hosts.
  - `inval_inode` (`vendor/fuser/src/notify.rs:188`) on the same inode, called from inside a write handler, may deadlock (libfuse warns about this kind of call). It should run on another thread, without the cell lock.
  - FSKit/FUSE-T support for notify is unknown, so treat this as Linux only.
- **The "Logged token" adds no safety.** It does what `log_write_out(lsn)` already does (`handlers.rs:504-507`). It is documentation, not a new guarantee.
- **fdatasync outside the mutex.** The `synced_upto` watermark must not advance past a failed sync, and the failure must set `broken`, as today (`journal.rs:229-236`).

**Hops, corrected**

| Path | Today | Format-kept design | Data-once (in-order streaming only) |
|---|---|---|---|
| Write, copies per byte | ~8 user + 2 kernel, plus the commit tail copy (read + write of bytes past the cut) | ~4 (agree), plus tail copy unless the log is segmented | ~2 |
| Read, syscalls per MiB (8 KiB chunks) | ~160 | ~24-32 (agree) | n/a |

For data-once, the pending and overlay paths stay at about 4 copies, and dup writes are unchanged until a GC pin exists. The read row assumes 8 KiB chunks; 16 MiB-chunk stores need their own analysis.

**What survives**

- A batched read per request with a leaf cursor, decode straight into a reused reply buffer, no zero fill, a clamped extent, and a reply as an iov (about 20 lines in vendored fuser).
- A byte-identical tag-12 record written by one pwritev with a chained CRC (small gain, about 0.5 ms/MiB).
- Group fsync outside the mutex with a watermark.
- Parallel hash and compress, with the order fixed.
- A crash test that cuts the trace at every prefix (MemIo). This is the real value of the "effects" idea. It can be built as a recording and fault-injecting backend behind the existing `Journal`, `SharedPacks` and `Scratch` traits, with no `Effect` enum and no two-phase handlers.

**What must change**

- Drop the effect enum and interpreter as an architecture. The cell state machine already runs IO as unlocked steps (`run_step`, STEP_TRIES, generation fences). A second plan layer duplicates it.
- Stage 6:
  - Do the stage pwrite before the record is queued.
  - Limit data-once to in-order streaming.
  - Keep bytes for dup ids until a GC pin that survives a crash is proven.
  - Use a segmented journal (with a #156 read path).
  - Add a stage-file cleanup rule.
- Give memory bounds per handle on big-chunk stores, and do the index run lookups outside the writer mutex.

**Single best first step.** Run `perf` on the cold read path first, to find where the 3.8 ms/MiB goes. Then change `FileReader::read` (`file.rs:436-485`):
- collect the ids for the request with a leaf cursor;
- make one `get_many`-style call (`writer.rs:1112-1145`) that is clamped to request + 1 chunk, reuses its buffers, does no zero fill, and decompresses with a zstd context per thread into the output.

This is about 2-3 days, needs no format change, and is measurable against the report's matrix plus syscall counts. Reads are the owner's top priority, and this step needs no effect framework.

===== CRITIQUE
**Verdict on the rival design ("land once, describe later")**

The core idea holds up: a disk-backed open pack whose bytes are never rewritten. The read extent cursor also holds up. Five points do not hold as written: the fsync rule, how long segments live, DedupRef, the extent sizing, and the gain estimates. Each needs a fix before it can ship.

**Claims the code confirms**
- **Gaps in a pack are legal.** `read_table` checks only the magic, `count*ENTRY+TAIL+data==len`, the tail hash and `end()<=data` (pack.rs:226-256). A pack's key is the hash of all its bytes (pack.rs:76-78). Sealed segments would be valid format-11 packs.
- **`stage/` is safe from the sweep.** `remove_dead` deletes only names with the given ending (`.part`) that are not locked (local.rs:95-115).
- **The pack write is heavy.** `write_pack` does a 32 MiB `write_all_at` + sync + rename + dir sync while it holds `self.packs` (shared_dir.rs:310-341).
- **Each fsync is its own journal sync** under the state mutex (journal.rs:229-236). `drop_before` re-scans the old records and copies the rest into a new file (journal.rs:258-296).
- **Old binaries fail loudly on a new tag** (oplog.rs:192 `_ => return None`). They do not lose data silently.

**Crash-safety holes**
1. **Group fsync can lose fsynced data (critical).** A journal `fdatasync` makes all earlier records durable, also file G's WriteRefs whose segment bytes were never synced. After a power loss, G's record fails its hash check. I2 then stops replay at that record, so F's fsynced records after it are dropped. That breaks POSIX fsync.
   - Fix: every journal sync first runs `fdatasync` on every segment with unsynced bytes. There is about one open segment per shard, so this is cheap.
   - Or: a hash mismatch on a WriteRef makes a hole for that record only, and replay goes on. That is safe only if later records that depend on it are handled.
   - Side effect: an fsync of one file now also flushes the segment bytes of all other streams (the same tangle as ext3 `data=ordered`).
2. **Segment lifetime tied to the lease loses acknowledged writes.** I4 deletes a dead writer's segments when its lease expires. The journal belongs to the branch and survives the lease. Another process can take it over and replay it (`end_dead_leases` takes the journal lock, branch_log.rs:320-339).
   - Scenario: the daemon is down longer than the lease. The collector deletes `stage/S`, then replay of the WriteRefs fails.
   - Also, a pack that was published but not committed belongs to a writer that has no floor once the lease is gone. It is then `Good` with `live==0` and gets deleted (collect.rs:1297, 1541-1544). Only the `stage/` hard link keeps its bytes.
   - Fix: `stage/` is owned by the branch journal, named `<branch>/<lsn-range>`, and is deleted only after the commit cut. Never on lease expiry.
3. **DedupRef (S7) is not safe.** Today a dedup hit is protected by the writer's in-RAM `hits`/`saved` state (writer.rs:343-349). That state is gone after a crash. If the collector runs during the downtime, it can delete ids that only the journal tail names. Replay then installs a manifest that points at missing objects, which is a silent loss. Today this cannot happen, because the journal holds the full data.
   - Land-first duplicates are safe: the bytes stay in the segment and replay chunks them again.
   - Drop S7. Or add a durable pin, such as journal-tail ids in the GC root set, and prove it first.
4. **The payload hash is not counted.** Hashing 1 MiB with BLAKE3-128 on the reply path costs about 0.2-0.35 ms/MiB, which the reply-path budget leaves out. Use CRC32C (in hardware, about 0.03 ms/MiB), the same as the journal uses today. The pack key at seal gives the real content binding.
5. **The "incompat marker in the branch head" is a second format change.** The design does not list it. It still needs to be checked whether old binaries reject an unknown marker (record.rs is not verified).

**Memory**
- In RAM the design is bounded, except in two places:
  - **Reads that have not been chunked yet.** Read-after-write of data that is not yet chunked needs a per-inode map of pending extents. Its bound is the in-flight buffer pool; the design must state that.
  - **The fuser buffer.** Handing the buffer over needs a change to vendored fuser: today one `read_buf` is reused per worker (read_buf.rs:8), and with more than one worker it is copied out (`to_vec`, fuse_callbacks.rs:829).
- **Space on disk is not bounded in a useful way.** E = 4-8 MiB per stream, in 32 MiB segments, with 1B small files: a 100 KiB file can leave about 4 MiB dead. GC copies any pack that is at least one fifth dead (`dead_one_of: 5`, collect.rs:52 and 1541). Almost every pack would be copied again, which brings back the hop the design removes.
- **Duplicate-heavy streams** give packs that are more than 20% dead, so GC copies them as well.
- Fix: extents start at 64-256 KiB and grow geometrically per stream. GC must also count dead bytes in a different way.
- **16 MiB chunk profiles:** with E smaller than the maximum chunk, the extent edges force a cut every 4-8 MiB. That breaks the big-chunk profile. E must be at least the maximum chunk.

**Gains are overstated**
- **CDC + BLAKE3 + index.** The design assumes 0.9-1.6 ms/MiB. The report measured 3.3-3.5 ms/MiB as the lowest total, of which about 1-2 is mmap churn (report lines 95 and 262-264). It also says "after Tier 1, one core still needs about 5-9 ms/MiB" (line 246). So one chunk core keeps up to about 300-600 MiB/s, not 600-1000. With backpressure, a realistic new-write figure is about 250-450 MiB/s.
- **Cold reads.** The summary says 900-1200 MiB/s; the design's own S2 row says 600-900. A cold `preadv` from disk waits on the device. The FUSE floor was measured for writes (about 1200). Use 500-900 until measured.
- **Read request size.** The claim "a 1 MiB request is one preadv" is not shown. The report says readahead is capped by `read_ahead_kb` (line 195), often 128 KiB. Then there are 8 requests per MiB, and each must also read and hash the whole chunks at its two edges. With 16 MiB chunks, a 128 KiB read reads and hashes 16 MiB.
- **Seal read-back.** It is one more full read and hash pass. The key hash uses the store hasher, which can be SHA-256 per store, so it cannot be built up as the bytes arrive. "2 copies" is really 3: kernel to user, pwrite, and read-back.

**macOS (FSKit via FUSE-T)**
- io_uring, passthrough, FUSE-over-io_uring and KEEP_CACHE do not apply.
- With `F_FULLFSYNC` used twice, every fsync flushes the device twice. Do a plain `fsync` of the segment, then one `F_FULLFSYNC` of the journal. One device flush covers both.
- The disk-backed pack and the extent cursor do apply.

**Complexity**
- **S1 (10 days, zero gain).** It refactors every handler with no change in behavior. Cut it down to effects for the write and fsync path plus the crash simulator, built together with S3/S5. Everything else stays as it is. A narrow "functional core with effects" is where the owner's idea pays: the ordering rules above (fsync, segment lifetime) can be checked by the simulator.
- **Many shards.** For one writer they gain about 0%; leave them to a later stage.

**What survives**
- S0
- S2 (extent cursor, one batched locate per manifest leaf, `preadv` into the reply buffer, a verify-policy hook)
- S3 (disk-backed open pack, sealed by link on a seal thread). Note that `write_pack` today uses `temp/*.part`, so the link variant needs its own lock path.
- S4 (compression in compaction)
- S5 (only after the fsync and segment-lifetime fixes, with CRC32C records and geometric extents)
- A narrow effect interpreter with a crash simulator

**What must change**
- Fix the fsync rule and segment lifetime as above.
- Drop or prove S7.
- Size extents geometrically and change the GC dead-fraction rule.
- E must be at least the maximum chunk.
- State the extra format marker.
- Use one device flush on macOS.

**Single best first step: S2, the read extent cursor.** Reads are the owner's top priority. It needs no format change and no change to crash rules, and it works on both platforms. Measure it with the read column and CPU per MiB, and record the actual FUSE read request size (128 KiB or 1 MiB) first.

===== CRITIQUE
**Verdict:** the read-side direction holds up: one plan per READ, batched preads, reused buffers, a per-thread decompressor, and no index lookup under the writer mutex. But several claims are wrong against the code. The memory figures are 4-5x low. The design breaks the dedup case and big-chunk stores, and its concurrency stage fights the per-inode reader map. The two hash-skipping ideas weaken the integrity check, not only cut its cost. The 10-20% goal rests on a `read_ahead_kb` step that a normal Docker container cannot do.

**What survives (checked against the code)**
- **Per-chunk fetch today:** `file.rs:471` calls `store.read(&id)`, which reaches `Writer::get` → `get_many([id])` at `writer.rs:1105-1140`, then `place` under the state mutex (`writer.rs:267-270`). Correct.
- **Allocations and copies today:** `vec![0; len]` per extent (`reader.rs:584`), `to_vec` / new decompression context in `check` (`pack.rs:173-176`), `extend_from_slice` (`file.rs:476`), `reply.data` (`fuse_callbacks.rs:470`). Correct.
- **Gather reply:** `ChannelSender::send` already takes `&[IoSlice]` (`channel.rs:144-149`), so `data_iov` is a small vendored patch. Correct.
- **Readahead:** `open_flags` sets no `KEEP_CACHE` on live mounts (`filesystem.rs:1893-1901`). Init can only lower readahead; `max_background` is 16 (`vendor/fuser/src/lib.rs:419-421`).
- **Pack tables:** each pack carries its own table, checked by `tail_hash` (`pack.rs:226-262`). The pack name is a content key, so a cached table can be "gone" but never "wrong".
- **Index blocks:** read with no cache, then `short_hash` and a Vec decode per lookup (`index.rs:408-431`). Correct.
- **Crash promise:** untouched. Reads write nothing durable, apart from today's streaming-read `finish()` puts.
- **Format 11:** no on-disk change in S1-S6. Correct, provided the verify policy goes in daemon TOML and not in a store key.

**What is wrong or overstated**
1. **Table size is 4-5x too low.** `pack_objects` defaults to 16Ki (`store.rs:314`), not 4096.
   - Text packs (about 2.5 KiB stored per chunk) and small-object packs hit about 12-16k entries.
   - On disk that is 736 KiB per table. Decoded as `Vec<(ObjectId, Loc)>` (33 B + a 24 B `Loc`, about 64 B with alignment) it is about 1 MiB in RAM.
   - The 64-table LRU is therefore about 64 MiB, not 13. The "verified" bitmap is 2 KiB per pack, so 8192 packs is 16 MiB, not 4.
   - `read_table` also does 2 overlapping preads (64 KiB, then the whole table, `pack.rs:239-247`).
2. **Dedup breaks the predictor.** A file whose chunks dedup into many packs makes every new pack touched trigger a 736 KiB table load plus hash plus decode, to serve maybe one 8 KiB chunk.
   - That is up to about 90x read amplification on exactly the files dedup exists for.
   - Fix: load a table only after N index hits in the same pack within a window; otherwise stay on the index.
3. **`verify = always` plus the "verified" bitmap is not "always".** After page-cache eviction the bytes come from disk again and are not hashed. Disk corruption is exactly what the check exists to catch.
   - The bitmap is therefore a weaker trust policy in disguise and needs the same owner call as `ingest`.
4. **`ingest` has no base in the code.** The "peer fetch checked by pack key (`writer.rs:1523`)" does not exist.
   - `key_of` runs only on the write side (`writer.rs:1523`, `collect.rs:1982`). No read path checks a pack against its key.
   - The shared dir also holds packs written by `slicefs gc` and other writers, and the daemon has no record of where a pack came from.
   - In practice `ingest` means "unverified unless this daemon sealed it in this lifetime".
   - With hash checks off, any planner off-by-one on the reused, unzeroed `ExtentBuf` sends another file's bytes to the caller. That is a data leak across users, not only a wrong read.
   - Also: stores may use SHA-256, so the 0.6-0.7 ms/MiB hash cost is BLAKE3-only.
5. **The manifest cache is stale-prone.** The content digest is immutable, but the mapping from inode to digest is not.
   - Today `get_manifest(ino)` runs on every read (`filesystem.rs:4149-4153`), so another handle's close/commit, a truncate, or a splice install is seen at once.
   - Caching it per handle at `open()` breaks that. It needs the same invalidation points as `KEEP_CACHE` (S5), so it cannot ship in S2 alone.
6. **S4 concurrency conflicts with the per-inode cursor.** `read_root` uses `try_lock` on the per-inode reader, and a busy lock makes it open a private `Reader` (root reload, no cursor) (`filesystem.rs:3196-3198`).
   - With k = 3-4 readahead READs on one file, 2-3 of them take the cold path every time.
   - Fix (and the right functional shape): the cursor is a value computed per request from a shared, bounded node cache keyed by content id. The planner then takes immutable inputs, not `&mut LeafCursor`.
7. **Big-chunk stores (up to 16 MiB chunks) regress.** Today `FileReader.chunk` keeps the last decoded chunk (`file.rs:396, 471-475`). The design drops it.
   - A zstd 16 MiB chunk must be fully decompressed and hashed for every 1 MiB (or 128 KiB) request: 16-128x more work.
   - Smaller version for 8 KiB chunks: each chunk that straddles two requests is read and hashed twice.
   - Keep a bounded per-reader decoded-chunk slot for chunks larger than R.
8. **Wall-clock claims.**
   - The FUSE write floor is about 1200 MiB/s at k = 1, already about 15% below direct (1400-1460). A read floor is likely similar.
   - At k of about 1.3, wall time is roughly transport plus unoverlapped disk plus CPU/k, which is at least 1.0-1.3 ms/MiB. So S3 is more likely 600-850 MiB/s than 800-1000.
   - The 10-20% goal needs S4. Non-privileged Docker mounts `/sys` read-only, so "root or Docker" is wrong: it needs host root or a privileged container.
   - The 256 MiB table runs hold about 32k ids, which equals `index_in_ram` (`store.rs:316`). The 0.5-0.6 ms/MiB `place` saving may be near zero there.
9. **Hidden costs today that support the design.** `SharedDir::pack_file` takes a mutex on every read. Every 64th read, `close_removed` runs `fstat` on up to 64 cached files (`shared_dir.rs:183-218`). That is about 1 `fstat` per pread, about +128 syscalls/MiB today. Batched extents remove it.
   - Also: a pack that GC deleted usually stays readable through its cached fd (it stays on disk while the file is open), so NotFound comes later than the design assumes. That is harmless because the content is the same.
10. **Copies for zstd data are 4 passes, not 3:** pread, decompress, FUSE copy, user copy. Today it is 5.
11. **The read-only capability claim is empty.** The committed path never stored objects. The streaming path still calls `st.finish()` (`filesystem.rs:4126-4130`) until Tier 1 #9 lands.
12. **macOS (FUSE-T):** `StreamSocket::send` serializes every reply under one write mutex and adds socket and NFS-server copies (`channel.rs:206-222`). The 128 KiB `mallopt` threshold is Linux glibc only (`alloc_tune.rs:30-36`), so the buffer-reuse gain is smaller there. A 2-3x gain on macOS is not supported until a macOS baseline exists.

**What must change**
- Gate table loads by hit count, and size the LRU from real entry counts. Budget about 1 MiB per table, or store the table as compact sorted slices rather than `Vec<(ObjectId, Loc)>`.
- Make the cursor a per-request value over a shared, content-keyed node cache.
- Keep a decoded-chunk slot for chunks larger than R.
- Move the manifest-digest cache and `KEEP_CACHE` together under one invalidation hook at every manifest install.
- Treat the "verified" bitmap and `ingest` as one owner-gated trust policy, local backends only. Keep strict length checks (no `set_len` past n).
- Restate targets:
  - Linux without the readahead step: about 600-850 MiB/s.
  - With host-root readahead: a measured, not assumed, about 1000-1250 MiB/s.

**Single best first step:** have `FileReader::read` collect the request's chunk ids and make one `get_many` call, using the existing `read_located` coalescing (`reader.rs:521-560`). Clamp it to the request plus one chunk. Add a per-thread zstd decompressor and an in-place `check` (no `to_vec`). Measure in the same run the FUSE READ size and in-flight count, using `SLICEFS_FUSE_TRACE` with no code changes. This step has no format, policy or locking risk, it is easy to compare against today's reader, and the READ-size trace decides whether every per-MiB number above is off by 8x (128 KiB READs instead of 1 MiB).

===== CRITIQUE
**Verdict:** most of the design is sound, but it is too heavy and it overstates two gains. Keep KEEP_CACHE, RootCache, READDIRPLUS with values from the cursor, the journal fixes and negative entries. Remove the notifier and withhold bitset from the writable-mount path, cut the Effects spine down, defer S8, and re-estimate the small-file and commit-stall gains. None of this moves the measured cold-read number (250-330 vs 1400-1460 MiB/s), which is the owner's top priority. This lane improves warm reads and metadata only.

**Claims that match the code**
- `ctl::Op` has only `Commit` (ctl.rs:102-107).
- The lease holder is the only writer, and a lost lease gives EIO on writes (lease.rs:1-12).
- `open_flags` sends no flag on writable mounts, KEEP_CACHE on fixed mounts and DIRECT_IO on following mounts (filesystem.rs:1893-1901).
- `TTL` is 1 s (filesystem.rs:2592).
- Today init asks for only ASYNC_READ and BIG_WRITES (vendor/fuser/src/lib.rs:113), plus ATOMIC_O_TRUNC (fuse_callbacks.rs:329). AUTO_INVAL_DATA is not asked for today, so the EXPLICIT_INVAL_DATA point only protects the size-change path. It is optional, not required.
- Every READ with no cell calls `get_manifest`, then `load_manifest`, then `get_object`, which is `cs.read` with no cache (filesystem.rs:4154, store.rs:1747-1750, store_io.rs:113). So RootCache is a real saving.
- `FileJournal::append` makes 2 pwrites per record (storage/src/journal.rs:213-217).
- `sync` runs fdatasync inside `change()`, so it holds the state mutex (journal.rs:229-236).
- `drop_before` re-reads and CRC-checks the whole prefix under that mutex, then installs (journal.rs:258-283).
- open, release and flush each call `log_write_out` before the reply (handlers.rs:300, 313, 332).
- `Replayer::finish` releases the open replay handles (oplog.rs:291-296).

**Crash-safety holes and errors**
1. **Withhold bitset is unsafe as written.** Inode A misses an inval and its slot bit is set. Inode B hashes to the same slot, opens first and clears the bit. A then opens with KEEP_CACHE and reads stale pages. So "a collision costs one dropped cache" is false unless the bit is never cleared on open. Better: drop the bitset. Your own invalidation table shows that writable mounts need no invals. On a write error the kernel already clears up-to-date (as the design says), so the notifier guard does nothing there.
2. **Ride-along Release.**
   - The kernel does not wait for the RELEASE reply in close(); only FLUSH blocks close(). Release riding along saves daemon pwrites but no app latency.
   - `finish()` calls `handle_release` with the replay-time `logged()` (oplog.rs:293). So ctime, and maybe atime, differ after a crash.
   - Only Flush is worth riding along.
   - "+10-20% creates/s" is overstated. The saving is about 2-3 page-cache pwrites of about 30 B each (a few µs), against 5 FUSE round trips and 3 object puts per file. Expect a few %. Measure it with S0 before you build it.
3. **Cut offset (S5b).**
   - Off-by-one risk: `WalCut.last` is the last record kept up to the cut. `drop_before(l)` drops records with lsn < l. The head checked at `end_off` must have lsn == `last+1`, not `upto`. Spell this out and test it.
   - Copying [end_off, E1) without the state mutex needs a separate drop mutex. Without one, two drops, or a drop racing `install`, can see `s.file` swapped mid-copy.
   - Reading the old file through a captured `Arc<File>` is fine.
4. **fdatasync outside the mutex.** If gen changed, the old-file fsync result is thrown away. An EIO on it must still set `broken`, or a fsync reports success after a writeback error (the fsyncgate problem). The design's handling is close; make it explicit.
5. **Commit-stall estimate.** The prefix re-read usually hits the page cache (just written), not the disk. The stall is CRC plus copy at memory speed, about 0.3-1 s for 2 GiB, not 1.5-3 s. It is still worth fixing.
6. **Commit trigger on log bytes.** Each commit cut may seal partial packs early (32 MiB write-once packs), which adds small packs and GC work. Check the cost per commit before choosing 256 MiB.
7. **Truncate during a grow (all mounts, already there today).** A closed-file splice serves the old manifest during the splice (filesystem.rs:4081-4086). A short READ reply while i_size is larger can make the kernel shrink i_size (fuse_short_read) if attr_version did not change. With KEEP_CACHE, those zero-tail pages stay cached across opens. Add a test: truncate-grow, then read at once.

**Overstated or hidden costs**
- **"0 FUSE requests" on warm re-read is false.** Each open still sends OPEN, FLUSH and RELEASE, plus GETATTR after 1 s until S4. The transfer itself is 0 requests, which is correct.
- **"Warm ≈ ext4".** Read-after-write is cached only for full pages. With no writeback cache, partly written pages are not marked up to date.
- **`ls -l` 10.1k → 400 requests is not proven.**
  - The handlers implement getxattr and listxattr (fuse_callbacks.rs:677, 716).
  - Newer coreutils (gnulib `file_has_aclinfo`) sends llistxattr per file. With an LSM on, the kernel also sends security.* getxattr.
  - That can keep N requests per listing. S0 must count them.
- **Effects spine.** Today handlers already return `(r, lsn)` and call `log_write_out` after the locks are released and before the reply. The interpreter only renames this. Batching across requests already happens: `write_out` drains every pending record under `writer` (wal/journal.rs:141-150). Keep only a `Durability` tag on the logged record. Do not tie it to S1.
- **pwritev.** It removes the 2N pwrites per drain. For a full-data log the time goes to the data bytes, so the gain is small except for small records.

**macOS (FSKit via FUSE-T)**
- No evidence was found that FUSE-T honors KEEP_CACHE, negative entries (ino 0), READDIRPLUS or the notify calls. Under FSKit, caching belongs to the FSKit/VFS layer.
- The init bit numbering below 32 may differ on macOS (fuser lib.rs notes this).
- Ship all of this on Linux only. The notifier gains nothing on macOS.

**Memory:** the bounds hold (RootCache 4 MiB, pc_root 2 MiB, per-handle hint). Removing the notifier queue and the bitset removes about 360 KiB and a thread. Kernel negative dentries can be reclaimed and are not counted in daemon RSS.

**Format 11:** S1-S7 change nothing on disk. S8 is a one-way door, and RootCache already gets most of its read gain at runtime. Defer S8 until the 1B-entry index cost is measured.

**What survives, by stage**
- **S1-min:** KEEP_CACHE on writable Linux mounts behind a flag. No notifier, no bitset, no Effects.
- **S2:** RootCache.
- **S3:** values from the cursor and READDIRPLUS. Negative entries only on writable and fixed mounts.
- **S4:** TTL flag.
- **S5:** with the fixes above (drop mutex, lsn+1 check, EIO handling).
- **S6:** Flush only.
- **S7:** the pc_root rule without the prolly diff.

**Single best first step:** S0 counters together with S1-min.
- KEEP_CACHE on writable Linux mounts, about one line in `open_flags`, behind a flag.
- A coherence suite: write then reopen-read, partial-page write, O_TRUNC, truncate grow and shrink, rename-over, write EIO, mmap write.
- A new "warm" benchmark column (read twice, no drop_caches).
- Count FUSE requests per opcode for `ls -l`, including GETXATTR and LISTXATTR.

===== CRITIQUE
**Verdict on "stage-final":** the core idea holds up. The "1 disk write" and throughput claims are overstated. The crash argument has two real holes, both fixable. The reads gain belongs to other changes.

**Verified true**
- Pack format allows gaps and overlaps. Entries are only id/off/stored/raw/kind, with no per-object framing, and `read_table` checks only `l.end() <= data` and `want+data==len` (pack.rs:1-7, 254-256). So a sealed stage file is a legal format-11 pack.
- GC copies a pack when dead*5 >= len (collect.rs:34,49,1540-1544). A dead writer's packs below its floor are collected (collect.rs:725-733, 1297-1299).
- No sweeper touches `<key>.journal/`. `journal.rs` and `branch_log.rs` have no `read_dir` or `remove_file` cleanup.
- Today `append` does 2 pwrites under the state mutex (journal.rs:213-216). `sync` is one data sync (journal.rs:229-236). fsync is flush followed by `flush_wal` (handlers.rs:341-358).
- P1 under R1 is the same level as today: bytes and record are in the page cache before the reply.

**Crash-safety holes (must fix)**
1. **A stage CRC failure stops the mount; it does not cut the journal.** Today replay treats any bad record as a hard error and the mount fails (oplog.rs:221-234, 298). The journal cut exists only at open, for journal-level CRC (journal.rs:7-9). "Cut at r_j" therefore needs a new `Journal::truncate_at(lsn)` plus sync before the first new append. Without it, records appended and fsynced after r_j sit behind a record that still fails. At the next crash they are dropped, so P2 is broken. Add this to R2 and to the simulation model.
2. **Retry by rewriting the tail in place corrupts a published pack.** `write_pack` retries after an unclear result with a new origin (writer.rs:1508-1520). SharedDir returns Ambiguous when the dir sync fails after the rename (shared_dir.rs:300-304). With a hard link, the inode may already be visible as `pack/<key1>`. Rewriting its 56 B tail makes the bytes no longer match their name. This also contradicts the "no pwrite after seal" typestate. Rule: once a link was tried, any retry writes a new file (`copy_file_range`). Never mutate the inode.
3. **Seal and reserve race.** "Wait until inflight==0" is a TOCTOU (check-then-act) race: a write can reserve after the check. Put a closed bit and `reserved` in one atomic word and set it with CAS before the wait. Without this, a late pwrite lands inside a linked pack.
4. **Every journal sync path must sync stages first,** not only fsync. That includes `fsyncdir` (handlers.rs:357), commit and release. R3 has to hold for all of them, or the prefix argument breaks.
5. **Replay order under concurrency.** Today the record is logged inside the hold that applies the write (filesystem.rs:3501), so LSN order equals apply order. StageWrite may run outside the cell lock, but Log must stay inside it. The effect DAG must say this explicitly.
6. **The stage dir fsync must come before the journal sync** that covers the stage's first record (R3 states this). On macOS, plain `fsync(stage)` followed by `F_FULLFSYNC(journal)` costs one cache flush. `FileSync::data` is `sync_data`, which is `F_FULLFSYNC` on Apple (local.rs:20-23,44-48). Two of those per fsync at 20-35 ms each would double macOS fsync latency, so this order is required, not optional. Linux has 2 flushes either way. `sync_file_range` is not safe there: unwritten-extent metadata is not committed.

**Overstated gains**
- **Stage 4 at 300-380 MiB/s is not supported by the measurements.** "No zstd + no mmap churn", with the full log, already measures 3.5 ms/MiB and 218 MiB/s on text, and 4.5 ms/MiB and 163 MiB/s on random (report 2.1/2.2). That row already includes deleting the zstd work. Stage 4 removes the remaining copies (about 1 ms/MiB, critiques:270) and adds pwrite+CRC (about 0.4). Expect about 3.0-3.4 ms/MiB, so about 220-280 MiB/s. Most of the jump from 57-71 comes from removing zstd from the request path, which needs no journal change at all.
- **Hidden copy at seal.** The pack key is computed over all bytes (pack.rs:13, writer.rs:1523). Hashing 32 MiB through pread is one more kernel copy per byte: 3 kernel copies, not 2. If the store uses SHA-256, it also costs about 0.5 ms/MiB CPU, competing for the same VM cores.
- **"1 disk write" holds only when there is little duplicate data.** Any stage with at least 20% dead bytes is copied, either at seal by the design's own rule or by GC right after the commit (collect.rs:1540). Partly-duplicate data (a common pattern for a program that embeds SliceFS) then writes its live bytes twice. Overlapping fsync-tail objects are counted twice as live (saturating_sub), so GC compaction can fail to trigger.
- **Little or nothing is gained in several cases:**
  - Writes below `inline_max`: small files stay at 2 disk writes.
  - The Small class (last chunk under 4 KiB).
  - `--local` on another filesystem, the decentralized setup: `copy_file_range` is a second write.
  - The big-chunk profile: a 16 MiB chunk crosses a 32 MiB stage boundary about half the time and is copied.
  - macOS, if FUSE-T 1.2 delivers writes below `inline_max`. Not verified. Measure write sizes there first.
- **fsync claim is wrong.** Today's fsync syncs about 1x the bytes, not 2x: packs are not synced at fsync. The design gives the same byte count with 2 flushes, so it is no win and slightly worse on Linux.
- **Reads (owner priority): this design gives almost nothing.**
  - Random data is already raw: `compress` returns None (pack.rs:145-161), yet reads are 326 vs 1396 MiB/s.
  - A sequential single writer already appends file-ordered into one open pack (writer.rs:1253-1263).
  - `get_many`/`read_gap` already exist (reader.rs:316, 569-578).
  - The read gain comes from no-zstd policy, batching, KEEP_CACHE and removing `to_vec` in `check` (pack.rs:172). Take out the 600-1,000 MiB/s claim.
- **S5 is inconsistent.** If fsync does not wait for the chunking backlog, put errors cannot "surface at fsync". If it does wait, `dd conv=fsync` is limited by total CPU (about 3 ms/MiB over the cores), not by 0.6-0.8. Pick one.

**Memory**
- The per-writer bound (about 1-2 MiB vs up to 128+8 MiB) holds. This is S3's real, measurable win.
- Until S7, the pending map (REORDER_WINDOW, filesystem.rs:56) and the overlay still hold bytes, up to 64 MiB per handle. The memory section implies S4 removes this; it does not.
- Docker charges dirty page cache to the cgroup. The commit trigger must count that memory as well.
- `close_removed` keeps the fds of packs with nlink>0 (shared_dir.rs:221-224). After GC unlinks `pack/<key>`, the stage link keeps nlink=1, so fds leak until the stage is unlinked. Minor, but bound it.

**Format, GC and complexity**
- The shared store stays format 11. Tag 16 is a one-way door for the journal (oplog.rs:192 gives "cannot decode" and the mount fails), so it is the owner's call. Prefer a journal-start incompat flag so the failure message is clear.
- Scrub and stats on packs with gaps are still untested.
- The sans-IO planner as a rewrite of the whole write path is too much for 10 days. Use effects only at the durability boundary (stage, journal, link, reply), with a simulator that models two crash kinds:
  - Daemon crash: page cache kept.
  - Power loss: unsynced data lost in any writeback order, torn sectors.
- Plug it into crash_inproc (#490) and make the ordering rules R1-R6 into assertions. That is the useful part of the "functional with effects" idea.

**What must change**
- Add `truncate_at` to replay.
- Retry by copying, never by rewriting a linked inode.
- Set the closed bit with CAS before the inflight wait.
- Stage-before-journal sync on every sync path. On macOS: plain fsync, then one `F_FULLFSYNC`.
- Fix the numbers: S4 about 220-280 MiB/s; 3 kernel copies; a second write for stages with at least 20% dead bytes.
- Drop the reads claims.
- Move "no zstd on the request path" (kind-0 now, compression later in the background or at upload) to S0. Its gain is already measured.

**Single best first step:** S0 extended:
- one-encode pwritev;
- reused buffers;
- per-thread zstd context;
- a switch for kind-0 on the request path.

It has no format change and no change to the crash path. The measured gain is about 2.5-3.8x on new writes (57-71 to 163-218 MiB/s). Ship the effect-trace crash simulator for the journal next, then S3 (stage file as the open pack, about -100 MiB RSS), then tag 16 behind the owner decision.