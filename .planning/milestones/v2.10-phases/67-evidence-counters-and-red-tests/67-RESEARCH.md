# Phase 67: Evidence, counters and red tests - Research

**Researched:** 2026-12-24
**Domain:** Rust FUSE file system (SliceFS). Counters for EIO and `Busy` sources, a ctl `stats` request, one S7 evidence run, one red test.
**Confidence:** HIGH for the code map and the plumbing design. MEDIUM for the EVID-04 test seam (one step is unproven). The S7 result is unknown until the run.

All line numbers in this file are from the tree of branch `gsd/phase-67-evidence` (= `origin/develop`, HEAD `e666ad59`), read in this session. The line numbers in `.planning/research/*.md` and in `67-CONTEXT.md` are older. Do not use them.

<user_constraints>
## User Constraints (from CONTEXT.md)

### Locked Decisions

**Transport of live counters to `slicefs stats`**
- A new ctl request `stats` in the existing ctl spool (`crates/slicefs/src/ctl.rs`, schema 1, the same pattern as `Op::Mount`). When a mount of the store is live, `slicefs stats` sends the request and prints a "Live mount counters" section. An older mount answers "does not parse", and `stats` then says that live counters are not available. With no live mount, `stats` prints no live section. Reversibility: costly (it adds an op to the ctl protocol, which other releases of the mount and of the client must understand).
- The counters stay in memory. The mount writes nothing on a timer. Disk is touched only when a user runs `slicefs stats` on a live mount: one small request file and one small reply file, not synced, and removed at once. This is an owner constraint ("in-memory, SSD-friendly"). No periodic counters file.

**JSON shape**
- `slicefs stats --json` gets a nested object `"live": {"busy_sources": {"slot_wait": n, "step_wait": n, "step_tries": n, "request_deadline": n, "gate_deadline": n, "parked_queue_space": n}}`. The `live` key is missing when no mount is live. Later live counters (for example the Phase 72 `steps_dropped` and `step_fallbacks`) go under `live` next to `busy_sources`. Reversibility: costly (`--json` output is a public contract for scripts).

**Decided autonomously**
- [Counters] Plain atomics in one struct that is injected through `App` (no globals, owner DI rule); every path that can give one of the six EIO/Busy results adds 1 at that point.
- [EVID-04] The test reaches a busy manifest-page put through the existing busy-store test seams (for example the seams of `store_busy_tests.rs`), on virtual time (`ManualClock` or events), no real sleeps.
- [EVID-02] The S7 run is `scripts/docker-linux-test/run.sh harness s7_budget_baseline`, seed `1795492903707110156`, `S7_THREADS=4 S7_FILE_MIB=2048 S7_FLUSHER=1`, `LOG_SYNCS` on, stderr and counters kept; the record is appended to `.planning/debug/170-eio-under-load.md`.

### Claude's Discretion
- The names of the Rust items for the counters and the ctl op, provided that the JSON keys above stay as they are.
- How the slowest commit is split into gate, cut and finish (`cs.sync`, journal sync, `commit_branch`). The log lines that exist (`commit_timer.rs:158`, `filesystem.rs:4742`, `[commit-cut] finish_ms`, `[pack] sync`) are the first choice. Add a line only where a part is not yet timed.

### Deferred Ideas (OUT OF SCOPE)
- A Unix socket for live stats (writes zero bytes).
- A periodic counters file in `ctl/`.

