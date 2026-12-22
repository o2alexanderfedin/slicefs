# Phase 57: Branch open at scale - Context

**Gathered:** 2026-12-18
**Status:** Ready for planning (after Phase 62)

<domain>
## Phase Boundary

A branch open (`root create`, `mount --branch`, `Writer::open_marked`) makes a number of GETs that does not grow with the pack count, and dedup still finds chunks in old packs. The phase adds an optional store index object for this. A first commit with a large-chunk profile is no longer about 2x slower than one with ordinary packs (upload slots). The `--chunk-profile` docs state the large-chunk rule. Issue #709.

</domain>

<decisions>
## Implementation Decisions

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

</decisions>

<code_context>
## Existing Code Insights

### Reusable Assets
- `Writer::open_lean` / `open_bare` (`crates/storage-engine/src/writer.rs`): an open that reads no pack table; `DedupMap` + `BaseLookup` (`dedup.rs`) look up an object on demand and read the table of a found pack one time. The index lookup can take the same place.
- `Index` (`crates/storage-engine/src/index.rs`, `new_index`): the writer's index of sorted runs with filters and fences (#85); the same run format family as the planned store index.
- `snap_make.rs`, `snapshot.rs`, `snap_file.rs`: paged snapshot objects read through a page cache (`base_page_cache_bytes`).
- `pack_list.rs`: per-commit pack-list objects (D-10).

### Established Patterns
- Format 11 is frozen: a new object is optional and has a read path (memory: store compat since v2.6.0).
- A7 protocol order: lease, then `gc/state`, then packs; a hit in a condemned/doomed pack counts only if noted.
- Optimizations are injectable through `Tuning` / the composition root (DI).
- Per-file daemon memory is bounded; no whole map in RAM.

### Integration Points
- `Writer::open_marked` (branch open) and `Writer::open` call `refresh()` today.
- `branch_log.rs` (`open_branch_with`, mount), `roots.rs` (`open_branch_from`, `root create`).
- GC (`collect.rs`): merges or drops index runs of condemned packs.
- Upload slots: `writer.rs` around `seals_in_flight` (lines ~1234, ~1580); `Tuning` in `store.rs`.

</code_context>

<specifics>
## Specific Ideas

- #709 repro: profile 256/1024/4096, 12 GB tar, 5,037 objects; `root create` 5,157 GETs, `mount --branch` 5,177 GETs; about 30 s at +40 ms per request; estimate 60-125 s at 20k packs on real S3.
- Performance numbers come from interleaved A/B runs, not from a quiet machine; no 16 MiB chunks.

</specifics>

<deferred>
## Deferred Ideas

- The local chunk-index options of #110 (shards, mapped filters) as product changes: Phase 62 only measures them.

</deferred>
