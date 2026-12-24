# Phase 67: Evidence, counters and red tests - Pattern Map

**Mapped:** 2026-12-24
**Files analyzed:** 16 (new or changed)
**Analogs found:** 15 / 16

Line numbers are from branch `gsd/phase-67-evidence` (HEAD `72972e21`). All analog paths are git-tracked. Check the line numbers again before you edit.

## File Classification

| New/Changed File | Role | Data Flow | Closest Analog | Match |
|---|---|---|---|---|
| `crates/storage-engine/src/busy.rs` (NEW) | model (atomics) | event counters | `FlushCtl` atomics, `crates/slicefs/src/filesystem.rs:990-1012` | role-match |
| `crates/storage-engine/src/lib.rs` | config (module export) | - | `pub use codecs::{..}`, `lib.rs:44-45` | exact |
| `crates/storage-engine/src/store.rs` | model (Store field) | DI | `pub codecs` / `pub buffers`, `store.rs:550-554`, `:644-645` | exact |
| `crates/storage-engine/src/writer.rs` | service (count site) | request-response | its own `Busy` return, `writer.rs:1943-1944` | exact |
| `crates/chunk-store/src/engine.rs` | accessor | DI | `ChunkStore::buffers()`, `engine.rs:899-901` | exact |
| `crates/slicefs/src/app.rs` | composition root | DI | `codecs`/`buffers` in `Inner`, `AppBuilder`, `build` (`app.rs:106-149`, `:309-310`, `:358-366`, `:417-441`) | exact |
| `crates/slicefs/src/opener.rs` | factory | DI | `store.buffers = self.buffers();`, `opener.rs:64-65` | exact |
| `crates/slicefs/src/filesystem.rs` | service (count sites + accessor) | event counters | `codecs()/buffers()` read, `filesystem.rs:1968-1971`; `wait_step` `:716-745`; `gate_shared_bounded` `:2461-2462` | exact |
| `crates/slicefs/src/retry.rs` | service (count site) | event counters | `RetryPark::admit`, `retry.rs:261-284` | exact |
| `crates/slicefs/src/ctl.rs` | protocol (Op, Reply, handle, client) | request-response (file spool) | `Op::Mount` / `Reply::Mounted` / `older_release` / `send` | exact |
| `crates/slicefs/src/store_host.rs` | router | request-response | `route` `Op::Commit` arm, `store_host.rs:477-497` | exact |
| `crates/slicefs/src/stats.rs` | CLI command (output) | transform | `StoreStats` + `#[serde(skip)] no_commit`, `stats.rs:114-151`; `run_stats` `:242-261` | exact |
| `crates/slicefs/src/mount.rs` (tests, EVID-04) | test | virtual-time busy store | `a_busy_store_at_the_last_release_of_a_replay_loses_no_data`, `mount.rs:4595-~4730` | exact |
| `crates/slicefs-cli/tests/stress_harness.rs` | test harness | batch / print | S7 `println!` `:2475-2500`; `commit_loop_every` `:997-1018`; `tune_at_start` `:2287` | exact |
| `crates/metadata/src/store.rs` + `crates/metadata/src/wal/journal.rs` (one new stderr timing line) | service (log line) | logging | `[commit-cut] begin_ms` line, `filesystem.rs:4787`; `finish_inner` uses `Instant` at `store.rs:1263` | role-match |
| `scripts/time-inventory.sh` | config (gate) | - | class line `time-inventory.sh:240` | exact |
| `docs/user/README.md:229` (`--json` field list) | docs | - | the field list itself | exact |
| `.planning/debug/170-eio-under-load.md` (append) | record | - | its own `## Evidence` section | n/a (append only) |

Counter-forcing tests extend existing tests (no new analog needed): `storage-engine/tests/seal.rs:356`, `slicefs-cli/tests/lock_free_io.rs:700` and `:873`, `filesystem.rs:6438` and `:6507` tests, `retry.rs` test near `:915`.

## Pattern Assignments

### `crates/storage-engine/src/busy.rs` (NEW, counters)