Also from CONTEXT.md `<specifics>`: EVID-03 is DONE (test `a_busy_store_at_the_last_release_of_a_replay_loses_no_data`); plan nothing new for it. Append to `.planning/debug/170-eio-under-load.md`; never overwrite old evidence. "No EIO seen" is a valid EVID-02 result; do not change the run to force one. If the EVID-04 test is red: stop, tell the owner, open a bug issue, do not merge a failing test. Code goes through a branch and a PR into `develop` (merge gate: `gh pr checks N` exits 0 and the head contains develop).
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| EVID-01 | Six always-on counters, visible in `slicefs stats`; a virtual-time test forces each source once | "The six sources" table, "Counter plumbing", "ctl stats op", Validation map |
| EVID-02 | One S7 run on current code, recorded in `170-eio-under-load.md`; sources of EIO and flusher errors; commit split gate/cut/finish | "EVID-02 run plan", Pitfalls 4 to 7 |
| EVID-03 | Already done (#792/#793) | Confirmed: test exists at `crates/slicefs/src/mount.rs:4595`. Plan nothing new. |
| EVID-04 | A red test: can a busy manifest-page put install a ZERO digest? | "EVID-04 seam" |
</phase_requirements>

## Summary

The phase adds evidence only. The code needs six `AtomicU64` counters, one new ctl op (`stats`), one new section in `slicefs stats`, and test code. The S7 run is a manual step on Docker Linux.

There is an exact DI precedent for the counters. `App` owns `Arc<Codecs>` and `Arc<Buffers>`. The store opener copies them into `Store` (`crates/slicefs/src/opener.rs:62-66`). The engine and the front read them from `Store`, and the file system reads them back from its chunk store (`filesystem.rs:1968-1971`). Put the counters on this path. Then the engine site needs no new argument, and the roughly 80 bare `SliceFsFilesystem::new(..)` call sites need no new argument either. This path also reaches the S7 harness, which builds its store with `Store::new` and no `App`.

Three of the six sources cannot fire in S7. The harness has no `RequestScope`, no retry park and an unbounded gate (`fs.gate_shared()`). So `request_deadline`, `gate_deadline` and `parked_queue_space` are 0 by construction in the S7 record. The record must say this. A flusher error can never be one of the six either: the flusher treats a busy store as `FlushStep::Busy`, takes the gate unbounded, and skips a cell that has a step in flight. A flusher error is a non-busy store error, and only its stderr line names the cause.

**Primary recommendation:** Add one `BusyCounters` type to `storage-engine`, carry it in `Store` like `codecs`, count at the nine code sites below, answer a new `Op::Stats` in both `StoreHost::route` and `ctl::handle`, and keep the live query out of `store_stats()` (put it in `run_stats`). Land the counters before the S7 run, because the harness prints them.

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| Slot-wait `Busy` count | Engine (`storage-engine` `Writer::store_in`) | Chunk-store front (accessor) | The `Busy` is made only at `writer.rs:1944`. Count at the source. |
| Step wait, step tries, request deadline, gate deadline counts | File system core (`slicefs` `filesystem.rs`) | Retry park (`retry.rs`) | These exits are in `wait_step`, the `STEP_TRIES` loops and `gate_shared_bounded`. |
| Parked-queue space count | Retry park (`RetryPark::admit`) | none | The park, not the pool, gives EIO for the space wait. |
| Counter ownership and DI | Composition root (`App`) | `Store` field, then `ChunkStore` accessor | Same path as `codecs` and `buffers`. |
| Live counter transport | ctl spool (`ctl.rs`, `store_host.rs`) | `stats.rs` client | Only the mount process holds the counters. |
| Stats output (human and `--json`) | CLI command `stats.rs` `run_stats` | none | `store_stats()` also serves `slicefs report`; keep it offline. |
| S7 evidence run | Test harness (`stress_harness.rs`) | `run.sh harness` | In-process, no mount, no FUSE. |

## Standard Stack

### Core
| Library | Version | Purpose | Why Standard |
|---------|---------|---------|--------------|
| `std::sync::atomic::AtomicU64` | std | The counters (`Ordering::Relaxed`) | Same as `FlushCtl` counters (`filesystem.rs:995-1010`) and `Writer::slot_waits` (`writer.rs:293`). |
| `serde` + `serde_json` | workspace | The `Reply::Stats` body and the `--json` object | Already used in `ctl.rs` and `stats.rs` (`crates/slicefs/Cargo.toml:38-39`). |

`storage-engine` has NO `serde` dependency (`crates/storage-engine/Cargo.toml` lists blake3, object-core, pools, storage, zstd). Keep the engine type plain. Make the `Serialize`/`Deserialize` mirror in `slicefs`.

### Supporting
| Item | Purpose | When to Use |
|------|---------|-------------|
| `ManualClock` (`storage-engine/src/manual_clock.rs`) | Virtual time in every new test | All six forcing tests |
| `MemShared::hold_writes` | A busy store | slot_wait test, EVID-04 test |
| `scripts/time-inventory.sh --gate` | Keeps real waits out of tests | Every task that adds a test or a wait |

### Alternatives Considered
| Instead of | Could Use | Tradeoff |
|------------|-----------|----------|
| `Store` field (the `codecs` path) | `Arc<BusyCounters>` as a new argument of `SliceFsFilesystem::new` | About 80 call sites change (counted with grep this session). No gain. |
| `Store` field | A field of `Tuning` | `Tuning` is `Clone + Debug` with public fields built by struct literal in tests. A shared `Arc` inside a "sizes and times" struct is the wrong place. |
| One struct for all six | Engine counter on `Writer` (like `slot_waits`) plus five in `slicefs` | Two places to merge at stats time. The writer also goes away at `close()`. |

**Installation:** none. No new package.

## Package Legitimacy Audit

No external package is installed by this phase. Every item above is a workspace crate, `std`, or `serde`/`serde_json` that `crates/slicefs/Cargo.toml` already uses. The package legitimacy check was not run because there is nothing to check.

**Packages removed due to [SLOP] verdict:** none
**Packages flagged as suspicious [SUS]:** none

## Architecture Patterns

### System Architecture Diagram

```
 write / flush / release / replay / commit requests
        |
        v
 FUSE job (fuse_callbacks.rs: RequestScope 120 s)           S7 harness (no scope, no park)
        |  serve(): gate_shared_bounded ---- None -> EIO  [gate_deadline]
        v
 retry_or_park (retry.rs) --first attempt--> handler
        |   busy EIO + busy mark                              |
        |   park -> RetryPark::admit --deadline--> EIO  [parked_queue_space]
        |   retry thread: limit / deadline -> EIO       [request_deadline, + busy limit, NOT counted]
        v                                                     v
 write_in_cell / setattr_size_open / drain_lined_up / flusher free_dirty
        |  wait_step: expired -> EIO [request_deadline]
        |             no progress or 120 s -> EIO [step_wait]
        |  drops >= STEP_TRIES -> EIO / note [step_tries]
        v
 ChunkStore (chunk-store) -> Writer::store_in (storage-engine)
        |  slot wait over slot_wait -> Error::Busy [slot_wait]  (writer.rs:1944)
        v
 packs on disk / S3

 Counters: BusyCounters in Store.busy  <-- App (built once, like codecs)
 Read path: slicefs stats --> ctl/<id>.req (Op::Stats) --> slicefs-ctl thread
            --> StoreHost::route --> snapshot --> ctl/<id>.res --> client prints
```

### Recommended Project Structure
```
crates/storage-engine/src/busy.rs      # NEW: BusyCounters (6 AtomicU64), BusySnapshot (Copy, plain)
crates/storage-engine/src/store.rs     # Store gets `pub busy: Arc<BusyCounters>` (Store::new makes one)
crates/chunk-store/src/engine.rs       # ChunkStore::busy() -> Arc<BusyCounters>, like buffers() at :899
crates/slicefs/src/app.rs              # Inner gets `busy`; AppBuilder::busy(..) optional; App::busy()
crates/slicefs/src/opener.rs           # store.busy = self.busy(); next to store.buffers at :65
crates/slicefs/src/filesystem.rs       # FlushCtl.busy (Arc), fs.busy_counters(); count at 7 sites
crates/slicefs/src/retry.rs            # RetryPark holds Arc<BusyCounters>; count in admit
crates/slicefs/src/ctl.rs              # Op::Stats, Reply::Stats, handle() arm
crates/slicefs/src/store_host.rs       # route() arm for Op::Stats
crates/slicefs/src/stats.rs            # LiveStats (serde), run_stats live query, human section
```

### Pattern 1: Counter injection (copy the `codecs` path)
**What:** `AppBuilder::build` makes `Arc<BusyCounters>`. `opener.rs` sets `store.busy = self.busy()` after `store.buffers = self.buffers()`. `ChunkStore::busy()` returns `Arc::clone(&self.store.busy)`, like `buffers()`. `SliceFsFilesystem::new` already reads `content.clock()`; it reads `content.busy()` the same way. No signature changes.
**Evidence:**
- `[VERIFIED: crates/slicefs/src/opener.rs:62-66]` `store.clock = self.clock(); store.t = self.tuning().clone(); store.codecs = self.codecs(); store.buffers = self.buffers();`
- `[VERIFIED: crates/slicefs/src/filesystem.rs:1968-1971]` `let (codecs, buffers) = { let io = self.io.lock()...; let store = io.store(); (store.codecs(), store.buffers()) };`
- `[VERIFIED: crates/storage-engine/src/store.rs:523-560]` `pub struct Store { ... pub codecs: Arc<Codecs>, pub buffers: Arc<Buffers>, ... }` and `Store::new` at `:632-648` builds default `codecs` and `buffers`.

**Consequences:**
- In a mount, one `App` owns one counter set. All roots of one store process share it. So `StoreHost::route` needs no summing. `[ASSUMED]` that every root of a host is opened through the same `App` (it is, for the `Joiner`; confirm in the plan).
- The counters also count other stores of the same `App` (the collector store). Say so in the doc comment. It is process-wide evidence.
- The S7 harness opens its store with `Store::new` (no `App`): `[VERIFIED: crates/slicefs-cli/tests/common/mod.rs:166-175]` `new_fs_with_options` calls `branch_front(store, opts)` and `SliceFsFilesystem::new(...)`. It gets its own private counter set, which the fs reads from `content.busy()`. So the harness can print them.
- A test that builds a `Store` by hand (`store_busy_tests.rs` rig) also gets a private set. Assert on `fs.busy_counters().snapshot()` or on `cs.busy()`.

### Pattern 2: Count at the point of the error, not at the busy mark
Count `slot_wait` at `writer.rs:1944`, not in `note_store_busy`. Metadata and commit puts never call `note_store_busy`, and a retried `Busy` would count more than once at the mark.

### Anti-Patterns to Avoid
- **A global or `static` counter.** Owner rule. Tests would also share it.
- **A periodic counters file.** Rejected by the owner (SSD).
- **Calling the ctl query inside `store_stats()`.** `store_stats_with` also serves `slicefs report` (`report.rs:918`, `:1584`) and many tests. Put the query in `run_stats` (`stats.rs`, after `store_stats`). The `StoreStats` literal is built at `stats.rs:357` and again in a test at `stats.rs:660`; both need the new field set to `None`.
- **Gating the live query on `ctl::mode()`.** `mode()` runs `header::check(app, store, Want::Write)` (`ctl.rs:848-863`), which fails on a store that this build can only read. Use `ctl::probe(app, store)` (`Server::Live`), as `ctl.rs:903` and `:926` do.
- **A new real-time wait in the client without a classification line.** See Pitfall 8.

## The six sources (current tree)

`[VERIFIED]` below means: opened with `Read` this session, line range cited, text quoted.

| Counter | Site (file:line) | What ends in EIO / Busy | Count rule |
|---------|------------------|-------------------------|------------|
| `slot_wait` | `crates/storage-engine/src/writer.rs:1943-1944` `[VERIFIED]` `if left.is_zero() { return Err(Error::Busy(t.slot_wait)); }` | `Error::Busy` -> `chunk-store/src/engine.rs:229` `E::Busy(wait) => crate::timed_out("a free upload slot of a pack", wait)` (`[CITED: sed this session]`) -> an `io` error of kind `TimedOut` that `is_store_busy` knows -> `note_store_busy` -> EIO | +1 just before the `return`. Other branches (`background` large packs, `slot_backpressure`) wait with no limit and never give `Busy`. The older `Writer::slot_waits` counts wait turns, not `Busy`; do not reuse it. |
| `step_wait` | `filesystem.rs:741-742` `[VERIFIED]` `if token.progress.load(Ordering::Relaxed) == seen \|\| clock.now().saturating_sub(start) >= STEP_WAIT_MAX { return Err(libc::EIO); }` | EIO, no busy mark, nothing retries it | +1 before the return. One counter for both operands (slice with no progress, and `STEP_WAIT_MAX` 120 s). Constants: `[VERIFIED: filesystem.rs:280,284,288]` `STEP_WAIT = 15 s`, `STEP_WAIT_MAX = 120 s`, `STEP_TRIES = 16`. |
| `step_tries` | `filesystem.rs:3135` (`drain_lined_up`, EIO; its caller prints only), `:3853` (`write_in_cell`, EIO to the FUSE reply), `:4038` (hard-cap loop; only `after_err`, the write stays Ok), `:5068` (`setattr_size_open`, EIO) `[CITED: sed this session]` | Four sites, not three. The brief and CONTEXT name three. | +1 where `drops >= STEP_TRIES` is true, before the return or `break`. Count all four; say in the doc comment that `:4038` does not fail the write. |
| `request_deadline` | `filesystem.rs:721-722` and `:738-739` `[VERIFIED]` `if crate::request::expired() { return Err(libc::EIO); }` (twice, in `wait_step`). Also the deadline part of: `retry.rs:521` (retry thread), `retry.rs:704` (first attempt in `retry_or_park`), `handlers.rs:573` and `:613` (`handle_write_retrying`, `busy_retrying`) `[CITED: sed this session]` | EIO | +1 only when `request::expired()` / `passed(deadline)` is true. See Pitfall 2 for the shared `\|\|`. `request::expired()` is a free function with no state, so count at the call site. |
| `gate_deadline` | `filesystem.rs:2461-2462` `gate_shared_bounded` -> `hold_shared_until`, which returns `None` at `:2582-2584` `[VERIFIED]` `if deadline.passed() { drop(rank); return None; }` | `serve()` (`fuse_callbacks.rs:126-137`) answers `T::fails(EIO)` and does not run the handler | +1 in `gate_shared_bounded` when the result is `None`. Only FUSE `serve` calls it. |
| `parked_queue_space` | `retry.rs:278-279` `[VERIFIED]` `if passed(deadline) { return Err(st); }` inside `RetryPark::admit` (`:261`) | the item is given up, EIO | +1 in this branch only. The branch above it (`if st.closed { return Err(st); }`, `:270`) is a shutdown, not a space wait; do not count it. |

**Correction to CONTEXT.md:** the parked-queue space EIO is in `retry.rs` (`RetryPark::admit`), not in `pool.rs`. The pool's own queue wait (`Pool::submit`, `pool.rs:462`) aborts the process after `SUBMIT_WAIT` 200 s with no progress. It does not give EIO. Do not count it.

### Further EIO / Busy sources that the six do NOT cover (all on the same paths)
1. **The 60 s busy-retry limit** (`STORE_BUSY_RETRY_MAX`, `filesystem.rs:297`). It ends a busy retry with EIO at `retry.rs:521`, `retry.rs:704`, `handlers.rs:573`, `handlers.rs:613`. Each of those four lines is one `\|\|` of "limit passed" and "deadline passed". Each exit prints `the chunk store stayed busy for ... it fails with EIO` (stderr). This is probably the dominant source of a write EIO after a slot `Busy`. No counter exists. See Open Question 1.
2. **Non-busy store errors.** `overlay_base`, `step_io`, `stream_step_in`, `end_padded` each print `content store error: {e}` (`filesystem.rs:2915` `end_padded`, `:2998` `overlay_base`, `:3073` `stream_step_in`, `:3308` `step_io`, `:5024` `setattr`) and return EIO. A busy error prints the same line with the text `waited 10 s for a free upload slot of a pack`.
3. **Silent EIO:** `free_dirty` maps every error of `rebase_cell` to `EIO` (`filesystem.rs:4337` `self.rebase_cell(g, want).map_err(|_| libc::EIO)`), and `set_manifest_digest(...).map_err(|_| libc::EIO)` and `stamp_content` errors print nothing. The `wait_step` exits print nothing too (the new counters now cover them).
4. **Commit errors.** `finish_inner` turns every store error into `MetaError::Corrupted(String)` (`metadata/src/store.rs`, lines near 1337 to 1382). `root commit` prints `commit failed: ...`.
5. **The swallowed put error** of EVID-04 (below).
6. **A flusher error is never one of the six.** `flush_step` (`filesystem.rs:4302-4323`) takes `gate_shared()` with no deadline, skips a cell with `g.stepping.is_some()`, runs on a thread with no `RequestScope`, and maps a busy store to `FlushStep::Busy`: `Err(_) if take_store_busy() => FlushStep::Busy`. A `FlushStep::Failed(e)` (flusher counter `errors`) is therefore a non-busy store error, `forced_fail`, or a silent `map_err`. The `[FLUSH] step of ino=.. failed (errno N)` line (`flusher.rs`) shows only the errno. Pair it by time with the nearest `content store error:` line.

## ctl `stats` op

### Server side
- `Op` is `#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "snake_case")] pub(crate) enum Op` with `Commit {..}` and `Mount {..}` `[VERIFIED: ctl.rs:130-136]`. `SCHEMA` stays 1.
- Add `Stats` (a unit variant). JSON on the wire: `{"schema":1,"id":"..","op":"stats"}`.
- Add `Reply::Stats { busy_sources: BusySources }` (`Reply` has `Committed` and `Mounted`, `#[serde(rename_all = "snake_case")]`, derives `PartialEq, Eq`; the new struct needs the same derives).
- The compiler forces both servers: `ctl::handle` (`ctl.rs:530-540`, `match op`) and `StoreHost::route` (`store_host.rs:451`, `match op`). Answer at once from `route`; no gate and no `RootGate::enter` is needed for an atomic read. In `route` use the counters of any live root (all share one `App`); answer `ctl::ENDING` if no root is left.
- `read_request` (`ctl.rs:795-820`) only applies `check_request_owner` to `Op::Mount`. `stats` is read-only data; leave it without the owner check, or add it if the owner wants (Open Question 4).
- The ctl thread serves one request at a time. A `stats` request waits behind a running `root commit` (which can take tens of seconds). This is the moment the counters matter most. See Pitfall 6.

### Old server
A server of an older release parses the envelope (schema 1) and fails on the op name. Its answer is `Outcome::Error("request <id> does not parse: unknown variant ...")` (`read_request`: `format!("request {id} does not parse: {e}")`). The client sees `Err(text)` from `send`. The existing helper `older_release` (`ctl.rs:1778-1790`) tests exactly `text.starts_with("request ") && text.contains(" does not parse:")`. Do not reuse its message (it says "cannot add a mount"). Write a `stats`-specific check with the same test.

### Client side
- `ctl::send(places, store, op)` (`ctl.rs:1813`) writes `<id>.req.tmp`, renames it, polls `<id>.res` every `POLL` 200 ms, and removes the reply. It does not call `fsync`. This meets the "not synced" rule. It has NO time limit: it loops until an answer or until the server lock goes free.
- `run_stats` flow: call `store_stats` (offline, unchanged). Then `if matches!(ctl::probe(app, store), Server::Live)` send `Op::Stats`. Handle three outcomes without failing the command: reply ok (print), "does not parse" (note "live counters are not available: the mount is an older release"), any other error such as `Gone` (note and go on).
- Human output: a "Live mount counters" section with the six values. `--json`: add `#[serde(skip_serializing_if = "Option::is_none")] pub live: Option<LiveStats>` to `StoreStats` with `LiveStats { busy_sources: BusySources }`. `live` is then absent with no live mount, and absent for an older mount. Put the "not available" note on stderr, never in the JSON.
- Docs: `docs/user/README.md:229` lists the `--json` fields and is checked in CI (`scripts/docs-check.py`). Add `live`. Rewrite the text through `af:plain` (owner rule). The full docs pass is Phase 73 (DOC-01); a one-line field list update is enough here.

## EVID-04 seam (ZERO digest)

**The path** `[VERIFIED: sed this session; lines cited]`:
- `crates/metadata/src/store_io.rs:366-376` and `:181-191`: `put_with` on error stores the first error in `self.failed` and returns `ObjectKey::ZERO` (`NodeWriter` and `StoreIo`).
- `crates/metadata/src/store.rs:1492-1497` `prepare_manifest`: `let digest = intern_manifest(&mut w, blocks); self.kept(w); Ok(digest)`. It never returns `Err`.
- `intern_manifest` (`manifest.rs:23-25`) is `storage.put_with(&mut |cs| write_pages(cs, blocks))`.
- `crates/slicefs/src/filesystem.rs:4858` (`flush_cell`): `Ok((k, self.meta.prepare_manifest(&[k]).map_err(|_| libc::EIO)?))`; then `set_manifest_digest(ino, digest)` and `s.last_committed_root = Some(new)`. The same pattern is in `overlay_base` (`:3010`), `step_io` (`:3327`) and the truncate at `:5113`.
- The kept error fails the next commit once: `begin_put_sync` does `self.put_error.lock().take()` (`store.rs:1010-1015`). The commit after that passes.
- `ObjectKey::ZERO` `[VERIFIED: crates/slicefs-traits/src/key.rs:20-21]` `/// All zero bytes: no object (tag 0 is no hash).` `pub const ZERO: ObjectKey = ObjectKey([0; KEY_BYTES]);`
- `metadata/src/refs.rs:57-64` skips an all-zero value on purpose when it follows links.

**What the red test must show:** after the busy page put, is `ObjectKey::ZERO` the manifest digest of the inode (`fs.meta().manifest_digest(ino) == Some(ZERO)`), and did the flush or fsync still return Ok? If yes, the test is red.

**A seam that makes ONLY the manifest-page put busy (MEDIUM; spike it first).** The reason the data puts of `flush_cell` do not hit `Busy` first is the class of each object:
- `[VERIFIED: crates/storage-engine/src/writer.rs:1413-1418]` `_ if node => Class::Ordinary, n if n >= t.large_object_min => Class::Large, n if n < t.small_object_max => Class::Small, _ => Class::Ordinary,`
- `small_object_max` default is `4 << 10` (`store.rs:426`, `[CITED: sed]`).
- So a file smaller than 4096 bytes has one tail chunk of class `Small`, which goes to the SMALL open pack. The manifest page is a node, so it goes to the ORDINARY open pack. The two classes have separate open packs and share the `seals_in_flight` slots.
- Recipe: (1) fill the ORDINARY open pack to its object cap with both slots held (as `fill_to_the_cap` does for `(4096, 2)` in `mount.rs:4560-4570`); leave the SMALL pack empty; (2) create a file of about 1000 bytes and flush it (`handle_flush`, or `fsync`); (3) the chunk put succeeds, the page put waits `slot_wait` on the `ManualClock` and gives `Busy`.

**Template to copy:** the #793 test `a_busy_store_at_the_last_release_of_a_replay_loses_no_data` (`crates/slicefs/src/mount.rs:4595` to about 4730) has the whole rig: a `ReplayHook` with `hold_writes`, `Tuning { pack_objects: 4, slot_wait: SLOT_WAIT, ..r4_tuning() }`, two helper threads that park two uploads, `fill_to_the_cap`, and `clock.drive(..)`. Its helpers (`ReplayHook`, `r4_*`, `fill_to_the_cap`, `noise`) are private to that test module, so put the new test in the same module. The other choice is `crates/slicefs-cli/tests/store_busy_tests.rs` (`rig()`, `Rig`, `slow_disk`), but its helpers do not fill one class.

**Unproven steps (write them as Open Questions to the executor, not as pattern):**
- That `put_kind` -> `Writer::put_node` -> `put_as(data, true)` gives `node = true` for the page (`writer.rs:1388`, `:1743`). Confirm by reading `put_node`.
- That a deduplicated page does not skip the wait: `store_in` returns early on a dedup hit, so the page must be new content.
- What a read of a ZERO digest returns (not read this session). Assert it only if the test also needs it.

**If the test is red:** stop, tell the owner, open a separate bug issue (the milestone treats the fix as a conditional item of Phase 71). Do not merge a failing test. If it is green, keep it as a regression test and record "not installed" in the phase summary.

## EVID-02 run plan

### Command (from `run.sh` and the harness)
`[VERIFIED: scripts/docker-linux-test/run.sh, `harness)` case]` `run.sh harness <test-name>` passes these variables into the container: `STRESS_SEED`, `S7_FILE_MIB`, `S7_WRITE_MIB`, `S7_COMMIT_SECS`, `S7_SERIALIZE`, `S7_FLUSHER`, `S7_THREADS`, `S7_STORE_WAIT_MS` (and others). It runs `cargo test -q --release -p slicefs-cli --test stress_harness -- --ignored --exact --nocapture s7_budget_baseline`. It mounts nothing.

