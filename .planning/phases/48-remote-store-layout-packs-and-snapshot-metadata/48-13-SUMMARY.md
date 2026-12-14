---
phase: 48-remote-store-layout-packs-and-snapshot-metadata
plan: 13
subsystem: storage-engine writer
status: complete
tags: [OBJ-03, D-10, D-11, dedup-map, bounded-ram, lean-writer]
requires: [48-03, 48-04, 48-05, 48-09, 48-11]
provides:
  - "storage_engine::dedup::{DedupMap, ENTRY_BYTES, PACK_BYTES}; storage_engine::DedupMap"
  - "Writer::open_lean(store, snaps: &[SnapName])"
  - "Tuning.dedup_snapshots (2), Tuning.dedup_map_bytes (16 MiB)"
affects: [49 (seed into an existing store: first caller and snapshot picker)]
tech-stack:
  added: []
  patterns: ["sorted Vec of fixed records with capacity capped by a byte budget", "first map hit in a pack reads its table with no lock (existence proof after the lease, A7)"]
key-files:
  created:
    - crates/storage-engine/src/dedup.rs
    - crates/storage-engine/tests/dedup.rs
  modified:
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/src/lib.rs
key-decisions:
  - "A map hit reads the table of its pack one time (no lock held) and adds the whole table to the index; this proves the pack is there after the lease. Without it, a pack that a finished round deleted (on no list, not in gc/state) would give a hit and the commit would name a gone pack"
  - "The map keeps id + pack slot only (40 B); the place comes from the pack's own table, not from the snapshot"
  - "open_lean: lease, then gc/state (State::see), then the map (A7 order)"
  - "A gone or damaged snapshot object gives no entry (counted in unread); other store errors are errors"
pr: 528
metrics:
  completed: 2026-12-12
actuals:
  tokens: 9550    # 38202 chars / 4 of git diff plan_head_before..plan_head_after -- crates
  tasks: 2
  commits: 5
plan_head_before: a8ef83ad950e4a7b830e047999d1477e43ab05ec
plan_head_after: 542aac85c035be71c94f8beb236aaefea2a2df8e
---

# Phase 48 Plan 13: Advisory dedup map Summary

A lean writer (`Writer::open_lean`) reads no pack table at its open; it builds a bounded, advisory map from the location tables of the snapshot objects that its caller gives, and a put that misses its index asks the map. The first hit in a pack reads that pack's table one time (no lock held), adds it to the index, and then goes through `State::hit` with the collector rules.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/528 (head 542aac85, base develop, open, not merged; head contains origin/develop a8ef83ad, the current develop at the last push). PR CI run 48961255321 was pending at the last look (`gh pr checks 528`, one look, no wait)
- crash.yml (optional, not waited for): https://github.com/o2alexanderfedin/slicefs/actions/runs/48960494045 on da563cb2 (in progress at the last look). The later head 542aac85 adds one test and a sort key in `dedup.rs`; no second crash run
- No production caller: `grep -rln open_lean crates --include='*.rs' | grep -v /tests/ | grep -v writer.rs | wc -l` = 0. The snapshot picker is Phase 49.

## Commits