**Analog:** `FlushCtl` in `crates/slicefs/src/filesystem.rs:990-1012`: a flat list of `pub(crate) x: AtomicU64` fields, read with `Ordering::Relaxed`.
```rust
    pub(crate) passes: AtomicU64,
    pub(crate) steps: AtomicU64,
    ...
    pub(crate) errors: AtomicU64,
    pub(crate) busy: AtomicU64,
```
Make `BusyCounters` `#[derive(Default)]` with six `pub AtomicU64` fields named exactly as the JSON keys (`slot_wait`, `step_wait`, `step_tries`, `request_deadline`, `gate_deadline`, `parked_queue_space`), plus a plain `Copy` snapshot struct. No serde here: `storage-engine` has no serde dependency. Export it in `lib.rs` next to `pub use codecs::{CodecStats, Codecs, DEFAULT_CODECS};` (`lib.rs:45`).

### `crates/storage-engine/src/store.rs` (Store field)

**Analog:** `store.rs:550-554` and `Store::new` at `:644-645`:
```rust
    pub codecs: Arc<Codecs>,
    ...
    pub buffers: Arc<Buffers>,
// in Store::new:
            codecs: Arc::new(Codecs::pooled(DEFAULT_CODECS)),
            buffers: Arc::new(Buffers::pooled()),
```
Add `pub busy: Arc<BusyCounters>` and `busy: Arc::new(BusyCounters::default())` the same way. A `Store::new` with no `App` (S7 harness, `store_busy_tests.rs`, `seal.rs`) then gets a private set.

### `crates/storage-engine/src/writer.rs` (slot_wait site)

**Site** `writer.rs:1940-1945`:
```rust
                    let now = self.store.clock.now();
                    let end = *deadline.get_or_insert_with(|| now.saturating_add(t.slot_wait));
                    let left = end.saturating_sub(now);
                    if left.is_zero() {
                        return Err(Error::Busy(t.slot_wait));
                    }
```
Add `self.store.busy.slot_wait.fetch_add(1, Ordering::Relaxed);` inside the `if`, before the `return`. `self.store.clock` shows the writer already reaches `Store` fields this way. Do not use `Writer::slot_waits` (`writer.rs:293`): it counts wait turns.

### `crates/chunk-store/src/engine.rs` (accessor)

**Analog** `engine.rs:893-901`:
```rust
    pub fn codecs(&self) -> Arc<storage_engine::Codecs> {
        Arc::clone(&self.store.codecs)
    }

    /// The read buffers of the engine store of this front: for a store that
    /// was opened through an `App`, the buffers of the `App`.
    pub fn buffers(&self) -> Arc<storage_engine::Buffers> {
        Arc::clone(&self.store.buffers)
    }
```
Add `pub fn busy(&self) -> Arc<storage_engine::BusyCounters>` with the same body shape and the same style of doc comment.

### `crates/slicefs/src/app.rs` (composition root)

**Analog:** the `buffers` path through the whole file:
- `Inner` field, `app.rs:111-112`: `/// The read buffers of every store.` `buffers: Arc<Buffers>,`
- getter, `app.rs:148-149`: `pub fn buffers(&self) -> Arc<Buffers> { Arc::clone(&self.inner.buffers) }`
- builder field `app.rs:310` `buffers: Option<Arc<Buffers>>,`, and its default `buffers: None` in the literal at `app.rs:122`
- builder setter `app.rs:365-366`: `pub fn buffers(mut self, b: Arc<Buffers>) -> Self { self.buffers = Some(b); self }`
- build `app.rs:423`: `let buffers = self.buffers.unwrap_or_else(|| { .. });` then `buffers,` in `Inner` at `:441`.

Copy each of the five places for `busy`. A builder setter is optional (tests may want to share one set); the default is `Arc::new(BusyCounters::default())`.

### `crates/slicefs/src/opener.rs` (factory)

**Site** `opener.rs:61-66`:
```rust
        let mut store = Store::new(parts.packs, parts.values, mode.scratch.clone().unwrap_or(parts.scratch));
        store.clock = self.clock();
        store.t = self.tuning().clone();
        store.codecs = self.codecs();
        store.buffers = self.buffers();
```
Add `store.busy = self.busy();` after `store.buffers`. If `opener.rs` reaches the `App` through a trait (`StoreOpener`), add `busy()` to that trait the same way `buffers()` is there.

### `crates/slicefs/src/filesystem.rs` (accessor + five count sites)

