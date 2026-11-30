# Phase 32: GC hardening and registry scale - Research

**Researched:** 2026-11-30
**Domain:** Rust workspace (chunk-store, prolly, metadata, slicefs-cli): GC roots, the ref registry, the GC mark
**Confidence:** HIGH for code facts and the measured numbers; MEDIUM for the exact fix shapes (they are designs, not yet built)

<user_constraints>
## User Constraints (from CONTEXT.md)

### Locked Decisions

#### Carried from Phase 31 (not reopened)
- Registry is an in-RAM `BTreeMap` with a full checkpoint in each `RootUpdate`; caps `MAX_REFS` = 16,384 and `MAX_CHECKPOINT_BYTES` = 32 MiB (review WR-04).
- `Registry::gc_roots` is the only root source; the mark takes each target commit and its tree, never parents.
- `put_ref` already refuses a target that is not a commit (`RefChangeError::NotACommit`, WR-02 part 1). Part 2, the race with a running online GC, is this phase (GC-02).
- `gc_roots_at()` records the root and the registry epoch at the first root take of a GC run (WR-06); the online-GC skip uses that.
- No store backward compatibility; format may change freely (still format 9 unless a record layout must change).

#### Decided autonomously
- [GC-02 capture] Q: "When is the registry captured?" → Selected: "once, under the same exclusive gate hold as the GC start (`gc_begin_full` or its current equivalent), and that frozen list is used for every partition and every retry of the run" — research D12, PITFALLS P2.
- [GC-02 protocol] Q: "Publish-then-verify or read-under-commit_lock?" → Selected: "a short written spike decides (research D12); default publish-then-verify: the ref is published (synced) first, then its target closure is checked; on failure the ref is deleted and the call fails with an error that names the ref" — the spike result goes in the phase research file; the choice is internal and reversible.
- [GC-02 proof] Q: "How to prove it?" → Selected: "forced interleavings in tests (fault or hook points in GC and in `put_ref`), not timing-based sleeps" — deterministic tests.
- [GC-03] Q: "Mark cost fix?" → Selected: "measure first at 1, 100 and 10,000 refs that share a 1M-inode state; if refs that share one tree cost one walk each, add the cheapest fix that keeps memory bounded (for example skip a root whose tree key was already walked in this run, or reuse the existing live set as the visited check); else document the limit" — research D13. No whole map in RAM: a visited set must be bounded or reuse the existing mark structure.
- [GC-03 scale] Q: "1M-inode fixture cost?" → Selected: "build the fixture with the metadata API (no FUSE); if 1M inodes is too slow for the normal suite, the bench is `#[ignore]` or a bench binary, run by hand, and its numbers are recorded in the docs" — test-time budget.
- [REG-06] Q: "What to measure?" → Selected: "commit time and checkpoint size with 10,000 refs (and 1 and 100 for scale); write the soft limit and the numbers into `docs/user/limits.md`" — research D2 (about 1-1.5 MB per commit expected).
- [REG-06 fix?] Q: "Build a prolly registry if 10k is slow?" → Selected: "no; document the limit (FUT-04 holds the prolly registry)" — owner rule "no work before needed".

### Claude's Discretion
- Names of hook points, bench layout, exact wording of errors.
- Whether the measurement lives in a bench crate (`benchmarks/`) or an ignored test.

### Deferred Ideas (OUT OF SCOPE)
- Registry as a prolly map (FUT-04).
- Grace period for objects of a just-deleted ref (PITFALLS D12 note) unless the spike shows it is needed for correctness.
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| GC-02 | A GC captures the registry once, under the same gate hold as its start, and uses that list for the whole run (all partitions); a ref made from a raw hash during a GC never loses objects (publish-then-verify or an equivalent protocol, chosen by a spike). | Section "GC-02": where roots are taken today, the race (reproduced), the spike (4 options), the recommended protocol with hook points. Two items need the owner: the frozen list is a floor (A1), and a raw-hash ref asked for during a GC is refused, so it cannot rescue a state that the running GC is about to sweep (A2). |
| GC-03 | The mark cost with many refs is measured (1, 100 and 10,000 refs sharing a 1M-inode state); the result is either a fix (for example a visited set) or a documented limit. | Section "GC-03": measured 4.0 s per distinct root at 1M files (linear); a bounded visited set on internal prolly nodes needs a `prolly::visit` change; the temp-space estimate must change with it. |
| REG-06 | A registry with 10,000 refs is measured (commit time and checkpoint size), and the soft limit is documented in `docs/user/limits.md`. | Section "REG-06": measured 768,896 B and no visible commit-time cost at 10,000 refs; where to write the limit. |
</phase_requirements>

## Project Constraints (from CLAUDE.md)

There is no project `./CLAUDE.md`. The global instructions say: "Avoid doing things with little to no value." The owner's standing rules (project memory) that bind this phase:
- No whole file or whole map in RAM: a GC visited set must be bounded (`no-whole-file-in-ram`, `global-decentralized-goal`).
- No store backward compatibility; no work before it is needed (`no-store-backward-compat`, `no-work-before-needed`).
- Test time budget: short waits; long runs (1M-inode bench) are by hand only (`test-time-budget`). Full suite is `scripts/docker-linux-test/run.sh test` (always pass a mode).
- Parallel or background agents use their own git worktree (`use-worktrees-for-agents`). Never mention licensing in public text.

## Summary

