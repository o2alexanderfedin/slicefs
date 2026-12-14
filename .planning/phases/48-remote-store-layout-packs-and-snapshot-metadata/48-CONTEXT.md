# Phase 48: Remote store layout: packs and snapshot metadata - Context

**Gathered:** 2026-12-11
**Status:** Ready for planning
**Source:** discuss-phase input written by the planning agent (owner not present), from ROADMAP.md (Phase 48), REQUIREMENTS.md (OBJ-01, OBJ-02, OBJ-03, OBJ-08), GitHub #281, #419 and #165 (with the owner status comments), the owner rules in project memory, and the code on `develop` (21fb1fb6). Each decision has a door rating: **reversible** (a later PR can change it with no store change), **costly** (a change needs work across crates or a new test set, but no store is lost), or **one-way** (it fixes bytes in the store format; after the freeze of #156 a change breaks stores of users). The owner decision of this phase (the pack retention rule, OBJ-08) is NOT decided here: it is a `checkpoint:decision`.

<domain>
## Phase Boundary

OBJ-08, OBJ-01, OBJ-02, OBJ-03 (all from #281):

1. **OBJ-08:** The pack retention rule is decided by the owner and written in the design doc before the pack writer merges.
2. **OBJ-01:** Files smaller than the minimum chunk size go into immutable packs of about 8 MiB, one zstd frame per entry, pack key = hash of the pack. A larger file keeps one object per chunk. Every object is written with `If-None-Match: *`. A test on the S3 emulators (versitygw, rustfs) shows few pack objects for many small files, and no overwrite of a key.
3. **OBJ-02:** Each snapshot has one metadata object with all tree nodes of the commit and a location table `id -> (pack, offset, length)`. The tree stays content-addressed, so a diff between two snapshots still works.
4. **OBJ-03:** A small file that is in the location table of a recent snapshot is not packed again. The map is advisory: a test with a removed table entry stores a duplicate and reads the right bytes.

Folded in (see D-04, D-05): #419 (one layout for S3 and directory stores) and #165 (remove the reference-count table). All store changes of this phase go in ONE format bump, 10 -> 11.

Not in scope (Phase 49): `seed` into an existing store (OBJ-04), the read-only mount of one commit with one GET (OBJ-05), a name at commit (OBJ-06), the tar view (OBJ-07). Not in scope at all: a global dedup index (#281 open question 2; deferred), the NVMe backend code (postponed; only the design is modeled, D-13), the format freeze itself (#156, owner call).

**Key fact for all plans:** #281 was written against a model with one object per chunk and one object per tree node. The engine of today (`crates/storage-engine`) already keeps ALL objects (chunks and tree nodes) in packs of up to 32 MiB (64 MiB for big chunk profiles), with a table at the end of each pack, one zstd frame per object when smaller, packs written once with `If-None-Match: *`, pack keys `pack/<writer>/<number>-<length>` (directory) and `PREFIX/packs/<name>` (S3), and a collector that copies live objects out of sparse packs and deletes them (`moved/<pack>` records). So this phase does NOT add packs. It changes: the pack key (content hash, not writer + number), the split of small and large objects, the per-snapshot metadata object with its location table, and the GC rule for packs that location tables point into.
</domain>

<decisions>
## Implementation Decisions

### The owner decision (not decided here)
- **D-01 (one-way, OWNER):** The pack retention rule (OBJ-08) is not decided by the planner or the executor. Research lists 2 to 4 options with trade-offs (GC cost, S3 request count and cost, dedup, crash safety, multi-writer leases, and which format parts each option changes) and a recommendation. The plans put a `checkpoint:decision` plan (`autonomous: false`) before the pack writer plan. A task after the checkpoint writes the chosen rule in the design doc (through the af:plain skill). The pack writer plan depends on both. Plans that do not depend on the rule (D-04, D-05, and the parts of D-06 to D-12 that the research shows to be the same under every option) go first.

### How #281 maps onto the engine
- **D-02 (costly):** The layout is a change of the engine store (`storage-engine` with the `storage`, `storage-s3` and directory backends), not a second store beside it. One code path serves directory and S3 stores. Reason: the engine already has packs, tables, zstd frames, create-once writes, leases and a collector with a proof of safety (`docs/design/storage-many-writers.md` §Why this is safe). A second store would need all of that again.
- **D-03 (one-way):** One store format bump, 10 -> 11 (`FORMAT_NUMBER`, the header line `slicefs-store 11`), not a new incompat flag. A header below 11 gets M2. Reason: no deployments of format 10 to protect (owner rule), and a flag is for an optional feature; this layout is the only layout. The bump is a one-way door for FUTURE users only, so all format changes of this phase (D-04, D-05, D-06 to D-10) land in this one bump, and no other plan of the milestone changes the format after it.

### Folded issues
- **D-04 (one-way for the layout, costly for the work): fold #419.** The S3 and the directory backend get the same names under the store root for all shared parts (packs, the snapshot metadata objects, the values of the spaces, the header). Parts that exist only because of the medium (`temp/`, `lock-<space>` of a directory; the local folder of S3) stay per backend, and `docs/design/store-format.md` names them. Plan order: first the inventory of every key and path that each backend writes (with file:line), then the one layout in `store-format.md`, then the code. A conformance test writes the same store through each backend (the directory backend and the S3 stub) and compares the name lists without the per-medium parts. A test copies a directory store to the S3 stub and back by plain file copy and opens it. Reason: Phase 48 rewrites the pack keys of BOTH backends anyway (content-hash keys); #419 says "do this first or together with Phase 48, so the layout changes only once", and the owner comment on #419 asks for one bump 10 -> 11.
- **D-05 (one-way for the record, reversible for the stats output): fold #165.** Remove the reference-count table: `refcounts` of `DictMetadataStore`, `increment_refcount` / `decrement_refcount` and their calls on the write path, the `REFCOUNTS` slot of the root record, the map kind `K_MAP_REFCOUNT`, and the "saturated blocks" line of `slicefs scrub`; drop the refcount distribution of `slicefs stats` (or compute it from the GC mark only if cheap). Record the pool bench numbers (Phase 21 small-file metadata phase, 1, 4 and 8 workers) before and after. Align the docs that #165 lists. Reason: the owner comment on #165 says "do it in the same bump as #419 and #281, before the freeze"; the root record is format bytes, and this phase changes the commit metadata anyway. This plan does not depend on the retention rule, so it is in the first wave. Note: an older memory note put #165 "into the milestone after v2.2"; the owner comment of 2026-12 on the issue is newer and wins.

### Pack, key and hash
- **D-06 (one-way):** Pack keys and location table keys use the hash of the store (SHA-256 or BLAKE3, owner rule "hash per store"), as full 33-byte tagged ids (first byte names the hash, then 32 bytes). "BLAKE3" in the roadmap text means the default hash. The rehash copy (`docs/design/chunk-store.md` §Rehash) writes new packs and new snapshot metadata objects under the new hash; it never keeps keys of the old hash. The key text form is the lowercase hex of the id. Reason: global/decentralized goal with full-width ids (owner rule); a truncated key would make two stores disagree.
- **D-07 (costly; the size is reversible; PENDING D-16 questions 3 and 4 — the tiers and where branch-commit nodes go are owner answers):** The split: an object whose raw size is below the minimum chunk size of the store's `ChunkProfile` goes to a small-object pack with a target size of about 8 MiB (a `Tuning` value). A larger chunk is one object under its own key (one key per chunk). Chunks go up to 16 MiB (`ChunkProfile::MAX_LIMIT`, owner rule); the 4 MiB limit raise asked in #281 is already done. Tree nodes go into the snapshot metadata object (D-08), not into small-object packs. Research confirms whether a large chunk is stored as raw bytes, as one zstd frame, or as a one-entry pack with the same table format (one reader for both).
- **D-08 (one-way; PENDING D-16 question 2 — under the recommended variant B a 412 on a pack key is an error, not a success):** Every object of the store (pack, large chunk, snapshot metadata object, header) is written once with `If-None-Match: *`. A 412 means the object is there; with a content-hash key that is a success (same bytes), checked by its hash on the next read. No overwrite of any key. The "lost answer" rules of `storage-many-writers.md` (mark, read back) stay for values (`name/`, `branch/`, `lease/`, `gc/`).

### The snapshot metadata object
- **D-09 (one-way; PENDING D-16 question 3 — which commits get the object):** One metadata object per snapshot (commit) holds all tree nodes of the commit and the location table. It must work at 1B+ files with no whole map in RAM (owner rule): it is written as a stream (multipart on S3), sorted, in pages, with a small index of pages at a fixed place, so a reader reads the index with one ranged GET and then only the pages it needs. For a small snapshot one GET reads it all. The tree stays content-addressed: each node keeps its id, so a diff of two snapshots compares node ids as today. **Flag for the owner:** at 1B files the object is tens of GB; S3 allows 5 TiB per object, so one object still works, but the owner may prefer a cap with more than one object per snapshot. The plans keep one object (as OBJ-02 says) and record this as an open point in the design doc.
- **D-10 (costly; PENDING D-16 question 2 — the table may list every packed object, not only small ones):** The location table maps `id -> (pack, offset, length)` for every small object that the snapshot uses. For a reader of that snapshot it is the authority for where an object is; the bytes are always checked by their hash, and a mismatch is "damaged", never wrong bytes. Whether the engine index (scratch file, rebuilt at open) still reads pack tables for a writer, or reads location tables instead, is a research item; the plans keep the engine index as the dedup authority of a writer and add the location table beside it unless research shows a clear win.

### Dedup of small files (OBJ-03)
- **D-11 (reversible):** Before packing, a writer builds an advisory map from the location tables of the N most recent snapshots (N and the RAM budget are `Tuning` values; the map never grows past its budget, and a dropped entry only costs a duplicate). A missing entry stores a duplicate; it never gives wrong bytes. The test removes a table entry, writes the same small file, and shows a second copy and the right bytes on read. Scope in this phase (narrowed after planning): the map and its writer hook (`Writer::open_lean`) are built and tested through the real write path, and the caller passes the snapshots, newest first. The code that picks the N most recent snapshots at a real writer open is deferred to Phase 49, where `seed` into an existing store (OBJ-04) is its first caller. Reason: in Phase 48 no command writes into a store that already has snapshot objects except the test; a picker without a caller is dead code.

### Design, tests and rules
- **D-12 (reversible):** `docs/design/store-format.md` (format 11, the one layout, the snapshot metadata object, the location table, the retention rule) and `docs/design/storage-many-writers.md` (keys, collect) are updated. Every doc page written or rewritten goes through the af:plain skill (owner rule).
- **D-13 (reversible):** The design doc has a section on NVMe 2.0 KV (owner rule: model it now, build later): KV keys of the NVMe KV command set are at most 16 bytes, so a 33-byte content key does not fit as it is; the doc says how a pack or a metadata object maps (for example a 16-byte key prefix with the full id checked in the value), and the cost of large values. No NVMe code.
- **D-14 (reversible):** Tests use virtual time (`ManualClock`, `SliceScope`/`InScope`), no real sleep, with a real-time watchdog that fails, not hangs. DI is through `App`/`AppBuilder`; no global. Per-file daemon memory stays bounded: no whole file and no whole snapshot table in RAM (owner rules). The S3 emulator tests run in `storage-s3.yml` (versitygw, rustfs). The merge gate is `gh pr checks <N>` exit 0 and a PR head that contains the current `develop`; `crash.yml` and other long tests are optional, not a merge gate.
- **D-15 (reversible):** Plans are small (2 or 3 tasks each), and plans of the same wave own different files. No text names the work-side projects of the owner or the first user; say "a program that embeds SliceFS".

### After research (48-RESEARCH.md)
- **D-16 (one-way, OWNER): one checkpoint, four questions.** Research found three more one-way doors beside retention. The `checkpoint:decision` plan of D-01 asks all four at once, each with the research table and a recommendation; nothing that depends on an answer is built before it:
  1. Retention (OBJ-08): O1 freeze, O2 redirect, O3 rewrite tables, O4 hybrid by live ratio. Recommended: O1 now, O4 later with no format change.
  2. Pack key (K1/K1b): a pure content hash breaks "a pack name is sent one time" and "doomed is for ever" of the collector proof. Recommended: variant B, key = hash of the whole pack bytes, with writer id and number in the tail; a retry takes a new number, so a 412 on a pack key is an error (this replaces the "412 is a success" words of D-08 for packs only; values keep their mark rule). Large chunks are one-entry packs, and the location table lists every packed object (this widens D-10 from "small" to "every packed object").
  3. Which commits get a metadata object: every commit (a full object every 30 s commit, about 1.5 GB at 10M files) or only seed, tag and an explicit snapshot. Recommended: seed/tag/explicit only; a timed branch commit keeps its changed nodes in ordinary packs, routed by object kind (this narrows D-07 "tree nodes go into the metadata object" to published snapshots).
  4. Tiers (D-07): as written, every chunk at or above the 4 KiB profile minimum gets its own key (about 131,072 one-entry packs per GiB, against about 32 packs per GiB today). Recommended: small class below the profile minimum (8 MiB packs); own key only from a `Tuning` value `large_object_min` (default 1 MiB); the middle goes to ordinary packs as today.
  The plans build the recommended answers only after the owner confirms them; a different answer re-plans the dependent plans, not wave 1.
- **D-17 (reversible):** Recommendations the planner takes unless the owner objects at the checkpoint: the metadata object key is the hash of its bytes (spooled to a scratch file while it is hashed; RAM is one page); the one layout is `pack/<h2>/<hex>` and `snap/<h2>/<hex>` for both backends, and the S3 `packs/` prefix and the old S3 `pack/`/`root/` layer go (after a grep proves them unused); the pack length is carried in the commit record and in the pack dictionary of the metadata object, not in the key; the metadata object has a two-level page index above about 64,000 pages; the `REFCOUNTS` slot is removed, not zeroed.
- **D-18 (reversible):** The size estimate of D-09 is corrected: at 1B files the nodes are about 150 to 200 GB raw (an estimate, not measured). One object is still within the S3 limit of 5 TiB; the open point stays in the design doc.
- **D-19 (reversible):** `storage-s3.yml` (versitygw, rustfs) is not a PR check. The plan that adds the OBJ-01 emulator test runs that workflow by `workflow_dispatch` on its branch before merge and links the run in the PR. The fast in-repo S3 stub test runs on every PR.

### Claude's Discretion
- Exact type, module and trait names; the page size and the page index form of the metadata object; the default of N and of the dedup map budget; the exact names of the one layout (from the #419 inventory).
- Whether the large-chunk tier uses a one-entry pack or a raw object (D-07), if research shows no cost difference.
</decisions>

<canonical_refs>
## Canonical References

**Downstream agents MUST read these before planning or implementing.**

### Requirements and issues
- `.planning/ROADMAP.md` — Phase 48 section, the research flag (OBJ-08; `If-None-Match: *` on the emulators), and the split with Phase 49
- `.planning/REQUIREMENTS.md` — OBJ-01, OBJ-02, OBJ-03, OBJ-08 (and OBJ-04..07 of Phase 49, to keep the layout fit for them)
- GitHub #281 (`gh issue view 281 --comments`), #419 (one layout), #165 (refcount table), #156 (format freeze, owner call)

### Design
- `docs/design/store-format.md` — format 10, header, flags, messages M2/M3, root record (`REFCOUNTS` at offset 148)
- `docs/design/storage-many-writers.md` — keys, packs, leases, collect, `moved/`, costs, where objects are found
- `docs/design/storage-backends.md` — directory, memory and S3 backends; the lifecycle rule; NVMe 2.0 section
- `docs/design/chunk-store.md` — object ids and the hash, rehash, where the objects go, compression
- `docs/design/limits.md` — sizes and limits
- `docs/design/composition-root.md` — `App`, `AppBuilder`, `Tuning`, services
- `docs/design/clocks.md` — `ManualClock`

### Code
- `crates/storage-engine/src/pack.rs` (pack bytes: table, tail, zstd frames), `writer.rs`, `reader.rs`, `index.rs`, `collect.rs`, `store.rs` (`Tuning`)
- `crates/storage/src/shared.rs` (`PackName`), `crates/storage/src/shared_dir.rs` (directory keys)
- `crates/storage-s3/src/lib.rs`, `crates/storage-s3/src/shared.rs` (S3 keys, `if_none_match("*")`)
- `crates/metadata/src/store.rs`, `crates/metadata/src/kinds.rs`, `crates/metadata/src/refs.rs` (refcounts, `K_MAP_REFCOUNT`, root record)
- `crates/slicefs/src/filesystem.rs` (refcount calls on the write path)
- `crates/object-core/src/lib.rs` (`ChunkProfile`, `MAX_LIMIT`)
- `scripts/storage-s3/emulator.sh`, `.github/workflows/storage-s3.yml` (emulator tests)
</canonical_refs>

<code_context>
## Existing Code Insights

### Reusable Assets
- The pack format of `pack.rs` (table per object: id 33, offset, stored, raw, kind; zstd frame when smaller) is close to the small-object pack of #281.
- `if_none_match("*")` is already used for pack and root writes on S3.
- The S3 stub and the emulator script give tests on two real S3 servers.
- The conformance feature of `storage-engine` and its simulator (`conformance/sim.rs`).

### Established Patterns
- Content needs no coordination; only branches, tags and deletes do (`storage-many-writers.md`).
- `Tuning` carries sizes; `App`/`AppBuilder` inject services.

### Integration Points
- Pack names: `PackName` (writer + number) is used by the writer, the collector, `moved/` and the backends; a content-hash key touches all of them.
- The commit publish order (packs, then the check of each object, then the swap) must now include the snapshot metadata object before the swap.
</code_context>

<specifics>
## Specific Ideas

- Wave 1 candidates that do not depend on the retention rule: #165 removal; #419 inventory and layout text; the research note on retention for the owner.
- The checkpoint plan presents the options table from RESEARCH.md and the recommendation.
</specifics>

<deferred>
## Deferred Ideas

- A global dedup index (daily base, hourly rollups, per-writer diffs): #281 open question 2; only if trees share much data.
- A cap on the size of one snapshot metadata object (more than one object per snapshot): owner flag of D-09.
- NVMe 2.0 KV backend code (design only now).
- The picker of the N most recent snapshots for the dedup map (D-11): Phase 49, with `seed` into an existing store (OBJ-04).
</deferred>

---

*Phase: 48-remote-store-layout-packs-and-snapshot-metadata*
*Context gathered: 2026-12-11*