**Accessor analog** `filesystem.rs:1968-1971`:
```rust
        let (codecs, buffers) = {
            let io = self.io.lock().unwrap_or_else(|e| e.into_inner());
            let store = io.store();
            (store.codecs(), store.buffers())
        };
```
Read `content.busy()` once in `SliceFsFilesystem::new` (next to where it reads `content.clock()`) and keep the `Arc` on `FlushCtl` or the fs, so hot sites do not take `io.lock()`. Add `pub fn busy_counters(&self)` (name is free) for tests and the S7 harness.

**`wait_step` sites** `filesystem.rs:721-742` (count `request_deadline` at both `expired()` returns, `step_wait` at the last one):
```rust
            if crate::request::expired() {
                return Err(libc::EIO);
            }
            ...
            if token.progress.load(Ordering::Relaxed) == seen || clock.now().saturating_sub(start) >= STEP_WAIT_MAX {
                return Err(libc::EIO);
            }
```
`wait_step` already has `let ctl = self.ctl;` (`:717`); reach the counters through `ctl` like `ctl.step_waiters`.

**`gate_shared_bounded`** `filesystem.rs:2461-2462`:
```rust
    pub(crate) fn gate_shared_bounded(&self) -> Result<GateGuard<'_>, i32> {
        hold_shared_until(&self.commit_gate, crate::request::deadline()).ok_or(libc::EIO)
    }
```
Split into a `match`/`let ... else` and add 1 to `gate_deadline` on `None`.

**`step_tries` sites:** the four `drops >= STEP_TRIES` checks (`:3135`, `:3853`, `:4038`, `:5068`). Add 1 before each `return`/`break`. Doc comment: `:4038` does not fail the write.

### `crates/slicefs/src/retry.rs` (parked_queue_space site)

**Site** `retry.rs:270-280`:
```rust
            if st.closed {
                return Err(st);
            }
            ...
            if passed(deadline) {
                return Err(st);
            }
```
Count only in the `passed(deadline)` branch, not in `st.closed`. `RetryPark` holds `self.shared` (`let s = &*self.shared;`); put the `Arc<BusyCounters>` there, next to `s.clock`. Also count `request_deadline` at the deadline half of the `||` exits `retry.rs:521`, `:704`, `handlers.rs:573`, `:613` (Pitfall 2 rule: count when `passed(deadline)`/`expired()` is true at the exit).

### `crates/slicefs/src/ctl.rs` (Op, Reply, handle, client)

**Op analog** `ctl.rs:130-153`: `#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "snake_case")] pub(crate) enum Op { Commit {..}, Mount {..} }`. Add a unit variant `Stats` with a doc comment in the same style (it reads the counters of the store process; no gate). Wire form: `"op":"stats"`.

**Reply analog** `ctl.rs:220-232`:
```rust
    /// The result of [`Op::Mount`]: the ID of the mount (32 hex, the ID of
    /// its files in `ctl/`) and the lines of its start.
    Mounted { mount_id: String, lines: Vec<Line> },
```
Add `Stats { busy_sources: BusySources }`. `BusySources` needs `Debug, Clone, PartialEq, Eq, Serialize, Deserialize` (same derives as `Reply`). Define it in `stats.rs` and import it, or in `ctl.rs`; one definition only.

**handle analog** `ctl.rs:530-541`:
```rust
pub(crate) fn handle(app: &(impl StoreOpener + HostPlaces + Hashers), fs: &SliceFsFilesystem, store: &Path, op: Op) -> (Result<Reply, String>, Vec<String>) {
    match op {
        Op::Commit { .. } => { .. }
        Op::Mount { .. } => (Err(no_more_mounts(store)), Vec::new()),
    }
}
```
Add `Op::Stats => (Ok(Reply::Stats { busy_sources: fs.busy_counters().snapshot().into() }), Vec::new())`.

**Old-server check analog** `ctl.rs:1778-1789` (`older_release`):
```rust
    let text = e.to_string();
    if text.starts_with("request ") && text.contains(" does not parse:") {
```
Write a stats-specific helper with the same test; do not reuse the "cannot add a mount" text.

**Client analog:** `ctl.rs:1703-1712` (the mount client: build `Op`, `send`, `let Reply::Mounted { .. } = reply else { .. }`) and `send` at `ctl.rs:1813`. `send` has no time limit. For the bound (Pitfall 6), add `max_polls: Option<u32>` to `send` itself so the class line `time-inventory.sh:240` (`ctl[.]rs@send@thread::sleep[(]POLL[)]`) stays valid; all old callers pass `None`. Liveness check: `probe(places, store)` / `Server::Live` (`ctl.rs:903`, `:927`), not `mode()`.

