# Phase 48: Remote store layout: packs and snapshot metadata - Research

**Researched:** 2026-12-11
**Domain:** Rust storage engine (`storage-engine`, `storage`, `storage-s3`), store format 10 -> 11, S3 create-once writes, prolly-tree metadata
**Confidence:** MEDIUM (code facts are HIGH; the cost numbers and the emulator quirks are MEDIUM or LOW, and marked)

<user_constraints>
## User Constraints (from CONTEXT.md)

### Locked Decisions

- **D-01 (one-way, OWNER):** The pack retention rule (OBJ-08) is not decided by the planner or the executor. Research lists 2 to 4 options with trade-offs (GC cost, S3 request count and cost, dedup, crash safety, multi-writer leases, and which format parts each option changes) and a recommendation. The plans put a `checkpoint:decision` plan (`autonomous: false`) before the pack writer plan. A task after the checkpoint writes the chosen rule in the design doc (through the af:plain skill). The pack writer plan depends on both. Plans that do not depend on the rule (D-04, D-05, and the parts of D-06 to D-12 that the research shows to be the same under every option) go first.
- **D-02 (costly):** The layout is a change of the engine store (`storage-engine` with the `storage`, `storage-s3` and directory backends), not a second store beside it. One code path serves directory and S3 stores. Reason: the engine already has packs, tables, zstd frames, create-once writes, leases and a collector with a proof of safety (`docs/design/storage-many-writers.md` §Why this is safe). A second store would need all of that again.
- **D-03 (one-way):** One store format bump, 10 -> 11 (`FORMAT_NUMBER`, the header line `slicefs-store 11`), not a new incompat flag. A header below 11 gets M2. Reason: no deployments of format 10 to protect (owner rule), and a flag is for an optional feature; this layout is the only layout. The bump is a one-way door for FUTURE users only, so all format changes of this phase (D-04, D-05, D-06 to D-10) land in this one bump, and no other plan of the milestone changes the format after it.
- **D-04 (one-way for the layout, costly for the work): fold #419.** The S3 and the directory backend get the same names under the store root for all shared parts (packs, the snapshot metadata objects, the values of the spaces, the header). Parts that exist only because of the medium (`temp/`, `lock-<space>` of a directory; the local folder of S3) stay per backend, and `docs/design/store-format.md` names them. Plan order: first the inventory of every key and path that each backend writes (with file:line), then the one layout in `store-format.md`, then the code. A conformance test writes the same store through each backend (the directory backend and the S3 stub) and compares the name lists without the per-medium parts. A test copies a directory store to the S3 stub and back by plain file copy and opens it. Reason: Phase 48 rewrites the pack keys of BOTH backends anyway (content-hash keys); #419 says "do this first or together with Phase 48, so the layout changes only once", and the owner comment on #419 asks for one bump 10 -> 11.
- **D-05 (one-way for the record, reversible for the stats output): fold #165.** Remove the reference-count table: `refcounts` of `DictMetadataStore`, `increment_refcount` / `decrement_refcount` and their calls on the write path, the `REFCOUNTS` slot of the root record, the map kind `K_MAP_REFCOUNT`, and the "saturated blocks" line of `slicefs scrub`; drop the refcount distribution of `slicefs stats` (or compute it from the GC mark only if cheap). Record the pool bench numbers (Phase 21 small-file metadata phase, 1, 4 and 8 workers) before and after. Align the docs that #165 lists. Reason: the owner comment on #165 says "do it in the same bump as #419 and #281, before the freeze"; the root record is format bytes, and this phase changes the commit metadata anyway. This plan does not depend on the retention rule, so it is in the first wave. Note: an older memory note put #165 "into the milestone after v2.2"; the owner comment of 2026-12 on the issue is newer and wins.
- **D-06 (one-way):** Pack keys and location table keys use the hash of the store (SHA-256 or BLAKE3, owner rule "hash per store"), as full 33-byte tagged ids (first byte names the hash, then 32 bytes). "BLAKE3" in the roadmap text means the default hash. The rehash copy (`docs/design/chunk-store.md` §Rehash) writes new packs and new snapshot metadata objects under the new hash; it never keeps keys of the old hash. The key text form is the lowercase hex of the id. Reason: global/decentralized goal with full-width ids (owner rule); a truncated key would make two stores disagree.
- **D-07 (costly; the size is reversible):** The split: an object whose raw size is below the minimum chunk size of the store's `ChunkProfile` goes to a small-object pack with a target size of about 8 MiB (a `Tuning` value). A larger chunk is one object under its own key (one key per chunk). Chunks go up to 16 MiB (`ChunkProfile::MAX_LIMIT`, owner rule); the 4 MiB limit raise asked in #281 is already done. Tree nodes go into the snapshot metadata object (D-08), not into small-object packs. Research confirms whether a large chunk is stored as raw bytes, as one zstd frame, or as a one-entry pack with the same table format (one reader for both).
- **D-08 (one-way):** Every object of the store (pack, large chunk, snapshot metadata object, header) is written once with `If-None-Match: *`. A 412 means the object is there; with a content-hash key that is a success (same bytes), checked by its hash on the next read. No overwrite of any key. The "lost answer" rules of `storage-many-writers.md` (mark, read back) stay for values (`name/`, `branch/`, `lease/`, `gc/`).
- **D-09 (one-way):** One metadata object per snapshot (commit) holds all tree nodes of the commit and the location table. It must work at 1B+ files with no whole map in RAM (owner rule): it is written as a stream (multipart on S3), sorted, in pages, with a small index of pages at a fixed place, so a reader reads the index with one ranged GET and then only the pages it needs. For a small snapshot one GET reads it all. The tree stays content-addressed: each node keeps its id, so a diff of two snapshots compares node ids as today. **Flag for the owner:** at 1B files the object is tens of GB; S3 allows 5 TiB per object, so one object still works, but the owner may prefer a cap with more than one object per snapshot. The plans keep one object (as OBJ-02 says) and record this as an open point in the design doc.
- **D-10 (costly):** The location table maps `id -> (pack, offset, length)` for every small object that the snapshot uses. For a reader of that snapshot it is the authority for where an object is; the bytes are always checked by their hash, and a mismatch is "damaged", never wrong bytes. Whether the engine index (scratch file, rebuilt at open) still reads pack tables for a writer, or reads location tables instead, is a research item; the plans keep the engine index as the dedup authority of a writer and add the location table beside it unless research shows a clear win.
- **D-11 (reversible):** Before packing, a writer builds an advisory map from the location tables of the N most recent snapshots (N and the RAM budget are `Tuning` values; the map never grows past its budget, and a dropped entry only costs a duplicate). A missing entry stores a duplicate; it never gives wrong bytes. The test removes a table entry, writes the same small file, and shows a second copy and the right bytes on read.
- **D-12 (reversible):** `docs/design/store-format.md` (format 11, the one layout, the snapshot metadata object, the location table, the retention rule) and `docs/design/storage-many-writers.md` (keys, collect) are updated. Every doc page written or rewritten goes through the af:plain skill (owner rule).
- **D-13 (reversible):** The design doc has a section on NVMe 2.0 KV (owner rule: model it now, build later): KV keys of the NVMe KV command set are at most 16 bytes, so a 33-byte content key does not fit as it is; the doc says how a pack or a metadata object maps (for example a 16-byte key prefix with the full id checked in the value), and the cost of large values. No NVMe code.
- **D-14 (reversible):** Tests use virtual time (`ManualClock`, `SliceScope`/`InScope`), no real sleep, with a real-time watchdog that fails, not hangs. DI is through `App`/`AppBuilder`; no global. Per-file daemon memory stays bounded: no whole file and no whole snapshot table in RAM (owner rules). The S3 emulator tests run in `storage-s3.yml` (versitygw, rustfs). The merge gate is `gh pr checks <N>` exit 0 and a PR head that contains the current `develop`; `crash.yml` and other long tests are optional, not a merge gate.
- **D-15 (reversible):** Plans are small (2 or 3 tasks each), and plans of the same wave own different files. No text names the work-side projects of the owner or the first user; say "a program that embeds SliceFS".

### Claude's Discretion

