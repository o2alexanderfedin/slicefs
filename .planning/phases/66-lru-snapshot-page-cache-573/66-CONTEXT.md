# Phase 66: LRU snapshot page cache (#573) - Context

**Gathered:** 2026-12-23
**Status:** Ready for planning
**Mode:** autonomous smart discuss; all choices reversible (internal cache policy, no format or API contract)

<domain>
## Phase Boundary

The page cache of `SnapFile` (`crates/storage-engine/src/snap_file.rs`, `PageCache`) drops the least recently used page instead of the oldest page, so a page that every lookup uses (the dictionary page of a lean writer, `--dedup-from`, plan 49-16) stays in the cache. SNAPC-01, SNAPC-02.

Not in scope: the other `index::PageCache` (already LRU, #496), cache sizes, the store format.
</domain>

<decisions>
## Implementation Decisions

- **D-01:** LRU by recency of use: a `get` hit makes the page the most recent; `put` of a new page evicts least recently used pages until it fits. The byte limit (`max`) and the rule "a page longer than the limit is not kept" stay.
- **D-02:** A hit stays O(1) under the one lock (no linear scan of a `VecDeque` on each hit). Follow the pattern of `index::PageCache` (use-order list in a slab, #496) or share its code if that is clean; planner's choice. No new dependency unless it is already in the workspace.
- **D-03:** Keep the hash check of `get` (a page is returned only when its index hash matches).
- **D-04:** Tests: (a) unit tests of the policy (hit makes recent; eviction order; byte limit; oversize page not kept; a re-put of a kept offset); (b) the count test of SNAPC-02: a test that counts backend reads in the 4-page cache case of plan 49-16 (find it: .planning/milestones/*/49-16* and its test) and shows that the dictionary page is not read again while lookups use it — fewer reads than FIFO. Virtual time if any waiting; no real sleeps.
- **D-05:** Memory stays bounded by `max` bytes plus O(pages) bookkeeping.

### Claude's Discretion
- Data structure details, names, whether to share code with index.rs.
</decisions>

<code_context>
- crates/storage-engine/src/snap_file.rs: `PageCache { max, kept: Mutex<Kept> }`, `Kept { pages: HashMap<u64, ([u8;16], Arc<Vec<u8>>)>, order: VecDeque<u64>, bytes }`, `get(off, hash)`, `put(off, hash, page)`, `bytes()`.
- crates/storage-engine/src/index.rs ~160-360: `PageCache` with LRU slab list (#496).
- Issue #573; plan 49-16 (PR #572) measured about 1,900 of 11,816 reads as re-reads of the dictionary page with a 4-page cache.
</code_context>

<deferred>
None.
</deferred>