**Test analogs:** round trip of `Op::Mount`/`Reply::Mounted` at `ctl.rs:2109-2135`; `send_in_thread` helper `ctl.rs:2150-2157`; a fake server that answers through `r.answer(Ok(Reply::Mounted { .. }), Vec::new())` at `ctl.rs:2346-2348`. Copy these for `Op::Stats`, the "does not parse" reply and the bounded-poll timeout.

### `crates/slicefs/src/store_host.rs` (route arm)

**Analog** `store_host.rs:477-497` (`Op::Commit` arm):
```rust
            Op::Commit { sel, message, snapshot, name } => {
                let (gate, fs) = match self.target(app, sel.as_deref()) {
                    Ok(Some(t)) => t,
                    Ok(None) => return responder.answer(Err(ctl::ENDING.to_owned()), Vec::new()),
                    Err(e) => return responder.answer(Err(e), Vec::new()),
                };
                ...
                let Some(fs) = fs.upgrade() else {
                    drop(held);
                    return responder.answer(Err(ctl::ENDING.to_owned()), Vec::new());
                };
                let (result, notes) = ctl::handle(app, &fs, &self.inner.store, Op::Commit { .. });
                drop(fs);
                drop(held);
                responder.answer(result, notes);
            }
```
For `Op::Stats`: no `gate.enter()`; take any live root's fs (or the `App` counters, since all roots share one `App`; check A1 by reading the `Joiner`), answer `ctl::ENDING` if none is left, and answer at once.

### `crates/slicefs/src/stats.rs` (output)

**Struct analog** `stats.rs:114-151`. The precedent for a field kept out of JSON is:
```rust
    #[serde(skip)]
    pub no_commit: Option<String>,
```
For `live` use `#[serde(skip_serializing_if = "Option::is_none")] pub live: Option<LiveStats>,`. Set `live: None` in both literals: `stats.rs:357` and the test literal `stats.rs:660`.

**run_stats analog** `stats.rs:242-261`:
```rust
pub fn run_stats(app: &(impl StoreOpener + HostPlaces + Hashers), store_path: &Path, json: bool) -> Result<(), Box<dyn std::error::Error>> {
    let stats = store_stats(app, store_path)?;
    if stats.mounted && !json {
        eprintln!("Note: store appears to be mounted; stats reflect the last commit of the branch only.");
    }
    ...
    if json { .. serde_json::to_string_pretty(&stats) .. } else { print!("{}", human_stats(&stats)); }
```
Make `stats` mutable, then after `store_stats` do the live query (only in `run_stats`, never in `store_stats`, which also serves `report.rs:918`, `:1584`). Notes ("not available ...") go to stderr with `eprintln!`, like the existing note. Add the "Live mount counters" section to `human_stats`.

### `crates/slicefs/src/mount.rs` (EVID-04 test)

**Analog:** `a_busy_store_at_the_last_release_of_a_replay_loses_no_data`, `mount.rs:4595-~4730`, in `mod tests` (`mount.rs:2890`). Put the new test in the same module to reuse `ReplayHook` (`:4137`), `r4_tuning` (`:4337`), `r4_store`, `fill_to_the_cap` (`:4560`), `noise`.

Rig to copy (`mount.rs:4602-4630`):
```rust
        const SLOT_WAIT: Duration = Duration::from_millis(100);
        let (dog, dog_rx) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            // real time: watchdog: the real-time bound of a test that hangs
            if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = dog_rx.recv_timeout(Duration::from_secs(120)) {
                eprintln!("...: no finish after 120 s");
                std::process::abort();
            }
        });
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let tuning = storage_engine::Tuning { pack_objects: 4, slot_wait: SLOT_WAIT, ..r4_tuning() };
        let app = crate::App::builder(crate::Config::default())
            .clock(clock.clone())
            .tuning(tuning)
            .backend(Arc::new(Arc::clone(&hook)))
            .build()
            .unwrap();
```
`fill_to_the_cap` (`mount.rs:4560-4570`) fills both classes `(512, 1)` and `(4096, 2)`. EVID-04 needs only the ORDINARY pack full and the SMALL pack empty; write a variant that runs only the `(4096, 2)` pass, keep the `is_store_busy` loop shape:
```rust
            let busy = (0..64u64).find_map(|i| match cs.put(&noise(size, (class << 32) | i)) {
                Ok(_) => None,
                Err(e) if chunk_store::is_store_busy(&e) => Some(Ok(())),
                Err(e) => Some(Err(format!("put of {size} bytes: {e}"))),
            });
```
The real-time watchdog comment `// real time: watchdog: ...` is the classification form that `time-inventory.sh --gate` accepts; copy it exactly. Assert `manifest_digest(ino) != Some(ObjectKey::ZERO)`. Spike A2-A4 of RESEARCH first.