**GC-02.** Every offline path (`gc`, `gc --full`, rehash, scrub) takes the registry roots once, under the exclusive store lock, and reuses them for the exact try and the partitioned fallback. Only the online path is open: `gc_start_with` drops the exclusive gate (`filesystem.rs:2453`) and then reads the registry (`:2460`), and the partitioned fallback calls `gc_start_with` again for every part (`gc/mod.rs:356`), so each part re-reads the registry and the head. `gc_roots_at` (WR-06) freezes only the pair (head tree, epoch) for the skip test, not the roots. The race of WR-02 part 2 is real and I reproduced it in a throwaway test (not committed): a tag put on an old commit after the roots were taken leaves the commit object (put_ref's read touches it) but the sweep removed 28 of the tag's 89 tree nodes, and the next mark fails with "root node ... object not in the store". So the GC is stuck until the ref is deleted.

I compared four protocols. Publish-then-verify (the CONTEXT default) has two defects found in the code: the closure walk cannot touch the leaf content chunks (a walk lists them without reading; `contains` does not touch, `touch` is private), and a crash between publish and verify leaves a durable ref whose tree may be gone, which is the "GC stuck forever" state again. **Recommended instead: verify first, then publish, with a GC-generation recheck under `commit_lock`**, a free path for targets that a ref or the head already names, and a clear refusal (`GcRunning`) when a raw-hash ref is asked for while a GC runs. It is exact, needs no touch of content, publishes nothing unverified, and holds no lock during the walk. It needs about 15 lines in chunk-store (a GC-state probe). The per-run frozen list must stay a floor, not a closed list: the head and refs added during the run must still join the roots of later partitions (A1).

**GC-03.** Measured on a 1M-file state (macOS, release): one root takes 4.05 s to mark, two take 7.98 s, six take 23.97 s: 4.0 s per distinct root, linear, no sharing benefit. Identical trees are already deduplicated (`push_commit`), but refs with distinct trees that share 99% of their nodes are each walked in full. 100 refs is about 7 minutes and 10,000 refs about 11 hours (extrapolated; not run). A second hidden cost: `check_temp_space` adds the estimate of every root, so at 10,000 roots it asks for about 690 GB of temp space and the GC would refuse or fall to the partitioned path. The fix is a bounded exact set of already-walked internal prolly nodes, used to skip a subtree before it is loaded; the mark's Bloom-filter rule is not touched. It needs a small addition to `prolly::visit`, and the temp-space estimate must follow it.

**REG-06.** At 10,000 refs the checkpoint is 768,896 B (76.9 B per ref with one short `name` property). Commit time is flat: 98-103 ms at 10,000 refs against 84-106 ms at 1 ref, on a 1M-file store and on a 1,000-file store (macOS, real per-op write log, `F_FULLFSYNC`). No fix is needed; write the soft limit and the numbers in `docs/user/limits.md`.

**Primary recommendation:** (1) capture a registry copy under the gate hold, reuse it as a floor for later partitions; (2) `put_ref`: free path for already-named targets, otherwise verify closure lock-free, then publish only if no GC began or runs, else refuse with an error that names the ref; (3) add a bounded visited set for internal prolly nodes to the strict mark walks and fix the temp-space estimate; (4) measure with one ignored test binary, by hand, and record the numbers.

## Architectural Responsibility Map

This is a storage engine, not a web stack. The tiers are crates.

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| "A GC is running" and "a GC began" signals | chunk-store (`ChunkStore`) | metadata | The touched set already marks a GC window (`lib.rs:2263`, `:2309`, `:2417`); only it sees every start and end. |
| Registry copy at GC start, roots from it | slicefs-cli `gc_start_with` (the gate) | metadata store (`refs` lock, `Registry`) | The gate and `commit_cut` are owned by the file system; the copy and the commit reads are store methods. |
| `put_ref` protocol (free path, verify, recheck, publish) | metadata store | chunk-store (state probe) | `put_ref` owns `commit_lock` and the registry. |
| Closure walk of a raw target | metadata `gc` module (same walker as the mark) | prolly | One walker avoids a second definition of "reachable". |
| Visited set of walked nodes | metadata `gc` module | prolly (`visit` skip hook) | The mark owns the sinks; prolly owns the traversal. |
| Soft limit and numbers | docs | bench test | `docs/user/limits.md`, `docs/design/limits.md`. |

## Standard Stack

No new external package is needed. Everything uses code already in the workspace.

### Core
| Library | Version | Purpose | Why Standard |
|---------|---------|---------|--------------|
| `chunk-store` (workspace) | 0.1.0 | touched set, `gc_begin*`, sweep | owns the GC window |
| `prolly` (workspace) | 0.1.0 | tree walk (`visit`) | the walker of the mark |
| `metadata` (workspace) | 0.1.0 | registry, `put_ref`, roots, `testkit::bulk_store` | owns the protocol |
| `std::collections::HashSet` | std | the bounded visited set | no new crate; a capped exact set |

### Supporting
| Library | Version | Purpose | When to Use |
|---------|---------|---------|-------------|
| `tempfile` (dev) | workspace | bench and test stores | already used by the tests |

### Alternatives Considered
| Instead of | Could Use | Tradeoff |
|------------|-----------|----------|
| bounded exact `HashSet` of node IDs | `LiveVector::contains` (`phv.rs:230`) | exact but only for IDs of one part (`(self.filter)(id) &&`), and it exists only in the partitioned path; no use in the exact (sorter) path |
| bounded exact `HashSet` | `ExactMark` (sorter) | insert-only, no `contains` |
| bounded exact `HashSet` | Bloom filter | forbidden: `mark.rs:17-18` "A mark must never use the filter to skip a part of its walk" |
| bounded set | prolly diff between roots | more code, same effect for the shared-tree case |

**Installation:** none.
**Version verification:** not applicable; no package is installed. Toolchain on this host: `cargo 1.95.0-nightly (fe2f314ae 2026-01-30)` [VERIFIED: `cargo --version`].

## Package Legitimacy Audit

No external package is installed in this phase. Nothing to audit.

**Packages removed due to [SLOP] verdict:** none
**Packages flagged as suspicious [SUS]:** none

## Architecture Patterns

### System Architecture Diagram

```
 ONLINE GC (mounted)                                   REF CHANGE (put_ref, any thread)
 -------------------                                   --------------------------------
 gc thread / `slicefs gc` request                      caller (Phase 33+)
        |                                                      |
        v                                                      v
 wait_for_commit (store.rs:1111)                    validate; read_commit(target) -> NotACommit{id}
        |                                                      |
 gate_exclusive  --- requests wait ---                         v
   gc_begin_full  (touched set starts, G++)         take commit_lock; target == head or named by a
   cells -> file roots                                  registry ref?  --yes--> publish (WAL sync, apply)
   commit_cut  (takes commit_lock briefly)                     | no (raw hash)
   CAPTURE registry copy + head + epoch  <- NEW                v
 drop(gate)                                           s0 = cs.gc_state()   <- NEW (active, G)
        |                                              active? --yes--> Err(GcRunning{id})
        v                                                      | no
 roots = commits of (floor U current) + head                   v
   (commit reads, no gate)                            verify closure of target (walk, no lock)
        |                                              fails? --> Err(TargetUnresolved{id,...})
        v                                                      v
 mark (visited set skips walked subtrees <- NEW)      take commit_lock; gc_state() == s0 ?
        |                                               no --> release, retry once, else GcRunning
        v                                               yes -> publish (WAL sync, apply)
 sweep (packs up to boundary; touched packs kept)
        |
 gc end: touched = None  (lib.rs:2419, 2694, 2717)
 partitioned fallback: the same, once per part; floor reused
```

### Recommended Project Structure
```
crates/chunk-store/src/lib.rs            # + gc_state() probe (active flag, begin counter)
crates/prolly/src/visit.rs               # + visit with a skip callback (checked before a child is loaded)
crates/metadata/src/store.rs             # + GcCapture, gc_roots_from(floor), put_ref protocol, RefChangeError variants
crates/metadata/src/gc/mod.rs            # + seen-set in mark / live_objects_partition, verify_closure, estimate fix
crates/slicefs-cli/src/filesystem.rs     # gc_start_with takes the run floor; capture inside the gate hold
crates/metadata/tests/ref_race_tests.rs  # new: forced interleavings at the store level
crates/metadata/tests/ref_scale_bench.rs # new: #[ignore] bench (REG-06, GC-03)
docs/user/limits.md, docs/design/limits.md, docs/research/ref-scale.md   # numbers and the soft limit
```

### Q1. How each GC path takes its roots today

| Path | Entry (file:line) | When roots are read | Lock or gate at that moment | Reused across exact try and fallback? |
|------|-------------------|--------------------|-----------------------------|----------------------------------------|
| Online exact | `gc_exact_paced` -> `gc_start_with(true)` (`filesystem.rs:2515-2522`) | `self.meta.gc_roots_at()` at `:2460`, after `drop(gate)` at `:2453` | gate exclusive from `:2422` to `:2453` covers `gc_begin_full` (`:2425`), the cells, `commit_cut` (`:2449`); the registry read is after it, under only the short `refs` lock for the copy | no |
| Online partitioned fallback | `gc_online_paced` (`:2491-2510`) -> `run_partitioned(&mut start)` -> `start()` per part (`gc/mod.rs:356`) -> `gc_start_with(false)` | re-read for every part | each part takes the gate, `gc_begin`, `commit_cut` again | no: registry, head and cells are re-read per part; only (head tree, epoch) of the first take is kept (`filesystem.rs:2465`) |
| Offline `gc`, `gc --full` | `gc_report` (`gc.rs:168`): `state.gc_roots` once at `:199`, then `gc_on_open_store(&cs, &roots, full)` (`gc.rs:111`) | once | exclusive store lock (`lock_offline`), no mount, no gate | yes: the exact try and `gc_partitioned(cs, roots)` share `&roots` (`gc.rs:111-129`) |
| Offline partitioned | `gc_partitioned` (`gc.rs:131`) | the caller's `roots` | same | yes (the `start` closure clones the one list) |
| Rehash | `registry.gc_roots(...)` once (`rehash.rs:346`) then `gc_on_open_store(..., true)` | once, from the rewritten state | store lock held | yes |
| Scrub | `state.gc_roots_lenient` once (`scrub.rs:412`) | once | read-only store, no GC | not a GC |
| Mounted `slicefs gc` | `request_gc_mode` -> GC thread -> `run_once` -> `gc_online_paced` (`online_gc.rs:126`) | as the online path | as the online path | as the online path |

Verified: offline paths already have one frozen capture. Only the online paths need work. `gc_roots_at` (WR-06) does not freeze the roots. Its body copies registry, head and epoch under the `refs` lock, builds the roots, and returns `(roots, (head tree, epoch))` (`store.rs:1595-1606`); `gc_start_with` keeps only the pair, with `get_or_insert` (`filesystem.rs:2465`). The run boundary is `take_gc_roots_at` (`filesystem.rs:1352`), called by the GC thread before and after a run (`online_gc.rs:310`, `:319`). [VERIFIED: files read this session]

Quoted from `filesystem.rs:2458-2466`:
```
// The roots come from the registry and the head, nowhere else
// (GC-01). A registry commit that cannot be read stops the GC.
let roots = match self.meta.gc_roots_at() {
    Ok((r, at)) => {
        // The first take of a run is kept: a run can take roots
        // again (the partitioned fallback), and a change between
        // two takes must still count as a change.
        self.gc_roots_at.lock().get_or_insert(at);
```

**Where the single capture goes.** Inside the gate hold in `gc_start_with`, right after `commit_cut` returns (`filesystem.rs:2449`) and before `drop(gate)` (`:2453`): clone the registry, the head and the epoch under the `refs` lock (cheap, no I/O; at most 16,384 entries). Read the commits (the 16k `read_commit` calls) after the gate is dropped: commit objects are immutable and `gc_begin_full` is already on, so the reads are touched. Do not read commits under the exclusive gate: it would block every request. The capture must come after `commit_cut`: that is what orders it after any `put_ref` that was holding `commit_lock` (see Q2). [ASSUMED: the "after `commit_cut`" ordering argument is from code reading; the forced-interleaving tests prove it]

**How the partitioned path reuses it.** The run owner (`gc_online_paced`) keeps `floor: Option<Registry>` for the run and passes `&mut floor` to `gc_start_with`. First part: capture, store the copy as the floor. Later parts and the fallback: capture again for the head and the current registry (inside that part's gate hold), then use `floor U current` for the commit list. Do not key the run on `gc_roots_at: Mutex<Option<..>>`: tests call `gc_start()` many times without `take_gc_roots_at()` and would keep a stale floor (`registry_gc_tests.rs:360-367` does exactly that). Direct `gc_start()` callers use a fresh floor.

**Why a floor and not a closed list (flag A1).** The CONTEXT decision says the frozen list is used for every partition. A strictly closed list is wrong for two things, both read in the code. (a) Each part is a whole GC with a new `gc_begin`, a new boundary and a new `commit_cut` (`gc/mod.rs:356` calls `start()` per part; `gc_run` ends with `touched = None`, `lib.rs:2694`, `:2717`). A commit made between parts is below the next part's boundary and in no old list, so the head must be re-taken per part, as it is today. (b) A ref added between parts (a tag of the head, a clone of a branch) is protected only by the touched set of the part during which it was added; the next part starts a new touched set, so a closed list would let that part sweep the ref's objects. The floor keeps the purpose of the decision (a ref deleted during the run never vanishes from some partitions: it stays in the floor) and adds only what is new. The `gc_roots` function takes two entry sources: the floor and the current registry; `push_commit` already dedups.

### Q2. The GC-02 race, walked and reproduced

Interleaving (current code):
1. GC thread: `gc_start_with`: gate, `gc_begin_full` (`:2425`, touched set starts), `commit_cut` (`:2449`), `drop(gate)`, `gc_roots_at` (`:2460`). The roots are R0 = commits of the registry and the head. Old commit `C_old` (a parent of the head, or the commit of a ref deleted a minute ago) is not in R0.
2. Caller: `put_ref(tag -> C_old)` (`store.rs:1487`): `read_commit(C_old)` (`:1490`) reads the commit object through `ChunkStore::read`, which touches the ID (`chunk-store/src/lib.rs:3341`: `inner.touch(*id);`). Only the commit object is read. Its tree `T_old` is never opened. Then `commit_lock` (`:1496`), WAL record synced, `registry.apply_put` (`:1513-1516`). `put_ref` never takes the gate.
3. GC mark walks only the trees of R0. Sweep (packs up to `boundary`) deletes every object that is neither in the live set nor touched: the nodes of `T_old`. The commit object survives (touched).
4. Next GC: `gc_roots` reads `C_old` fine, then the mark opens the tree root and fails. Every later GC, scrub and rehash refuse.

Reproduced with a throwaway test (`gc_begin_full`, roots taken, `put_ref(tag -> A)`, `live_objects_exact`, `gc_finish_full`; 3,000-file bulk store; not committed): `tag commit object readable: true; tree nodes of the tag: 89 total, 28 missing`, then `next mark: ERR corrupted data: root node ObjectKey([30, 136, ...]): object not in the store`. [VERIFIED: ran this session]. Note this refines the review text of WR-02 ("MissingCommit on every call"): after the part-1 fix the commit survives and the tree is what is lost.

Facts the spike relies on (all read this session):
- A read touches. `ChunkStore::read` touches under the store lock (`lib.rs:3341`), and `put` of an existing object touches (`:1902`, `:1934`). `read_commit` goes straight to the chunk store through `r.chunk_store()` and `FileReader` (`commit.rs:168-178`), not through the metadata node cache, so it touches. [VERIFIED]
- `contains` does not touch: `matches!(self.index.get(id), Ok(Some(_)))` (`lib.rs:3447-3449`). `touch` is a private method of `Inner` (`lib.rs:4086`). [VERIFIED]
- The leaf chunk IDs of a file value are listed without being read: `for_each_file_object` calls `f(e.id)` for each entry and loads only internal nodes (`chunk-store/src/file.rs:333-346`). The mark never reads content chunks either. [VERIFIED]
- A pack with an object touched during the GC is not rewritten: `lib.rs` doc of the sweep, step 5: "the plan of a pack that holds an object put or read during the GC (also during an earlier group) is dropped (that pack does not change)". [CITED: doc comment at `chunk-store/src/lib.rs:2450-2453`, read, not executed under fault injection]
- A completed sweep can leave a garbage state partly present (a pack with at least half its bytes live gets holes; stops and errors leave earlier groups done): so "the root commit and tree root exist" does not prove the closure exists. [CITED: same doc comment, "The groups before it are done"]
- GC is exclusive against GC: `gc_begin`, `gc_abort` and the whole `gc_finish` take `self.gc` (`lib.rs:1211`, `:2263-2264`, `:2417-2418`). Between parts of a partitioned GC, `touched` is `None`.
- `commit_cut` -> `begin_commit` takes `commit_lock` (`store.rs:1195-1197`) and `put_ref` / `del_ref` take it (`:1496`, `:1523+`). `commit_lock` is `Rank::Rename` (`store.rs:490`): never take it twice on one thread.

### Spike: four protocols compared

| | A. publish, then verify (CONTEXT default) | B. verify and publish under `commit_lock` | C. verify first, publish after a generation recheck (recommended) | D. GC adds late refs before sweep |
|---|---|---|---|---|
| Exact against the race | only if the verify touches every object of the closure. It cannot touch leaf chunks with today's API (`contains` no touch, `touch` private); a new `ChunkStore` call is needed | yes | yes (argument below) | the mark phase yes; after the last drain the sweep still runs for minutes, so it needs a refusal for that phase anyway |
| Publishes something unverified | yes: a crash between publish and verify leaves a durable ref whose tree may be partly gone; every later GC fails (the WR-02 stuck state) | no | no | no |
| Rollback | must restore the old entry on a failed move (delete drops the old target) | none | none | none |
| Lock held during the O(state) walk | none | `commit_lock` for the whole walk: 4.0 s per 1M files measured; blocks every commit and GC start | none | none |
| Raw-hash ref asked for DURING a GC succeeds? | yes, if the closure is still whole when walked and every object (leaf chunks too) is touched; needs the new touch call | yes (after the walk) unless refused for the GC | **no**: refused with `GcRunning`; after the GC the state is usually gone (a retry gives `TargetUnresolved`) | during the mark only; the sweep window is still refused |
| Effect on the running GC | every touched object keeps its pack from being rewritten, so a closure walk of a big state makes the sweep a near no-op | none | none | extra mark pass over late roots, new machinery in `OnlineGc` |
| New code | chunk-store touch call + walker + rollback | walker + a GC flag | walker + 15-line `gc_state()` probe | `OnlineGc` late-root drain + seal + refusal |
| Verdict | reject | works, worse than C | **choose** | reject (C plus more machinery) |

**Protocol C in full.** `put_ref(entry)`:
1. Existing: `validate`, `read_commit(target)` (error `NotACommit{id,...}`). Add the `name` property to the message when present.
2. Under `commit_lock` and `refs`: if `target` is the head commit, or equals the target of any ref in the current registry, take the free path: publish as today. No walk, no GC check. (Rule R1.)
3. Otherwise (a raw hash): `s0 = cs.gc_state()`; if `s0.active`, return `GcRunning{id}`. Walk and check the closure of the commit's tree and of the commit itself with no lock held; failure returns `TargetUnresolved{id, target, reason}`.
4. Take `commit_lock`. Read `cs.gc_state()` again. If it is active or its begin counter differs from `s0`, release and retry once from step 3; a second miss returns `GcRunning{id}`. Else do the existing cap checks, `log_registry_change`, `apply_put`.

Why C is exact (the cases, using that `gc_begin*` precedes the capture, and the capture follows `commit_cut`, which takes `commit_lock`):
- Publish done before the GC's `commit_cut` gets `commit_lock`: the ref is in the capture, so its target is a root.
- Publish after it: `gc_begin*` already ran (it is the first step of the gate hold), so the recheck at step 4 sees `active` or a new counter, and the ref is refused. The `commit_lock` handoff orders the two.
- A GC that ended before step 3: its deletions are done and the walk sees them (fails, names the ref).
- Verified closure, no GC from step 3 to step 4, GC later: the ref is in its capture.
- R1 is safe at any time. A ref in the registry at capture is in the snapshot. A ref added after capture entered by R1 or by step 4; by induction its target is protected, or it is a commit made after `gc_begin*`, whose objects were put during the window and are touched. If no GC runs, every ref's closure is intact (the invariant of the store).

Cost of the walk (measured): one mark walk of a 1M-file state is 4.05 s. The verify is that walk with an existence check on each ID produced (`contains`, an index lookup, no touch needed because no GC may run) and no sorter. [VERIFIED for the 4.05 s: scratch run; the `contains` sink is a design]

**What UX does C give.** A tag of the head, a clone of a branch or of a tag never waits and never walks (R1). A raw hash is refused with `GcRunning` while a GC runs and verified otherwise. Phase 33 and the Phase 35 spool can retry. If the owner wants a wait instead of a refusal, add a wait on a "GC ended" signal in step 3; that is an add-on (open question 1).

**What C gives up (needs the owner's OK, A2).** Under C a ref made from a raw hash while a GC runs is never made. No ref points at a swept state and no object of a ref is lost, which is what criterion 2 protects ("never loses objects"). But the state the caller wanted is not rescued: the running GC sweeps it, and a retry or a wait ends in `TargetUnresolved`. The common raw-hash case is a pin on an old commit of a branch's history (garbage: no ref reaches it). Only A (with a touch call that also reaches the leaf chunks) or D (during the mark only) can make such a ref succeed while a GC runs, and both cost new machinery and, for A, an unverified ref on disk after a crash. The deferred grace period of CONTEXT is the other way to rescue such a state, and it stays deferred. If the owner reads criterion 2 as "the ref is made and kept", choose A with a chunk-store touch call and accept its defects; if it reads as "no ref ever points at lost objects", C meets it.

### Hook points for deterministic tests (no sleeps)
1. **Between capture and mark/sweep.** `fs.gc_start()` returns after the capture and `fs.gc_content(&gc, boundary, &stop)` runs mark and sweep (`filesystem.rs:2404`, `:2572`). Existing tests already act between them (`registry_gc_tests.rs:338-341`). Use for: raw-hash `put_ref` during a GC is refused; R1 refs, moves and deletes during a GC lose nothing.
2. **Inside the mark and sweep.** `GcPacer::at_safe_point` runs between roots and between files in the mark, and before each group of 32 packs in the sweep (`chunk-store/src/lib.rs:436-443`). Pass a pacer that runs a closure at the Nth call to `gc_online_paced(full, &stop, &mark_pacer, &sweep_pacer)` (`filesystem.rs:2491`). No production change.
3. **Between verify and publish.** New `#[doc(hidden)]` setter on `DictMetadataStore` for a `Box<dyn Fn() + Send + Sync>` called after the walk and before `commit_lock` is taken (a file-system GC run inside the hook calls `commit_cut`, which takes that lock, and `commit_lock` is not re-entrant), in the style of `set_flush_hook` and `commit_fault` (`store.rs`, `injected_fault`). A test runs a whole GC (exact, full) inside the hook; `put_ref` must then fail with an error naming the ref, and the registry and the segments must be unchanged. Without the recheck the ref would be published over a swept closure; this test fails on the naive order.
4. **Between parts.** `run_partitioned_with(cs, parts, ...)` is private (`gc/mod.rs:339`); make it `#[doc(hidden)] pub` so a test can force 2 or 3 parts with a `start` closure that changes refs between calls. `run_partitioned` always computes 1 part for a small store (`partition_count`).
5. **Store-level without a file system.** `gc_begin_full`, `gc_roots`, `live_objects_exact`, `gc_finish_full` as in `crates/metadata/tests/gc_prolly_tests.rs:290-297` (`full_gc_registry`) and the `bulk_loaded` fixture (`:240-253`, real per-op log and attached registry).

### Error for a target that does not resolve
`RefChangeError::NotACommit { id, target, reason }` already prints `registry change refused: ref {id}: target {target} is not a commit: {reason}` (`store.rs:407-408`). `{id}` is the UUID (`registry.rs:79-89`). Add two variants in the same style: `TargetUnresolved { id, target, reason }` (the closure walk failed) and `GcRunning { id }`. Include the `name` property in the text when the entry has one, so the CLI of Phase 33 can show a human name. [VERIFIED: variant text read]

### Q3. GC-03: how the mark walks roots, and what already exists

- `mark` (`gc/mod.rs:149-217`) pushes the file roots, then for each root runs `for_each_referenced(&mut io, root, ...)`. A tree node (`Ref::Tree`) goes straight to `add` (the exact live set); every other key goes to a disk sorter and is read back one by one. `live_objects_partition` (`:262-322`) does the same into a perfect-hash `LiveVector`, and skips a file value that the vector has marked (`live.contains`). [VERIFIED]
- `for_each_referenced_lenient` (`store.rs:2199`) reads the root record, calls `walk_tree` for the 5 maps (`store.rs:2083`), which uses `prolly::visit` with an uncached context. `prolly::visit` (`prolly/src/visit.rs:31-60`) calls `f` once per node occurrence, parent first; "A node that two parents share is visited once per parent"; a `false` from `f` stops the whole walk; the child is loaded by `load_child` before `f` sees it. So there is no way to skip a subtree today. [VERIFIED]
- Dedup today: `GcRoots::push_commit` (`gc/mod.rs:37-43`) keeps one tree key once (`Vec::contains`). N refs on one commit cost one walk. N refs on N different commits whose trees differ in one path each give N roots that are each walked in full. The test `tag_roots_cost_one_walk_each` (`gc_prolly_tests.rs:374`) pins both: 50 tags on one commit give one root; two roots cost `two >= 2 * one - 5` nodes ("each root is walked in full"). That assertion must be flipped by the fix. [VERIFIED]
- Is there a live set usable as a visited check? No for the exact path: `ExactMark` is an insert-only sorter. `LiveVector::contains` is exact but only for IDs inside the part (`(self.filter)(id) && ...`, `phv.rs:230-232`); in a one-part run it covers all IDs, but the exact path (the normal one) has no such structure. The Bloom `LiveFilter` must never be used to skip (`mark.rs:17-18`). So a new, separate, exact, bounded set is needed. [VERIFIED]
- Memory rule: record only internal nodes (level >= 1). Their count is about the leaf count divided by the fanout, so a few hundred to a few thousand at 1M files. Keep the set in a `HashSet` that grows to a fixed cap and then stops inserting (still exact: a miss only means "walk it again"). Key one set per map (5 sets), because the leaf callback differs per map (manifest leaves list content; the others only validate). Pre-order insertion means that beyond the cap the right part of the first tree is not recorded; document that the cost degrades toward one walk per ref past the cap. Pick the cap by bytes (for example 16 MiB), a constant, not a function of the store. [ASSUMED: sizing; the owner's RAM budget decides (open question 2)]

**Where to skip, exactly.** Add `prolly::visit_skipping(ctx, root, skip, f)` where `skip(&ObjectId, level) -> bool` is asked with the child ID and level taken from the parent entry before `load_child` (`visit.rs:52-53`), so a skipped subtree costs no read at all, and also for the root. In `walk_tree` give it a set that inserts at `f` (pre-order, internal nodes). A node can be consulted again only after its first subtree was fully walked, because the graph is a hash DAG and the walk is depth first; any error or stop ends the whole mark, so a node never stays "seen" with an unfinished subtree. Use the skip only in the strict walks (`mark`, `live_objects_partition`), never in the lenient walk of scrub (`scrub_objects`): there an error does not end the walk, and scrub wants every root that reaches a bad object.

Effect on the 5 maps: roots that differ in one edit have identical roots for the maps they did not touch, so 4 of 5 maps skip at the root; in the edited map the changed path is walked and its unchanged siblings at level >= 1 are skipped. The leaves of the changed level-1 node are still walked (their entries are processed; for the manifest map each entry opens a manifest). That is roughly one level-1 node's leaves per map per extra ref, instead of the whole map. [ASSUMED: expected cost per extra ref in the tens of milliseconds at 1M files; the bench measures it]

**A second cost that the visited set does not fix: the temp-space estimate.** `check_temp_space` (`gc/mod.rs:95-116`) adds `referenced_estimate` of every meta root into `keys` and asks for `KEY_BYTES * (keys + keys.min(objects))` bytes. At 10,000 distinct roots of a 1M-file state that is 10,000 x about 2.1M keys, about 690 GB, so the exact GC fails the space check (when `gc_free_space` and `gc_tmp_dir` are set; `gc_temp_space_check` returns `Ok` otherwise, `lib.rs:2385-2392`) and falls to the partitioned GC, which walks every root in full as well. With the visited set the sorter also receives only the distinct keys. Change the estimate to the largest single root plus a small constant per other root (the doc already says "the estimate can be low ... each write of a temp file checks the space again"). Add a unit test with 100 roots. [VERIFIED: code read; arithmetic mine]

### Measured numbers (this session)

Machine: macOS host, `cargo test --release`, a temp directory on the local disk, per-op write log (`F_FULLFSYNC` on each sync). Store: `testkit::bulk_store`, `BulkSpec { files: 1_000_000, dirs: 1_000, xattr_every: 10, refcounts_per_file: 1 }`, 30,290 objects. The throwaway test was removed; the numbers below are what the bench of this phase must reproduce and extend.

| Step | Result |
|------|--------|
| `bulk_store` of 1,000,000 files | 2.55 s |
| one `commit` after a one-manifest edit (empty registry) | 84-105 ms |
| mark of 1 distinct root | 4.05 s |
| mark of 2 distinct roots | 7.98 s |
| mark of 6 distinct roots | 23.97 s |
| `put_ref` (one synced record), at 1, 100 and 10,000 refs | about 21-26 ms each (211 s for 10,000) |
| checkpoint, 1 / 100 / 10,000 refs | 80 B / 7,496 B / 768,896 B (80.0 / 75.0 / 76.9 B per ref) |
| commit time with 1 / 100 / 10,000 refs, 1M-file store | 85-106 ms / 85-107 ms / 97-103 ms (3 commits each) |
| same on a 1,000-file store | 84-105 ms / 84-127 ms / 98-103 ms |
| `gc_roots` with 10,000 refs on one commit | 36-42 ms (one commit, so `push_commit` dedups; not the worst case) |
| `GcRoots::push_commit` of 10,000 / 16,384 distinct pairs | 281 ms / 753 ms (quadratic: `Vec::contains`) |

[VERIFIED: scratch runs of this session; the scratch files were deleted before the commit]. Extrapolation, not measured: 100 distinct roots about 400 s; 10,000 distinct roots about 40,000 s (11 hours) for one GC mark, before the fix.

The mark is not helped by a warm cache: the walk uses an uncached context (`walk_tree` "no cache"), and two roots cost twice one. The first run is not a cold-cache outlier.

### Q3 bench design (GC-03 and REG-06)

Two shapes of N refs:
- (a) N refs on one commit: already one walk (`push_commit`). Report it once, as the baseline that is already fine.
- (b) N refs on N distinct commits that share a 1M-file state: make each by one small edit plus `commit_head()` (about 0.1 s each with a real log; 10,000 of them about 17 minutes). This is the case that costs.

Fixture: reuse `metadata::testkit::bulk_store` (streams five prolly builders; no FUSE; 2.55 s for 1M files) and the `bulk_loaded` shape of `gc_prolly_tests.rs:240-253` (`attach_refs` + `create_wal(WalConfig::PerOp, dir, 1)`). Per ref: `put_value` + `set_manifest` of one inode + `commit_head()` + `put_ref(tag at that commit)`.

Why not `scripts/gc-memory`: it drives the CLI (`seed`, `gc`, `rehash`) in Docker and measures peak RSS, and no CLI command makes a second ref before Phase 33, so it cannot build N distinct roots or time the mark per root. Reuse only its idea (record the machine and the method in `docs/research/`).

Where: **one ignored test binary** `crates/metadata/tests/ref_scale_bench.rs`, run by hand: `cargo test --release -p metadata --test ref_scale_bench -- --ignored --nocapture`. Not a `benchmarks/` crate: the fixture and the store types are `metadata` test APIs, a new workspace member buys nothing. Parameters by environment variable (`REFS=1,100,10000`, `FILES=1000000`) so a short run is possible. Print a markdown table. Time of a full run by hand: setup of 10,000 refs is about 20 minutes (commits plus synced `put_ref`) on macOS; marks after the fix are expected in the minutes range; before the fix 100 refs is about 7 minutes and 10,000 is not run (extrapolate from the slope of 1, 2, 6 and 100 and label it so). Run once before the fix (1 and 100, plus the slope) and once after (1, 100, 10,000). Record in a new `docs/research/ref-scale.md` (method, machine, table, same style as `docs/research/gc-memory.md`), and put only the soft limit and the headline numbers in `docs/user/limits.md`. Linux (Docker) numbers differ from macOS (`fsync` cost); label the platform. [ASSUMED: the Linux numbers]

### Q4. REG-06

Bytes per ref come from the encoding: each entry is `4` (length prefix) + `MIN_ENTRY` + `33` if a parent + `sum(1 + key + 2 + value)` per property. `MIN_ENTRY = 16 + 1 + 1 + KEY_BYTES + 8 + 2` (`registry.rs:98`) = 61 bytes, so the smallest ref is 65 bytes in the checkpoint. A ref with one short `name` property measured 76.9 B. A ref with a 100-byte name and a parent is about 200 B. So 10,000 refs are 0.77 MB (measured) to about 2 MB (long names and parents); the hard cap of 16,384 refs gives 1.26 MB at 77 B each. `MAX_CHECKPOINT_BYTES` is `32 << 20` and `MAX_REFS` is `16_384` (`registry.rs:103`, `:110`). The checkpoint is encoded and written inside every `RootUpdate`. [VERIFIED: registry.rs read; measured]

Result: commit time shows no cost from 10,000 refs on this host (flat at about 0.1 s, dominated by the fixed fsyncs of a commit). So the soft limit needs no change and no fix: "no prolly registry" (CONTEXT) stands. What to write in `docs/user/limits.md`:
- Replace the bullet at `docs/user/limits.md:133-134` ("The ref registry ... is held whole in RAM. The soft limit is about 10,000 refs; no test measures it.") with the measured numbers: 10,000 refs = 0.77 MB checkpoint with one short property, written in every commit; commit time unchanged at about 0.1 s; hard cap 16,384 refs and 32 MiB checkpoint; state the platform and the date; say that refs with large properties reach the byte cap before the count cap.
- After the GC-03 fix, add what a GC with many refs costs (from the bench).
- Update `docs/design/limits.md:22` (table row) and `:78-85` (the bullets "Limit to note" and "With N refs the GC mark visits up to N times the node count of one tree; shared subtrees are not skipped yet (owner decision of Phase 26 ...)": this last sentence becomes false after the fix).
- Also note: `push_commit` is quadratic (753 ms at 16,384 distinct refs per root take). It runs once per GC and once per part, outside the gate. Measured; no fix (no value at this size).

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| "Is a GC running or did one begin?" | a metadata-level flag with an RAII guard over every GC exit | a `ChunkStore::gc_state()` read of `touched.is_some()` and a begin counter | the chunk store already clears `touched` on every end and error path (`lib.rs:2419`, `:2694`, `:2717`); a second flag would need a guard on 5 exit paths of `filesystem.rs` |
| Closure walk of a raw target | a second tree walker | the walker of the mark (`for_each_referenced` + `for_each_file_object`) | one definition of "reachable" |
| Visited set for the walk | a Bloom filter, or an unbounded map | capped `HashSet`, one per map | Bloom is forbidden by `mark.rs:17-18`; unbounded breaks the RAM rule |
| Late-ref hand-off to the GC | a drain-and-seal protocol in `OnlineGc` | refusal during a GC for raw hashes | exactness without new GC machinery |

**Key insight:** every shortcut here fails at the same place: a read touches an object, a listing does not. Anything that must protect content has to be in the root set or has to be refused while a GC runs.

## Common Pitfalls

### Pitfall 1: Verifying a closure by walking it and calling that protection
**What goes wrong:** the walk reads manifest nodes (touched) but not the leaf chunks (listed only), so the sweep deletes the chunks of a file whose manifest survived.
**How to avoid:** do not rely on touching. Verify before publishing and refuse during a GC (protocol C).
**Warning signs:** a test that checks only that tree nodes survive.

### Pitfall 2: A closed frozen list across parts
**What goes wrong:** the head or a ref added between parts is in no list and below the new boundary; a later part sweeps its objects.
**How to avoid:** a floor plus the current registry and the head per part (A1). Test with `run_partitioned_with(parts = 2 or 3)`.

### Pitfall 3: Capturing before `commit_cut`
**What goes wrong:** a `put_ref` that already checked "no GC" and is about to publish is not ordered against the capture; its ref is neither in the capture nor refused.
**How to avoid:** capture after `commit_cut` in the same gate hold (`commit_cut` takes `commit_lock`, which `put_ref` holds from check to publish). Put a comment on the line that states the order.

### Pitfall 4: Moving `gc_roots_at()` above `drop(gate)` as is
**What goes wrong:** `put_ref` takes `commit_lock`, not the gate, so the gate does not exclude it. It also puts up to 16,384 `read_commit` calls under the exclusive gate (all requests wait).
**How to avoid:** clone under the gate, read commits after it (the design above).

### Pitfall 5: Using the skip in scrub
**What goes wrong:** `for_each_referenced_lenient` goes on after an error; a node marked seen with a failed subtree hides damage on the second root.
**How to avoid:** skip only in the strict walks; pass no skip hook from `scrub_objects`.

### Pitfall 6: The old test asserts the cost
**What goes wrong:** `tag_roots_cost_one_walk_each` asserts `two >= 2 * one - 5` (`gc_prolly_tests.rs`, "each root is walked in full"). It fails after the fix.
**How to avoid:** change it in the same plan as the fix to assert the new count and that the live set is identical (the set of marked IDs with the skip equals the set without it).

### Pitfall 7: The memory test
**What goes wrong:** `gc_mark_heap_does_not_grow_with_the_map` (`gc_prolly_memory_tests.rs:94-103`, cap `2 * 2_086_967`) measures the heap of the mark at 50,000 and 200,000 files and needs growth under 25% plus 2 MiB. A visited set that grows with the store breaks it.
**How to avoid:** record internal nodes only and cap the set; at 200,000 files the set is small. Run this test after the change.

### Pitfall 8: The temp-space estimate
**What goes wrong:** with many roots the exact GC is refused for "no room" even though the visited set made the mark small.
**How to avoid:** change the estimate in the same plan as the visited set.

### Pitfall 9: Rollback of a moved ref
**What goes wrong:** only if publish-then-verify is kept: a failed verify of a move deletes the ref and drops its old target.
**How to avoid:** protocol C has no rollback. If A is chosen by the owner, restore the previous entry.

## Code Examples

### The probe (chunk-store), sketch
```rust
// chunk-store/src/lib.rs, next to gc_abort (lib.rs:2417). `begun` is a new counter in Inner,
// bumped in gc_begin and gc_begin_full.
pub struct GcState { pub active: bool, pub begun: u64 }
pub fn gc_state(&self) -> GcState {
    let inner = self.inner.lock();
    GcState { active: inner.touched.is_some(), begun: inner.gc_begun }
}
```
[ASSUMED: shape. `touched` is `Some` from `gc_begin*` to the end of `gc_finish*` or `gc_abort`, including the sweep: `gc_run` replaces it with `Touched::exact()` (`lib.rs:2592`).]

### The skip hook (prolly), sketch
```rust
// prolly/src/visit.rs: in the child loop of visit_node, before `load_child` (visit.rs:52-53).
// The child level is `level - 1` and the child ID is `c.id`, both known from the parent entry.
for (i, c) in children.iter().enumerate() {
    if level - 1 >= 1 && skip(&c.id) {
        continue; // an internal node whose subtree was already walked in this mark
    }
    let l = node::load_child(ctx, &READ_CFG, level - 1, c, child_lo)?;
    ...
}
```
[ASSUMED: shape; the real code decides the level test. `NodeVisit.level` is 0 for a leaf (`visit.rs:14-23`).]

### Forced interleaving at the store level, sketch
```rust
// crates/metadata/tests/ref_race_tests.rs (new)
let (dir, cs, spec, store) = bulk_loaded(3_000);          // as gc_prolly_tests.rs:240
let a = store.commit_head().unwrap();                      // A: will become garbage
change_and_delete(&cs, &spec, &store, 1);                  // as gc_prolly_tests.rs
store.commit().unwrap();                                   // head moves
let _g = cs.gc_begin_full().unwrap();                      // a GC is running
assert!(matches!(store.put_ref(tag_on(a)), Err(RefChangeError::GcRunning { .. })));
cs.gc_abort();
```
[ASSUMED: shape. `GcRunning` and `put_ref` as `Result<_, RefChangeError>` with that variant do not exist yet; `tag_on`, `bulk_loaded` and `change_and_delete` are helpers of `gc_prolly_tests.rs` to copy into the new file.]

## State of the Art

| Old Approach | Current Approach | When Changed | Impact |
|--------------|------------------|--------------|--------|
| roots read after the gate is dropped, per part | one capture in the gate hold, floor for later parts | this phase | closes P2 race 1 and 3 |
| `put_ref` checks only that the target is a commit | target named by a ref/head is free; raw hash verified and checked against GC | this phase | closes P3 and WR-02 part 2 |
| each root walked in full ("accepted cost of snapshots", Phase 26) | bounded visited set on internal nodes | this phase | cost per extra ref falls from a full walk to a changed path |

**Deprecated/outdated:** the claim in `docs/design/limits.md` that shared subtrees are not skipped, after the fix. The sentence "put_ref ... races a running online GC" in `31-REVIEW.md` WR-02 (resolved by this phase).

## Runtime State Inventory

Not a rename or migration phase. Skipped on purpose. (No store format change: the records are untouched. The new error variants and the probe are in memory only.)

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | The "frozen list" of GC-02 must be a floor plus the current registry and the head per part, not a closed list. This deviates from the wording of the locked decision and needs the owner's confirmation. | Q1 | If the owner insists on a closed list, a head commit or a ref made between parts of a partitioned GC can lose objects. |
| A2 | Refusing a raw-hash ref while a GC runs (`GcRunning`) meets criterion 2: no ref ever points at lost objects. The cost is that the wanted state (for example an old commit pinned from history) is not rescued from the running GC. | Spike | If the owner wants the ref to be made and the state kept during a GC, protocol A (with a chunk-store touch call) or D is needed, with their defects; a wait does not help. |
| A3 | The cap of the visited set (about 16 MiB) and "internal nodes only" fit the owner's RAM budget for 1B-file stores. | Q3 | Past the cap the cost degrades toward one walk per ref. |
| A4 | Expected cost per extra ref after the fix is tens of milliseconds at 1M files. | Q3 | The bench may show less gain; then record the number and a documented limit. |
| A5 | `ChunkStore::gc_state()` is read-safe: `touched` is `None` after every GC end and error path (comments `lib.rs:2417-2419`, `:2694`, `:2717` read, not executed under fault). | Spike | A leaked `Some` would refuse raw refs until the next GC; the test with an aborted GC covers it. |
| A6 | Linux and macOS numbers differ; the measured table is macOS. | Measured | The documented soft limit must name the platform. |
| A7 | The sweep doc comment ("a pack that holds an object put or read during the GC ... does not change") holds for every sweep path (exact, full, partitioned). | Spike | The protocol C does not depend on it (it refuses instead of touching), but test 3 relies on the sweep deleting the closure to show the failure. |

## Open Questions

1. **Refuse a raw-hash ref during a GC (C), or make it and keep the state (A)?**
   - What we know: C is exact, publishes nothing unverified, and needs no content touch. It cannot rescue a state that the running GC will sweep; a wait does not change that. A can, but needs a new chunk-store touch call, walks and touches the whole closure (the sweep then frees little), and can leave an unverified ref after a crash.
   - What's unclear: how the owner reads criterion 2, and whether pinning an old commit during a GC is a case that matters.
   - Recommendation: C, with a clear error. Pin before the GC or retry after; a state that no ref held at GC time was garbage anyway.

2. **Size of the visited-set cap.**
   - What we know: internal nodes are about 1% of leaves; 1M files need a few thousand entries.
   - What's unclear: the RAM the owner allows the mark at 1B files.
   - Recommendation: a constant of 16 MiB, documented; change if asked.

3. **Should the closed-list wording of the roadmap be updated?**
   - Recommendation: yes, to "the frozen capture is the floor of every part" when the plan is made, with the owner's OK (A1).

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| cargo / rustc | all tests, the bench | yes | cargo 1.95.0-nightly (2026-01-30) | none needed |
| Docker (OrbStack) | `run.sh test` full suite | yes | client 29.8.2, context orbstack | host `cargo test` per crate for quick runs |
| ~20 min of wall time and ~1 GB disk | the 10,000-ref bench | yes | by hand only | `REFS=1,100` short run |

**Missing dependencies:** none.

## Validation Architecture

`.planning/config.json` has `workflow.nyquist_validation: true`.

### Test Framework
| Property | Value |
|----------|-------|
| Framework | Rust `cargo test` (libtest), `proptest` in places; Docker for the full Linux suite |
| Config file | workspace `Cargo.toml`; `.cargo/config.toml` |
| Quick run command | `export PATH="$HOME/.cargo/bin:$PATH"; timeout 600 cargo test -p <crate> --test <file> </dev/null` |
| Full suite command | `scripts/docker-linux-test/run.sh test` (always pass a mode) |

### Phase Requirements -> Test Map
| Req ID | Behavior | Test Type | Automated Command | File Exists? |
|--------|----------|-----------|-------------------|-------------|
| GC-02 | one capture in the gate hold; later parts use floor + current + head; a ref deleted mid-run keeps its objects; a ref added mid-run is in later parts | integration | `cargo test -p slicefs-cli --test registry_gc_tests` | extend (add tests) |
| GC-02 | `run_partitioned_with(parts = 2 or 3)` with refs changed between parts loses nothing | integration | `cargo test -p metadata --test ref_race_tests` | new, Wave 0 |
| GC-02 | tag/clone of a named target or the head during a GC: free path, no loss | integration | `cargo test -p slicefs-cli --test registry_gc_tests` | extend |
| GC-02 | raw-hash `put_ref` during a GC: `GcRunning` naming the ref; registry and segments unchanged | integration | `cargo test -p metadata --test ref_race_tests` | new |
| GC-02 | a whole GC inside the verify-to-publish hook: `put_ref` fails and names the ref (fails on the naive order) | integration (hook) | `cargo test -p metadata --test ref_race_tests` | new |
| GC-02 | raw hash of a partly swept state: `TargetUnresolved` naming the ref; nothing published | integration | `cargo test -p metadata --test ref_race_tests` | new |
| GC-02 | `gc_state()`: active during mark and sweep, false after finish, abort and error; counter grows per begin | unit | `cargo test -p chunk-store --lib gc_state` | new |
| GC-02 | WR-06 skip tests stay green | integration | `cargo test -p slicefs-cli --test registry_gc_tests` | exists (`:336`, `:360`) |
| GC-03 | `visit` skip: skipped subtree not loaded; same node set as no skip when nothing repeats | unit | `cargo test -p prolly --lib visit` | new |
| GC-03 | mark of N distinct roots sharing a state: marked set equals the no-skip set; node reads about the distinct count | integration | `cargo test -p metadata --test gc_prolly_tests tag_roots` | exists, flip the assertion (`:374`) |
| GC-03 | temp-space estimate does not add every root | unit | `cargo test -p metadata --lib gc::` | new |
| GC-03 | heap of the mark does not grow with the map | integration | `cargo test -p metadata --test gc_prolly_memory_tests` | exists |
| GC-03 | the lenient walk (scrub) does not skip | integration | `cargo test -p slicefs-cli --test scrub_report_tests` | exists, add a case |
| GC-03, REG-06 | numbers at 1, 100, 10,000 refs on a 1M-file state | bench (by hand) | `cargo test --release -p metadata --test ref_scale_bench -- --ignored --nocapture` | new, Wave 0, `#[ignore]` |
| REG-06 | soft limit and numbers in `docs/user/limits.md` (and `docs/design/limits.md`) | doc check | `grep -n "10,000" docs/user/limits.md docs/design/limits.md` plus a read | edit |

### Sampling Rate
- **Per task commit:** the quick command of the crate touched (a single test binary, under 1 minute; the target directory is large, so a test binary can take several seconds to start).
- **Per wave merge:** `cargo test -p metadata -p chunk-store -p prolly` and `cargo test -p slicefs-cli --test registry_gc_tests --test gc_online_tests --test scrub_report_tests`.
- **Phase gate:** `scripts/docker-linux-test/run.sh test` green before `/gsd-verify-work`. The bench is by hand and not a gate; its numbers are recorded in the docs.

### Wave 0 Gaps
- [ ] `crates/metadata/tests/ref_race_tests.rs`: forced interleavings and the hook (needs the hook setter and the `GcRunning`/`TargetUnresolved` variants first).
- [ ] `crates/metadata/tests/ref_scale_bench.rs`: `#[ignore]` bench.
- [ ] `run_partitioned_with` made `#[doc(hidden)] pub`.
- [ ] `ChunkStore::gc_state()`.

## Security Domain

`security_enforcement` is absent from `.planning/config.json`, so it is enabled.

### Applicable ASVS Categories

| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no | local store; no users |
| V3 Session Management | no | none |
| V4 Access Control | no | the store lock and the mount lock are the model; unchanged |
| V5 Input Validation | yes | the verify walk reads untrusted store data: keep size-gated reads (`read_commit` checks the length before reading, `commit.rs:168-178`; `read_root` checks the root length) and the existing prolly node checks; no allocation from an unchecked count |
| V6 Cryptography | no | hashes unchanged |
| V7 Error handling | yes | errors name the ref id and the target hash; no secret in them |

### Known Threat Patterns for this stack

| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| a hostile or damaged store whose ref target names a huge file | Denial of service | size gate before the read (already in `read_commit`); the verify walk uses the same walkers |
| many refs to exhaust RAM or the root record | Denial of service | `MAX_REFS` and `MAX_CHECKPOINT_BYTES` checks in `put_ref` (kept) |
| a ref to a half-swept state that blocks every GC | Denial of service | closure verified before publish (protocol C) |
| a ref made during a GC that loses data | Tampering (integrity) | free path only for named targets; refusal otherwise |

## Sources

### Primary (HIGH confidence)
- Source files read this session with line numbers: `crates/metadata/src/store.rs` (put_ref `:1487-1518`, `RefChangeError` `:397-420`, `gc_roots_at` `:1595`, `RefState` `:360`, walkers `:2083-2260`), `crates/metadata/src/registry.rs` (`:79-110`, `:381-430`), `crates/metadata/src/gc/mod.rs` (`:37-43`, `:95-116`, `:149-217`, `:262-322`, `:339-373`), `crates/metadata/src/commit.rs:168-178`, `crates/slicefs-cli/src/filesystem.rs` (`:2404-2476`, `:2491-2560`), `crates/slicefs-cli/src/online_gc.rs:296-320`, `crates/slicefs-cli/src/gc.rs:111-200`, `crates/chunk-store/src/lib.rs` (`:1211`, `:2263-2320`, `:2417-2420`, `:2431-2480`, `:2575-2720`, `:3330-3450`), `crates/chunk-store/src/file.rs:333-346`, `crates/chunk-store/src/mark.rs:1-70`, `crates/chunk-store/src/phv.rs:228-232`, `crates/prolly/src/visit.rs:25-60`.
- Test files: `crates/metadata/tests/gc_prolly_tests.rs`, `gc_prolly_memory_tests.rs`, `crates/slicefs-cli/tests/registry_gc_tests.rs`.
- `.planning/` context: CONTEXT.md, REQUIREMENTS.md (GC-02, GC-03, REG-06), ROADMAP.md Phase 32, research SUMMARY.md D2/D12/D13, PITFALLS.md P2/P3/P12/P17, 31-REVIEW.md WR-02/WR-04/WR-06, 31-VERIFICATION.md.
- Runs of this session (macOS, release): two throwaway test binaries (deleted before the commit) that produced the table "Measured numbers" and the race reproduction.

### Secondary (MEDIUM confidence)
- Doc comments of the sweep in `chunk-store/src/lib.rs` (not executed under fault injection).
- `docs/research/gc-memory.md`, `docs/design/limits.md`, `docs/user/limits.md` for the doc targets.

### Tertiary (LOW confidence)
- Cost per extra ref after the fix, Linux timings, the visited-set cap size: estimates marked `[ASSUMED]`.

## Metadata

**Confidence breakdown:**
- Standard stack: HIGH, no new dependency.
- Architecture (protocol C and the floor): MEDIUM-HIGH, argued from code and one reproduction; the forced-interleaving tests are the proof.
- Pitfalls: HIGH, each read in code or run.
- Numbers: HIGH for the macOS run; the 100- and 10,000-root marks are extrapolations and are labelled.

**Research date:** 2026-11-30
**Valid until:** 2026-12-30 (the GC code is moving only in this phase)