| Hash | Message |
|------|---------|
| 2ae038cb | test(48-13): failing tracer test of the advisory dedup map (RED) |
| 9cf02b79 | feat(48-13): an advisory dedup map from recent snapshot location tables (#281) |
| 74b4d005 | fix(48-13): the dedup map makes room for an entry before its pack |
| da563cb2 | test(48-13): the dedup map budget and the collector rules |
| 542aac85 | test(48-13): many snapshots in the dedup map; a gone pack without a round |

## Final signatures

```rust
// dedup.rs (pub mod dedup; DedupMap re-exported at the crate root)
pub const ENTRY_BYTES: usize;  // size_of::<Entry>() = 40 (ObjectId 33 B + u32 pack slot, aligned)
pub const PACK_BYTES: usize;   // size_of::<PackName>() + 32 = 80 (name + hash-map slot of the build)
pub struct DedupMap { .. }
impl DedupMap {
    pub fn empty() -> DedupMap;
    pub fn build(store: &Store, snaps: &[SnapName], t: &Tuning) -> Result<DedupMap>;
    pub fn find(&self, id: &ObjectId) -> Option<PackName>;
    pub fn len(&self) -> usize; pub fn is_empty(&self) -> bool; pub fn pack_count(&self) -> usize;
    pub fn bytes(&self) -> usize;   // entries.capacity() * ENTRY_BYTES + packs.capacity() * PACK_BYTES, <= dedup_map_bytes
    pub fn dropped(&self) -> u64; pub fn unread(&self) -> u64;
}
// writer.rs
pub fn Writer::open_lean(store: &Store, snaps: &[SnapName]) -> Result<Writer>;
fn Writer::map_hit(&self, id: &ObjectId) -> Result<bool>;   // called after State::hit misses, in put_as and pin
// State: mapped: HashMap<PackName, bool> (true: table in index; false: gone/damaged), cleared by refresh()
// Writer: map: Option<DedupMap> (immutable after open; find with no lock)
// store.rs
pub dedup_snapshots: usize,   // default 2
pub dedup_map_bytes: usize,   // default 16 << 20 (16 MiB): about 400,000 entries when each pack has many entries
```

Bytes per entry: 40 (the plan/RESEARCH said 45 with a `Loc`; the map keeps no `Loc`, see deviation 1). Each distinct pack of a kept entry: 80. Budget check is on capacity, so the reported `bytes()` is the real RAM of the two vectors and never passes the budget. Transient build RAM per snapshot object: one page of the reader plus the ordinal→slot hash map (counted inside `PACK_BYTES`). `bytes()` is the RAM of the two vectors of the map only: the writer's `mapped` set and its `packs` list add about 100 B per hit pack, at most `pack_count()` packs, and the index entries of the hit tables go to the scratch-file index (bounded by `index_in_ram` / `index_cache`).

## Tests run (output lines)

- RED 2ae038cb: `cargo test -p storage-engine --test dedup` failed to compile (`no function or associated item named open_lean`)
- `cargo test -p storage-engine --test dedup -- --nocapture`: `test result: ok. 6 passed; 0 failed` (on 542aac85)
  - `map: 494 entries, 494 packs, 1506 dropped, 60000 of 60000 bytes (40 B an entry, 80 B a pack)`
  - `F was in 1 pack(s), is now in 1 pack(s); moved: true`
- `cargo test -p storage-engine --features conformance`: exit 0, 30 result lines ok, 265 passed, 0 failed (on 542aac85; 264 on da563cb2)
- `cargo check --workspace --all-targets`: exit 0 (only the pre-existing vendored fuser and `multi_handle_posix` warnings)
- `cargo clippy -p storage-engine --all-targets`: no warning
- `cargo +1.100.0 clippy -p storage-engine --lib --test dedup --test snapshot --test tiers -- -D warnings`: clean
- `scripts/safety/clippy.sh` (pinned 1.100.0 and `stable`): exit 101 on `tests/snapshot_publish.rs:279` deprecated `fetch_update` -> pre-existing on develop, already filed as #526 (not by this plan); not fixed here
- `scripts/storage-inventory.sh --self-test`: 0; `--gate`: 0
- Mutation checks (reverted): `open_lean` without the `gc/state` read -> `a_map_hit_into_a_condemned_pack_is_refused` fails; a gone table treated as a hit -> `a_map_entry_of_a_gone_pack_gives_no_hit` fails (checked again on the reworked test)
- Acceptance greps: `pub struct DedupMap` 1; `pub fn open_lean` 1; non-test callers of `open_lean` outside writer.rs 0; `pub dedup_map_bytes: usize` 1; `fn dedup_advisory` 1; `fn the_map_stays_in_its_budget` 1; `fn a_map_hit_into_a_condemned_pack_is_refused` 1; PR count for the branch 1; `git merge-base --is-ancestor origin/develop HEAD` exit 0

## Deviations from Plan

1. **[Rule 2 - Correctness] First map hit in a pack reads that pack's table.** A lean writer lists no packs. When the tag of a snapshot is deleted and a whole round finishes before the writer's lease, the pack is gone and `gc/state` names it no more, but a snapshot object (or a stale caller list) can still name it. `State::hit` and `prepare` would accept it and the commit would name a deleted pack. So `map_hit` reads `store.table(pack)` one time per pack, with no lock held: after the lease this proves the pack is there (A7 proof holds: a later condemn waits for this lease). The whole table goes into the index (`State::add`), so the index has the true places from the pack itself, not from the snapshot (T-48-21 stronger). New test `a_map_entry_of_a_gone_pack_gives_no_hit`.
2. **`find` returns `Option<PackName>`, not `(PackName, Loc)`.** The `Loc` comes from the pack table read; the map keeps 40 B entries instead of 52+.
3. **Budget test asserts exact duplicates.** With the whole-table add, a hit in a pack also covers dropped ids of the same pack, so the test uses `pack_objects: 1` (one small object per pack) to keep "a duplicate exactly for each dropped entry" true and visible.
4. **Condemned test runs on the simulator**, not a `ManualClock` store: it stalls the doom swap (the 2nd `gc/state` swap after the collector's first pack list), so the packs are condemned while the lean writer opens. The stall is found by protocol order (list, condemn, doom), not by an absolute swap number, because 48-12 changes the collector.
5. **[Rule 1] Fix 74b4d005:** a full map added the pack of a dropped entry (512 packs for 476 entries); room for the entry is now checked first.
6. **`pin` asks the map before `refresh`**, so a lean writer's `put_node` does not list all packs for a reference that a recent snapshot has.
7. **Entries also include small tree nodes** (the location table lists every packed object the commit reaches; nodes below `small_object_max` pass the size filter). Harmless; a node hit is a normal hit.
8. **Two tests not in the plan:** `a_map_entry_of_a_gone_pack_gives_no_hit` (deviation 1; it removes the pack directly and asserts that the map still names it, so the test keeps its use when 48-12 also collects snapshot objects) and `the_map_reads_the_first_snapshots_and_skips_a_gone_one` (the `dedup_snapshots` cut, the join of two snapshots, `unread`).
9. **An id of two snapshots keeps the pack of the newest one** (sort by id, then pack slot; slots are given in list order).
10. GSD state steps (STATE, ROADMAP, REQUIREMENTS, WINDOWS, docs commit) skipped per owner exec rules; this SUMMARY is written in the main checkout and not committed.

## Open points

- `each_location` cannot stop early, so a full budget still reads the rest of the location pages (cost O(location table), RAM one page).
- Phase 49: the snapshot picker (newest first, read after the lease) and the first production caller (`seed` into an existing store).
- After 48-12 collects unnamed snapshot objects, a deleted snapshot gives `unread += 1` instead of entries to gone packs; both paths are safe.
- `docs/design/storage-many-writers.md` has no text for the order of a lean writer (lease, `gc/state`, table read at the first hit in a pack). Left for the doc pass (48-15 or Phase 49).

## af:plain

| text | af:plain |
|---|---|
| PR #528 body | yes (writing-plainly; one local-runs paragraph added after, same style) |

## Known Stubs

None. `open_lean` has no production caller by design (D-11 narrowed; picker in Phase 49).

## Threat Flags

None new. T-48-21: map hit = pack hint only; table read gives the places, `State::hit` gives the collector rules (`a_map_hit_into_a_condemned_pack_is_refused`, `a_map_entry_of_a_gone_pack_gives_no_hit`). T-48-22: `dedup_map_bytes` capacity bound, dropped counted, one page at a time (`the_map_stays_in_its_budget`).

## Issues filed

None. No flake seen. The safety clippy failure is #526 (already open, pre-existing on develop).

## TDD Gate Compliance

RED 2ae038cb (compile failure: no `open_lean`) -> GREEN 9cf02b79 (tracer 1 passed). Task 2 tests (da563cb2, 542aac85) after the code; the two mutation checks above show they can fail.

## Self-Check: PASSED

- FOUND: crates/storage-engine/src/dedup.rs, crates/storage-engine/tests/dedup.rs at 542aac85 (PR #528)
- FOUND commits 2ae038cb, 9cf02b79, 74b4d005, da563cb2, 542aac85 as ancestors of the PR head