Busy-store engine analog for the `slot_wait` counter test: `storage-engine/tests/seal.rs:356-380` (`MemShared::hold_writes(true)`, `ManualClock`, `Tuning { pack_objects: 2, seals_in_flight: 2, slot_wait: wait, .. }`, `wait_held(&m, n)`). Add one delta assert on `s.busy.slot_wait`.

### `crates/slicefs-cli/tests/stress_harness.rs` (S7 prints)

- `LOG_SYNCS`: one line next to `let mmap_threshold = slicefs_cli::alloc_tune::tune_at_start();` (`:2287`): `chunk_store::LOG_SYNCS.store(true, Ordering::Relaxed);`. Source of the call: `mount.rs:1861`.
- Counters: the S7 `println!` at `:2475-2500` lists `flusher_errors={}` ... `write_busy_retries={}` with args `fl.errors`, `ctx.fs.store_busy_retries()`. Append six `busy_*={}` keys and the snapshot fields in the same style. Do not reorder old keys (older logs are compared by key).
- Per-commit line: in `commit_loop_every` (`:997-1018`) the `Ok(Some(t))` arm records `t.gate_wait`, `t.hold`, `t.total`. Add one `eprintln!`/`println!` there with the three values in ms (use the existing `ms()` helper).

### `crates/metadata/src/store.rs` / `wal/journal.rs` (one new timing line)

**Analog:** the `[commit-cut] begin_ms=.. relog_bytes=.. relog_ms=..` line (`filesystem.rs:4787`) and `finish_inner`'s existing `std::time::Instant` (`store.rs:1263`). Add one new `eprintln!` (new tag, for example `[commit-head]`) with `presync_ms`, journal drain+sync ms and `commit_branch` ms. Do NOT change `[commit-cut] finish_ms=` (pinned by the test at `filesystem.rs:6405` and `docs/design/write-log.md:238`).

### `scripts/time-inventory.sh`

Only if a new function with a real wait is added. Line format to copy (`:240`):
```
crates/slicefs/src/ctl[.]rs@send@thread::sleep[(]POLL[)]@other-process@the ctl client poll of the reply file that the server process writes
```
Extending `send` with `max_polls` avoids a new line.

## Shared Patterns

### DI, no globals
**Source:** the `codecs`/`buffers` chain: `app.rs` -> `opener.rs:64-65` -> `store.rs:550-554` -> `chunk-store/src/engine.rs:893-901` -> `filesystem.rs:1968-1971`. Apply to `BusyCounters`. No `static`.

### Counting
`AtomicU64::fetch_add(1, Ordering::Relaxed)` at the line that makes the error, before the `return`. Same as `FlushCtl`. Count outcomes of the source, not requests.

### ctl op growth
Add the variant to `Op` and `Reply` (both `snake_case`); the compiler then forces an arm in `ctl::handle` (`ctl.rs:530`) and `StoreHost::route` (`store_host.rs:450`). `SCHEMA` stays 1. Old servers answer `request <id> does not parse: ...`.

### Virtual time in tests
`storage_engine::ManualClock` + `clock.drive(..)` or `ManualClock` steps; the only real wait is a watchdog with the `// real time: watchdog:` comment. Run `scripts/time-inventory.sh --gate`.

### Stderr notes
User notes go through `eprintln!("Note: ...")` (`stats.rs:247`); JSON stays clean.

## No Analog Found

| File | Role | Data Flow | Reason |
|---|---|---|---|
| `.planning/debug/170-eio-under-load.md` (append) | record | - | Plain append of run evidence; copy the heading style of the file's existing `## Evidence` entries; never edit old text. |

## Metadata

**Analog search scope:** `crates/slicefs/src`, `crates/storage-engine/src` and `tests`, `crates/chunk-store/src`, `crates/slicefs-cli/tests`, `scripts/time-inventory.sh`
**Files scanned:** 14
**Pattern extraction date:** 2026-12-24