```bash
STRESS_SEED=1795492903707110156 S7_THREADS=4 S7_FILE_MIB=2048 S7_FLUSHER=1 \
  scripts/docker-linux-test/run.sh harness s7_budget_baseline 2>&1 | tee <run-dir>/s7.log
```
`[VERIFIED: stress_harness.rs:2288,2296,2299]` `env_num("S7_THREADS", 4, 1, 64)`, `env_num("S7_FILE_MIB", 1024, 4, 8192)`, `env_num("S7_FLUSHER", 0, 0, 1)`. `[VERIFIED: stress_harness.rs:310-312]` `fn seed_from_env()` reads `STRESS_SEED`. Other defaults: `S7_WRITE_MIB` 128, `S7_COMMIT_SECS` 30.

### What the harness is (read this before you read the result)
`[CITED: sed of stress_harness.rs:567-585]` `gated()` takes `self.fs.gate_shared()` (unbounded) and calls the handler. `[CITED: grep, stress_harness.rs:2376]` each write is `h::handle_write_retrying(&ctx.fs, || ctx.gated(...))`. There is NO `RequestScope`, NO `RetryPark`, NO pool. The store is opened with `common::new_fs_with_options` (`Store::new`, default `Tuning`, `SystemClock`). So:
- `request_deadline`, `gate_deadline` and `parked_queue_space` are 0 by construction. Write this in the record. Do not call a 0 a finding.
- A write EIO in S7 is one of: the 60 s busy-limit exit of `handle_write_retrying` (a `the chunk store stayed busy for ... the write fails with EIO` line), a `step_wait` or `step_tries` EIO (new counters), or a non-busy store error (a `content store error:` line).