- Exact type, module and trait names; the page size and the page index form of the metadata object; the default of N and of the dedup map budget; the exact names of the one layout (from the #419 inventory).
- Whether the large-chunk tier uses a one-entry pack or a raw object (D-07), if research shows no cost difference.

### Deferred Ideas (OUT OF SCOPE)

- A global dedup index (daily base, hourly rollups, per-writer diffs): #281 open question 2; only if trees share much data.
- A cap on the size of one snapshot metadata object (more than one object per snapshot): owner flag of D-09.
- NVMe 2.0 KV backend code (design only now).
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| OBJ-08 | Owner decides the pack retention rule; it is written in the design doc before the pack writer merges | Section "Retention options" (4 options, a table, a recommendation, and what can go first) |
| OBJ-01 | Small files go into immutable packs of about 8 MiB, pack key = hash, large chunk = one object, all writes `If-None-Match: *`; emulator test shows few packs and no overwrite | Gap analysis G1-G5; key conflict (K1); small/large split; emulator section |
| OBJ-02 | One metadata object per snapshot with all tree nodes and a location table; tree stays content-addressed | Section "Snapshot metadata object" (layout, sizes at 1B, streaming, which commits get one) |
| OBJ-03 | A small file in the table of a recent snapshot is not packed again; the map is advisory | Section "Dedup map" (design, id used, test) |
</phase_requirements>

## Summary

The engine already has most of what #281 asked for. It has packs with a table and a tail, one zstd frame per object, create-once pack writes, leases, and a collector with a proof of safety. This phase changes four things. The pack key becomes a hash. Small objects and large chunks get different homes. Tree nodes of a snapshot get one metadata object with a location table. The collector gets a rule for packs that location tables point into. The folded work (#419 one layout, #165 no refcount table) is mostly independent of these and can go first.

There is one blocking conflict that the owner must see before any key code is planned. D-06 and D-08 say "pack key = hash of the pack bytes" and "a 412 is a success". The safety proof of the engine says a pack name is sent one time only and is never used again after the collector dooms it. A pure content hash breaks that rule when a retry or a second writer makes the same bytes. The cure is small: put the writer id and the pack number in the pack tail, so the hash always covers a unique value. That keeps the key a hash (D-06) and keeps the proof (A2/A3). It needs the owner to accept a changed meaning of "412 is success". See K1 below.

A second finding changes the size of OBJ-02. One metadata object with all nodes is O(all nodes) to write. A live mount commits every 30 seconds. At 10M files one small change touches about 52 nodes today, but the full object is about 1.5 GB. So the object must be made at snapshot publish (seed, tag, explicit snapshot), not at each timed branch commit. This narrows the word "snapshot" in OBJ-02 and is a one-way door; it needs the owner's yes.

A third finding: D-07 as written (own key for every chunk above the profile minimum) gives about 131,072 one-entry packs per GiB at the default 4/8/32 KiB profile, against about 32 packs per GiB today. It brings back the cost that the engine packs removed (see K1b, door 7).

**Primary recommendation:** Run wave 1 now (#165 removal, #419 inventory and layout text, one decision checkpoint with two questions: retention rule and pack key variant). Recommend retention option O1 "freeze" for the first release and the key variant "hash of the bytes, with writer id and number inside the pack tail".

## Architectural Responsibility Map

This is a storage phase. There is no browser, SSR or CDN tier. The tiers are crates.

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| Pack bytes, table, tail, zstd frames | `storage-engine` `pack.rs` | — | The one pack format of the engine |
| Pack key and one layout | `storage` (`shared.rs`, `shared_dir.rs`) and `storage-s3` | `slicefs` `backend/*` (header, `STORE_DIRS`) | Backends own names; the engine owns what a name means |
| Small/large split, dedup map | `storage-engine` `writer.rs` | `Tuning` in `store.rs` | The writer decides where an object goes |
| Snapshot metadata object (format, stream write, ranged read) | new module in `storage-engine` | `storage-s3` for multipart | The engine owns the bytes; the backend moves them |
| Tree nodes and trees | `metadata` crate | `prolly` | Nodes stay content-addressed there |
| Refcount removal | `metadata` | `slicefs` (filesystem, scrub, stats, rehash) | The table lives in `metadata`; callers are in `slicefs` |
| Retention and delete rule | `storage-engine` `collect.rs` | leases in `liveness.rs` | The collector is the only deleter |
| Format number, header, M2 | `slicefs` `header.rs` | docs | The header is the gate of every open |

## Standard Stack

### Core

No new external package is needed. All code uses crates that the workspace already pins.

| Library | Version | Purpose | Why Standard |
|---------|---------|---------|--------------|
| `blake3` | 1.8.3 (`Cargo.lock`) | Default object hash | [VERIFIED: Cargo.lock] `name = "blake3"` / `version = "1.8.3"` |
| `sha2` | 0.11 (workspace dep) | SHA-256 per-store hash | [VERIFIED: Cargo.toml] `sha2       = { version = "0.11", default-features = false }` |
| `zstd` | 0.13.6 (`Cargo.lock`) | One frame per object | [VERIFIED: Cargo.lock] `name = "zstd"` / `version = "0.13.6"` |
| `aws-sdk-s3` | 1.163.0, pinned | S3 backend | [VERIFIED: crates/storage-s3/Cargo.toml:10] `aws-sdk-s3 = { version = "=1.163.0", ...` |

### Alternatives Considered

| Instead of | Could Use | Tradeoff |
|------------|-----------|----------|
| Pack bytes with their own table | A new "bundle" format | Not needed: `pack.rs` already has table + tail + zstd frames; reuse it for small objects |
| One object with all nodes at every commit | Incremental nodes in packs for branch commits, one object per published snapshot | Chosen: see "Which commits get an object" |

**Installation:** none.

**Version verification:** versions above were read from `Cargo.lock` and `Cargo.toml` in this session. No `npm view` or `cargo search` was run, because no package is added.

## Package Legitimacy Audit

No external package is added by this phase. The legitimacy gate (`package-legitimacy check`) was not run, because there is nothing to check.

| Package | Registry | Age | Downloads | Source Repo | Verdict | Disposition |
|---------|----------|-----|-----------|-------------|---------|-------------|
| (none added) | — | — | — | — | — | — |

**Packages removed due to [SLOP] verdict:** none
**Packages flagged as suspicious [SUS]:** none

## Gap Analysis: what exists and what is missing

Format of each line: requirement or decision, what the code does now (file:line), what is missing.

### Pack key (OBJ-01, D-06, D-08)

- **Today the key is a writer and a number.** [VERIFIED: crates/storage/src/shared.rs:36-42]
  ```
  pub struct PackName {
      pub writer: WriterId,
      /// The count of the writer.
      pub num: u64,
      /// The bytes of the pack.
      pub len: u64,
  }
  ```
- **Directory layout** is `pack/<writer>/<tail>` [VERIFIED: crates/storage/src/shared_dir.rs:145-147] `self.dir.join("pack").join(w.to_string())`.
- **S3 layout** is `PREFIX/packs/<name>` [VERIFIED: crates/storage-s3/src/shared.rs:15-17] `format!("{}/packs/", self.prefix)`. The two backends already differ by one letter (`pack` and `packs`). This is the first #419 finding.
- **Create-once is there.** [VERIFIED: crates/storage-s3/src/shared.rs:96] `let put = put.if_none_match("*").metadata(MARK_KEY, &mark);`
- **The read of a pack uses `name.len`** to find the tail (`pack.rs` `read_table`; [ASSUMED]: read earlier in the session, the line was not re-quoted). The proposed hash key does not carry a length, so the length must come from the commit record or a listing (see Pitfall 3).
- **Missing:** a 33-byte tagged key type, a text form (lowercase hex), fan-out in directories, and the new meaning of 412.

### Small/large split (OBJ-01, D-07)

- **Chunk size limits.** [VERIFIED: crates/object-core/src/lib.rs:63-65] `pub const CHUNK_MIN: u32 = 4 * 1024;` `pub const CHUNK_AVG: u32 = 8 * 1024;` `pub const CHUNK_MAX: u32 = 32 * 1024;`. [VERIFIED: crates/object-core/src/lib.rs:94] `pub const MAX_LIMIT: u32 = 16 << 20;`
- **Meaning of "below the minimum chunk":** with the default profile this is below 4 KiB. A chunker emits a chunk smaller than `min` only as the last chunk of a file. So the "small tier" holds: files under 4 KiB, and the tail chunk of every bigger file. It does not hold files of 4 KiB to 1 MiB. [ASSUMED: from the chunker rule, not re-read this session] If the owner wants a 64 KiB threshold, that is a `Tuning` value, not the profile. D-07 locks "below the minimum chunk size"; I recommend a `Tuning::small_object_max` whose default equals the profile minimum, so the owner can raise it later with no format change.
- **Pack size limits today.** [VERIFIED: crates/storage/src/shared_dir.rs:41] `const MAX_PACK: u64 = 64 << 20;` and [VERIFIED: crates/storage-s3/src/lib.rs:49-53] `max_write: 64 << 20,` `min_part: 5 << 20,` `max_parts: 10_000,`. An 8 MiB small pack fits in one PUT.
- **Missing:** the split in `writer.rs` `put` / `store_new`, and a `Tuning` field for the 8 MiB target.

### Large chunk as raw, zstd frame or one-entry pack (D-07 research item, Claude's discretion)

Use a **one-entry pack** with the same table format, for objects at or above `large_object_min` (see K1b and door 7 for the threshold). Reasons:
1. One reader for both tiers. The reader (`reader.rs` `read_located`, `read_pack`) already reads a pack by table.
2. The collector, scrub, `moved/` records and the engine index all work on packs. A raw object would need a second path in each.
3. The cost is 46 + 32 bytes per large chunk [VERIFIED: crates/storage-engine/src/pack.rs:18-19] `pub const ENTRY: usize = ID + 13;` `pub const TAIL: usize = 32;`. A chunk of 32 KiB or more makes this under 0.3 percent.
4. The one real cost of one-entry packs is the number of pack paths: writer open reads one table per listed pack (`writer.rs:674-726`), and collector step 3 does the same (`collect.rs:913-973`). At 1B files of 1 MiB each that is 1B pack objects. This is the same count as "one object per chunk" (what D-07 asks), so it is not extra; it is the price of large chunks.
Raw objects would save 78 bytes and one table read per chunk. I judge that not worth a second reader. [ASSUMED: judgement]

### Snapshot metadata object (OBJ-02, D-09, D-10)

- **No such object exists.** The metadata is five prolly trees; each node is an object. [VERIFIED: docs/design/metadata-maps.md:3-5] "The metadata of a store has five maps: `inode_data`, `dir_data`, `manifest_data`, `xattr_data` and `refcounts`".
- **The root record** has `REFCOUNTS` as a slot [VERIFIED: crates/metadata/src/refs.rs:105] `at(root_rec::REFCOUNTS, K_MAP_REFCOUNT),` (inside the list of five roots returned by `root_refs`).
- **The commit record** names packs. [VERIFIED: crates/storage/src/lib.rs:43] `pub const MAX_ROOT: usize = 16 << 20;`. With 33-byte keys, 16 MiB holds about 500,000 pack keys. A commit that names its packs one by one stops working at that size. A metadata object with a pack dictionary fixes this: the commit names one key.
- **Missing:** the whole module (format, stream writer, ranged reader), the publish step, the collector walk, the reader path.

### Dedup (OBJ-03, D-11)

- **Today** a writer finds a copy through the engine index, built from the tables of packs at open. `State::hit` is the check [VERIFIED: crates/storage-engine/src/writer.rs:269] `fn hit(&mut self, id: &ObjectId) -> Result<bool> {`. [VERIFIED: crates/storage-engine/src/collect.rs:942] `let mut index = Index::new(scratch, self.store.t.index_in_ram, self.store.t.index_cache);` shows the collector uses the same scratch-file index.
- **Missing:** the advisory map from location tables and its `Tuning` budget.

### Format number (D-03)

- [VERIFIED: crates/slicefs/src/header.rs:52] `pub const FORMAT_NUMBER: u32 = 10;`
- [VERIFIED: crates/slicefs/src/backend/dir.rs:15] `pub const STORE_DIRS: [&str; 8] = ["pack", "name", "lease", "gc", "branch", "moved", "temp", "local"];`
  A new layout changes this list (see the #419 inventory).
- M2 text and `read_text`/`parse` are in `header.rs` (`msg_older`/`msg_newer` :438-451, `read_text` :597-620; read earlier).

## The key conflict: pack key = hash against "a pack name is sent one time" (K1, BLOCKING)

**What D-06 and D-08 say (verbatim):** "Pack keys and location table keys use the hash of the store ... as full 33-byte tagged ids" and "A 412 means the object is there; with a content-hash key that is a success (same bytes), checked by its hash on the next read."

**What the safety proof relies on.** The collector proof in `docs/design/storage-many-writers.md` (rules 5 and A2/A3/A23, read earlier) needs these facts:
1. A pack name belongs to one writer and is used one time. After an unclear answer, the writer takes a new number (`writer.rs:1034-1074`, `write_pack`).
2. A key that the collector has doomed is never written again. That is why "doomed is for ever" is safe.
3. The collector decides if a pack belongs to a live writer from its name: a pack whose number is at or above the lease floor is "of the writer" and is kept (`collect.rs:930`: `let of_writer = floors.get(&l.name.writer).is_some_and(|f| l.name.num >= *f);`). `saved` and `floor` are in `writer.rs:229-244`.

**Why a pure content hash breaks this.** Two cases:
- Writer W1 packs files F1..F9 into pack P (hash H). The collector dooms and deletes P. Later writer W2 (or W1 after a rebuild of the same tree) packs the same F1..F9. The bytes are the same, so the key is H again. W2 gets 412 (if P is not yet deleted) and counts it as a success, then the collector deletes P: W2's commit points to a deleted pack. Or P is deleted already, W2 writes H again, and the collector's `moved/H` record is now wrong.
- The owner-ship test of point 3 (is this pack of a live writer) cannot work: a hash key has no writer in it.

**Two variants. Both keep the key a hash.**

| | Variant A: hash of content only | Variant B (recommended): hash of the bytes, and the bytes include writer id and pack number |
|---|---|---|
| Key | `pack/<hex(hash(entries))>` | `pack/<hex(hash(whole pack incl. tail))>`; the tail holds writer id + number (16 + 8 bytes) |
| Same bytes from two writers | Same key, 412 | Different keys (different writer id or number) |
| Retry after a lost answer | Same key, 412 = success | The writer keeps today's rule [VERIFIED: crates/storage-engine/src/writer.rs:1034-1036 and 1040] `fn write_pack(&self, job: &Job) -> Result<()> {` ... `// After an unclear answer the same bytes go out under a new number.` : a retry takes a **new number**, so the tail differs and the key differs. A 412 on a pack key can then never be a success. The first, lost, pack is an orphan; the collector deletes it, as today |
| "Sent one time" and "doomed for ever" (A2/A3) | Broken; needs new rules for "a key that was doomed" and a durable tombstone for every doomed key forever | Kept. A pack is unique by construction |
| Collector test "pack of a live writer" (`collect.rs:930`) | Impossible | Read writer id and number from the tail. The collector already reads every table in step 3, so it reads the tail anyway [ASSUMED: tail is read with the table; `read_table` was read earlier but the exact range was not re-checked] |
| Dedup of equal packs across writers | Yes (but tiny gain: equal packs are rare) | No |
| Words of D-06/D-08/OBJ-01 that change | none | D-08: for a **pack**, "a 412 means the object is there ... a success" does not hold. A 412 on a pack key is an error ("damaged": it cannot happen unless the hash broke or someone copied our bytes). A 412 is still a success for a value written with a mark (unchanged rule A2 stays as it is). OBJ-01 "pack key = hash of the pack" stays true. |
| Extra cost | New tombstone set (grows for ever) | 24 bytes in the tail |

**Recommendation:** Variant B. It needs a checkpoint question for the owner, because it changes one sentence of D-08 (a 412 on a pack is an error, not a success). Plans that write keys must wait for this answer. The inventory part of #419 and the layout names do not.

**Related pitfall for the metadata object and large objects.** A key that is the hash of the whole bytes needs the whole bytes before the first PUT. A pack of 8 MiB is in RAM; fine. A snapshot metadata object of 100 GB is not. Write it to a scratch file (the engine already has `TempScratch`, `collect.rs:941`), hash while writing, then upload from the file with the hash as the key. RAM stays one buffer; disk holds the object once. The alternative is to name the object by the snapshot id (the commit id, known at the end of the build), and then a 412 means "a metadata object of this snapshot exists", with possibly different bytes (the pack dictionary can differ). I recommend the spool, because D-08 wants the same bytes.

## K1b: what the key of a large chunk is, and what the location table lists

D-07 says a larger chunk is "one object under its own key". Two ways, and both need the owner:

| | Key = chunk id (raw object) | Key = hash of a one-entry pack (variant B) |
|---|---|---|
| K1 problem | Yes: the key is equal for equal bytes, so a doomed key can come back. It needs its own doom rule (a tombstone per doomed chunk) | No: the tail has writer id and number |
| Phase 49 reader finds the chunk | From the id alone (no table entry needed) | Only if the location table lists it |
| Location table size | small objects only | all packed objects, small and large |
| Words that change | none for the key; D-08 needs a doom rule | D-10: "for every small object" becomes "for every packed object, small or large" |

**Recommendation:** one-entry pack with variant B, and the location table lists **every** object in a pack (small or large; a flag byte tells the kind of pack). One reader, one proof. This is part of door 2.

**Today against D-07 (packs per GiB).** With the default profile (4/8/32 KiB, average chunk 8 KiB), every chunk of 4 KiB or more is "larger than the minimum", so D-07 gives each its own key: about 131,072 one-entry packs per GiB, and 134 million per TiB [ASSUMED: 1 GiB / 8 KiB]. Today the engine writes about 32 packs per GiB (32 MiB packs). Three paths read one table per pack:
- writer open: one table per listed pack [VERIFIED: crates/storage-engine/src/writer.rs:674-726 was read earlier; the per-pack read was not re-quoted];
- collector step 3: [VERIFIED: crates/storage-engine/src/collect.rs:945-949] `let names: Vec<PackName> = listed.iter().map(|l| l.name).collect();` `for part in names.chunks(64) {` ... `self.store.tables(part, &mut |name, table| {`;
- the list of packs itself (one LIST page per 1,000 keys on S3).
So D-07 with the default profile brings back the "one object per chunk" cost that the engine solved. D-07 only makes sense when chunks are big (the owner's 1 to 16 MiB profiles). **Recommendation (door 7):** the "own key" tier starts at a `Tuning` value `large_object_min` (default 1 MiB), not at the profile minimum; objects between the small limit and `large_object_min` go into ordinary packs of 8 to 32 MiB, as today. Small objects (under the profile minimum) go to the 8 MiB small-pack class. The owner decides; this changes the words of D-07.

**`Commit.packs` and the 16 MiB limit.** [VERIFIED: crates/storage-engine/src/record.rs:36-38] `/// The packs that have all objects of the commit. A pack that is gone has` / `/// a record that says where its objects are now.` / `pub packs: Vec<PackName>,`. The coding groups packs by writer and writes number deltas [VERIFIED: record.rs:142-153] `fn packs(&mut self, packs: &[PackName]) {` ... `self.short(p.num - last);`. A hash key cannot be delta-coded: each pack costs 33 bytes (key) + about 4 bytes (length) = about 37 bytes. 16 MiB (`MAX_ROOT`, [VERIFIED: crates/storage/src/lib.rs:43] `pub const MAX_ROOT: usize = 16 << 20;`) holds about 450,000 packs. Whether the list is cumulative or per commit I did not settle [ASSUMED: "have all objects of the commit" reads as cumulative]. If it is cumulative, a 1 TiB store of 32 MiB packs (32,768 packs, 1.2 MB) is fine, but D-07 one-entry packs at the default profile (134M) overflow by 300 times. The fix for tags is the pack dictionary inside the snapshot object. The fix for branch commits is door 7 (fewer, bigger packs), and a plan task must read `record.rs` and `writer.rs` `publish` to see exactly what a branch commit lists.

**D-10 research item: does the writer index read pack tables or location tables?** Answer: **the writer index keeps reading pack tables.** A location table exists only for a published snapshot, while a writer must know every pack (branch packs, orphans, packs of other writers). The location table is added beside it, for the dedup map (OBJ-03) and for the Phase 49 reader. The cost of reading many tables at open is the reason for door 7.

## Retention options (OBJ-08): owner decision

**Question.** A small-object pack holds objects of many snapshots. A snapshot's location table points into it. When may the collector delete the pack or the dead objects in it?

**What exists.** The collector already copies live objects out of sparse packs and writes `moved/<pack>` records so readers find them (`collect.rs:1130` `copy`, `:1245` `write_moved`, `:1270` `clean_moved`, read earlier). It already receives every pack that a live commit names (`collect.rs:343-350`) and `pick` chooses sparse packs (`collect.rs:1105-1125`). A pack table is read at open and by the collector. There is no shared clock (`storage-many-writers.md:5`, read earlier), so "age" cannot be a wall time shared by hosts. A round count or a commit count is the only age that all hosts agree on [ASSUMED: judgement, from the "no clock" rule].

**Where location tables live.** In the metadata object of a published snapshot (tag, seed). Branch commits keep their nodes in packs and need no table (see "Which commits get an object").

### The four options

- **O1 Freeze.** A pack that any retained snapshot names in its pack dictionary is kept whole. The collector never copies objects out of it. It deletes the pack only when no retained snapshot and no live commit names it. Dead bytes stay until then.
- **O2 Redirect (today's behaviour, extended).** The collector may copy live objects out of a sparse pack and write `moved/<pack>`. An old snapshot's table still names the old pack. A reader that finds the pack gone reads `moved/<pack>` and finds the object in the new pack. Metadata objects stay immutable. `moved/` records must stay while any retained snapshot names the old pack.
- **O3 Rewrite tables.** The collector writes a new metadata object whose table points into the new packs. The snapshot key changes. It breaks "content-addressed snapshot" and the stable key that Phase 49 mounts. Listed for completeness; not recommended.
- **O4 Hybrid by live ratio.** Freeze (O1) while a pack's live ratio is at or above a threshold R (a `Tuning` value; start 50 percent). Below R, compact with redirect (O2). No age term. R = 0 is O1; R = 100 is O2.

### Comparison

Numbers for 50,000 files of 2 KiB raw each (about 100 MB raw). Profile: default 4/8/32 KiB. Pack target 8 MiB. [ASSUMED: sizes are my model; compression is not applied]. **Lead with request counts. S3 prices are [ASSUMED]:** a third-party page lists PUT/COPY/POST/LIST at $0.005 per 1,000 and GET at $0.0004 per 1,000 for S3 Standard in US East, and I could not confirm it on the AWS table; DELETE is free [CITED: https://aws.amazon.com/s3/pricing/ via search summary, US table not read].

| | O1 Freeze | O2 Redirect | O3 Rewrite | O4 Hybrid |
|---|---|---|---|---|
| Write: PUT requests for the build | about 13 small packs + 1 metadata object (about 1 PUT if under 64 MiB, else multipart: parts + 2) | same | same | same |
| For comparison: one object per file and node (no packs) | about 100,000 PUT (3 objects per small file) = about $0.50 at the assumed price | | | |
| GC cost per round | Reads pack dictionaries only (small). No copy. Cheapest. | Reads tables, copies live bytes, writes `moved/` records. Same as today. | Reads and rewrites whole metadata objects: O(snapshot) per round | O1 cost, plus O2 cost only for packs under R |
| Dead bytes | Highest. One live file pins its whole 8 MiB pack (worst case 8 MiB per live object). Bound: dead <= pack size x number of packs that hold at least one live object | Low (collector reclaims) | Low | Bounded by (1 - R) of frozen packs |
| Dedup effect | A dedup hit pins a whole old pack. N of D-11 (snapshots scanned) ties directly to dead bytes: more N = more hits = more pinned packs. Keep N small (start 2). | A hit can point into a pack that is later compacted. The hit is still safe: `State::hit` checks, and a moved pack is found by `moved/` | same as O2 | as O1 above R, as O2 below |
| Crash safety | Best: no copy, no new rule. The proof of `storage-many-writers.md` is unchanged | Same proof as today. New: a snapshot table naming a pack that is gone must read `moved/` (one more reader path) | Worst: a new snapshot object per round, with its own swap | O1 and O2 paths both exist |
| Fit with leases, condemn, doom | Simple: a retained snapshot keeps its dictionary packs alive. Condemn/doom of a pack happens only when nothing names it | Unchanged | New: the old and the new metadata object both name packs during the swap | Both |
| Phase 49 fit (OBJ-05: read-only mount, one GET, no store lock) | Best: table gives (pack, offset, length); one ranged GET per file; never a `moved/` read | A ranged GET can fail with not found; fall back to `moved/<pack>`: one extra GET only for moved packs | Best read path (table always current), but the snapshot key moves | As O1 above R; as O2 below |
| Phase 49 lease note | A read-only mount holds a hold lease (not the store lock) [CITED: .planning/ROADMAP.md:251 as read earlier]. The hold lease keeps the snapshot's packs alive under every option | same | same | same |
| Format parts changed | pack dictionary inside the metadata object; nothing else | pack dictionary; `moved/` records must name the new pack by hash key | metadata object becomes mutable-by-replacement | O1 and O2 |
| Work size (diff to what exists) | Small: collector marks "packs named by a retained snapshot" and skips `pick` for them | Medium: reader fallback via `moved/`; keep `moved/` while any table names a pack | Large | Medium+ |

### Recommendation (the owner decides)

**O1 Freeze for this phase,** with the `Tuning` field `freeze_ratio` left as the first step toward O4 later. Reasons:
1. It adds no new rule to the proof. The collector stays the only deleter and only has a new "named by a retained snapshot" mark.
2. Phase 49 reads become simple and have no `moved/` fallback.
3. Dead bytes are bounded by the pack size, and the pack target is a `Tuning` value (8 MiB). A user who deletes a snapshot gets the packs back at the next round.
4. It can grow into O4 with no format change: the pack dictionary and the tail already carry what O4 needs. [ASSUMED: judgement]
O2 is a valid second choice if the owner wants dead bytes low from day one.

### Which plans can go before the decision

All of wave 1, plus: the pack key type (after the K1 answer), the metadata object format and its stream writer and reader, the small/large split in the writer, the dedup map, the emulator test, the format bump. Only the collector plan (mark and pick for snapshot-named packs) and the retention text in the design doc wait for the decision. The text of the rule goes into the doc after the checkpoint (D-01).

## Which commits get a metadata object

**Facts.** A live mount commits every `--commit-interval`. [VERIFIED: crates/slicefs/src/commit_timer.rs:38-39] `/// Default `--commit-interval` in seconds.` `pub const DEFAULT_COMMIT_INTERVAL_SECS: u64 = 30;`. One change at 10M files touches 52 nodes [VERIFIED: docs/design/store-format.md:939-940] "One change at 10,000,000 files touches 52 nodes (median of 10 commits, nodes read and written; base config: 63)." A full object holds all nodes. A rough size at 10M files is 10M x (56 to 72 inode + about 40 dir + about 50 manifest) bytes = about 1.5 GB [ASSUMED: derived from record sizes in `metadata-maps.md`: inode 56 or 72 bytes]. Writing 1.5 GB every 30 seconds is not acceptable.

**Recommendation (one-way, owner yes needed).** Only these make a metadata object: `seed`, a tag (a published snapshot), and an explicit snapshot command. A timed branch commit keeps writing only its changed nodes into packs, as today. "Snapshot" in OBJ-02 means a tag or a seed. A tag makes the object by streaming the trees of its commit. The nodes also stay in packs because the branch wrote them; that is a copy, and the collector keeps both until the branch no longer reaches them.

**Where the nodes of a timed branch commit go.** D-07 says tree nodes go into the snapshot metadata object, not into small-object packs. But a branch commit writes only the nodes it changed, and has no metadata object. So those nodes need a home: a **node pack class**, routed by object kind (`K_MAP_*`, `K_ROOT`, `K_COMMIT`, `K_MANIFEST_PAGE`, `K_SFM`), written into ordinary packs as today and never as one-entry packs. Without this class the size rule would make every node of 4 KiB or more (nodes are up to `NODE_MAX` = 16,384 bytes) its own pack. So door 3 changes the words of D-07 ("tree nodes go into the snapshot metadata object" becomes "for a published snapshot; a branch commit keeps its nodes in packs, routed by kind"), not only the meaning of "snapshot" in OBJ-02.

**How the collector finds nodes in the object.** The mark walk (`collect.rs:1004`) follows refs from commits through node objects. For a tag that names a metadata object M, the collector does not walk M's nodes. It reads M's pack dictionary (a small section) and marks those packs "named by a retained snapshot" (O1). Under O2/O4 it reads M's location pages to mark individual objects. This is why O1 is the cheapest in GC.

**How a writer finds nodes that are in M and not in a pack.** `put_node` calls `pin` (`writer.rs:799-824`, read earlier). A writer that continues from a tag (a branch seeded from a snapshot) must read nodes of its base through M: the reader needs a "node source" that tries M's page index first. This is the largest unknown in the phase. Flag it for the planner as the work of one plan (the reader path), with a test that opens a branch on a tag and reads and changes a file. [ASSUMED: design; the code path was read but this change was not prototyped]

**Table field sizes.** The pack table uses `u32` for offset, stored and raw lengths [VERIFIED: crates/storage-engine/src/pack.rs:5-6] "table: per object, id 33, offset u32, stored u32, raw u32, kind u8" and "tail:  magic 8, count u32, data length u32, hash of the table 16". A metadata object of many GB cannot use that table. The metadata object has its own page index with `u64` offsets. The location table maps to small packs (under 64 MiB), so `u32` offset and length inside the pack is enough there.

## Snapshot metadata object design (1B+ files)

### Layout (recommended; page size is Claude's discretion)

```
[head      64 B ]  magic "slfsmeta1", format 11, hash tag, page size, counts
[node pages     ]  sorted by node id; each page: many (id 33, kind 1, len 4, bytes); zstd per page; about 256 KiB raw
[loc pages      ]  sorted by object id; entry = id 33 + pack index 4 + offset 4 + length 4 = 45 B
[pack dictionary]  array of pack keys (33 B each); entries of the location table point into it by index
[page index     ]  per page: first id (33) + offset u64 + stored length u32 = 45 B; one index for node pages, one for loc pages
[tail       64 B]  offset and length of the indexes, hash of the indexes, magic
```

- The magic is not the same as a pack magic. [VERIFIED: crates/storage-engine/src/pack.rs:20] `const MAGIC: &[u8; 8] = b"slfspak1";`. A reader must tell the two apart from the first 8 bytes.
- **Read of a small snapshot:** one GET of the whole object if the size is under the first read (a pack reader uses `FIRST_READ` of 64 KiB [VERIFIED: crates/storage-engine/src/pack.rs:22] `const FIRST_READ: u64 = 64 << 10;`). For a small snapshot, read the last 64 KiB: it holds the tail and often the whole index.
- **Read of a big snapshot:** one ranged GET for the tail, one for the index, then one ranged GET per page.
- **No suffix range in the stub.** [ASSUMED] The S3 stub (`crates/storage-s3/tests/common/stub.rs`) had no `bytes=-N` support when I read it earlier; the real servers probably do support it. Use `HEAD` for the length, then an absolute range, as `read_object` does [VERIFIED: crates/storage-s3/src/lib.rs:529] `let range = format!("bytes={off}-{}", off.saturating_add(more));`. That is two requests for a cold read, one if the commit record carries the length. Put the length in the commit record (key + length).

### Sizes at 1B files [ASSUMED: derived, owner should check]

| Part | Estimate | How |
|---|---|---|
| inode leaves | 56 to 72 GB | 1B x 56 to 72 B [`metadata-maps.md`] |
| dir leaves | about 40 GB | one entry per name, child number + type + name; 40 B is a guess |
| manifest leaves | about 50 GB | one entry per file |
| xattr | small unless used | |
| Total nodes | about 150 to 200 GB raw; less after zstd | D-09 says "tens of GB"; my estimate is higher. Tell the owner. |
| Node count (from project notes) | 23.5M nodes at 1B inodes with L=8192, `NODE_MAX`=16384 [CITED: .planning/PROJECT.md:187, which lists 23.5M versus 47.3M]; refcounts are about 47 percent of the nodes before #165 [ASSUMED: from an earlier read of store-format.md; not re-verified; PROJECT.md:187 gives only 23.5M against 47.3M nodes for two constant sets] | After #165 the count falls |
| Location table | up to 45 GB if all 1B objects were small | 45 B per entry. Only small objects are in it |
| Page index | 800,000 pages x 45 B = 36 MB at 1B | Too big for one read into RAM. Use a two-level index above about 64,000 pages: a top index of index-pages |

S3 allows 5 TiB per object [CITED: D-09 text, from the owner]. So one object works. The flag for the owner stays: a cap with several objects per snapshot is deferred (D-09).

### Writing as a stream with bounded RAM

- A multipart upload on S3 has `min_part` 5 MiB and `max_parts` 10,000 [VERIFIED: crates/storage-s3/src/lib.rs:49-53, quoted above]. A 200 GB object needs parts of at least 20 MB. Rule: the part size starts at 16 MiB and doubles each 1,000 parts. RAM is one part.
- Because the key is the hash of the bytes (K1), the writer spools to a local scratch file while it hashes, then uploads from the file. Scratch disk is O(object). RAM is O(page).
- The trees are sorted by key already. Pages of one tree are written in tree order. The node ids are hashes, so "sorted by id" (needed for lookup by id) is **not** the tree order. Two ways: (a) write nodes in tree order, and keep a separate sorted index by id; (b) write nodes sorted by id with an external sort (the engine has `Sorter`, `collect.rs:943`: `let mut places = self.sorter("places")?;`). Recommend (b): it matches how the collector sorts `places`, and the lookup by id is then a binary search of the page index. [ASSUMED: judgement; `Sorter` was seen in use but its limits were not re-read]
- A diff of two snapshots compares node ids as today. The ids do not change. The object is only a container.

### Sizes of a small snapshot

For a seed of 50,000 files of 2 KiB: nodes are about 50,000 x 200 B = 10 MB raw (a rough estimate), the table is 50,000 x 45 B = 2.2 MB. One object of about 12 MB, or about 5 MB after zstd. One GET if the size is in the commit record.

## #419: one layout (inventory and proposal)

### Inventory of today's keys and paths

| What | Directory backend | S3 backend | Source |
|---|---|---|---|
| Packs | `pack/<writer>/<tail>` and `<tail>`+`NEW` temp | `PREFIX/packs/<name>` | [VERIFIED: shared_dir.rs:145-153; storage-s3/shared.rs:15-17] |
| Value spaces: name, lease, gc, branch, moved | `name/`, `lease/`, `gc/`, `branch/`, `moved/` | `PREFIX/<space>/<key>` | [VERIFIED: shared.rs:127-135] `Space::Name => "name"`, `Space::Lease => "lease"`, `Space::Gc => "gc"`, `Space::Branch => "branch"`, `Space::Moved => "moved"`; [VERIFIED: storage-s3/shared.rs:24-26] `format!("{}/{}/{key}", self.prefix, space.dir())`. These are already the same names. |
| Directories made at open | `["pack", "name", "lease", "gc", "branch", "moved", "temp"]` | none (prefixes, not folders) | [VERIFIED: shared_dir.rs:99-100] |
| `STORE_DIRS` of the CLI | `["pack", "name", "lease", "gc", "branch", "moved", "temp", "local"]` | n/a | [VERIFIED: crates/slicefs/src/backend/dir.rs:15] |
| Old unused layer: packs | n/a | `PREFIX/pack/<id>` | [VERIFIED: crates/storage-s3/src/lib.rs:440-445] `format!("{}/pack/", self.prefix)` and `format!("{}/pack/{}", self.prefix, id.name())` |
| Old unused layer: roots | n/a | `PREFIX/root/<key>` | [VERIFIED: crates/storage-s3/src/lib.rs:593-595] `format!("{}/root/{}", self.prefix, key.name())` |
| Medium-only parts | `temp/`, `lock-<space>` files, `journal`, `journal.lock` | the local folder (`--local-dir`) with `store.lock`, scratch, ctl | [VERIFIED: crates/storage/src/journal.rs:97,114,144-146 for `journal.new`, `journal`, `journal.lock`; store.lock: docs/design/store-format.md §Store lock quoted above] |
| Header | tag `sys/format` in the name space | same | [VERIFIED: crates/slicefs/src/seed.rs:103-104 comment: "The tag `sys/format` is looked at first"] |

**Finding:** the value spaces and the header are already the same on both. The real differences are (1) `pack/` against `packs/`, and (2) the old `Packs`/`Roots` layer on S3 (`pack/`, `root/`; `storage/src/lib.rs`: `Packs`, `Roots`, `open_writer`). [ASSUMED: an earlier grep showed that only tests and conformance use it; the grep was not repeated, so the executor re-checks before deleting]. If it is unused, **delete** it, do not lay it out. That removes a conflicting `pack/` prefix on S3.

### Proposed one layout

```
<root>/header                      (the tag sys/format stays a name value; no new key)
<root>/name/<key>   lease/   gc/   branch/   moved/      (as today, same on both)
<root>/pack/<h2>/<hex66>           small-object packs and one-entry packs (large chunks); h2 = 2 hex chars after the tag byte
<root>/snap/<h2>/<hex66>           snapshot metadata objects
per medium only: temp/ , lock-<space>, journal*, store.lock, local dir
```

- One word, `pack`, on both backends (the S3 `packs/` goes away).
- Fan-out `<h2>`: a directory with 100,000 files is slow on some file systems and on a POSIX-backed S3 server such as versitygw [ASSUMED: versitygw `posix` mode maps keys to files; the script uses `versitygw ... posix /data`, [VERIFIED: scripts/storage-s3/emulator.sh:29] `"$versitygw_image" --port :7070 posix /data`]. S3 does not need it, but one layout means both get it. 256 sub-folders of about 400 packs each hold 100,000 packs.
- Key length: 2 + 1 + 66 = 69 chars plus prefix, far under [VERIFIED: crates/storage/src/shared.rs:139] `pub const MAX_KEY: usize = 240;`.
- The `STORE_DIRS` list changes: `pack` stays, `snap` is added. It is used to detect "this folder is a store" (`dir.rs:54` doc comment: "True when each entry of `dir` is one of the [`STORE_DIRS`]"), so the check and its tests change.
- The conformance test and the copy test in D-04 need the S3 stub to list keys with the same names. It does. [VERIFIED by reading the stub earlier]

### Tasks for the inventory plan (no code)

1. Table above, with line numbers re-verified by the executor.
2. Layout section in `store-format.md`, through af:plain.
3. List the per-medium parts by name.

## #165: removal surface

Two greps over `crates` this session. The first, `refcounts|REFCOUNTS|K_MAP_REFCOUNT`, gave these 19 files (verbatim):

```
crates/slicefs-cli/tests/posix_compliance_tests.rs
crates/slicefs-cli/tests/lock_stats_report.rs
crates/chunk-store/src/lock_stats.rs
crates/slicefs/src/rehash.rs
crates/slicefs/src/scrub.rs
crates/slicefs/src/filesystem.rs
crates/metadata/tests/commit_counter_tests.rs
crates/metadata/tests/commit_tests.rs
crates/metadata/src/refs.rs
crates/metadata/src/testkit.rs
crates/metadata/tests/refcount_tests.rs
crates/metadata/tests/slice_refs_tests.rs
crates/metadata/src/kinds.rs
crates/metadata/src/pmap.rs
crates/metadata/src/store.rs
crates/metadata/tests/commit_crash_tests.rs
crates/metadata/tests/support/branch.rs
crates/metadata/src/rehash/map.rs
crates/metadata/src/rehash/mod.rs
```

- **Root record slot:** [VERIFIED: crates/metadata/src/refs.rs:105] `at(root_rec::REFCOUNTS, K_MAP_REFCOUNT),`. The record is 197 bytes with the slot and 164 without (earlier measurement, `store.rs:74-87` `root_rec`).
- **Stats: no table is read, so D-05's "drop" is not needed.** The distribution comes from a walk of the live tree. [VERIFIED: crates/slicefs/src/stats.rs:54-86] `pub fn content_stats(meta: &DictMetadataStore) -> Result<ContentStats, MetaError> {` ... `let manifest = meta.get_manifest(entry.ino).unwrap_or_default();` ... `slot.1 += 1;` ... `1 => cs.dist.unique += 1,`. It counts files per content in a `HashMap` of all contents. So #165 does not change `stats`. Recommend: keep the distribution as it is (it is not a refcount), and rename `RefcountDist` to `SharingDist` only if cheap. Side note for the owner: that `HashMap` holds one entry per distinct content, which is a whole map in RAM (the owner rule says no). It is out of scope; open a separate issue if the owner agrees.
- **Scrub:** [VERIFIED: crates/slicefs/src/scrub.rs:158-162] `/// Number of blocks with saturated refcounts (u64::MAX).` ... `pub saturated_blocks: usize,` ("The collector does not read refcounts").
- **Docs to align** (from the #165 issue body, read earlier): `metadata-maps.md`, `store-format.md`, the root record table (`REFCOUNTS` at offset 148), `scrub` text. The executor re-reads the issue.
The second grep, `increment_refcount|decrement_refcount|RefcountDist|saturated`, adds these files that the first missed: `crates/slicefs-cli/tests/coverage_boost_tests.rs`, `crates/slicefs-cli/tests/dir_link_tests.rs`, `crates/slicefs/src/stats.rs` (only the `RefcountDist` name, see above), `crates/metadata/tests/scrub_walk_tree_tests.rs`, `crates/metadata/tests/commit_bench.rs`, `crates/metadata/src/closure.rs`. The union is about 25 files; the executor runs both greps again, plus `refcount` in lower case in `filesystem.rs` (lines 433-451 and 2651 have comments about decrement on overwrite).
- **Blast radius:** about 25 files, of which about 12 are tests. Rehash (`rehash/map.rs`, `rehash/mod.rs`, `slicefs/src/rehash.rs`) is in the list: the rehash copy rebuilds refcount nodes today, so removal also changes the rehash map and its tests.
- **Bench before and after.** The pool bench is `scripts/docker-linux-test/run.sh pool-bench` (via `pool-bench.sh`), baseline in `.planning/milestones/v2.2-phases/21-worker-pool/runs/pool-bench-NOTES.md`. Run 1, 4 and 8 workers before the first removal commit (task 1 of the #165 plan), and again after. Record both in the plan SUMMARY. Baseline (Phase 21 notes, medians of 3 runs, trace off) [VERIFIED: .planning/milestones/v2.2-phases/21-worker-pool/runs/pool-bench-NOTES.md]: `| 1 | 134.9 | 345.8 | 115.2 | 5000.0 | 57971.0 | 11527.4 | 27972.0 | 217.8 |`, `| 4 | 169.5 | 931.8 | 145.6 | 6578.9 | 60606.1 | 16260.2 | 41666.7 | 504.2 |`, `| 8 | 165.6 | 1304.5 | 151.4 | 6600.7 | 58823.5 | 16326.5 | 40816.3 | 634.4 |` (columns: workers, write MB/s, read MB/s, rand-write MB/s, create files/s, stat ops/s, read ops/s, unlink ops/s, rand check MB/s). The metadata phase is the create/stat/read/unlink columns. The machine differs now, so the "before" run must be redone on the same host as the "after" run. It runs in Docker (OrbStack); not run in this research. The expected effect is fewer node writes per small file (refcounts were 47 percent of nodes at 1B inodes [CITED: PROJECT.md:186-187 area, see above]).

## Dedup map (OBJ-03)

- **Id used:** the **chunk id** (the hash of the small object's raw bytes), not the content key. A small file's content key is an SFM root node over one chunk (`chunk-store/src/file.rs`; read earlier). The location table lists small objects (chunks) only. The SFM node and the manifest page are tree nodes and live in the metadata object (D-07). A dedup hit on a chunk id means: "this chunk is already in pack P at (off, len)". The new file's SFM node still gets written (cheap).
- **Source of the map:** the location pages of the N newest published snapshots (default N = 2). Read them in page order, stream into a bounded structure. The engine index (Phase 47, scratch-file based, bounded) is the dedup authority of a writer (D-10). The advisory map sits in front of it: a lookup first asks the map; a hit must pass `State::hit`, the excluded set and the noted set before use [VERIFIED by read earlier: `writer.rs:269` `hit`].
- **RAM bound:** a `Tuning` field `dedup_map_bytes`. Entries are 45 B. When full, stop adding (a dropped entry only costs a duplicate). Never grow past the budget. [D-11]
- **Why advisory is safe:** a wrong or missing entry only costs a duplicate. The bytes are checked by hash on read (D-10). The pinned-pack risk: a hit pins a whole old pack (see O1 dead bytes). Keep N small.
- **Test (D-11):** build a store; publish snapshot S1 with small file F; remove F's entry from S1's location table (test seam that builds the map from a table with the entry cut); write F again; assert two copies of F's bytes exist in packs (count by the engine index or by listing), and that a read returns F's exact bytes. Use `ManualClock` and a real-time watchdog (D-14).

## If-None-Match: * on versitygw and rustfs

- **What the repo does.** `scripts/storage-s3/emulator.sh` starts one container per server with a pinned image digest. [VERIFIED: scripts/storage-s3/emulator.sh:20-21] `versitygw_image=versity/versitygw@sha256:8319a530d08d537426e2f855bae5280709795dc73a3f0c347973ef915d6343c5` and `rustfs_image=rustfs/rustfs@sha256:69bd3c4d8d79b74723bfd68c9fbd9085155d4d4b44a5a136d87502f3075cc68c`. It runs the same tests on both.
- **Which request carries the header.** [VERIFIED: crates/storage-s3/src/lib.rs:575] `None => put.if_none_match("*"),` (`put` of a value), [VERIFIED: lib.rs:619] `let put = put.if_none_match("*").metadata(MARK_KEY, &mark);`, [VERIFIED: lib.rs:673] `let end = end.if_none_match("*").multipart_upload(parts.clone());` (CompleteMultipartUpload), [VERIFIED: storage-s3/shared.rs:96] (pack PUT). So both PutObject and CompleteMultipartUpload are covered.
- **Answer mapping.** [VERIFIED: crates/storage-s3/src/answer.rs:82] `(412, _) => Why::Condition,` and [VERIFIED: answer.rs:123] `(412, "PreconditionFailed", Why::Condition, K::Io, K::Io),`. 409 is a transient conflict (`"ConditionalRequestConflict"` at answer.rs:126; the status number was not quoted).
- **Conformance already covers create-once.** `crates/storage/src/conformance.rs` has If-None-Match tests at lines 113, 148, 236 and 254 (earlier read), and `pub fn store` runs `packs_in_one_call`, `packs_in_parts`, `pack_limits`, `pages`, `pack_race`, `one_winner_takes_parts`, `root_values`, `root_race` [VERIFIED: crates/storage/src/conformance.rs:24-35]. `pack_race` and `one_winner_takes_parts` are the "second writer, same key" tests. So the emulator run already proves "no overwrite" for the old key scheme; it must be re-pointed at the new key type.
- **Quirks of versitygw and rustfs:** **no source found.** My two web searches returned nothing specific. I do not claim any quirk. Everything beyond the repo's own green runs is [ASSUMED]. Keep the repo's own tests as the only evidence, and put a short note in the plan: "if a server ignores `If-None-Match` on multipart complete, the existing test fails first".
- **CI.** `storage-s3.yml` runs the emulator tests (read earlier); it is **not** a PR check: it runs only on push to `main` and `workflow_dispatch` (read earlier). The merge gate (`gh pr checks`) does not include it. So the emulator test of this phase must be run by hand (workflow_dispatch) before merge, and the plan must say so. The PR gate uses `cargo test --workspace` and `cargo test -p slicefs-cli --features s3 --test store_spec_tests --test s3_front_tests` [VERIFIED: .github/workflows/ci.yml:127-148 (lines of `run:` seen in this session)].
- **How to test no overwrite (OBJ-01 test):**
  1. Write 5,000 small files (2 KiB each) through the engine to the emulator. List `pack/` and assert the pack object count is at most `ceil(bytes / 8 MiB) + slack` (here 2 or 3), not 5,000.
  2. Try to PUT the same pack key with different bytes using the raw client. Assert `Why::Condition` (412) and that a GET still returns the first bytes.
  3. For a metadata object: multipart upload twice to the same key; assert the second `CompleteMultipartUpload` returns 412 and the first bytes remain.
  Count of objects after the build is read with a LIST; no request counter is needed.

## Hash per store and rehash

- The store has one hash (SHA-256 `0x12` tag or BLAKE3 default; `Cargo.toml` comment: "SHA-256 object IDs (tag 0x12)" [VERIFIED: Cargo.toml `# SHA-256 object IDs (tag 0x12).`]). Pack keys and table keys use the same hash and the same 33-byte id (D-06). The hash of a pack's bytes uses the store hash, so `sha256` stores get sha256-keyed packs.
- **Rehash.** `rehash` copies a store into a new one under another hash; it holds no collector-visible lease and takes the store lock shared [VERIFIED: docs/design/store-format.md §Store lock: "`rehash` holds nothing that a collector respects, so this lock is its only mark."]. With this phase the copy writes **new** packs (new keys), new metadata objects, and new location tables. It never copies a pack by name. The rehash map (`metadata/src/rehash/map.rs`) maps old node ids to new ones; location tables hold chunk ids, so they must be rebuilt from the new ids. This is in plan scope: one plan task and a test (rehash a store with a snapshot; open it; read a small file).
- **Cost:** a rehash rewrites every pack. Expected; it already did.

## NVMe 2.0 KV modeling (D-13, doc only)

- [CITED: docs/research/nvme2.md:19] says a key is "at most 16 bytes (a BLAKE3-256 digest is 32)". **Conflict in sources:** a Siemens white paper says 16 bytes; a SNIA Q&A says the key length field allows up to 255 bytes; value limit 4 GB bound by MDTS [CITED: web search summary of snia.org/blog/2020/nvme-key-value-standard-qa; spec text not read]. Tag the exact limits [ASSUMED] and tell the owner to check the ratified KV spec before the doc states a number.
- **Mapping to write in the doc:** device key = first 16 bytes of the 33-byte id (the tag byte + 15 bytes of hash = 120 bits, collision odds are fine) [ASSUMED]; the value starts with the full id, and the reader checks it. A pack (8 MiB) and a metadata object (many GB) are not one KV value: the metadata object maps to a **chain of values** keyed by (prefix, page number), using its own page index (this is a second reason for pages). One-entry packs for large chunks (up to 16 MiB) fit KV values only if MDTS allows; otherwise they split into pieces. No code.
- The location table and the page index are the same on KV: `id16 -> (pack key, offset, length)`.

## Architecture Patterns

### System Architecture Diagram

```
 writes (mount / seed / cp)                                         readers
   |                                                                  |
   v                                                                  v
 Writer (storage-engine) --split by raw size--> small object --> pack builder (8 MiB target)
   |                           |                                 |  one zstd frame per object
   |                           |                                 |  table + tail (writer id, num)
   |                           v                                 v
   |                      large chunk ---------> one-entry pack --+--> PUT pack/<h2>/<hex(hash)>  (If-None-Match: *)
   |                                                               |       412 + hash check = success (same writer retry)
   |  dedup: advisory map (from location pages of N newest snaps)  |
   |  -> hit must pass State::hit / excluded / noted               |
   v
 tree nodes (metadata crate, prolly) --branch commit--> nodes into packs (today's path)
   |
   +--tag / seed / explicit snapshot--> stream writer: sort nodes by id, pages, location table,
                                        pack dictionary, page index, tail -> scratch file -> hash
                                        -> PUT/multipart snap/<h2>/<hex(hash)> (If-None-Match: *)
   |
   v
 commit record (key + length of the metadata object)  --swap (compare and swap)--> branch / tag
   |
   v
 Collector (only deleter): marks live commits; for a tag with a metadata object, marks the packs of its
 dictionary (O1) ; condemn -> doom -> delete ; leases and holds protect readers
```

### Recommended Project Structure

```
crates/storage-engine/src/
  pack.rs          # tail gets writer id + number (K1 variant B)
  snapshot.rs      # NEW: metadata object format, StreamWriter, Reader (ranged)
  dedup.rs         # NEW: advisory map from location pages (budget in Tuning)
  writer.rs        # split small/large; publish writes the snapshot object before the swap
  reader.rs        # node source through the snapshot object; moved/ fallback only if O2/O4
  collect.rs       # mark packs named by a retained snapshot
  store.rs         # Tuning: small_object_max, pack_target, dedup_n, dedup_map_bytes
crates/storage/src/
  shared.rs        # PackKey (33 B tagged hash) replaces PackName in the key role
  shared_dir.rs    # pack/<h2>/<hex>, snap/<h2>/<hex>
crates/storage-s3/src/
  shared.rs        # same names; multipart for snap objects; delete old pack/ root/ layer
```

### Pattern 1: create-once, a retry takes a new number

**What:** A pack write that gets an unclear answer is sent again under a **new number** (today's rule, `writer.rs:1034-1074`). With variant B the new number changes the tail and so the key. A 412 on a pack is therefore an error. For a snapshot object (key = hash of its bytes, no writer number inside) a 412 may be a success; the writer then reads the object back and checks its hash.
**When to use:** every pack, one-entry pack and metadata object write (D-08).
**Example (shape only, names are not final):**
```rust
// Source: shape of Writer::write_pack (crates/storage-engine/src/writer.rs:1034-1074)
loop_up_to_4_times {
    let num = next_number();                 // new number on every try
    let key = PackKey::of(&seal(entries, writer, num)); // hash covers the tail
    match backend.put_new(&key, &bytes) {
        Ok(()) => return Ok(key),
        Err(e) if e.why() == Why::Condition => return Err(damaged(&key)), // never a success for a pack
        Err(e) if unclear(&e) => continue,   // the first pack may be an orphan; the collector removes it
        Err(e) => return Err(e),
    }
}
```

### Anti-Patterns to Avoid

- **A pure content-hash key for a pack with no unique part.** It breaks "sent one time" (K1).
- **Reading a whole snapshot table into RAM.** Owner rule. Page it.
- **One metadata object per timed commit.** O(all nodes) every 30 seconds.
- **Keeping both `pack/` and `packs/`.** Delete the old unused S3 layer.

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| Pack bytes with a table | A new bundle format | `pack.rs` (table, tail, zstd frame) | Tested; the collector and the reader know it |
| Create-once on S3 | A lock or a HEAD-then-PUT | `if_none_match("*")` on PUT and on CompleteMultipartUpload | Atomic on the server; HEAD-then-PUT is a race |
| A bounded sort of ids | A custom external sort | `Sorter` (`collect.rs`) | Already bounded and tested |
| A bounded index of object places | A hash map in RAM | `Index` (Phase 47) with the scratch file | Phase 47 solved this at 1B |
| Virtual time | `sleep` | `ManualClock`, tokio paused time | Owner rule (#390) |
| Multipart upload state | A new uploader | the existing multipart path in `storage-s3` (`Packs::finish`, lib.rs:673 area) | It already handles parts and the conditional complete |

**Key insight:** this phase is a change of names and of one container. Every hard part (create-once, bounded index, collector safety, multipart) exists. Reuse it.

## Runtime State Inventory

This is a format change, not a rename. There are no deployments of format 10 (owner rule "no store backward compat"; "no work before needed"). Categories answered:

| Category | Items Found | Action Required |
|----------|-------------|------------------|
| Stored data | None that need migration: no deployed stores. Dev and test stores of format 10 are thrown away | none; header below 11 gets M2 (D-03) |
| Live service config | None — verified: the S3 emulators are made fresh per run (`emulator.sh`) | none |
| OS-registered state | None — no task or service names a pack key | none |
| Secrets/env vars | None — keys and layout names are not secrets | none |
| Build artifacts | Test fixtures in `crates/**/tests` that hold format-10 stores or refcount nodes (e.g. `refcount_tests.rs`) | delete or regenerate with the code change |

## Common Pitfalls

### Pitfall 1: Hash key without a unique part (K1)
**What goes wrong:** The collector deletes a pack that a second writer just "reused" through a 412.
**Why it happens:** Equal bytes give an equal key. The safety proof assumed a name is used once.
**How to avoid:** Variant B: writer id and number inside the tail, covered by the hash.
**Warning signs:** A test where two writers store the same files and the collector runs between them.

### Pitfall 2: Object key that needs all bytes first
**What goes wrong:** A streamed 100 GB object cannot name itself before the upload starts.
**How to avoid:** Spool to a scratch file, hash, then upload (RAM stays one part).
**Warning signs:** A memory profile that grows with the snapshot.

### Pitfall 3: Pack length is not in the key any more
**What goes wrong:** `read_table` uses `name.len` to find the tail (pack.rs, read earlier). A hash key has no length. A reader would need a HEAD per pack.
**How to avoid:** Carry the length in the commit record and in the pack dictionary of the metadata object (`(key, length)` pairs; 8 more bytes each), or use a first read from the end with a known maximum (`MAX_PACK`). Plan task: decide and test.
**Warning signs:** Two requests per cold pack read.

### Pitfall 4: The 4 KiB default minimum chunk
**What goes wrong:** Plans assume "small file" means under 256 KiB (the #281 profile). With the 4/8/32 KiB default, files of 4 KiB to 1 MiB are **not** in the small tier; a 1 GiB file is about 130,000 one-chunk objects (about 8 KiB average chunks). The number of packs written depends on the profile.
**How to avoid:** State the profile in every estimate and every test. Example: 50,000 files of 100 KiB each (5 GB). With the #281 profile (256K/1M/4M, min 256 KiB) every file is below min, so all are small: about 5 GB / 8 MiB = about 600 packs. With the default profile (min 4 KiB) each file is about 12 chunks of about 8 KiB, all above min, so each chunk is a large object (one-entry pack): about 600,000 one-entry packs. Tell the owner this is the big cost lever: raise `small_object_max` or the profile. [ASSUMED: arithmetic from the chunk sizes]
**Warning signs:** A test that expects few packs and the default profile.

### Pitfall 5: Emulator tests are not a PR check
**What goes wrong:** The OBJ-01 emulator test is green nowhere before merge.
**How to avoid:** Put a workflow_dispatch run in the plan's last task, and also a stub-based test (`cargo test -p storage-s3`) in the PR gate that checks pack count and 412.

### Pitfall 6: Directory fan-out
**What goes wrong:** 100,000 packs in one folder slow the directory backend and versitygw posix.
**How to avoid:** `<h2>` sub-folders (layout above).

### Pitfall 7: Docs not through af:plain
**What goes wrong:** Owner rule broken.
**How to avoid:** Every docs task names the skill.

## Code Examples

### Pack tail with a unique part (shape; names not final)

```rust
// Source: shape of crates/storage-engine/src/pack.rs seal (TAIL is 32 bytes today:
// [VERIFIED: pack.rs:19] pub const TAIL: usize = 32;)
// Variant B: the tail also holds who wrote it and which number. The hash of the whole
// pack (including the tail) is the key. The tail length grows by 24 bytes.
struct Tail { table_len: u32, count: u32, writer: [u8; 16], num: u64, /* + today's fields */ }
```
Do not copy field names: the executor reads `pack.rs` first.

### Test: no overwrite (shape)

```rust
// Source: pattern of crates/storage/src/conformance.rs `pack_race`
let key = PackKey::of(&bytes_a);
store.put_new(&key, &bytes_a)?;
assert_eq!(store.put_new(&key, &bytes_b).unwrap_err().why(), Why::Condition); // [VERIFIED: answer.rs:82]
assert_eq!(store.read_all(&key)?, bytes_a);
```

## State of the Art

| Old Approach | Current Approach | When Changed | Impact |
|--------------|------------------|--------------|--------|
| One object per chunk and per node (the #281 model) | All objects in packs (engine) | v2.5 (engine) | #281 numbers are out of date; use the engine's |
| `pack/<writer>/<n>-<len>` | `pack/<h2>/<hex(hash)>` | This phase | One-way |
| Refcount table | Mark-based collector only | This phase (#165) | Smaller root record, fewer node writes |
| S3 `If-None-Match` only on PutObject | Also on CompleteMultipartUpload | Already in the code (lib.rs:673) | Needed for metadata objects |

**Deprecated/outdated:** the old `Packs`/`Roots` layer on S3 (`pack/`, `root/`): delete.

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | S3 prices ($0.005 per 1,000 PUT, $0.0004 per 1,000 GET) | Retention table | Cost numbers off; request counts are the lead and stay right |
| A2 | The pack tail is read together with the table so the collector can read writer id and number without extra requests | K1 | One extra ranged GET per pack in collector step 3 |
| A3 | Size model at 1B files (150 to 200 GB nodes; 45 GB table; 36 MB page index) | Snapshot object | D-09 says "tens of GB"; a bigger object raises the cap question sooner |
| A4 | One-entry packs for large chunks cost only 78 bytes each and one table read | Large chunk | If wrong, raw objects win for 1B-chunk stores |
| A5 | "Small" means under 4 KiB with the default profile (chunker emits sub-min chunks only as last chunk) | Gap analysis | Plans mis-size the small tier |
| A6 | The metadata object is made only at seed/tag/explicit snapshot, not at timed branch commits | Which commits | If the owner wants every commit, O(all nodes) per commit must be solved another way |
| A7 | versitygw and rustfs honor `If-None-Match: *` on both PUT and CompleteMultipartUpload (the repo's own tests say so; no vendor text found) | If-None-Match | A server fails the new multipart test |
| A8 | (resolved) the `stats` distribution is a tree walk and reads no refcount table; see #165 | #165 | none |
| A9 | NVMe KV key and value limits (16 B vs 255 B; 4 GB) | NVMe | Doc states a wrong limit; check the ratified spec |
| A10 | `Sorter` can sort 1B+ ids by external merge | Snapshot object | A custom pass is needed |
| A11 | `versitygw posix` stores keys as files, so fan-out matters | Layout | Fan-out is harmless if wrong |

## Open Questions

1. **K1: pack key variant.**
   - Known: a pure hash breaks "sent one time".
   - Unclear: owner accepts the changed meaning of D-08 "412 is success".
   - Recommendation: Variant B (checkpoint question 2, with K1b).
2. **Retention rule (OBJ-08).**
   - Recommendation: O1 (checkpoint question 1).
3. **Snapshot = tag/seed only?**
   - Recommendation: yes (A6). Owner yes needed.
4. **How a branch on a tag reads nodes that live only in the object.**
   - Unclear: the reader path; one plan with its own test.
5. **Pack length without `len` in the key.**
   - Recommendation: carry `(key, length)` in the dictionary and the commit record.
6. **`stats` refcount distribution source.**
   - Recommendation: the #165 plan reads `content.rs` first.
7. **Cap on the object size (D-09).** Deferred by the owner; record in the doc.
8. **Small tier threshold.** Keep the profile minimum (D-07); add `Tuning::small_object_max`; tell the owner the profile default gives a small small-tier (Pitfall 4).

## Environment Availability

Probed in this session (version commands only; no daemon check, no build):

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| Rust toolchain (`PATH="$HOME/.cargo/bin:$PATH"`) | all code | yes | `cargo 1.95.0-nightly (fe2f314ae 2026-01-30)` | none |
| Docker (OrbStack) | pool bench, emulator script, Linux FUSE | client yes; daemon not probed | `Docker version 29.8.2, build 7fc2dff` | the S3 stub (in-process) for PR checks |
| versitygw and rustfs images | OBJ-01 emulator test | pulled by `emulator.sh` (pinned digests, see above) | pinned | none; run by `workflow_dispatch` |
| `gh` CLI | merge gate | yes | `gh version 2.102.0 (2026-09-30)` | none |

**Missing dependencies with no fallback:** none known.

## Validation Architecture

### Test Framework
| Property | Value |
|----------|-------|
| Framework | Rust `cargo test` (std test harness); `proptest` available in the workspace |
| Config file | workspace `Cargo.toml`; features `conformance` and `index-internals` of `storage-engine` |
| Quick run command | `PATH="$HOME/.cargo/bin:$PATH" cargo test -p storage-engine -p storage -p storage-s3` |
| Full suite command | `PATH="$HOME/.cargo/bin:$PATH" cargo test --workspace` |

### Phase Requirements -> Test Map
| Req ID | Behavior | Test Type | Automated Command | File Exists? |
|--------|----------|-----------|-------------------|-------------|
| OBJ-01 | N small files -> few packs; key = hash; no overwrite (stub) | integration | `cargo test -p storage-s3 pack_layout` | no, Wave 0 |
| OBJ-01 | Same on versitygw and rustfs | emulator | `scripts/storage-s3/emulator.sh` (workflow_dispatch of `storage-s3.yml`) | script yes, test no |
| OBJ-01 | Two writers, equal bytes: no shared key (K1) | unit | `cargo test -p storage-engine pack_key_unique` | no, Wave 0 |
| OBJ-02 | Metadata object round trip; page lookup by id; ranged read | unit | `cargo test -p storage-engine snapshot` | no, Wave 0 |
| OBJ-02 | 1M synthetic nodes, bounded RAM (peak under a limit) | integration | `cargo test -p storage-engine snapshot_bounded` | no, Wave 0 |
| OBJ-02 | A diff of two snapshots by node id still works | unit | `cargo test -p metadata snapshot_ids_stable` | no, Wave 0 |
| OBJ-03 | Removed table entry -> duplicate stored, right bytes | integration | `cargo test -p storage-engine dedup_advisory` | no, Wave 0 |
| OBJ-08 | Retention rule in doc before the writer merges | doc check | `grep -n "Retention" docs/design/store-format.md` | no, doc task |
| D-04 | Same name list on directory and S3 stub; copy both ways | conformance | `cargo test -p storage layout_parity` | no, Wave 0 |
| D-05 | No refcount slot; root record 164 bytes; bench recorded | unit + bench | `cargo test -p metadata` ; `scripts/docker-linux-test/run.sh pool-bench` | tests to change |
| D-03 | Header 10 gets M2; 11 opens | unit | `cargo test -p slicefs header` | partly |
| Collector | O1: a tag's packs are not collected; an unnamed pack is | simulator | `cargo test -p storage-engine --features conformance collect_snapshot_packs` | no, Wave 0 |

### Sampling Rate
- **Per task commit:** the quick command for the crates the task touches.
- **Per wave merge:** `cargo test --workspace` (this is what the merge gate runs on macOS CI).
- **Phase gate:** full suite green and `gh pr checks <N>` exit 0 with a head containing `develop`; run the emulator workflow by hand once before merge.

### Wave 0 Gaps
- [ ] `crates/storage-engine/src/snapshot.rs` tests (round trip, bounded RAM)
- [ ] `layout_parity` test in `crates/storage`
- [ ] `pack_layout` test in `crates/storage-s3` (stub)
- [ ] `dedup_advisory` test
- [ ] A virtual-time watchdog helper reuse (exists: Phase 45/46 helpers)

## Security Domain

`security_enforcement` is not set in `.planning/config.json` [VERIFIED: .planning/config.json read this session; no such key], so it is enabled.

### Applicable ASVS Categories

| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no (S3 credentials come from the SDK chain; unchanged) | `aws-config` |
| V3 Session Management | no | — |
| V4 Access Control | partly: store files and `ctl/` modes | existing modes; new `snap/` folder gets the same mode as `pack/` |
| V5 Input Validation | yes: bytes from the store are untrusted | hash check on every read; bounds on every length and offset; page index checked against object length |
| V6 Cryptography | yes: object hash | `blake3`, `sha2`; never hand-rolled |

### Known Threat Patterns for this stack

| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| A bad location table points to wrong bytes | Tampering | Bytes are always checked by hash (D-10): mismatch = damaged |
| A crafted page index (huge offset or length) | DoS | Check against the object length before any read or allocation |
| Overwrite of a key by another writer | Tampering | `If-None-Match: *`; 412 plus hash read-back |
| Key collision by short key | Spoofing | Full 33-byte tagged id (D-06) |
| A growing dictionary or index in RAM | DoS | Paged, bounded, budgets in `Tuning` |
| Path traversal through a key text | Tampering | Keys are lowercase hex only; reject other characters when parsing |

## Project Constraints (from CLAUDE.md)

- No `./CLAUDE.md` in the repo (checked: `ls CLAUDE.md` failed).
- The global instruction file says: "Avoid doing things with little to no value." and to use graphify only when `/graphify` is typed. This research did not use graphify.
- Owner rules from project memory that apply (treated as locked):
  - No format backward compatibility; no work before needed.
  - Full BLAKE3/SHA-256 ids; no whole map in RAM; design for 1B+ files.
  - Hash per store; rehash; chunks up to 16 MiB.
  - Model NVMe 2.0 KV now, build later.
  - Virtual time in tests; no real sleep; flaky test seen once gets a fix the same day.
  - Docs go through af:plain.
  - Merge only when `gh pr checks N` exits 0 and the head contains current `develop`.
  - No text names the work-side projects or the first user; say "a program that embeds SliceFS".
  - Parallel agents use their own git worktree.

## One-way doors: list for the owner, with recommendations

| # | Door | Options | Recommendation |
|---|------|---------|----------------|
| 1 | Pack retention rule (OBJ-08, D-01) | O1 freeze, O2 redirect, O3 rewrite, O4 hybrid | O1 now, O4 later with no format change |
| 2 | Pack key variant (K1) and the key of a large chunk (K1b) | A pure content hash; B hash of bytes with writer id + number in the tail. For large chunks: chunk-id key with a doom rule, or a one-entry pack | B, and one-entry packs for large chunks, with every packed object in the location table. Changes D-08 (a 412 on a pack is an error, not a success) and D-10 ("every small object" becomes "every packed object") |
| 3 | What "snapshot" means for OBJ-02, and where branch-commit nodes go | every commit; tag/seed/explicit only | Tag/seed/explicit only (A6); branch-commit nodes go to ordinary packs by kind. Changes the words of D-07 and OBJ-02 |
| 4 | Key of the metadata object | hash of bytes (spool to scratch); snapshot id | Hash of bytes |
| 5 | Layout names | `pack/<h2>/<hex>`, `snap/<h2>/<hex>`; delete S3 `packs/` and the old `pack/`/`root/` layer | As proposed |
| 6 | Pack length source | in the key; in the commit record and dictionary | Commit record and dictionary |
| 7 | Tiers and thresholds (D-07 against today) | D-07 as written (own key above the profile minimum): about 131,072 one-entry packs per GiB at the default profile; today about 32 packs per GiB | Small class below the profile minimum (8 MiB packs); "own key" tier only from `large_object_min` (default 1 MiB); the middle goes to ordinary packs. Changes the words of D-07 |
| 8 | Root record without `REFCOUNTS` | keep slot as zero; remove slot | Remove (D-05) |
| 9 | One object per snapshot at 1B files | one object; capped, many objects | One object now (D-09); cap deferred |
| 10 | Metadata object index form | one-level index; two-level above 64,000 pages | Two-level |

Doors 1, 2, 3 and 7 need an owner answer before code that depends on them. The others are recommendations the planner can take unless the owner objects at the checkpoint.

## Plan split and waves (suggested; the planner decides)

Each plan has 2 or 3 tasks. Plans of one wave own different files (D-15).

**Wave 1 (no dependency on doors 1, 2, 3 and 7):**
- 48-01 #165 removal. Task 1: run the pool bench (1, 4, 8 workers), record. Task 2: remove the table, slot, kind, calls, scrub line, stats distribution (read `content.rs` first). Task 3: fix tests, rehash map, docs (af:plain); bench again. Files: `metadata/*`, `slicefs/src/{filesystem,scrub,rehash,stats}.rs`.
- 48-02 #419 inventory and layout text. Task 1: inventory table with file:line. Task 2: layout section in `store-format.md` (af:plain). Files: `docs/design/store-format.md`, a planning note.
- 48-03 `checkpoint:decision` (`autonomous: false`): four questions (doors 1, 2, 3, 7). It shows the retention table and K1 table from this file. After the answer, a task writes the rule into `store-format.md` and `storage-many-writers.md` (af:plain).
- 48-04 Snapshot object format and stream writer/reader in a new `snapshot.rs`, standalone with a synthetic node stream; no collector work. Does not depend on doors 1 or 3 (the format is the same). Files: new module only. (Key naming waits for door 2; the writer takes the key as input.)

**Wave 2 (after 48-02, 48-03):**
- 48-05 Key type and one layout in both backends (door 2, #419 code), the conformance `layout_parity` test, the copy test, deletion of the old S3 layer. Files: `storage/src/{shared,shared_dir}.rs`, `storage-s3/src/*`.
- 48-06 Pack tail with writer id + number, hash key, `write_pack` retry rule, 412 read-back. Files: `pack.rs`, `writer.rs` (the pack part).

**Wave 3:**
- 48-07 (needs doors 3 and 7) Size and kind routing, `Tuning` fields (`small_object_max`, `large_object_min`, 8 MiB target), one-entry packs for large chunks, node pack class. Files: `writer.rs` (split), `store.rs`.
- 48-08 Publish path: metadata object before the swap at seed/tag/snapshot; commit record with key + length; reader node source. Files: `writer.rs` (publish), `reader.rs`, `record.rs`.
- 48-09 Collector: mark packs named by a retained snapshot (the chosen rule). Files: `collect.rs`.

**Wave 4:**
- 48-10 Dedup map (OBJ-03) and its test. Files: new `dedup.rs`, `writer.rs` hook.
- 48-11 Format bump 10 -> 11, M2 text, `STORE_DIRS`, rehash writes new keys and tables. Files: `slicefs/src/header.rs`, `backend/*`, `rehash`.
- 48-12 OBJ-01 emulator test, stub test, workflow_dispatch note; NVMe section and the open point of D-09 in the design doc (af:plain).

48-06 and 48-08 both touch `writer.rs`; the planner should put them in different waves or split the file ownership by function, as shown.

## Sources

### Primary (HIGH confidence)
- Repo files read this session or the one before it (file:line given inline): `crates/storage/src/shared.rs`, `shared_dir.rs`, `lib.rs`, `conformance.rs`, `journal.rs`; `crates/storage-s3/src/lib.rs`, `shared.rs`; `crates/storage-engine/src/pack.rs`, `writer.rs`, `reader.rs`, `collect.rs`, `record.rs`, `store.rs`; `crates/slicefs/src/header.rs`, `backend/dir.rs`, `seed.rs`, `commit_timer.rs`, `stats.rs`; `crates/metadata/src/refs.rs`; `crates/object-core/src/lib.rs`; `scripts/storage-s3/emulator.sh`; `.github/workflows/storage-s3.yml`, `ci.yml`; `Cargo.toml`, `Cargo.lock`; `.planning/config.json`.
- Design docs: `docs/design/store-format.md`, `storage-many-writers.md`, `storage-backends.md`, `metadata-maps.md`, `chunk-store.md`, `docs/research/nvme2.md`.
- GitHub issues #281, #419, #165, #156 (bodies and owner comments of 2026-12-11).

### Secondary (MEDIUM confidence)
- AWS S3 pricing page (search summary only: DELETE free; LIST priced like PUT): https://aws.amazon.com/s3/pricing/

### Tertiary (LOW confidence)
- Cloudian blog price figures (third party): https://cloudian.com/blog/5-components-of-aws-s3-storage-pricing/
- SNIA NVMe KV Q&A (255-byte key field, 4 GB value): https://snia.org/blog/2020/nvme-key-value-standard-qa
- Siemens white paper on KV namespaces (16-byte key): https://resources.sw.siemens.com/en-US/white-paper-unblocking-the-full-potential-of-ssds-using-zoned-and-key-value-namespaces
- NVMe KV Command Set spec 1.0e (not read): https://nvmexpress.org/wp-content/uploads/NVM-Express-Key-Value-Command-Set-Specification-1.0e-2024.07.01-Ratified.pdf

## Metadata

**Confidence breakdown:**
- Standard stack: HIGH, no new packages; versions read from lock files.
- Architecture: MEDIUM, the reader path for nodes inside the object (48-08) and the K1 variant B were not prototyped.
- Pitfalls: MEDIUM-HIGH, K1, the 4 KiB default, and the CI gap come from code and workflow files that were read.
- Costs and sizes: LOW-MEDIUM, derived or from third-party pages; request counts are firmer than dollars.
- Emulator quirks: LOW, no vendor source found.

**Research date:** 2026-12-11
**Valid until:** 2026-12-25 (the code on `develop` moves fast; re-check `writer.rs` and `collect.rs` before planning)
