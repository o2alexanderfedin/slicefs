# Phase 57: Branch open at scale - Research

**Researched:** 2026-12-18
**Domain:** SliceFS storage engine (`crates/storage-engine`), store index at global size, upload slots, CLI help text
**Confidence:** HIGH for the facts about today's code (all read this session). MEDIUM for the sizes and GET counts of the candidate layouts (derived by arithmetic from Phase 62 rows and from code constants). LOW for every figure at 1B objects (extrapolation).

How to read this file. Facts are numbered `F1...`, constraints `C1...`, decisions for the owner `D1...`, risks `R1...`. A tag `[VERIFIED: path:lines]` means the lines were read this session (the `Read` tool, or `sed -n` for the larger blocks). A discrete value that is quoted (a constant, an enum variant, a path, a default) was re-read with the `Read` tool at that range and is quoted verbatim. "Derived" means arithmetic on verified inputs, done here, not measured. A layout in section 4 is a proposal and is never tagged `[VERIFIED]`.

<user_constraints>
## User Constraints (from CONTEXT.md)

### Locked Decisions

### Index object (owner decision 2026-12-18, after a review of global/enterprise size)
- Design for a global store (1B+ files, many writers, no whole map in RAM). Each of these fails at that size and is rejected: the full read of every pack table at open (O(all packs) GETs and the whole map in RAM); a snapshot location table at each commit (`snap_make` walks the tree and joins all pack tables, so O(store) at each commit); branch + recent tags only (chunks of the branch's own big commit are not found, the #709 case).
- The phase adds an optional, sharded, incremental store index: each commit writes a small delta run of the entries that the writer already knows (O(new chunks)); GC (or a background merge) merges runs; a lookup reads one shard page on demand through a bounded cache and filters; a branch open reads no pack table. — **Reversibility:** one-way — a new object type in format 11 stays readable for ever.
- A store without the index object (v2.6.0 / v2.7.0 stores) uses the full read of today (read path, BOPEN-02). How an old store gets an index (a first build by a command, by GC, or by the first commit) is a research question; the full read stays valid for ever.
- The shard and filter layout comes from the Phase 62 numbers (IDX-01..03). Phase 62 runs first.
- STOP before code: the planner puts a `checkpoint:decision` before the first task that writes the index object. The owner gives an OK on the final object layout (keys, shard count, run format, merge rule, read path).

### Dedup scope (owner: "You decide")
- Whole store, as today. The index makes this possible at flat open cost. A lookup miss in the index stores the chunk (a copy is a lost saving, never a wrong read).

### Decided autonomously
- [Upload slots] Q: "How do large one-entry packs stop filling the 2 `seals_in_flight` slots?" → Selected: "A separate slot count for one-entry large packs in `Tuning` (injectable, as other optimizations), with a fixed RAM bound per slot; its default comes from an interleaved A/B run" — a `Tuning` field, no format change.
- [Docs] Q: "Where does the large-chunk rule go?" → Selected: "`--chunk-profile` help text and the store-create docs, written through af:plain and docs-check" — text only.
- [Tests] Q: "How is BOPEN-01 proved?" → Selected: "A test with a counting backend: GETs of a branch open on a store with about 100 packs and with about 5,000 packs, compared" — test code only.
- [Scope] Q: "Does the periodic `refresh` of a long writer change?" → Selected: "It uses the index too when the store has one; without it, the old refresh" — internal call path.

### Claude's Discretion
- How dedup scope edge cases behave (for example a pack condemned by GC that the index still names): the rules of a hit stay as today (a condemned or doomed pack gives no hit unless the writer noted it).

### Deferred Ideas (OUT OF SCOPE)
- The local chunk-index options of #110 (shards, mapped filters) as product changes: Phase 62 only measures them.
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| BOPEN-01 | `root create` and `mount --branch` on a store with N packs make a number of GETs that does not grow with N | F1-F5 (today's cost is 1 table GET per pack, 2 above 1,423 entries), C1, C3, D2 (registry listing, lazy run opens), section 5.3 (the test), section 6 (counting seam) |
| BOPEN-02 | A v2.6.0/v2.7.0 store opens a branch and writes correctly; a new object is optional with a read path | C4, F13, F14, D8 (GC builds the first index), section 3.7 (old binaries), section 6 (fixture seam) |
| BOPEN-03 | A write of data already in an old pack adds no new chunk, also when the open did not read that table | F9, F10, C2 (a hit is a hint; the table read proves the pack), section 3.3 |
| BOPEN-04 | The docs of `--chunk-profile` say that chunks of 1 MiB or more give one object for each chunk | section 5.2 (the three clap sites, two doc lines, the per-chunk class rule at writer.rs:976-981) |
| BOPEN-05 | A one-entry pack of a large chunk does not take one of the 2 upload slots, or large chunks get more slots; first commit with 256/1024/4096 no longer about 2x slower | F11, F12, section 5.1 (field, RAM formula, the tests that pin the bound) |
</phase_requirements>

## Project Constraints (from CLAUDE.md)

There is no `./CLAUDE.md` in the repo (checked: `ls CLAUDE.md` fails). The directives that apply come from the user's global `CLAUDE.md` and from the owner's memory notes in the session context. The planner must treat them as locked.

- Avoid work with little or no value (global `CLAUDE.md`).
- Format 11 is frozen since v2.6.0: every format or layout change needs a read path or a conversion, and a test against the v2.6.0 fixture (memory "Store compat since v2.6.0"; `docs/design/store-format.md:1698-1700`).
- Design for 1B+ files, full BLAKE3-256 ids, no whole map in RAM; per-file daemon memory is bounded (memories "Global decentralized goal", "No whole file in RAM").
- `slicefs rehash` and `--dry-run` must succeed for every valid store state (memory "Rehash always works"). A rehash refusal of a valid store is a bug.
- Tests use the injected `Clock` or a manual clock, never real sleeps (memory "Virtual time in tests", #390). Short test and CI waits (memory "Test time budget").
- Every docs page written or rewritten goes through the `af:plain` skill (memory "Docs via /af:plain"). The `--help` text is checked from Phase 59 on.
- Host, boot and file ids in a shared store only as keyed per-store digests (memory "IDs in shared store: keyed").
- Optimizations are injectable through `Tuning` and the composition root; no globals (memory "DI composition root").
- Performance numbers come from interleaved A/B runs on a busy machine, not from a quiet one; no 16 MiB chunks in the A/B (memory "Perf A/B, no quiet gate"; CONTEXT specifics).
- Commit trailer: `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>` on every commit, also by subagents (memory "Commit trailer: Opus 5.5").
- Never name the owner's work-side projects in SliceFS text; never put an e-mail or license text in repo text (memories "No work project names", "No e-mail in repo", "No license talk in issues").
- Merge only when `gh pr checks N` exits 0 and the PR head contains current develop (memories "Merge gate", "Merge only up-to-date heads").
- No work before it is needed (memory "No work before needed"); do not build a migration for old stores.

## Summary

Today a branch open reads every pack table. `Writer::open_marked` ends with `w.refresh()` (writer.rs:639). `refresh` lists all packs and reads one table per pack, 16 at a time (writer.rs:859-913, store.rs `parallel: 16`). A table read is 1 GET of the last 64 KiB, and a second GET only when the pack has more than 1,423 entries (pack.rs:30, 258-271). For the #709 store (5,037 one-entry packs) that is 5,037 GETs and about 330 MB of requested bytes at each open. The same index is the only read path of a writable mount: `Places::place` for the writer looks in that index and nothing else (writer.rs:269-274), and a miss is `Missing` (reader.rs:568 ff.). So the store index is not only a dedup hint. It must also let a branch writer find the pack of any object that the head commit reaches, without the full read. This constraint (C1) is absent from CONTEXT and decides the design: the index may be incomplete (old stores, old writers, crash windows), so every miss on a read path must fall back to today's full refresh. A miss on a put only stores a copy.

The design that fits the code with the least new surface: index runs are snapshot-form objects in `snap/` with a new role byte, built by the existing `SnapshotBuilder`/`store_object` machinery; they are found through a new value space (`Space::Index`): one create-once key for each commit delta, and one immutable manifest value for each GC round, written by the one collector, so an open costs 2 LIST requests and 1 value GET and no value is swapped by all writers; each commit writes one unsharded delta object and one key; GC is the only merger, and it builds the base shards from the sorted (id, pack) file that its step 3 already makes. A hit stays a hint: the writer reads the table of the named pack once, which is the A7 proof, exactly as `map_hit` does today for the lean writer. Old v2.6.0/v2.7.0 binaries cannot read role 3, and their collector counts such an object as damaged and keeps it (collect.rs:749-760 is the same in v2.7.0, verified with `git show`).

Phase 62 numbers say that a layout of 4 KiB filter parts and fence pages read by ranged GET costs 1.4 to 10 GETs for each id of a cold sorted batch of 1,000 ids (rows in section 4.3). A per-put lookup against that layout is too slow on S3. A filter that is cached on the local disk makes a miss free (about 0.8% false positives, derived), and a hit then costs one page GET plus the table read of its pack. Hits are local after the first table read of a pack, as the lean writer shows. Layouts A, B and C in section 4 differ on this point. B is the recommendation.

Two findings change the plan beyond the layout. First, `put_node` pins every link of a node (F19), so with one-entry packs the cost of the open can move to the first commit that rewrites a manifest leaf (about 576 table GETs on average, at most 4,096); it does not grow with the pack count. Second, uploads run on the putting thread (F12): for the #709 repro (one file, one worker) the slot count cannot change the first-commit time, so plan 57-02 starts with a measurement and may need a background upload (D14), which the owner must see.

**Primary recommendation:** Plan 57-01 is the design page plus the owner `checkpoint:decision` on D1-D14 (section 4.5). Put BOPEN-04 and BOPEN-05 and the counting seam in wave 1 beside it, because none of them writes an index object. Put all index code after the OK, in this order: object and registry, writer read path with the full-refresh fallback, GC build and merge, then the BOPEN-01/02/03 tests.

## Architectural Responsibility Map

This is a local-first engine, not a client/server web system. The tiers below are the layers of the code.

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| Index object bytes (run, filter) | `storage-engine` (`snapshot.rs`, new module) | `storage` (object read/write) | The snapshot form and `SnapFile` already do paged ranged reads with hash checks |
| Run discovery (registry keys) | `storage` (`Space`, `Values::list`) | `storage-engine` | A key list is the only discovery that needs no shared compare-and-swap value |
| Delta run at commit | `storage-engine` writer (`commit_on`, `write_pack`) | none | Only the writer knows the entries of its own new packs |
| Merge and first build | `storage-engine` collector (`collect.rs`) | none | GC already reads all tables and holds the sorted places file |
| Lazy `place`, `pin`, `relocate` | `storage-engine` writer | `storage-engine` store | The writer index is the read path of a writable mount |
| Branch open and `root create` GET count | `storage-engine` writer open | `metadata` (`names.rs`), `slicefs` (`roots.rs`) | `names.rs:1042` and `:1368` call `open_branch_new` / `open_branch_from` |
| Upload slots | `storage-engine` writer (`store_in`, `flush`) | `Tuning` | The slot check is in `store_in` |
| `--chunk-profile` help and docs | `slicefs-cli` (`cli.rs`) | `docs/user` | Text only |
| Fixture and compat tests | `slicefs` tests (`store_v11_fixture.rs`) | `scripts/docker-linux-test` | BOPEN-02 |

## Standard Stack

### Core

No new crate is needed. Everything below is in the workspace today.

| Library | Version | Purpose | Why Standard |
|---------|---------|---------|--------------|
| `storage-engine` | workspace | writer, collector, snapshot form, page cache, `extsort` use | The index is a part of the engine; `snapshot.rs` and `pack_list.rs` are the pattern |
| `storage` | workspace | `SharedPacks`, `Values`, `Space`, `MemShared`, `SharedDir` | New `Space` variant and key rules only |
| `object_core::extsort` | workspace | external sort with bounded RAM (`Sorter`, `SortedFile`) | Used by the collector, `ListBuilder` and `SnapshotBuilder`; the delta and the base build are sorts |
| `blake3` | workspace (already used for short hashes) | 16-byte page hashes | Same as `snapshot.rs` and `pack.rs` |

### Supporting

| Library | Version | Purpose | When to Use |
|---------|---------|---------|-------------|
| `zstd` | workspace | page compression of runs | Only if the owner wants compressed pages; ids are random, so the gain is small (derived: 33 of 50 bytes of an entry are an id) |
| `index-bench` (Phase 62) | workspace | A/B and layout checks | Reuse `benchmarks/index-bench/src/store.rs` counting backend for the cost tables |

### Alternatives Considered

| Instead of | Could Use | Tradeoff |
|------------|-----------|----------|
| Registry keys in a new `Space` | One manifest value with a compare-and-swap at each commit | A shared value for all writers; against `storage-many-writers.md:83-84` ("Two branches share no value, so their writers never wait for each other") |
| Role byte in `snap/` | A new `index/` prefix with new `SharedPacks` methods | Each hand-written wrapper of `SharedPacks` in tests must pass new methods on (`shared.rs`: "The `snap_` methods are required, so each wrapper must pass them on"); at least 6 test files hold such wrappers: `seal.rs`, `snapshot.rs`, `snapshot_publish.rs`, `dedup.rs`, `read_batch.rs`, `collect_snapshots.rs`, plus the simulator `Host` |
| Index runs named as kept snapshots of a commit | none | Not possible: a kept snapshot pins every pack of its dictionary (`store-format.md:258-262`), which would freeze all packs |

**Installation:** none. No package is added.

**Version verification:** not applicable (no new package). Toolchain on this machine: `cargo 1.95.0-nightly` and `cargo-llvm-cov 0.9.2` are in `~/.cargo/bin` (not on `PATH` in this shell).

## Package Legitimacy Audit

No external package is installed by this phase. `gsd-tools query package-legitimacy check` was not run because there is no package name to check.

| Package | Registry | Age | Downloads | Source Repo | Verdict | Disposition |
|---------|----------|-----|-----------|-------------|---------|-------------|
| none | - | - | - | - | - | - |

**Packages removed due to [SLOP] verdict:** none
**Packages flagged as suspicious [SUS]:** none

## Architecture Patterns

Sections 1 to 7 below are the body of this research. The patterns the planner must follow:

1. **Advisory index with a full-read fallback.** An index entry is a hint. A put miss stores a copy; a read, `pin` or `relocate` miss ends in `refresh()` (C1).
2. **Hint, then table read.** A hit names a pack; the writer reads that table once after the lease and `gc/state` (A7) and then applies the normal hit rules (`map_hit`, F7, C2).
3. **Discovery by key listing.** Create-once keys in a new value space name each run; no shared value is swapped (C3, D2).
4. **GC is the only merger and builds from the sorted places file** that step 3 already makes (F13, 3.4).
5. **Reuse the snapshot form** for run objects (F8, F9) and `store_object` for the origin and floor rules.

### Recommended Project Structure (proposal, after the owner OK)

```
crates/storage/src/shared.rs            Space::Index and its dir name (+ shared_dir.rs, mem_shared.rs, S3 key map)
crates/storage-engine/src/store_index.rs   (new) run builder and reader, registry key codec, filter object, lookup
crates/storage-engine/src/snapshot.rs   role byte(s) for index runs and filters (head_of, the role list at :992)
crates/storage-engine/src/writer.rs     indexed open in open_marked; resolve(id) for place/pin/relocate; delta at commit; large-slot count
crates/storage-engine/src/collect.rs    registry as a root, kept role-3 objects, base build from `sorted`, delete merged runs
crates/storage-engine/src/store.rs      Tuning fields (index switch, caches, thresholds, large slots)
crates/storage-engine/src/conformance/  shared CountingStore; check_end exempts registered runs
crates/slicefs/src/backend/dir.rs       STORE_DIRS gets `index`; has_engine_spaces does not require it
docs/design/store-index.md              (new) the layout and the rules, through af:plain
```

## 1. Today's open path (facts)

**F1. `open_marked`.** It writes a marker lease (writer.rs:615-621), calls the `taken` closure (`take_branch` or `create_branch`, writer.rs:622), builds the writer (writer.rs:637) and calls `w.refresh()?` (writer.rs:639). The comment at writer.rs:635 says "The list of the head is not read: a commit merges with it (D-10)". [VERIFIED: writer.rs:595-641]

**F2. `refresh`.** It does these requests, in this order: `gc_state()` (1 value GET, writer.rs:865); `packs.each` (one LIST request for each 1,000 packs, `page: 1000` in `Tuning::default`, store.rs:328; writer.rs:867); `store.tables(&names, ...)` (one `Store::table` for each pack, 16 at a time, `parallel: 16`, store.rs:322; writer.rs:882); one more `store.table` for each own pack that came during the list (writer.rs:893-902). It then replaces `st.index`, `st.packs` and clears `st.mapped` (writer.rs:908-911). [VERIFIED: writer.rs:859-913]

**F3. Table read cost.** Verbatim: `pub const ENTRY: usize = ID + 13;` with `pub const ID: usize = 33;` (pack.rs:21, 23), `pub const TAIL: usize = 56;` (pack.rs:24) and `const FIRST_READ: u64 = 64 << 10;` (pack.rs:30). `read_table` reads `len.min(FIRST_READ)` bytes from the end of the pack (pack.rs:261) and reads again only when `want > buf.len()` (pack.rs:269-271), with `want = count * ENTRY + TAIL`. So 1 GET up to (65,536 - 56) / 46 = 1,423 entries, 2 GETs above. A one-entry pack has a 102-byte table but its first read is still the last 64 KiB. [VERIFIED: pack.rs:21-30, 248-285]

**F4. Cost for the #709 store (derived).** 5,037 packs: 5,037 table GETs, about 5,037 x 65,536 = 330,104,832 requested bytes, 6 LIST pages. The issue reports 5,157 GETs for `root create` and 5,177 for `mount --branch`. The issue does not itemize the other 120 and 140 requests, and this research did not measure them. At 20,000 packs the requested bytes are 1.31 GB (derived). [VERIFIED: gh issue 709 body for the 5,157, the 5,177 and the 5,037 objects]

**F5. Callers of `refresh`.** Exactly four: `relocate` (writer.rs:278), `Writer::open` (writer.rs:453), `open_marked` (writer.rs:639), and `pin` on a miss (writer.rs:1104). The rest are tests (`attacks.rs:183`, `writer_get.rs:133`, `pack_list.rs:531`, `conformance/model.rs:280`). No code in `crates/` outside tests calls it on a timer. The doc comment at writer.rs:857-858 ("A long writer calls it from time to time") describes a caller that does not exist. This contradicts the CONTEXT item "the periodic `refresh` of a long writer": the real scope of that item is `relocate` and `pin`. [VERIFIED: grep over `crates/` excluding `vendor`]

**F6. Who calls `open_marked`.** `Writer::open_branch_with` (writer.rs:532-543, used by `BranchLog::open_with` for `mount --branch`, branch_log.rs:267), `Writer::open_branch_from` (writer.rs:557-573), and `Writer::open_branch_new` (writer.rs:579-589). In `metadata/src/names.rs`: `make_branch` (names.rs:1061) calls `open_branch_new` and then `empty_commit`, so it puts objects; `adopt` (names.rs:1368) calls `open_branch_from` and then `w.close()` at once, so its refresh is never used; `adopt_older` (names.rs:1310) calls `open_branch_new` for a branch and then `w.pin(id)` for each object of the closure of an older commit (names.rs:1318-1335), which is a pin for each object, see R15. `rehash` opens the new store with `BranchLog::open_with` (`open.rs:153`). [VERIFIED: names.rs:1055-1075, 1286-1340, 1366-1369; open.rs:136-159]

**F7. The lean path that already exists.** `Writer::open_bare` (writer.rs:461-475) makes a lease and nothing else. `Writer::open_lean` (writer.rs:495-507) adds a `DedupMap` and a `BaseLookup` from snapshot objects that the caller gives. `map_hit` (writer.rs:990-1036) takes the pack that the map or the base names, reads the table of that pack once with no lock held (`self.store.table(pack)`, writer.rs:1012), records the result in `State::mapped` (true: table in the index; false: the pack gives no hits), adds the entries with `st.add`, and then applies the normal hit rules through `st.hit(id)`. A pack in `st.excluded` that this writer did not note gives no hit and no table read (writer.rs:1008). The doc says the same: "A hit of the map is only a pack to look at" (dedup.rs:1-12). [VERIFIED: writer.rs:461-507, 990-1036; dedup.rs:1-30]

**F8. Snapshot location tables.** `SnapshotReader::location(id)` (snapshot.rs:1223) and `place(id)` (snapshot.rs:1232) find an entry through the page index (fences), read one page, and return the pack key and length from the dictionary. `SnapFile` reads an object of at most `snapshot_whole_max` (64 MiB, store.rs:337) whole with one GET into a scratch file, and a larger one by ranges: the first read is `(len / 32).min(4 << 20)` and at least 64 KiB (snap_file.rs:`first_read`; `FIRST_READ = 64 << 10`, snapshot.rs:145). `BaseLookup::find` goes through the bases newest first and drops a base that is gone or damaged (dedup.rs:`gone_or_damaged`). Constants: `pub const LOC_ENTRY: usize = ID + 4 + 4 + 4 + 4 + 1;` (snapshot.rs:140), `pub const DICT_ENTRY: usize = ID + 8;` (snapshot.rs:142), `pub const INDEX_ENTRY: usize = ID + 8 + 4 + 4 + 16;` (snapshot.rs:123), `pub const MIN_PAGE: usize = 256;` and `pub const MAX_PAGE: usize = 16 << 20;` (snapshot.rs:125-126), `pub const PAGE_BYTES: usize = 256 << 10;` (snapshot.rs:131), `pub const TOP_AFTER: u64 = 64_000;` (snapshot.rs:133). So a location entry is 50 bytes, a dictionary entry 41, an index (fence) entry 65. [VERIFIED: snapshot.rs:119-145, 1215-1260; snap_file.rs:1-60; dedup.rs]

**F9. Roles.** Verbatim: `pub const ROLE_SNAP: u8 = 0;` (snapshot.rs:167), `pub const ROLE_LIST_INDEX: u8 = 1;` (snapshot.rs:169), `pub const ROLE_LIST_PAGE: u8 = 2;` (snapshot.rs:171). The reader finds the role by trying `[ROLE_SNAP, ROLE_LIST_INDEX, ROLE_LIST_PAGE]` against the tail hash; an unknown role fails with `bad()` (snapshot.rs:992). `store_object(store, origin, ROLE_LIST_PAGE, ...)` in pack_list.rs:281 and :336 is the helper that stores a role object. [VERIFIED: snapshot.rs:160-171, 980-1000; pack_list.rs:281, 336]

**F10. Pack-list object.** A plain commit names a paged pack-list object in `list`; a snapshot commit names its snapshot object (store-format.md:512-560). A commit lists packs, not objects: there is no id to pack map in it. `commit_on` builds it with `merge_list` (writer.rs:2246) from `Delta { added, removed }` (writer.rs:323-328). The packs that a commit adds are `fresh` = hit packs and own packs (writer.rs:1716-1727, `prepare`). [VERIFIED: writer.rs:1716-1782, 2218-2256]

**F11. Upload slots.** The check is `if full || large { let mut fl = lock(&self.flight); if fl.packs.len() >= t.seals_in_flight.max(1) { ... wait ... } ... if large { ... return self.upload(job); } }` (writer.rs:1232-1272). A large object (class chosen by `n if n >= t.large_object_min => Class::Large`, writer.rs:976-981) is sealed into `fl.packs` and uploaded by the calling thread (`return self.upload(job)`, writer.rs:1271). `flush` uses the same limit (writer.rs:1580). `Tuning::default()` has `seals_in_flight: 2,` (store.rs:329) and `large_object_min: 1 << 20,` (store.rs:331). `for_chunk_max` keeps `seals_in_flight` at 2 (store.rs:388-389). [VERIFIED: writer.rs:975-982, 1197-1275, 1579-1583; store.rs:314-343, 382-401]

**F12. Uploads run on the putting thread, so a slot count helps only with more than 2 putting threads.** A full ordinary pack is detached and uploaded by the caller (`return job.map_or(Ok(()), |j| self.upload(j))`, writer.rs:1293); a large object is sealed and uploaded by the caller (`return self.upload(job)`, writer.rs:1271). The slot check only stops a third thread from sealing while two packs are sealed and not yet durable (writer.rs:1234). So the number of uploads in flight is at most the number of threads that are inside `put` at that time, and at most `seals_in_flight`. Who puts, and from how many threads: `seed` and `import` run `--jobs N` workers, each taking one regular file as a job (`default_jobs()` is the CPU count, at most `MAX_DEFAULT_JOBS` = 8, seed.rs:141-147, 678-681); the chunking of one file is one thread (`chunk-store/src/file.rs` has no thread spawn: grep finds none); a mount puts from the FUSE request threads and one flusher thread (`spawn_flusher`, flusher.rs:78-96). For the #709 repro (one 12 GB tar file) there is one putting thread, so one upload at a time whatever the slot count is: the locked decision "a separate slot count" cannot change that run. This is a finding, not a verdict: A/B first, see 5.1 and D14. [VERIFIED: writer.rs:1230-1293 (Read 1230-1274), seed.rs:141-147; grep for `spawn` in file.rs]

**F13. GC reads all tables each round.** `Collector::packs` lists packs, then `snap_each`, then reads all leases, then reads all tables in parts of 64, and it pushes every (id, state, pack, stored) record into the `places` sorter (collect.rs:1232-1319). After step 5 (copies) the sorted file is rebuilt with the copied packs (collect.rs:518-540). `CollectOptions::default()` has `small_packs: 8,` and `max_packs: 4096,` (collect.rs:53-54). So a GC round is O(packs) GETs already, and the sorted (id, pack) file that a base build needs already exists. [VERIFIED: collect.rs:518-540, 1232-1319]

**F14. Old-binary behavior on an unknown snapshot role.** `snap_origin` calls `SnapshotReader::open`; on `Corrupt` it does `self.out.snaps_damaged += 1; Ok(None)` (collect.rs:749-760). `unnamed_snaps` then does `continue` for such a name, so the object stays (collect.rs:713-725). The v2.7.0 tag has the same lines: `git show v2.7.0:crates/storage-engine/src/collect.rs` at 740-762 and `snapshot.rs` at 992 are identical to HEAD (`git diff v2.7.0 HEAD --stat` for the two files is empty). The v2.6.0 tag has the same role list at snapshot.rs:992 and the two `snaps_damaged += 1` lines at collect.rs:753 and 757; `git diff v2.6.0 v2.7.0 --stat` for `collect.rs` shows 3 changed lines and none is in `snap_origin`, and `snapshot.rs` is unchanged. `snaps_damaged` is only counted; no code prints it (grep over `crates/`). So a v2.7.0 collector never deletes a role-3 object. [VERIFIED: collect.rs:713-762; git show v2.7.0]

**F15. Directory backend names.** `STORE_DIRS` is `pub const STORE_DIRS: [&str; 9] = ["pack", "snap", "name", "lease", "gc", "branch", "moved", "temp", "local"];` (dir.rs:15). `has_engine_spaces` requires every dir of it but `local` (dir.rs:79), and `only_engine_entries` accepts only those names (dir.rs:66-67). The fixture test has `const OPEN_DIRS: [&str; 8] = ["pack", "snap", "name", "lease", "gc", "branch", "moved", "temp"];` (store_v11_fixture.rs:44) and `const CHECKED_DIRS: [&str; 6] = ["pack", "snap", "name", "branch", "gc", "moved"];` (store_v11_fixture.rs:49). A new space directory `index/` must be optional in `has_engine_spaces`, or a v2.7.0 store (which has no `index/`) stops counting as a store. [VERIFIED: dir.rs:15, 54-80; store_v11_fixture.rs:40-49]

**F16. `Space` and keys.** Verbatim variants: `Name, Lease, Gc, Branch, Moved` (shared.rs:227-238) with `dir()` strings `"name"`, `"lease"`, `"gc"`, `"branch"`, `"moved"` (shared.rs:242-250). `pub const MAX_KEY: usize = 240;` (shared.rs:254). `pub const MAX_ROOT: usize = 16 << 20;` (storage/src/lib.rs:37), the largest value. `Values::list(space, prefix, after, limit)` (shared.rs:281) returns `(key, value length)` pairs in key order. A key may use only `a-z 0-9 _ -` and `.` not at the start (`encode`, shared.rs:292-303). [VERIFIED: shared.rs:224-312]

**F17. `Writer::place` is index-only.** `fn place(&self, id) { let st = self.state(); let found = st.index.find(id)?; Ok(found.map(|l| (st.packs[l.pack as usize], l))) }` (writer.rs:269-274). In `read_located_into`, a `None` is `return Err(from.lost(&ids[*i]))` (reader.rs:~590) and `Writer::lost` is `Error::Missing(*id)` (writer.rs:282-284). `ChunkStore::read` for a writable front calls `w.get(id)` (engine.rs: `Engine::Write(_) => self.with_writer(|w| w.get(id))`). `pin` on a miss calls `refresh()` and then returns `Missing` (writer.rs:1097-1108). `relocate` calls `refresh()` (writer.rs:276-280). [VERIFIED]

**F18. Commit and write log.** `commit_on` order: `prepare` (pin root, `flush`, own and hit packs), `delta`, `merge_list` (pack-list object), then the branch swap (writer.rs:2218-2330). The write log is the local journal; the commit "covers" the journal up to a cut; a crash before the head commit leaves the old head and the whole log, and the next mount replays it (write-log.md:212-240, 102-128). A replay runs the same puts again.

**F19. `put_node` pins every link, and a first commit can pay for it.** `ChunkStore::put_kind` parses the links of a node and calls `Writer::put_node(data, &links)` (engine.rs:526-551: "Cost over `put`: one parse of the bytes, and one lookup in the index for each link"). `put_node` calls `self.pin(id)` for each link (writer.rs:1083-1091), and `pin` is `hit || map_hit`, then a full `refresh` on a miss (writer.rs:1097-1108). A file manifest node has at most `LEAF_ENTRIES` = 4096 links and at least `NODE_MIN` = 64 before a content cut, one cut in `NODE_CUT_ONE_IN` = 512 ids (file.rs:36-42), so a re-put leaf has about 64 + 512 = 576 links on average (derived, rough) and at most 4,096. Today these pins are local hits after the full refresh. In indexed mode, a link to an object that this writer has not loaded is a lookup, and with one-entry packs each link is its own pack, so one table GET each. So the cost of the #709 open can move to the first commit that rewrites a manifest leaf of the big file: about 576 table GETs on average and at most 4,096, plus index page GETs. This is bounded by the leaf size, not by the pack count, so BOPEN-01 still holds, but it must be measured (4.4, row "First commit after open") and it is the reason for D13. Objects that this writer read or wrote are already in its index and cost nothing. [VERIFIED: engine.rs:526-551, file.rs:28-50, writer.rs:1083-1108]

**F20. `Writer::contains` is index-only (writer.rs:1174-1177) and has no production caller on a writer.** `ChunkStore::try_contains` reaches it for a write front (engine.rs:729-733). Its non-test callers are `RefMap::log` (names.rs:1419) and `verify_closure` (closure.rs:33, `#[cfg(test)]`); `log` opens its front with `open_front`, a read-only front on a held reader (names.rs:1007-1012), so it never reaches `Writer::contains`. A lazy writer needs no change there; the plan must keep it so (a test that `contains` on a lazy writer is not used for a decision). [VERIFIED: names.rs:1005-1012, 1419; closure.rs:30-34; engine.rs:726-746]

## 2. Constraints that decide the layout

**C1. The writer index is the read path, not only a dedup hint.** A writable mount reads existing data through `Writer::get` (F17). A lazy writer therefore needs, for each id that a read or a `pin` asks for, a way to find the pack that holds it. The index gives that for objects it covers. For a miss the only complete source is the full refresh. Rule for the plan: **on a read path (`place`, `pin`, `relocate`) an index miss falls back to `refresh()` once and then answers; on a put path an index miss stores a copy.** No code may treat an index miss as proof that an object is absent. Completeness of the index is a performance property only.

**C2. A hit is a hint, and the table read is the A7 proof.** For a dedup hit and for `pin`, `map_hit` reads the table of the named pack once after the lease and after `gc/state` (F7). With one-entry packs that is 1 GET for each deduped chunk of a distinct pack. A full `Loc` in the index entry would let a plain read skip that GET, but a dedup hit still needs the table read, because only a table read after the lease proves that the pack is there (storage-many-writers.md:369-399 "A lean writer", steps 1-5). The safety proof of the lean writer carries over unchanged to an index-driven hit, because the hit goes through the same `map_hit` code. A read of an object does not need the proof: reading the object itself proves the pack, and a gone pack goes to `relocate`.

**C3. Run discovery must not be a shared compare-and-swap value.** A manifest that each commit swaps is one value for all writers (against storage-many-writers.md:83-84). A LIST over the run set costs one request for each 1,000 keys, and that number grows with unmerged runs, so GC must bound it. `refresh` also lists `pack/` (F2), so the new open must not list packs either. The BOPEN-01 test must count GETs, LIST requests and value reads separately.

**C4. Old binaries and a store that gains an index later.** A header is never rewritten (store-format.md:901-902: "Write the flag line in the first header of a store that uses the feature. A header is never rewritten."), so an existing store cannot gain a flag. A v2.6.0/v2.7.0 writer adds packs and writes no delta. A v2.7.0 collector deletes packs and updates no index. A v2.7.0 collector keeps role-3 objects (F14). It does not see `Space::Index` keys at all. So an index can be incomplete or stale at any time, and nothing can detect it. This is why C1 is a rule and not an option.

**C5. An index run must not pin packs.** The collector keeps every pack named by the dictionary of a kept snapshot whole (store-format.md:258-262). A role-3 object has a dictionary that names many packs. The collector must treat a registered index object as kept itself and pin nothing. A registered object is not a commit snapshot.

**C6. Registry writes must not count as "names changed".** Step 8 of a GC round compares a digest of live names (`NamesDigest`, collect.rs:101 ff.) and dooms nothing when a name changed. Delta keys appear at each commit, so the registry must stay out of that digest, or no round would ever doom a pack.

## 3. Where the index fits

### 3.1 System diagram

```
commit (writer)                          open (mount --branch / root create)
  flush: packs durable                     lease + marker swap             (as today)
  merge_list -> pack-list object           gc/state GET                    (as today)
  delta: sort (id,pack,loc) of own         LIST d- keys, LIST m- (limit 1)
    packs -> 1 run object in snap/         no manifest -> full refresh     (as today)
    + 1 create-once key index/d-...        manifest    -> GET it; indexed mode;
  swap branch record                                     no table read at open
        |                                              |
        v                                              v
  Space::Index: d- keys, m- manifest  <--  put / get / pin miss in the writer index:
        ^                                   deltas, then the shard base (+ local filter)
        |                                   hit: named pack -> table read once (A7)
        |                                   miss on put  -> store the chunk
  GC round (step 3 sorted file)             miss on read -> full refresh, then answer
   -> shard + filter objects from the file
   -> m- manifest last
   -> delete merged d- keys and old rounds
```

### 3.2 Object key naming, shard key, delta run (proposal)

- **Data object.** A snapshot-form object in `snap/<h2>/<hex>` with a new role byte (D1). Its key is the store hash of all its bytes, as today (store-format.md:545-547, 411). No change to `SharedPacks`.
- **Registry.** A new value space `Space::Index` (directory `index/` on a directory store, `PREFIX/index/` on S3, through `Space::dir()`). Two kinds of entries, both create-once (`Values::swap(space, key, None, ...)` is atomic and durable on Ok; two writers never write one key, because the object key holds the origin, writer id and number):
  - a **delta key** for each commit, `d-<snap hex 66>-<len:016x>`: the key text names the delta object, so a LIST gives it with no GET;
  - a **round manifest** for each GC build, `m-<inverse round:016x>`, written last by the one collector after all shard and filter objects are durable. Its value lists the shard objects of the round: `bits`, and for each shard the object name (key 33 B + length 8 B) of the run and of its filter, so 82 B for each shard. Sizes (derived): 1.3 KB at 16 shards, 21 KB at 256, 168 KB at 2,048, all below `MAX_ROOT` (16 MiB). The inverse round makes the newest manifest sort first, so `Values::list(space, "m-", None, 1)` returns it. The manifest is not a value that writers swap: it is written once by the collector and read by everybody, so it does not break the rule of storage-many-writers.md:83-84.
  - Key length is at most 100 characters, below `MAX_KEY` = 240 (F16).
- **Shard key.** Shard = the leading `bits` bits of the first digest byte(s) after the tag byte of the object id. Ids are hashes, so no extra hashing is needed. Phase 62 sharded by the first 8 digest bytes (chunk-store.md:633-634); a prefix of the id keeps `sorted` order equal to shard order, which lets the base build write one shard at a time. `bits` is a per-build parameter in the key, so a rebuild can change the shard count (D4).
- **Delta run per commit.** One unsharded object that holds the entries of the packs that this writer sealed since its last commit, sorted by id. The writer pushes one record for each entry of an uploaded pack into a bounded external sorter at the point where the upload ends (writer.rs:1551-1553, next to `st.add(name, &job.entries)`), and at commit it finishes the sort into the builder. RAM is the sorter buffer, not the entry count. Cost: 1 `snap_write` and 1 `Values::swap` for each commit that has new packs. Per-shard deltas would be up to S PUT requests for each commit; Phase 62 shows 237 objects at S = 64 and 1,086 at S = 256 for 10M ids (chunk-store.md:766-769).
- **Order at commit.** Packs durable, pack-list object, delta object, delta key, branch swap. The delta is written before the swap, but a failed delta write must not fail the commit: count it and go on. The index is advisory, so the order is not a safety matter (3.5).

### 3.3 Reader side: how a writer finds and uses the runs

1. At open: `Values::list(Space::Index, "m-", None, 1)` (1 LIST request) for the newest round manifest. With none, the store has no usable index: run `refresh()` as today (F2) and write no delta. This is the whole read path for v2.6.0/v2.7.0 stores (BOPEN-02).
2. With a manifest, the writer is in indexed mode: 1 GET of the manifest value, 1 LIST of `d-` (the deltas, bounded by the cap of D7), no `packs.each`, no table read at open. Open cost is 2 LIST requests and 1 value GET, whatever N and P are. A base shard run and its filter are opened on first use of the shard: 1 GET for the roots and 1 GET for the filter (whole object, kept in a local scratch file).
3. `put`: local `hit` first; then the index (deltas newest first, then the base shard of the id). A filter says "no" locally. On "maybe" the page is read (1 ranged GET) and the entry gives a pack name. The pack goes through the `map_hit` steps (table read once, `mapped` cache, hit rules). A miss stores the chunk.
4. `place` (reads): local index, then the same resolution, then `refresh()` once if still unknown (C1).
5. `pin` on a miss: the same resolution, then `refresh()` (as today), then `Missing`.
6. `relocate(gone)`: first the `moved/` records of the gone packs (the way `Reader::relocate` does, reader.rs:520-526), read the tables of the packs they name, add them; if no record answers, re-LIST the registry, drop caches and `mapped`, resolve again; the full refresh is the last step. This removes the O(packs) path from the normal GC-moved case.
7. A run object that is gone or damaged is dropped and counted, as `BaseLookup` does (`gone_or_damaged`, dedup.rs), and the registry is listed again once.

### 3.4 GC: build, merge, delete

- **Where.** In the round that already has the sorted places file, and in both exits of `run`. `Collector::run` returns early when nothing is condemned and no snapshot object is unnamed (collect.rs:513-515: `if condemned.is_empty() && snaps.is_empty() { return Ok(()); }`). The first GC on a clean store, which is the D8 path of the #709 user, takes that exit, so the index step must run before it: with no condemned pack, all listed good packs stay and `sorted` is the input as it is. On the other exit, after the copies (step 5, collect.rs:518-540) and the doom swap (step 10), the base is written from `sorted` without the packs of the `doomed` list and with the copied packs. Because shards are id prefixes and `sorted` is in id order, the build writes one shard object at a time (RAM: one builder). Cost: no extra GET; bytes written = entries x 50 B (layout A/B, section 4) plus filters.
- **Order that makes the merge complete (derived from A4/A6).** List the registry first, then list packs and read tables (already step 3), build the shard and filter objects, create the round manifest last, then delete the deltas that were listed at the start and the older rounds (manifest key, shard objects, filter objects). A delta that was listed before the pack list names packs that were written before the pack list, so their entries are in `sorted`. A delta that came later is not deleted.
- **When.** Rebuild only when the registry has no base, or the deltas hold at least a fraction of the base bytes, or the delta count is above a cap (D7). The bytes written for each rebuild are about the whole base, so the amortized write amplification is 1 + 1/f for a threshold of f x base bytes (derived): 9 at f = 1/8, 5 at 1/4, 3 at 1/2. Phase 62 measured 11.06 (S = 1) and 11.51 (S = 64) for its halving merge rule at 100M ids: 61,937,553,408 and 64,522,166,400 bytes written for 5,601,660,928 and 5,607,041,920 bytes of runs (chunk-store.md:732-733, 770-771). [derived from those rows]
- **Registry and snaps in the round.** Read the registry with the other names after `snap_each` and the leases (A4/A5/B8 order), and again in step 8. A role-3 object that a registry key names is kept and pins nothing (C5). An object that no key names and whose origin is below the floor of a live writer's lease is condemned and doomed like an unnamed snapshot object (`unnamed_snaps`, collect.rs:713). The registry stays out of `NamesDigest` (C6).
- **Deleting old runs.** No condemn/doom pair is needed, because a reader that loses a run treats it as a miss (3.3 item 7) and a run never comes back under the same key (the key is the hash of bytes that hold a unique origin). A stale collector can only delete objects that it already found obsolete.
- **First build for an old store (BOPEN-02, D8).** The first GC with the new build writes the first base. The GC already holds everything it needs. A store with no GC run yet keeps the full read, which is cheap at small size. No new command, and no build at commit (an O(store) build at a commit is what the owner rejected). The #709 user runs `slicefs gc` once. A round is refused while a reader holds the store lock (`refuse_beside_readers`, M27: slicefs/src/gc.rs:142; store-format.md:986-989), so a store that always has a read-only mount of a store that this release can only read never gets its first index from the CLI or the mount thread; a writable mount is not such a reader.

### 3.5 Crash safety, lease and GC rules, write log

- **Index data is advisory.** A crash between the pack write and the delta write loses entries, not safety: the packs are whole and the commit never named the delta. An orphan delta names durable packs; a hit in such a pack gets the normal rules (the writer notes the pack, GC waits for its lease; A21).
- **Floor rule.** A run object is written by `store_object` with an origin (writer, number) from the writer's counter, as pack-list objects are, so the origin floor keeps an object that its writer has written and not yet registered (store-format.md:550-553).
- **A7 order** stays: lease, `gc/state`, table of a hit pack (C2). The lazy path reads `gc/state` at open as `refresh` does (writer.rs:865) and notes `excluded` packs.
- **A condemned pack named by the index** gives no hit unless noted (CONTEXT discretion; `map_hit` already does this, writer.rs:1008).
- **Write log replay.** A replay runs the puts again after a crash. With the full refresh a new writer finds the durable packs of the crashed writer and dedups against them. With the index it finds them only if their delta was registered. After a crash before a commit, the replay can store copies of up to one commit interval of data (30 s by default, write-log.md:236-238). This costs space and bandwidth, never correctness; GC drops the copies later. Option: write the delta at each `flush` instead of at commit (more small objects) - D11.
- **Lease loss.** A writer with a lost lease writes no delta (every later write is an error, chunk-store.md:489-490).

### 3.6 Rehash and the index

- The source of `rehash` is opened by `open_read_only`, which builds a `ChunkStore` with `read_only: true`; that calls `Reader::open_all` (engine.rs:309), a full read of all tables that never looks at the index (engine.rs:309, open.rs:518-531). `scrub` uses the same front. So rehash and `--dry-run` work for a store with no index, a complete index, a stale index, or a damaged role-3 object.
- `--dry-run` writes nothing (store-format.md:1010-1012; chunk-store.md:406-422). The new `index/` directory and the registry must not be created by a read-only open. The existing rule is "a command that only reads makes no file in that store" (store-format.md:20-23). A test must compare the store tree before and after `--dry-run`.
- The copy target is opened by `open_copy_target` (open.rs:136-159) with `BranchLog::open_with`, and by `open_copy_front` (open.rs:339-345) with `ChunkStore::new` and so `Writer::open`, which keeps the full refresh. The new store has no base, so it runs in full mode and builds no index until its first GC. The source index is not copied (rehash is a logical copy; the ids may change).
- Recovery of a pending write log on the source before the copy (memory "Rehash always works") opens a branch writer on the source. It may now run in indexed mode and write a delta, which is allowed: that open already writes the recovery commit.
- Test matrix for the plan: each store state of the memory note (empty, tags only, pins only, branches of other hosts, mixed refs, temp branches, names in grace) x index state (none, complete, partial, one damaged object).

### 3.7 Old binaries on an indexed store (table)

| Actor | What it does with `index/` keys and role-3 objects | Result |
|---|---|---|
| v2.6.0/v2.7.0 reader or writer | Does not read `Space::Index`; adds packs with no delta | Index incomplete; new binaries fall back (C1) |
| v2.6.0/v2.7.0 collector | Lists `snap/`; role 3 fails `SnapshotReader::open` with `Corrupt`; counts `snaps_damaged`; keeps the object (F14) | Runs stay; keys stay; no wrong delete |
| v2.6.0/v2.7.0 collector, pack delete | Updates no index | Entries name deleted packs; a table read gives NotFound, no hit |
| v2.6.0/v2.7.0 `store create` on a dir with `index/` | `only_engine_entries` would treat `index` as foreign (dir.rs:54-71, read; not run) | Inferred, not run: a re-create of an existing store is affected (A11); the new build must list `index` in its own `STORE_DIRS`; old builds are not changeable |

Open point for the owner (D2): an old `store create` of an existing store with an `index/` folder would answer "not a store" instead of "exists". This needs the owner to accept or to place the registry elsewhere (for example under `name/` with a reserved prefix, which has other problems, see section 7 R9).

## 4. Candidate layouts for the owner

All three share: advisory data (C1, C2); runs in `snap/`; deltas as in 3.2; GC build as in 3.4; hits as in 3.3. They differ in the run form, the filter, and what a miss costs. Sizes are derived: N = number of indexed objects.

### 4.1 Inputs (verified)

- **P1.** A Phase 62 entry is 54 bytes: a 33-byte id and 21 bytes of place (chunk-store.md:519-520). The 21 bytes hold a local pack number of 8 bytes and 13 bytes of offset, stored length, raw length and kind (`Loc`, pack.rs:82-92). A store entry must name the pack by key and length, so: **inline** = 33 + 41 + 13 = 87 B; **with a per-run dictionary** = 33 + 4 + 13 = 50 B plus 41 B for each distinct pack in the run (the snapshot form, F8). For a store of one-entry packs (the #709 case) the dictionary saves nothing: 50 + 41 = 91 B against 87 B.
- **P2.** Filter in the Phase 62 layout: `const BITS: u64 = 10;` and `const PROBES: u64 = 7;` (index.rs:44-45), parts of 4 KiB, fence pages of 4 KiB, blocks of 64 entries, `const BLOCK: usize = 64;` (index.rs:33). False-positive rate of 10 bits and 7 probes, from the standard formula (1 - e^(-7/10))^7: 0.82% (derived; the code does not state it).
- **P3.** Phase 62 numbers and the caveats that go with them:
  - Batches are cold; nothing is kept between batches; inside a batch only the last page of each kind is kept (benchmarks/index-bench/src/store.rs:8-11).
  - A "model ms" is local time + requests x added latency, counted one after the other: a serial upper bound (chunk-store.md:647-649).
  - "shard 0 before merge" hits come only from the oldest half of the ids and are a worst case (chunk-store.md:759-762; 62-REVIEW.md WR-03).
  - The 100M rows use the counting `dir` backend and modeled latency; the S3 emulator rows are at 10M only (62-VERIFICATION.md advisory 3).
  - The capped-RAM cases have no shard or store rows (chunk-store.md:618-623, 936).
  - The macOS rows come from another bench commit for IDX-01 (62-VERIFICATION.md advisory 1).
  - `resident` columns show the page cache of the whole run, not one layout (62-REVIEW.md WR-01); "reads/hit" differs between `current` and `mapped` (WR-02). Neither column is used below.

### 4.2 What Phase 62 measured about GETs for a cold lookup (rows)

Per 1,000 sorted ids of one batch, cold, as store objects (chunk-store.md rows):

| Row (system, ids, S, scope) | Hit GETs / 1,000 | Miss GETs / 1,000 | Source lines |
|---|---|---|---|
| linux 10M, S = 1, all | 2,907 | 1,368 | 779-780 |
| linux 10M, S = 1, shard 0 after merge | 2,534 | 869 | 785-786 |
| linux 10M, S = 64, all | 3,100 | 3,339 | 795-796 |
| linux 10M, S = 64, shard 0 after merge | 824 | 839 | 801-802 |
| linux 10M, S = 256, shard 0 after merge | 492 | 480 | 809-810 |
| linux 100M, S = 1, shard 0 after merge | 3,056 | 1,012 | 817-818 |
| linux 100M, S = 64, all | 9,408 | 10,452 | 819-820 |
| linux 100M, S = 64, shard 0 after merge | 1,196 | 1,180 | 825-826 |

Batch size changes the cost a lot. At 10M, S = 1, 100,000 hit ids cost 79,348 GETs (0.79 per id) and 100,000 miss ids cost 6,583 GETs (0.066 per id) (lines 781-782). At 100M, S = 64, 100,000 ids cost 315,743 GETs for hits and 361,226 for misses (lines 821-822). The model time of 1,000 cold hits at S = 1, 10M, +40 ms is 116,323.8 ms (line 779). One merge of one shard at 100M, S = 64: 8 GETs, 87,627,264 bytes in, 8 put requests, 87,561,728 bytes out, 831.3 ms local (line 867); at S = 1, 9 GETs, 5,601,660,928 bytes in, 336 put requests, 76,631.3 ms (line 866). Local lookup once the files are local (`current` layout, 16 MiB page cache): hit 32,475.3 ns and miss 22,374.2 ns at 100M with free RAM; 79,572.2 ns and 42,708.1 ns under a 114 MiB cap (lines 692, 695). RAM of the current layout: 1.775 heap B/id at 10M and 0.196 at 100M (lines 686, 692).

**What this says.** Findings L1 to L4 (numbered for the checkpoint):

- **L1.** A cold per-id lookup of 1.4 to 10 GETs (rows above) is too slow for a put that waits on it at +40 ms (model: 116 s for 1,000 hits at S = 1, 10M).
- **L2.** Larger batches cut the GETs for each id by a factor of 4 (hits) to 20 (misses) at S = 1, 10M. The engine put path is one object at a time; a batch needs a new deferred-dedup path (R2).
- **L3.** Merging shard 0 to one run cuts the GETs for 1,000 hit ids from 1,172 to 824 (S = 64, 10M; lines 799, 801) and from 4,209 to 1,196 (S = 64, 100M; lines 823, 825), and for 1,000 miss ids from 1,170 to 839 and from 4,168 to 1,180 (lines 800, 802, 824, 826). The "before" rows are a worst case (P3), so the gain is smaller for a uniform set. The bytes written by one merge scale with 1/S (87.6 MB at S = 64 against 5.6 GB at S = 1, 100M).
- **L4.** No Phase 62 row measures a lookup with a filter kept on the local disk, a page of 16 KiB, or a delta run. Those numbers in 4.3 are derived, not measured.

### 4.3 The three candidates

**Layout A: snapshot-form shards, no filter.**

| Item | Value |
|---|---|
| Object | Snapshot form, role 3 (D1). Node part empty. Location part: 50-byte entries (id, pack index u32, offset, stored, raw, kind). Dictionary part: 41-byte entries (F8). Page 16 KiB (327 entries; D9). |
| Base | `S = 2^bits` shard objects, target 32 MiB each, so `bits` grows with N (D4). Named in the round manifest (D2). |
| Delta | One unsharded object per commit, same form. |
| Filter | None. |
| Cold hit | roots GET once per shard run (first read = len/32, at least 64 KiB, at most 4 MiB, F8) + 1 page GET (+ 1 dictionary page GET until cached) + the table GET of the pack (C2) |
| Cold miss | 1 page GET (the page is read to learn that the id is absent) |
| Code reuse | `SnapshotBuilder::add_location`, `SnapshotReader::place/location`, `SnapFile`, page cache, `store_object` |
| Weakness | A miss costs a GET. On the default 4/8/32 profile (about 131,072 chunks for each GiB of new data, derived: 2^30 / 8,192) that is about 131,072 GETs for each GiB of new data. |

**Layout B: layout A plus one filter object for each base shard.** Recommended.

| Item | Value |
|---|---|
| Filter object | Bloom pages of 4 KiB with 10 bits and 7 probes for each id (P2), each page ends with a 16-byte hash, plus a tail with the origin and counts. Stored with `snap_write`, named in the round manifest next to its shard. Fetched whole (1 GET, 0.5 to 0.8 MB at 100M/1B) at the first lookup of its shard, and kept in a scratch file on the local disk behind a bounded RAM page cache. |
| Delta filter | None: a delta is small and is fetched whole (1 GET) and kept locally at first use. |
| Cold hit | as A, plus 1 filter GET once per shard |
| Cold miss | 0 GETs; 0.0082 GETs expected from false positives (P2) |
| Local disk | The sum of the filters: 1.25 B/id (derived: 10 bits) |
| Weakness | Filters of all shards on the local disk: 125 MB at 100M and 1.25 GB at 1B ids. The bound on RAM holds (page cache), the bound on disk is a `Tuning` value. |

**Layout C: the Phase 62 run layout as store objects.**

| Item | Value |
|---|---|
| Object | A new object form: blocks of 64 entries, 4 KiB filter parts and 4 KiB fence pages in the object (index.rs:30-47, "A run in a file has three regions"), plus a tail with counts and origin (the Phase 62 form is not self-describing: its offsets come from the maximum entry count, index.rs:11-14). Entry 87 B inline or 50 B with a dictionary (P1). |
| Base | S shard objects, several runs for each shard under the Phase 62 merge rule (mean 8.391 runs for each shard at 100M, S = 64, line 733). |
| Cold hit/miss | The rows in 4.2 (Phase 62 measured). |
| Weakness | Per-id GETs of 1.4 to 10 at batch 1,000 (4.2). Many small objects (537 at 100M, S = 64, line 771). A new reader and a new builder. |

### 4.4 Sizes and costs at four scales (derived)

N = 5,037 is the #709 store (one-entry packs, so one pack for each entry). The other three use the default profile (about 4,096 entries for each ordinary pack; the dictionary is then 0.01 B for each entry and is left out). 1B is an extrapolation.

| N | A/B entries at 50 B | Inline at 87 B | Pages of 16 KiB | Roots at 65 B a page | Shards S (32 MiB target) | Bytes for each shard | Filter (B) at 1.25 B/id | Filter for each shard |
|---|---|---|---|---|---|---|---|---|
| 5,037 (#709) | 252 KB (+ 207 KB dictionary = 458 KB) | 438 KB | 16 | 1.04 KB | 1 | 458 KB | 6.3 KB | 6.3 KB |
| 10M | 500 MB | 870 MB | 30,582 | 1.99 MB | 16 | 31.2 MB | 12.5 MB | 781 KB |
| 100M | 5.0 GB | 8.7 GB | 305,811 | 19.9 MB | 256 | 19.5 MB | 125 MB | 488 KB |
| 1B (extrapolation) | 50 GB | 87 GB | 3,058,104 | 199 MB | 2,048 | 24.4 MB | 1.25 GB | 610 KB |

The four costs, kept apart (S as in the table; D = delta objects not merged):

| Cost | Today | A | B (recommended) | C (as measured) |
|---|---|---|---|---|
| **Open (BOPEN-01)** | `ceil(P/1000)` LIST + `gc/state` + P to 2P GETs | 2 LIST requests + 1 manifest GET (D2); 0 run GETs | same as A | with the same manifest: 2 LIST + 1 GET; the manifest lists about 8.4 x S objects (82 B each) |
| **First lookup in a shard** | - | 1 GET (roots) | 2 GETs (roots, filter) | rows 4.2 |
| **Hit, cold** | table GET per pack (in the open) | 1 page GET (+ dictionary page until cached) + 1 table GET per distinct pack | same as A | 2.9 to 9.4 GETs for each id in the "all" rows, 0.5 to 3.1 after a shard merge (4.2), + 1 table GET per pack |
| **Miss, cold** | - | 1 page GET | 0 GETs (0.0082 expected) | 1.4 to 10.5 GETs for each id in the "all" rows, 0.5 to 1.2 after a shard merge (4.2) |
| **Commit** | pack-list object + swap | + 1 `snap_write` + 1 key | same as A | + 1 object + 1 key (unsharded); up to S objects if sharded like Phase 62 |
| **GC rebuild** | - | write N x 50 B in S objects (100M: 5.0 GB, about 256 objects of 19.5 MB; a put above 16 MiB is 2 requests + 1 for each 16 MiB part, chunk-store.md:645-646) | A + filters (100M: +125 MB in 256 objects) | Phase 62: 11.06 to 11.51 bytes written for each byte kept, 857 put requests at 100M, S = 64 |
| **First commit after open (F19)** | 0 (pins are local hits) | about 576 table GETs on average and at most 4,096 for each re-put manifest leaf of a one-entry-pack file, + up to the same number of page GETs | same as A (a pin of an unloaded link is a hit lookup) | not measured |
| **#709 case** | 5,157 GETs | 1 LIST + 1 GET (458 KB, one object under `snapshot_whole_max`) | same, + 1 GET for a 6.3 KB filter | not measured |

For N = 5,037 the whole index is one object of 458 KB under `snapshot_whole_max` (64 MiB, store.rs:337), so it is read with one GET into a scratch file and every later lookup is local.

### 4.5 Decisions for the owner (D1-D14) and what is one-way

| # | Decision | Recommendation | Alternatives | One-way? |
|---|---|---|---|---|
| D1 | Object home and form | `snap/<h2>/<hex>`, snapshot form, new role byte 3 for a run; the filter has its own role 4 | Role 0 (an ordinary snapshot object): an old collector can read its origin, so it would delete a run that no commit names once its writer is gone (F14 protects only unknown roles); new `index/` prefix with new `SharedPacks` methods | Yes (role byte and bytes) |
| D2 | Run discovery and key order | New `Space::Index`: delta keys `d-<snap hex>-<len>` (one per commit, LIST) and one immutable manifest value per GC round `m-<inverse round>` (written last by the collector, newest sorts first, 1 LIST with limit 1 + 1 GET at open). All names in the key (`b-`, `f-`, `d-` only), listed by kind: 2S keys at open, 4,096 keys (5 LIST pages) at 1B, growing with the store: rejected for the open | One manifest value that each commit swaps (shared compare-and-swap); keys under `name/` (collected as tags, R9) | Yes (key order, space name, manifest bytes) |
| D3 | Entry content | Full `Loc` with a per-run dictionary: 50 B + 41 B per pack (a plain read can skip the table GET; a hit cannot, C2) | Pack name only: 37 B + dictionary; inline 87 B | Yes |
| D4 | Shards | `bits` is a per-build parameter in the key, chosen by GC so a shard is about 32 MiB: 1 / 16 / 256 / 2,048 shards at 5K / 10M / 100M / 1B | Fixed 64 or 256 | Key syntax yes; policy no |
| D5 | Filter | Separate per-shard filter object, 10 bits and 7 probes as Phase 62, cached on the local disk | None (layout A: fails the default profile); in-object (layout C) | Yes (filter hash and probes) |
| D6 | Delta | One unsharded object per commit plus one key | Per-shard deltas | Yes (key kind) |
| D7 | Merge | GC rebuild from the sorted places file when deltas reach 1/8 of the base bytes or 64 objects (the 1/8 and 64 are [ASSUMED]; amortized write amplification 9) | Phase 62 halving rule by writers (amplification 11); rebuild one shard only. A delta holds ids of all shards, so each shard gets entries from every delta and a one-shard policy rewrites all shards anyway, S times the cost of one shard (100M, S = 64: 8 GETs, 87.6 MB in and out, 831.3 ms for one shard, chunk-store.md:867, so about 5.6 GB for 64); it helps only with per-shard deltas, which cost up to S PUTs for each commit | No |
| D8 | Old store gets an index | The first GC of the new build | A command; the first commit | No |
| D9 | Page size | 16 KiB (327 entries); roots stay in the first read | 256 KiB default (5,242 entries) | No, a header field per object |
| D10 | Put path | Per-put lookup now; batching later | A deferred dedup batch now (new path) | No |
| D11 | Delta timing | At commit | At each `flush` | No |
| D12 | Index writes on or off by default | On when a manifest exists; `Tuning` switch to turn off (also the seam that makes an "old writer" in tests) | Off by default | No |
| D13 | Pins of links at a commit (F19) | Pin as today; measure the first commit after open on a big one-entry-pack file | Skip the table read for a link whose pack is in the pack list of the head (A20: "The head that a commit replaces needs none", storage-many-writers.md:511). This changes what `hit` notes in `hits` and so `prepare`/`delta` (writer.rs:1716-1782); needs its own proof | No |
| D14 | BOPEN-05 mechanism (F12) | Plan 57-02 measures first: reproduce the 2x with one file and with several, count the putting threads, then pick | A separate slot count (the locked CONTEXT choice; helps only with 3 or more putting threads); a background upload of sealed packs, so a put returns after sealing and the slot count bounds the uploads in flight (the `Sealed.busy` and `claim` machinery in writer.rs:147-152, 1331-1345 already tracks them; a thread or pool is new) | No |

The checkpoint also needs the owner's answer to the D2 note in 3.7 (an old `store create` of an existing store with an `index/` folder).

## 5. The other phase items

### 5.1 Upload slots (BOPEN-05)

- **First step is a measurement (F12, D14).** Reproduce the 2x with one file and with several files, count the putting threads, and only then choose between a slot count and a background upload. If one thread puts, the slot count cannot meet BOPEN-05 and the plan must send the choice to the owner (D14).
- **Field (the locked choice).** Add a `Tuning` field for the count of large one-entry packs in flight (name is a proposal: `large_seals_in_flight`). The check in `store_in` (writer.rs:1234) then counts packs by class: a sealed pack needs a `large` flag in `Sealed` (writer.rs:147) and the count of `fl.packs` with the flag is compared with the new field; ordinary and small packs keep `seals_in_flight`. `flush` (writer.rs:1580) keeps counting the ordinary packs against `seals_in_flight`. The default comes from an interleaved A/B run (CONTEXT).
- **RAM bound for a slot.** A large slot holds one pack buffer of `stored.len() + ENTRY + TAIL` bytes (writer.rs:1257: `Vec::with_capacity(stored.len() + ENTRY + TAIL)`), at most `max_object + 102` bytes: `max_object` is at most 16 MiB (`Tuning::MAX_OBJECT_LIMIT`, store.rs:377), `ENTRY` is 46 and `TAIL` is 56. Formula for the new bound: `(1 + seals_in_flight) x pack_bytes + large_seals_in_flight x (max_object + 102)` plus the caller's own copy of each large object. With the profile 256/1024/4096 (`max_object` 4 MiB) a count of 8 is 32 MiB; with 16 MiB chunks it is 128 MiB.
- **Tests that pin the bound** (they must be rechecked with the new field and updated where the new term applies):
  - `crates/storage-engine/tests/big_objects.rs:204` (`assert_eq!(big.seals_in_flight, 2);`) and `:330` (`let (seals, pack) = (s.t.seals_in_flight, s.t.pack_bytes);`), with the bound `let most = ((1 + seals) * pack + pack) as u64;` and `peak < 512 << 20` at lines 368-377.
  - `crates/chunk-store/tests/front_bounded_memory.rs:110` and `:121`: `let seals = storage_engine::Tuning::default().seals_in_flight as u64;`.
  - `crates/slicefs-cli/tests/s3_front_tests.rs:442` and `:455`, and the 512 MiB test `sha256_16mib_chunks_on_s3_stay_below_512mib` (s3_front_tests.rs:~462; ignored, needs an S3 emulator).
- **Time-free test.** `Writer::slot_waits()` (writer.rs:944) counts the turns in which a put waited. A gated `SharedPacks` (the `Gate` in snapshot_publish.rs:417 is the pattern) lets a test hold N large uploads and show that all N are in flight at once and that a (N+1)-th waits, with no sleep and on a `ManualClock`.
- **A/B.** Interleaved A/B of first commit with 256/1024/4096 against ordinary packs, on a backend with an added delay per request. Phase 62's model adds latency by arithmetic only (store.rs:19-21), so the A/B needs a bench wrapper that really delays each request, and both a one-file and a multi-file writer (F12). `scripts/storage-s3/emulator.sh` starts the S3 emulators (versitygw, rustfs) for it. Do not use 16 MiB chunks (memory). `scripts/chunk-profiles/bench.sh` is the existing profile bench.

### 5.2 `--chunk-profile` text (BOPEN-04)

- **The rule.** The class is chosen for each chunk by its raw size: `n if n >= t.large_object_min => Class::Large` with `large_object_min: 1 << 20` (writer.rs:976-981, store.rs:331). So the sentence is: "a chunk of 1 MiB or more is stored as one object of its own" - it is per chunk, not per profile. A profile whose minimum chunk is 1 MiB or more gives one object for each chunk (all chunks are at least 1 MiB), and a profile with a maximum of 1 MiB or more can give some of them. Check against chunk-store.md:456-466 and store-format.md:368-385.
- **Clap sites** (`crates/slicefs-cli/src/cli.rs`): mount `chunk_profile` at line 251 (the help block is lines 247-250), rehash at 499 (block at 497-498), store create at 801 (block at 799-800). `seed` has no store settings (docs/user/README.md:65), so it has no site.
- **Docs.** `docs/user/README.md:36` (the `--chunk-profile MIN/AVG/MAX` bullet of store create) and `docs/user/limits.md:130` (the chunk-size row). `docs/user/config.md:101` mentions the flag only as fixed for the life of a store.
- **Process.** `af:plain` for each changed page, `python3 -I scripts/docs-check.py pages PAGE...` and `summary` (it needs a row in the af:plain table for each changed page). Phase 59 later compares `docs/user/commands.md` with `--help`; this phase's help text is an input of that check (ROADMAP line 272).

### 5.3 The GET-count test (BOPEN-01) and a store with about 100 and about 5,000 packs

- A store with one pack for each object is cheap to make on `MemShared`: set `large_object_min` low (it must not be below `small_object_max`, `check_tuning` writer.rs:1064-1069) and put distinct 2 KiB blobs; 5,000 puts and no real wait. Build the store with the index (a registered base, made by `collect`) and without it.
- Count at the backend: `SharedPacks::read`, `snap_read`, `snap_copy` (the default loops `snap_read`, so a wrapper must override it to count 1, shared.rs), `Values::get`; and as LIST: `each`, `snap_each`, `Values::list`. Assert, on a branch open and on `root create`: with the index, the GETs and LISTs for 100 packs equal those for 5,000 packs; without the index (full read), the GETs grow with the packs (the characterization half).
- A slicefs-level version: `Backend::connect` returns `Parts { packs, values, scratch }`; a user backend can wrap them (the `Counting` backend of `crates/slicefs/tests/library_commit.rs:50-66` counts connects and shows the pattern). It reaches `root create` (`RefMap::create_branch`) and `BranchLog::open_with` through `App::open_store` (opener.rs:37-65) with a `VirtualClock` (library_commit.rs:9, `storage_engine::conformance::VirtualClock`).
- BOPEN-03: write the same chunk twice, the second time through a lazy branch writer, and count objects: `st.hit` plus `map_hit` must find the chunk in the old pack with 0 table reads at open and 1 table read at the first hit (the assertion `c.tables() == 1` of `dedup.rs:210` is the pattern).

### 5.4 `refresh` uses the index when one is present

- `Writer::open`, `open_marked`, `relocate` and `pin` are the four callers (F5). In indexed mode: `open_marked` runs no `refresh`; `relocate` and `pin` use 3.3 items 5-6; the full refresh stays as the last step and as the only path of a store with no base.
- `Writer::open` (tag writer) keeps the full refresh: `create_bytes` (header.rs:1200), `ChunkStore::new` (engine.rs:315, used by `open_copy_front` and a writable front) and tests rely on it, and BOPEN is about branches. The CONTEXT item "periodic refresh" has no periodic caller to change (F5); report this in the plan.
- A lazy first-use refresh (not an index) would help `adopt` (F6: `open_branch_from` then `close`), but it does not help `make_branch` (it puts) or a mount (it reads). It is outside the five requirements; leave it out (scope).

## 6. Test seams

| Seam | Where | Use |
|---|---|---|
| Counting backend | `Counting` wrappers in `tests/dedup.rs:40-85`, `tests/read_batch.rs:42-100`, `tests/snapshot_publish.rs:41`, `tests/collect_snapshots.rs:182`. Each is hand-written for one file. | Add one shared `CountingStore` to `storage_engine::conformance` (feature `conformance`, `lib.rs:37`) that counts GETs, LISTs and value reads, and overrides `snap_copy` |
| Virtual time | `ManualClock` (`manual_clock.rs`, `lib.rs:60`) and `conformance::VirtualClock`; `store.clock = clock` as in `tests/dedup.rs:93-98` | No real sleep anywhere in the new tests. A test that waits on a slot or the collector grace time moves the clock |
| Fault and model tests | `conformance::sim` (`Host`, `Fate`), `conformance/model.rs` (`check_end` compares `snap_each` with the names that live commits hold, model.rs:515-530), `tests/each_step.rs`, `tests/model.rs` | `check_end` must exempt registered role-3 objects, and the model needs a run that writes deltas and a GC that rebuilds. Faults at each call then cover the new requests |
| Fixture | `crates/slicefs/tests/store_v11_fixture.rs` (read-only checks; `OPEN_DIRS` at :44, `CHECKED_DIRS` at :49), `scripts/docker-linux-test/fixture-v11.sh`. The fixture is the v2.6.0 store and is never made again (store-format.md:1703-1705). | BOPEN-02: a new test copies the fixture, runs `collect` (first base), opens a branch lazily, puts, commits and reads back; and one that writes through the full-read path. `index/` must not be in `CHECKED_DIRS` |
| Old writer | A `Tuning` switch (D12) that stops delta writes | Simulates a v2.7.0 writer on an indexed store: index incomplete, reads fall back, dedup misses, no wrong bytes |
| Slicefs-level counting | `Backend::connect` wrapper (library_commit.rs:50-66) | `root create` and `mount --branch` through the real flows |
| Coverage | `scripts/safety/coverage-floor.txt` line 2 is `95.00` (line 1 is the comment "Coverage goal (2026-12-01): 95.00, the owner's goal for the Linux tests-only workspace number."). The job `coverage` in `.github/workflows/safety.yml:163-175` runs `scripts/safety/coverage.sh` and gates the tests-only workspace line coverage on that floor. Safety gates are a release gate, not a PR gate (memory "Verify threading safety"). | New code in `crates/*/src` needs tests in the tests-only run. Run `scripts/safety/coverage.sh` before the phase PR, not only at release |

## 7. Risks and a suggested plan split

### 7.1 Risks

- **R1. Reads depend on the index (C1).** A lazy writer can fail a read if the fallback is missing. Mitigation: one code path `resolve(id)` used by `place`, `pin` and `relocate`, ending in `refresh()`; a test that reads every object of a store through a writer whose index is empty, partial and damaged.
- **R2. Per-put lookups cost GETs (L1, L2).** Layout A costs a GET for each new chunk. Layout B costs a GET for each distinct pack that a hit touches, and nothing for a miss. A write of old data that is scattered over many packs costs a GET for each pack. The put path is synchronous for one object (writer.rs:957-984), so batching is a new path (D10). Mitigation: choose B; measure on the A/B run with a scattered duplicate workload.
- **R3. Mixed-version fleets (C4).** Old writers leave holes in the index. Mitigation: GC rebuild repairs; reads fall back; the doc says which versions write deltas.
- **R4. Replay after a crash re-uploads up to one commit interval (3.5).** Acceptable; D11 is the alternative.
- **R5. GC digest (C6).** If the registry is in `NamesDigest`, no round dooms anything. Test: a round with a concurrent delta registers still dooms.
- **R6. GC write cost at 1B (derived).** A rebuild writes about 50 GB (layout A/B) plus 1.25 GB of filters. The threshold of D7 sets how often; at 1/8 the amortized amplification is 9. Needs an owner view on how often a GC may run this.
- **R7. `max_packs: 4096` for each GC round** (collect.rs:54) means a store with 20,000 packs needs several rounds to condemn, each round re-reading all tables; the index rebuild should run once at the end of a round that doomed something or that found no base, not at each round.
- **R8. `STORE_DIRS` and fixture names (F15).** A new `index/` directory is created by `SharedDir::open` for a writable open of the store; a read-only open must not create it (`store-format.md:20-23`). `has_engine_spaces` must not require it.
- **R9. Registry space.** Keys under `name/` are read as tags by the collector and by `list_tags`; a separate `Space` avoids this. The cost is that an old `store create` on a folder with `index/` calls it foreign (3.7).
- **R10. Memory tests with the new slot term (5.1).**
- **R11. Test time.** 5,000 puts and several `Store::tables` runs on `MemShared`: seconds. The model and each-step tests multiply cost with the new calls; keep the new model run small and on the manual clock.
- **R12. One-way door.** Role byte, key syntax, entry layout, filter hash and probes are in the store for ever (CONTEXT). Section 4.5 marks which decisions these are.
- **R13. A corrupt or hostile index object** must never give wrong bytes or an unbounded allocation (Security section). A hit goes through the table read, and the object bytes are checked by their hash on read.
- **R14. Bounded registry size.** A store with an unbounded number of keys makes the LIST unbounded. Cap the `d-` keys that open reads (for example 10 x the delta cap of D7) and fall back to the full read above the cap (the cap value is [ASSUMED]).
- **R15. `adopt_older` pins a whole closure.** `adopt_older` (names.rs:1310) opens a branch writer with `open_branch_new` and calls `pin` for each object of the closure of an older commit (names.rs:1318-1335). In indexed mode each pin is a lookup, and each distinct pack costs a table GET. Today it is one full refresh and then local hits. For a large closure the indexed path can cost more requests than the full read. Mitigation: that caller keeps the full refresh (an open mode argument), or batches its pins by pack; decide in plan 57-06.

### 7.2 Suggested plan split

The first plan is the design page and the checkpoint. No plan before the checkpoint writes the index object. Plans 57-02 to 57-04 do not touch the index and can run in wave 1 beside 57-01.

| Plan | Wave | Content | Requirements | Gate |
|---|---|---|---|---|
| 57-01 | 1 | Design page `docs/design/store-index.md` (byte tables for the chosen layout, registry keys, read path, GC rule, crash rules, old-binary table, rehash matrix) through `af:plain` and `docs-check`; update pointers in `store-format.md` and `storage-many-writers.md` only after the OK. Then `checkpoint:decision` D1-D14 + the `store create` note (3.7). | - | Owner OK on the layout |
| 57-02 | 1 | Upload slots. Task 1 is a measurement (one file and several files, count the putting threads, reproduce the 2x). Then, by the result and D14: a `Tuning` field with a class-aware slot count (the locked choice), or a background upload with the same bound; `Gate` test, memory-bound tests, A/B result in a doc. If one thread puts, stop and send D14 to the owner. | BOPEN-05 | A/B shows no 2x gap |
| 57-03 | 1 | `--chunk-profile` help (3 sites), `README.md:36`, `limits.md:130`; `af:plain`, `docs-check`. | BOPEN-04 | `docs-check` ok |
| 57-04 | 1 | Counting seam: shared `CountingStore`, characterization tests (GETs at about 100 and about 5,000 packs grow today), fixture-copy write test on the full-read path, rehash matrix on today's code. Test code only. | BOPEN-01 (half), BOPEN-02 (half) | Tests pass on today's code |
| 57-05 | 2 | After the OK: `Space::Index` (`storage`, `shared_dir`, `mem_shared`, S3 key map, sim `Host`), `STORE_DIRS` changes, role byte(s), run builder and reader, registry key codec, filter object. Unit tests, fault tests. | BOPEN-02 | `cargo test -p storage-engine -p storage` |
| 57-06 | 2 | Writer: indexed open in `open_marked`, `resolve(id)` for `place`/`pin`/`relocate` with the full-refresh fallback, `map_hit` source, delta at commit, `Tuning` switch. | BOPEN-01, BOPEN-03 | 57-04 tests turn green for the index case |
| 57-07 | 2 | GC: registry as a root after `snap_each` and leases, kept role-3 objects that pin nothing, `NamesDigest` exemption, base build from the sorted file, delete merged runs, report counters; model and each-step runs. | BOPEN-02 | `model` and `each_step` pass |
| 57-08 | 3 | Final tests (100 vs 5,000 packs, fixture + first GC, old-writer store, rehash x index states), docs of the object and of `slicefs gc` output, coverage run, `verify` on Linux. | BOPEN-01, 02, 03 | Coverage 95.00, Linux run |

57-05, 57-06 and 57-07 are sequential (06 needs the reader of 05; 07 needs the builder of 05). Keep each plan to one crate or one concern.

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| Paged object with fences, hash checks, whole or ranged read | A new file format and reader | `SnapshotBuilder::add_location` + `SnapshotReader::place/location` + `SnapFile` (F8), new role | Bounds checks, page cache, hash checks and the open in one GET exist and are tested |
| Storing an object with an origin and the floor rule | A new write path | `store_object` (pack_list.rs:281, 336) | The origin floor, `snap_write` retry and `AlreadyExists` rules are in it |
| Sorting entries with bounded RAM | A `Vec` of all entries | `object_core::extsort::Sorter`/`SortedFile` (used in `snapshot.rs`, `collect.rs`) | The collector and the builders already do this |
| Page cache with a byte budget | A new cache | `snap_file::PageCache` / `index::PageCache` | Both exist |
| Dedup hit safety | A new hit protocol | `map_hit` (F7) | Carries the A7 proof and the `excluded`/`noted` rules |
| Bloom filter | A new hash scheme | The Phase 62 parts (`part_of`, `probes`, 10 bits, 7 probes; index.rs:44-135) | Measured and tested |
| Counting GETs | Counters in product code | A wrapper backend (`Counting` pattern) | Product code stays clean |
| Run discovery | A shared manifest swapped at each commit | `Values::list` over create-once keys | No coordination (storage-many-writers.md:20-23) |

**Key insight:** every part of the index except the registry key rules already exists in the engine. The new risk is not the format; it is the read-path rule C1 and the GC rules C5/C6.

## Common Pitfalls

### Pitfall 1: Treating the index as complete
**What goes wrong:** a lazy writer returns `Missing` for an object that is in a pack the index does not name (old writer, crash window).
**Why it happens:** `Writer::place` is index-only (F17).
**How to avoid:** C1: `resolve` ends in `refresh()`. **Warning signs:** a test with a partial index that reads a missing id.

### Pitfall 2: A registered run pins packs
**What goes wrong:** the collector treats a role-3 object as a kept snapshot and freezes every pack in its dictionary. **How to avoid:** C5; test that a pack named only by an index run is still condemned and doomed.

### Pitfall 3: Registry keys in `NamesDigest`
**What goes wrong:** each commit changes the digest; rounds doom nothing. **How to avoid:** C6.

### Pitfall 4: A read-only open creates `index/`
**What goes wrong:** the fixture check and `--dry-run` see a changed store. **How to avoid:** create the directory only in a writable open and only when the first key is written; test the tree before and after.

### Pitfall 5: `snap_copy` counted as many GETs
**What goes wrong:** the default `snap_copy` loops `snap_read` (shared.rs), so a wrapper that overrides only `snap_read` counts one GET as many. **How to avoid:** the shared `CountingStore` overrides `snap_copy`.

### Pitfall 6: Slot bound tests pass for the wrong reason
**What goes wrong:** the existing bound `(1 + seals) * pack + pack` is loose for large objects (a large pack is chunk-sized, not pack-sized), so a new slot count can pass without being checked. **How to avoid:** a test with the new formula (5.1) and a profile with 4 MiB chunks.

### Pitfall 7: Pin on a miss runs the full refresh at commit
**What goes wrong:** `commit_on` calls `prepare`, which calls `pin(root)` (writer.rs:1717), and a miss there is a full refresh. A store with an incomplete index then pays O(packs) at its first commit. **How to avoid:** the root of the previous head is in the delta of that commit, so `resolve` finds it; test the first commit after a mount. `put_node` pins each link of a node (F19), so a first commit that re-puts a manifest leaf of a file of one-entry packs does up to 4,096 lookups; measure it.

## Code Examples

There is no Rust skeleton in this file by design: the layouts are proposals. The byte layout for the chosen candidate goes into the design page of plan 57-01. For orientation, the facts that a skeleton must not contradict:

| What | Value | Source |
|---|---|---|
| Location entry | `pub const LOC_ENTRY: usize = ID + 4 + 4 + 4 + 4 + 1;` = 50 | snapshot.rs:140 |
| Dictionary entry | `pub const DICT_ENTRY: usize = ID + 8;` = 41 | snapshot.rs:142 |
| Index (fence) entry | `pub const INDEX_ENTRY: usize = ID + 8 + 4 + 4 + 16;` = 65 | snapshot.rs:123 |
| Page size range and default | `MIN_PAGE = 256`, `MAX_PAGE = 16 << 20`, `PAGE_BYTES = 256 << 10` | snapshot.rs:125-131 |
| Filter | `const BITS: u64 = 10;`, `const PROBES: u64 = 7;`, parts of 4 KiB | index.rs:44-45 |
| Roles in use | `ROLE_SNAP` 0, `ROLE_LIST_INDEX` 1, `ROLE_LIST_PAGE` 2 | snapshot.rs:167-171 |
| Registry key length | at most 240 | shared.rs:254 |
| First read of a ranged object | `(len / 32).min(4 << 20)`, at least `FIRST_READ = 64 << 10` | snap_file.rs, snapshot.rs:145 |

## Runtime State Inventory

Not a rename or migration phase. One note for the plan: the index adds stored state that no code reads today, so the answer to "what runtime state does an old store hold" is: no index keys and no role-3 objects until a new GC builds them (F14, 3.4). Nothing else holds a string that this phase renames.

## State of the Art

| Old Approach | Current Approach | When Changed | Impact |
|--------------|------------------|--------------|--------|
| A branch writer reads all tables at open | Tag mounts and `seed` use `open_bare`/`open_lean` (no table at open) | Phase 49 (D-9, D-11) | The branch open is the remaining O(packs) path (#709) |
| A commit names its packs in the record | A paged pack-list object (D-10, #515) | format 11 | The commit has a pack list but no id to pack map (F10) |
| Index rebuilt at each open from tables | Optional store index (this phase) | Phase 57 | Open reads no table when a complete index exists |

**Deprecated/outdated:** the doc line writer.rs:857-858 says a long writer calls `refresh` from time to time. No caller does (F5).

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | The false-positive rate of 10 bits and 7 probes is 0.82% (standard Bloom formula; the code does not state it) | 4.1 P2, 4.3 | A miss costs more GETs than shown; the filter bits would need a change before the one-way OK |
| A2 | 1/8 of the base bytes and 64 delta objects as merge thresholds | 3.4, D7 | Only amplification and fan-out change; reversible |
| A3 | A target of 32 MiB for a base shard is a good size (below `snapshot_whole_max`, big enough for few objects) | D4 | Number of objects and merge cost change; the key syntax carries `bits`, so the policy is reversible |
| A4 | Cap of the registry keys read at open: 10 x the expected count | R14 | Unbounded LIST on a hostile store; a wrong cap falls back to the full read |
| A5 | Deleting merged runs needs no condemn/doom step because a lost run is a miss | 3.4 | A stale reader would see a miss and fall back; no wrong data. Reviewer should confirm against A2/A3 of storage-many-writers.md |
| A6 | 1B-object figures (50 GB, 1.25 GB filters, 2,048 shards) | 4.4 | Extrapolation of linear sizes; Phase 62 measured only to 100M |
| A7 | Default `large_seals_in_flight` (CONTEXT says the A/B run decides) | 5.1 | Plan 57-02 measures it |
| A8 | A hostile writer of the store can add arbitrary index objects (store access is the trust boundary) | Security | If not, fewer checks are needed; none are removed |
| A9 | S3 `PUT` of a part above 16 MiB is counted as in the Phase 62 model | 4.4 | Request counts for the GC rebuild are model values |
| A10 | The A/B run with a delaying backend reproduces the issue's 2x | 5.1 | The slot change could show no gain; with one putting thread it cannot (F12); then BOPEN-05 needs a background upload (D14) |
| A11 | An old `store create` on an existing store with an `index/` folder answers "not a store" or refuses (inferred from the doc of `only_engine_entries`, not run) | 3.7 | If it is worse (for example it clears the folder), the registry must go elsewhere |
| A12 | The average leaf has about 576 links (`NODE_MIN` + `NODE_CUT_ONE_IN`) | F19 | The first-commit cost is off by a factor; the bound of 4,096 stands |

## Open Questions

1. **Does the owner accept a new `Space::Index` and the old-`store create` note (3.7)?**
   - Known: old builds list only their own `STORE_DIRS`; only a re-create of an existing store is affected.
   - Unclear: whether that case matters to the owner (the first user has an existing store).
   - Recommendation: accept; the new build lists `index` in its own `STORE_DIRS` and does not require it in `has_engine_spaces`.
2. **Per-put lookup or a deferred batch (D10)?** Phase 62 shows a factor of 4 to 20 less GETs for each id at batch 100,000 against 1,000 (4.2). The put path is per object. Recommendation: per-put now with filters local; batch as a later phase.
3. **How much local disk may filters use (D5)?** 125 MB at 100M, 1.25 GB at 1B. Recommendation: a `Tuning` budget with a fallback to ranged filter pages (a GET for each miss) above it.
4. **Does the owner want `lean` writers (`seed`, `import`) to use the store index for `--dedup-from`-free whole-store dedup?** Not required by BOPEN-01..05; the lean writer keeps its snapshots. Recommendation: not in this phase.
5. **A lazy first-use refresh for `adopt`?** Outside the five requirements (5.4). Recommendation: no.

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| `cargo` / `rustc` | all code and tests | yes (`~/.cargo/bin`, not on `PATH` in this shell) | cargo 1.95.0-nightly | - |
| `cargo-llvm-cov` | coverage floor | yes | 0.9.2 | `scripts/safety/coverage.sh` in Docker |
| Docker (OrbStack) | Linux tests, S3 emulators, A/B | yes | Docker 29.8.2, context orbstack | - |
| S3 emulator images (versitygw, rustfs) | BOPEN-05 A/B, ignored S3 tests | not probed (pulled by `scripts/storage-s3/emulator.sh`) | pinned by digest in the script | counting `dir` backend with real delay wrapper |
| Python 3 | `scripts/docs-check.py` | yes | 3.9.6 (`python3 -I`) | - |
| `gh` | issue text | yes | used this session | - |
| FUSE-T / libfuse | mount tests of BOPEN-01 through a real mount | not needed: the GET test uses the library path (`BranchLog::open_with`) | - | - |

**Missing dependencies with no fallback:** none found.
**Missing dependencies with fallback:** the S3 emulator was not probed; the A/B can use a delaying wrapper over the `dir` backend.

## Validation Architecture

`.planning/config.json` has `"nyquist_validation": true`, so this section applies.

### Test Framework
| Property | Value |
|----------|-------|
| Framework | Rust `cargo test` (workspace); integration tests in `crates/*/tests/` |
| Config file | workspace `Cargo.toml`; feature `conformance` on `storage-engine` (Cargo.toml:20) |
| Quick run command | `cargo test -p storage-engine --test store_index` (new file) and `cargo test -p storage-engine --test dedup` |
| Full suite command | `cargo test --workspace`; Linux: `scripts/docker-linux-test/run.sh` |

### Phase Requirements to Test Map
| Req ID | Behavior | Test Type | Automated Command | File Exists? |
|--------|----------|-----------|-------------------|-------------|
| BOPEN-01 | GETs + LISTs of `root create` and of a branch open equal at about 100 and about 5,000 packs, with the index | integration (counting backend, `MemShared`, manual clock) | `cargo test -p storage-engine --test branch_open_gets` | no, Wave 0 |
| BOPEN-01 | Same flows through `App`/`Backend::connect` (`root create`, `BranchLog::open_with`) | integration | `cargo test -p slicefs --test branch_open_gets` | no, Wave 0 |
| BOPEN-02 | Fixture copy: first GC builds the index, a branch opens lazily, writes, reads back; without GC the full read still works | integration | `cargo test -p slicefs --test store_v11_fixture` (extend) | partly (read-only today) |
| BOPEN-02 | Old writer (switch off) on an indexed store: reads fall back, no wrong bytes | integration | `cargo test -p storage-engine --test store_index` | no, Wave 0 |
| BOPEN-02 | Rehash and `--dry-run` for each store state x index state; tree unchanged after `--dry-run` | integration | `cargo test -p slicefs --test rehash_index_states` | no, Wave 0 |
| BOPEN-03 | A duplicate of a chunk in an old pack stores no new object; 0 table reads at open, 1 at first hit | integration | `cargo test -p storage-engine --test store_index` | no, Wave 0 |
| BOPEN-04 | `--help` of mount, rehash and store create has the rule; `docs-check pages` ok | unit + script | `cargo test -p slicefs-cli cli::tests::test_chunk_profile_flag` and `python3 -I scripts/docs-check.py pages docs/user/README.md docs/user/limits.md` | test exists (extend) |
| BOPEN-05 | N large uploads in flight at once, N+1 waits; memory bound with the new term | integration (gated backend, manual clock) | `cargo test -p storage-engine --test seal` (extend) and `--test big_objects` | files exist |
| BOPEN-05 | First commit A/B, profile 256/1024/4096 against ordinary packs | bench, by hand | `scripts/chunk-profiles/bench.sh` + delay wrapper | wrapper no, Wave 0 |
| Model | GC with deltas, rebuild, faults at each call | conformance | `cargo test -p storage-engine --test model --test each_step` | files exist (extend) |

### Sampling Rate
- **Per task commit:** the quick run command of the touched crate.
- **Per wave merge:** `cargo test --workspace` (the full run takes about 77 s per memory, with no Boost run).
- **Phase gate:** full suite green, `scripts/safety/coverage.sh` at or above the floor `95.00` (`scripts/safety/coverage-floor.txt`), and the Linux Docker run for the paths that touch mount, crash or GC, before `/gsd-verify-work`.

### Wave 0 Gaps
- [ ] `crates/storage-engine/src/conformance/` - shared `CountingStore` (GETs, LISTs, value reads, `snap_copy` override)
- [ ] `crates/storage-engine/tests/branch_open_gets.rs` - BOPEN-01 at 100 and 5,000 packs
- [ ] `crates/storage-engine/tests/store_index.rs` - object, registry, fallback, dedup, old-writer switch
- [ ] `crates/slicefs/tests/branch_open_gets.rs` - flows through `App`
- [ ] `crates/slicefs/tests/rehash_index_states.rs` - the rehash matrix
- [ ] extend `store_v11_fixture.rs` with a write test on a copy
- [ ] a bench delay wrapper for the BOPEN-05 A/B

## Security Domain

`security_enforcement` is not set in `.planning/config.json`, so it is enabled.

### Applicable ASVS Categories

| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no | The store has no user login; writers hold leases |
| V3 Session Management | no | - |
| V4 Access Control | no | Access to the store is access to its bytes; an index object adds no new right |
| V5 Input Validation | yes | An index object is untrusted bytes. Reuse the snapshot reader checks: "A reader checks each offset and length against the object length, the page size and the index before a read or an allocation" (store-format.md:505-506), and a hash for each page |
| V6 Cryptography | yes | BLAKE3 short hashes of pages and the store hash of the object key; no new primitive; never truncate ids in the index (memory "Global decentralized goal") |
| V7 Errors and logging | yes | A damaged object is counted and ignored; log object keys (hashes) only, no file names or paths |

### Known Threat Patterns for this stack

| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| Hostile or damaged index object names a wrong pack | Tampering | A hit goes through the table read, and each object read is checked against its id; a wrong entry gives no hit, never wrong bytes (C2) |
| Entry names a pack that GC condemned | Tampering | Existing `excluded`/`noted` rules in `map_hit` (writer.rs:1008) |
| Huge registry or huge object makes open unbounded | Denial of service | Cap on keys read at open (A4/R14); `SnapshotReader` bounds; page cache budgets |
| Registry keys leak host data | Information disclosure | Keys hold hashes, round numbers and the random writer origin only (the origin is already in pack tails); no host, boot or file id (memory "IDs in shared store: keyed") |
| A writer registers a run that names packs it does not own | Spoofing | Same as the first row: a run is a hint |
| Replay of an old registry state | Repudiation | Not applicable: keys are create-once and content-keyed |

## Sources

### Primary (HIGH confidence)
- Source files read this session: `crates/storage-engine/src/writer.rs` (lines 70-230, 225-640, 957-1275, 1297-1620, 1716-1800, 2180-2330), `dedup.rs` (all), `store.rs` (all), `pack.rs` (1-60, 247-285), `index.rs` (1-140, 525-600), `snapshot.rs` (119-330, 980-1300), `snap_file.rs` (1-80), `snap_make.rs` (1-60), `pack_list.rs` (60-70, 281, 336, 560-570), `collect.rs` (1-120, 466-790, 1215-1330), `reader.rs` (100-330, 520-720), `branch_log.rs` (195-330), `crates/storage/src/shared.rs` (1-420), `shared_dir.rs` (1-60, 225-300, 365-640), `crates/slicefs/src/backend/dir.rs`, `opener.rs`, `open.rs` (136-159, 339-345, 518-531), `roots.rs` (296-360), `crates/metadata/src/names.rs` (1010-1075, 1340-1400), `crates/chunk-store/src/engine.rs` (285-400, 630-700, 895-935), `crates/slicefs-cli/src/cli.rs` (240-262, 485-505, 795-806, 1218-1240), tests `dedup.rs`, `read_batch.rs`, `big_objects.rs`, `front_bounded_memory.rs`, `s3_front_tests.rs`, `library_commit.rs`, `store_v11_fixture.rs`.
- `git show v2.7.0:crates/storage-engine/src/collect.rs` and `snapshot.rs` (same lines as HEAD).
- Docs read: `docs/design/chunk-store.md` (380-948, the Phase 62 section), `storage-many-writers.md` (1-130, 316-560, 560-724), `store-format.md` (1-170, 168-382, 380-700, 854-1013, 1690-1738), `write-log.md` (13-130, 212-242).
- `.planning/phases/57-branch-open-at-scale/57-CONTEXT.md`, `.planning/ROADMAP.md` (Phase 57, 62), `.planning/REQUIREMENTS.md` (BOPEN-01..05), `62-VERIFICATION.md`, `62-REVIEW.md`.
- GitHub issues #709 and #110 (`gh issue view`).
- Owner memory notes: store-index-for-branch-open, rehash-always-works, nvme-kv-postponed, virtual-time-in-tests, test-time-budget.

### Secondary (MEDIUM confidence)
- None used.

### Tertiary (LOW confidence)
- None used. No web search was needed; the phase has no external library.

## Metadata

**Confidence breakdown:**
- Standard stack: HIGH - no new package; every building block exists and was read.
- Architecture: MEDIUM - the read-path rule C1 and the registry rules are derived from the code, but the layout is a proposal that the owner must choose.
- Pitfalls: HIGH for R1, R5, R8, Pitfalls 1-5 (each traced to code); MEDIUM for R6, R7 (derived sizes).

**Research date:** 2026-12-18
**Valid until:** 2027-01-17 for the code facts if develop changes `writer.rs` or `collect.rs`; the Phase 62 rows are fixed.