### What is missing for a complete record (test code only, no behavior change)
1. **`LOG_SYNCS` is not on.** `[VERIFIED: grep]` it is a `static AtomicBool` in `chunk-store/src/lib.rs`, set only at `mount.rs:1861` (`chunk_store::LOG_SYNCS.store(true, ...)` in `run_mount`). `run.sh harness` passes no variable for it. Add one line at the top of `s7_budget_baseline`, next to the existing `tune_at_start()` call "as the daemon does at start": `chunk_store::LOG_SYNCS.store(true, std::sync::atomic::Ordering::Relaxed);`.
2. **The counters must be printed.** The S7 `println!` (about `stress_harness.rs:2476`, the `println!("S7 threads=..")` call) prints `fl.errors`, `ctx.fs.store_busy_retries()` and others. Add the six values from `ctx.fs.busy_counters().snapshot()` (name of the accessor is the planner's choice). `slicefs stats` cannot show them: S7 has no mount and no ctl server. So EVID-01 must be merged into the working tree BEFORE the run.
3. **Per-commit times.** The S7 line has only the three maxima, and they need not come from one commit. Print one line per commit in `commit_loop_every` (`stress_harness.rs:997`) from the `CommitTimes` that `timed_commit` returns: `gate_wait`, `hold`, `total`. The slowest commit is then named exactly.
4. **Finish is not split.** Split of the finish part (`finish_inner`, `metadata/src/store.rs:1262`):
   - `[commit-cut] finish_ms=<n> commit=.. parent=..` exists (`filesystem.rs:4648`; format pinned by the unit test at `filesystem.rs:6405` and by `docs/design/write-log.md:238`; do not change it).
   - `[commit-cut] begin_ms=.. relog_bytes=.. relog_ms=..` exists (`filesystem.rs:4787`). This is the cut.
   - `[t=..][pack] sync of N bytes took M ms` exists once `LOG_SYNCS` is on (`chunk-store/src/engine.rs:782-787`). The two `cs.sync()` calls of the finish part (`store.rs` near 1363, and `pre_root_sync` near 1366-1369) each print one. The pre-gate `content().sync()` (`commit_timer.rs:104`) prints one too. Pair by the `[t=sec.ms]` stamps: the two between the `begin_ms` line and the `finish_ms` line are the finish syncs.
   - `CommitStats.presync_ms` (tree apply and node puts) exists but is never printed.
   - NOT timed: the journal sync (`wal/journal.rs:207-210`, `self.drain()` then `self.sync()`) and `cs.commit_branch(...)` (`:212`). The text "Add a line only where a part is not yet timed" applies here: add ONE new stderr line (a new line, not a change of the existing ones) around `wal.commit_head` in `finish_inner`, with `presync_ms`, the head time, and, in `journal.rs::commit_head`, the time of drain+sync and the time of `commit_branch`. `metadata/src` is outside the `time-inventory.sh` scope (`scripts/time-inventory.sh:193` "not converted"), and `finish_inner` already uses `std::time::Instant` (`store.rs:1263`).
5. **Names for the record.** Gate = `CommitTimes.gate_wait`. Cut = `CommitTimes.hold` (also the `begin_ms` line). Finish = `total - gate_wait - hold` = the `finish_ms` line. Inside finish: presync + two `[pack] sync` + head (journal sync + `commit_branch`).

### Time and bounds
Old runs of this exact shape took 244.5 s (failed run) and 106 s (second run) `[CITED: .planning/milestones/v2.2-phases/21-worker-pool/runs/s7-memory-diagnosis.log, lines for base4-2048 and base4-2048-r2]`. A first release build in the container is extra. Owner rule: every foreground wait under 600 s and bounded.
- Warm-up first (small and bounded): `S7_THREADS=1 S7_FILE_MIB=64 S7_FLUSHER=1 scripts/docker-linux-test/run.sh harness s7_budget_baseline` in the background, to build and to check that the new lines print.
- Then the real run with `run_in_background`, wrapped in `timeout 1800`, and a bounded wait loop with a limit (the harness watchdog is 60 min: `stress_harness.rs` `watchdog(Duration::from_secs(60 * 60), seed)`). Do not poll without a limit.
- Run one test per call and nothing else beside it (`run.sh` says the recorder is process-global).
- Environment: image `slicefs-fusetest` exists; the target volume for this tree is `slicefs-target-4026934643` (the `cksum` of the repo path gives the same number); the Docker VM has 373 GiB free (checked with `docker run alpine df`). 4 x 2 GiB plus packs fits.

### Record
Append a new section to `.planning/debug/170-eio-under-load.md` (do not edit old text; the file has `## Evidence` and `## Resolution` and status `awaiting_human_verify`). Put in it: tree commit, command, the S7 line, the counters, each EIO and each flusher error with its source (or "none seen"), the per-commit table, and the finish split. If no EIO is seen, say so; do not change the run.

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| Counter sharing across threads | A mutex-protected map | `AtomicU64` + `Relaxed` | Same as `FlushCtl`; no lock rank to manage |
| ctl transport | A socket or a counters file | The existing spool (`send`, `serve_once`) | Locked by the owner; atomic rename, 0600 files, size cap already done |
| JSON shape | Hand-written JSON | `serde` derive on `LiveStats` | `StoreStats` already derives `Serialize` |
| Virtual time in tests | `thread::sleep` | `ManualClock` + `drive` / events | Owner rule; `time-inventory.sh --gate` fails a fixed wait |
| Busy store in a test | A real slow disk | `MemShared::hold_writes` + small `Tuning` | Existing rig (`seal.rs`, `store_busy_tests.rs`, `mount.rs` #793 test) |

## Runtime State Inventory

Not a rename or migration phase. Omitted.

## Common Pitfalls

### Pitfall 1: A counter that counts retries, not outcomes
**What goes wrong:** `slot_wait` goes up on each 10 s `Busy` while a write retries for 60 s. One user EIO then shows 6 counts.
**How to avoid:** Name the doc comment: "counts each time the source produced the error", not "each failed request". Tests assert the delta of one forced source.

### Pitfall 2: One `||` with two causes
**What goes wrong:** `retry.rs:521`, `retry.rs:704`, `handlers.rs:573`, `handlers.rs:613` test `over(limit) || passed(deadline)` (or `waited >= limit || expired() || shut_down`) in one expression. Also `limit = request::clamp(store_busy_limit())` cuts the limit to the time left, so a deadline exit can look like a limit exit.
**How to avoid:** Use one rule: count `request_deadline` when `request::expired()` / `passed(deadline)` is true at the exit, whatever else is true. Do not count it for a pure limit exit. Write the rule in a doc comment and test both branches.

### Pitfall 3: Counting `slot_wait` where the busy mark is set
`note_store_busy` runs in the slicefs layer on a retry path and not for commit puts. Count at `writer.rs:1944` only.

### Pitfall 4: Claiming S7 shows six sources
S7 cannot reach three of them (see "What the harness is"). Print all six anyway. State the structural zeros in the record.

### Pitfall 5: A flusher error with no named cause
The `[FLUSH] ... failed (errno N)` line has only an errno. Name the cause from the nearest `content store error:` line (same `ts()` second) or say "no cause line: a silent `map_err`" (`filesystem.rs:4337` and the `set_manifest_digest` / `stamp_content` maps). Do not guess.

### Pitfall 6: `stats` waits behind a commit
The ctl thread is one thread. Also `send` has no time limit. `slicefs stats` on a mount that is in a 45 s commit, or wedged, blocks. Add a bound to the stats call (for example a poll count of 50, about 10 s with `POLL` 200 ms), then print "live counters are not available (the mount did not answer in 10 s)". Use a poll count, not a clock read.

### Pitfall 7: Changing a pinned log line
`commit_cut_line` has a unit test (`filesystem.rs:6405-6410`) and a doc (`docs/design/write-log.md:238`). Add new lines; do not edit `[commit-cut] finish_ms=`.

### Pitfall 8: Unclassified real wait in production code
`scripts/time-inventory.sh` fails on a production hit that has no class line. The existing client wait is classed by function name: `crates/slicefs/src/ctl[.]rs@send@thread::sleep[(]POLL[)]@other-process@...` (`time-inventory.sh:240`). A new function with `thread::sleep(POLL)` (for example `send_within`) needs its own line there. The simplest path: add a `max_polls: Option<u32>` argument to `send` itself and keep the class line valid.

### Pitfall 9: Stale line numbers in the research files
`STACK.md` says the slot `Busy` is at `writer.rs:1862`; it is `1944`. `CONTEXT.md` says `filesystem.rs:4742`; the `begin_ms` line is at `4787`. Use this file.

### Pitfall 10: A write to disk for a periodic counter
Owner rule. The mount writes nothing on a timer.

## Code Examples

### Counter type (engine, plain)
```rust
// crates/storage-engine/src/busy.rs  (new)
use std::sync::atomic::{AtomicU64, Ordering};

/// How often each source of EIO or `Busy` gave its error (process-wide for one App).
#[derive(Default)]
pub struct BusyCounters {
    pub slot_wait: AtomicU64,
    pub step_wait: AtomicU64,
    pub step_tries: AtomicU64,
    pub request_deadline: AtomicU64,
    pub gate_deadline: AtomicU64,
    pub parked_queue_space: AtomicU64,
}

impl BusyCounters {
    pub fn add(c: &AtomicU64) { c.fetch_add(1, Ordering::Relaxed); }
}
```
```rust
// writer.rs, at the Busy return (writer.rs:1943-1944)
if left.is_zero() {
    self.store.busy.slot_wait.fetch_add(1, Ordering::Relaxed);
    return Err(Error::Busy(t.slot_wait));
}
```

### JSON mirror and `live` (slicefs, serde)
```rust
// crates/slicefs/src/stats.rs
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusySources { pub slot_wait: u64, pub step_wait: u64, pub step_tries: u64,
    pub request_deadline: u64, pub gate_deadline: u64, pub parked_queue_space: u64 }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveStats { pub busy_sources: BusySources }
// in StoreStats:
#[serde(skip_serializing_if = "Option::is_none")]
pub live: Option<LiveStats>,
```

### Op and Reply (ctl.rs)
```rust
// Op (snake_case on the wire: "stats")
Stats,
// Reply
Stats { busy_sources: BusySources },
```

## State of the Art

| Old Approach | Current Approach | When Changed | Impact |
|--------------|------------------|--------------|--------|
| Evidence in a one-off `DBG170` debug patch (old 170 session) | Always-on counters, read through `slicefs stats` | This phase | Later phases (68 to 73) assert on the counters |
| `STORE_WAIT` in the chunk store | Engine `slot_wait` in `Writer::store_in` | v2.5 engine | Many comments still say `STORE_WAIT`; stale text only |

**Deprecated/outdated:** the S7 line of 2026-11-23 (old tree `1a0c354`, before the v2.5 engine) is old evidence. The new run is on the current tree.

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | Every root of one store process is opened through the same `App`, so one counter set covers all roots and `route` needs no sum | Pattern 1 | `stats` shows only part of the counts. Fix: sum over the roots in `route`. |
| A2 | `put_kind` -> `put_node` -> `put_as(data, true)` gives `node = true` (class `Ordinary`) for a manifest page | EVID-04 seam | The recipe puts the page in the Small pack and does not fail. Spike it first. |
| A3 | The data chunk of a file smaller than 4096 bytes is class `Small` | EVID-04 seam | The chunk put would also wait. Use a smaller `small_object_max` in the test `Tuning` or a tail-only file. |
| A4 | `flush_cell` is reached by `handle_flush`/`fsync` for a streaming file with `cas_committed == false` | EVID-04 seam | Another call is needed. Read `handle_flush` before the test. |
| A5 | The harness `Store::new` default `slot_wait` is 10 s (`Tuning::default`) | EVID-02 | Only affects how the record reads. |
| A6 | A send-side poll count (50 polls, about 10 s) is a long enough bound for `stats` | Pitfall 6 | A slow ctl thread gives "not available" too early. Owner may set the number. |
| A7 | The S7 run on a quiet host shows no EIO (old note: "not reproduced on a quiet host") | EVID-02 | None. "No EIO seen" is a valid result. |

## Open Questions

1. **Add a seventh counter for the 60 s busy-retry limit?**
   - What we know: the six cannot name this exit. It is probably the most common write EIO after a slot `Busy`. Each of the four exits already prints a stderr line.
   - What's unclear: whether the owner wants a key beyond the six locked names. The CONTEXT says later counters go under `live` next to `busy_sources`; it does not forbid another key inside `busy_sources`.
   - Recommendation: keep exactly six keys (locked). Name the 60 s exit in EVID-02 from its stderr line and the existing `store_busy_retries`. Ask the owner in the plan whether to add `busy_limit` (additive, costs one atomic).
2. **Where should the `BusyCounters` type live?**
   - Recommendation: `storage-engine` (lowest crate; it must reach the engine site). If the planner prefers not to touch `Store`, the fallback is an engine counter on `Writer` (like `slot_waits`) plus a `ChunkStore::slot_busy()` accessor, and five counters in `slicefs`. This is more merge work at stats time.
3. **Does a joined root share the `App`?** (A1) Read `Joiner` in `store_host.rs` and `mount.rs` before the plan fixes `route`.
4. **Owner check on `Op::Stats`?** `read_request` checks the request-file owner only for `Mount`. Recommendation: none for `stats` (read-only counters), but it is a one-line decision for the owner.
5. **Where does the EVID-04 test live?** `mount.rs` test module (helpers there) is the lowest-risk choice.

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| Docker (OrbStack) | EVID-02 run | yes | Client 29.8.2, server answers `docker ps` | none |
| Image `slicefs-fusetest` | `run.sh harness` | yes | 3.35 GB | `run.sh` rebuilds it (`docker build -q`) |
| Target volume `slicefs-target-4026934643` | build cache for this tree | yes | exists | cold build, slower |
| Docker VM disk | 4 x 2 GiB files + packs | yes | 373.7 GiB free | none needed |
| `cargo` on the host | unit tests off Docker | yes (`~/.cargo/bin/cargo`; not on the default PATH of this shell) | not run | run tests through `run.sh test` or `cli-test` |
| `gh` | merge gate | yes | `/Users/alexanderfedin/.local/bin/gh` | none |

Linux FUSE tests only through `scripts/docker-linux-test/run.sh` (owner rule). Host unit tests are fine for crates that have no FUSE.

## Validation Architecture

`workflow.nyquist_validation` is `true` in `.planning/config.json`.

### Test Framework
| Property | Value |
|----------|-------|
| Framework | `cargo test` (libtest); CI coverage uses `cargo nextest` through `run.sh coverage` |
| Config file | `scripts/docker-linux-test/nextest.toml` (coverage only) |
| Quick run command | `cargo test -p slicefs --lib <name>` / `cargo test -p slicefs-cli --test <file> -- <name>` / `cargo test -p storage-engine --test seal -- <name>` |
| Full suite command | `scripts/docker-linux-test/run.sh test`; coverage gate: `COVERAGE_FLOOR=95.00 scripts/docker-linux-test/run.sh coverage` |
| Gates | `scripts/time-inventory.sh --gate`; `cargo clippy --workspace` |

### Phase Requirements -> Test Map
| Req ID | Behavior | Test Type | Automated Command | File Exists? |
|--------|----------|-----------|-------------------|-------------|
| EVID-01 slot_wait | one slot `Busy` -> `slot_wait` +1 | integration (engine, ManualClock) | `cargo test -p storage-engine --test seal -- a_put_waits_for_a_slot_no_longer_than_slot_wait_and_then_gives_busy` | extend existing (`seal.rs:356`) |
| EVID-01 step_wait | no-progress step slice -> `step_wait` +1 | integration | `cargo test -p slicefs-cli --test lock_free_io -- a_writer_waits_for_a_step_while_it_makes_progress` | extend existing (`lock_free_io.rs:873`) |
| EVID-01 step_tries | 16 dropped steps -> `step_tries` +1 | integration | `cargo test -p slicefs-cli --test lock_free_io -- sixteen_dropped_stream_steps_give_eio` | extend existing (`lock_free_io.rs:700`) |
| EVID-01 request_deadline | `wait_step` at the deadline -> +1 (and `handle_write_retrying` exit) | unit | `cargo test -p slicefs --lib wait_step_ends_at_the_request_deadline` | extend existing (`filesystem.rs:6438`) |
| EVID-01 gate_deadline | gate wait past deadline -> +1 | unit | `cargo test -p slicefs --lib the_gate_wait_ends_at_the_request_deadline` | extend existing (`filesystem.rs:6507`) |
| EVID-01 parked_queue_space | park over the byte bound, deadline passed -> +1; a closed park -> +0 | unit | `cargo test -p slicefs --lib a_park_over_the_bound_ends_at_its_deadline_with_give_up` | extend existing (`retry.rs`, near `:915`) |
| EVID-01 ctl op | `Op::Stats` round trip; old server text; unknown op | unit | `cargo test -p slicefs --lib ctl::tests` | Wave 0 (new tests in `ctl.rs`) |
| EVID-01 stats output | `live` present with a live server, absent otherwise; human section; "not available" note; bound on a silent server | unit/integration | `cargo test -p slicefs --lib stats::tests` and a live-host test | Wave 0 |
| EVID-01 each-by-one | each counter goes up by exactly 1 when its source is forced once (assert the delta, not the total) | the six above | see rows above | extend |
| EVID-02 | the run and its record | manual (Docker) | `STRESS_SEED=1795492903707110156 S7_THREADS=4 S7_FILE_MIB=2048 S7_FLUSHER=1 scripts/docker-linux-test/run.sh harness s7_budget_baseline` | harness edits (Wave 0) |
| EVID-03 | replay loses no data on a busy last release | unit | `cargo test -p slicefs --lib a_busy_store_at_the_last_release_of_a_replay_loses_no_data` | EXISTS (`mount.rs:4595`); confirm it is green, plan nothing new |
| EVID-04 | a busy page put installs no ZERO digest | unit (ManualClock) | `cargo test -p slicefs --lib <new test name>` | Wave 0 (new) |

### Sampling Rate
- **Per task commit:** the one named test of the task, plus `scripts/time-inventory.sh --gate` when a test or a wait changed.
- **Per wave merge:** `cargo test -p slicefs --lib` and the touched integration test files.
- **Phase gate:** `scripts/docker-linux-test/run.sh test` green, coverage floor 95.00 held, `gh pr checks N` exits 0, head contains `develop`.

### Wave 0 Gaps
- [ ] `BusyCounters` plumbing (engine, store, opener, fs) BEFORE any counter test and before the S7 run.
- [ ] Harness edits: `LOG_SYNCS` on, print the six counters, print one line per commit (`stress_harness.rs`).
- [ ] One new stderr line for the head part of the commit (`metadata/src/store.rs`, `wal/journal.rs`).
- [ ] New ctl and stats tests (`ctl.rs`, `stats.rs`); the new code must keep line coverage at or above 95.00.
- [ ] EVID-04 test and its rig (the #793 test as template).

## Security Domain

`security_enforcement` is not set in `.planning/config.json`, so it is enabled.

### Applicable ASVS Categories

| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no | none; the ctl spool trusts the file system user |
| V3 Session Management | no | none |
| V4 Access Control | yes | `ctl/` folder and files are private to the user (replies written with mode 0600, `create_new`, `ctl.rs` `write_file`). `read_request` opens with `O_NOFOLLOW` and checks the owner for `Mount` only. Decide for `Stats` (Open Question 4). |
| V5 Input Validation | yes | `MAX_BODY` 1 MiB, schema check, ID check in `read_request`. `Op::Stats` has no fields, so no new parse surface. |
| V6 Cryptography | no | none |

### Known Threat Patterns for this stack

| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| A symlinked request or reply file | Tampering | `O_NOFOLLOW` read; `create_new` write (existing) |
| A request flood on `ctl/` | Denial of service | The ctl thread answers one request at a time; `stats` is O(1). A bounded client wait (Pitfall 6) keeps the CLI from hanging. |
| Counter data leak | Information disclosure | The values are six counts, no path and no user data. Same-user files only. |

## Project Constraints (from CLAUDE.md and owner memory)

No `./CLAUDE.md` or `.claude/CLAUDE.md` exists in the repo. The owner rules that apply (from the user memory index, `67-CONTEXT.md` and `PROJECT.md`):
- Tests on virtual time (`ManualClock`, events); no real sleeps; `scripts/time-inventory.sh --gate` stays green.
- No raised timeout and no added retry to hide a cause; no behavior change in this phase.
- DI through `App`/`Config`; no globals (`static`).
- Coverage floor 95.00 in CI.
- Per-file daemon memory is bounded; this phase adds none.
- Linux FUSE tests only through `scripts/docker-linux-test/run.sh`; every foreground wait under 600 s and bounded; every background wait loop has a timeout.
- A docs page that is written or rewritten goes through `af:plain`.
- Commit trailer on every commit (also by subagents); merge only when `gh pr checks N` exits 0 and the head contains `develop`; delete a branch only after its PR is MERGED.
- Never name the owner's work-side projects in SliceFS text.
- Store format 11 stays frozen; this phase touches no store format. The ctl schema stays 1.
- This research task: do not modify source, do not commit (Step 7 skipped).

## Sources

### Primary (HIGH confidence; opened with `Read` this session)
- `crates/storage-engine/src/writer.rs:1396-1418` and `:1936-1947` (class rule, the `Busy` return)
- `crates/slicefs/src/filesystem.rs:278-288`, `:716-745`, `:1968-1971`, `:2576-2585`
- `crates/slicefs/src/retry.rs:268-284` (`admit`)
- `crates/slicefs/src/ctl.rs:112-141` (`Request`, `Op`)
- `crates/slicefs/src/opener.rs:40-80` (the `codecs`/`buffers` path)
- `crates/slicefs-traits/src/key.rs:17-22` (`ObjectKey::ZERO`)
- `crates/slicefs-cli/tests/stress_harness.rs:2286-2301`
- `crates/metadata/src/refs.rs:48-68`
- `crates/slicefs/src/mount.rs:4615-4724` (the #793 test body)

### Secondary (MEDIUM confidence; read with `sed` or `grep` this session, line numbers checked)
- `crates/slicefs/src/ctl.rs` (`handle`, `Responder`, `serve_once`, `read_request`, `send`, `older_release`, `probe`, `mode`), `store_host.rs` (`route`, `target`, `Entry`), `stats.rs` (`StoreStats`, `run_stats`, `store_stats_with`), `report.rs:918,1584`
- `crates/slicefs/src/filesystem.rs` (`FlushCtl`, `FlusherStats`, `wait_step`, the four `STEP_TRIES` sites, `flush_step`, `flush_cell`, `overlay_base`, `step_io`, `commit_cut_*`)
- `crates/slicefs/src/handlers.rs:540-630`, `commit_timer.rs:60-165`, `flusher.rs:285-340`
- `crates/metadata/src/store.rs` (`prepare_manifest`, `kept`, `begin_put_sync`, `finish_inner`), `store_io.rs`, `manifest.rs`, `wal/journal.rs:194-215`
- `crates/chunk-store/src/engine.rs` (`ChunkStore`, `sync`, `map_err`, `buffers()`), `lib.rs` (`is_store_busy`, `LOG_SYNCS`)
- `crates/storage-engine/tests/seal.rs:356-446`, `crates/slicefs-cli/tests/store_busy_tests.rs:1-140`
- `scripts/docker-linux-test/run.sh` (`harness)` case), `scripts/time-inventory.sh` (lines 193, 235-241)
- `.planning/research/{SUMMARY,ARCHITECTURE,STACK}.md`, `.planning/debug/170-eio-under-load.md`, `.planning/milestones/v2.2-phases/21-worker-pool/runs/s7-memory-diagnosis.log`

### Tertiary (LOW confidence)
- None used.

## Metadata

**Confidence breakdown:**
- Standard stack: HIGH. No new package. The DI path was read in `opener.rs` and `store.rs`.
- Architecture: HIGH for sites and plumbing; MEDIUM for the multi-root route (A1).
- Pitfalls: HIGH for 1 to 9 (all from code read); the S7 outcome is unknown.
- EVID-04 seam: MEDIUM. The class rule is verified. The `put_node` class (A2) and the call path (A4) are not.

**Research date:** 2026-12-24
**Valid until:** 2027-01-23 (30 days) or until `develop` changes the cited files. Re-check line numbers before editing.
