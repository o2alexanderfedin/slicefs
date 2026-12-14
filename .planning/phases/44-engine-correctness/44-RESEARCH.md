# Phase 44: Engine correctness - Research

**Researched:** 2026-12-09
**Domain:** Rust storage engine (collector, leases, fork/adopt), FUSE worker pool, GitHub Actions
**Confidence:** MEDIUM (code facts HIGH; the #325 race scenario and the CORR-04 design are reasoned, not run)

<user_constraints>
## User Constraints (from CONTEXT.md)

### Locked Decisions

**Read-only mount lease (#356, CORR-02)**
- A read-only mount of an `ro_compat` store writes its hold lease (a lease record only, never data). The `ro_compat` rule changes from "no writes" to "lease writes only". - **Reversibility:** one-way - owner decision of 2026-12-09 (option 1 of #356); older builds see lease records from a read-only mount. There is no store backward compatibility to keep (no deployments).

**Decided autonomously**
- [Fork race #325] Q: "How does the collector close the 5-point race of #325?" -> Selected: "After the second lease read of step 8, the collector reads the name list again. If a name was added or changed, it does not doom any pack in this round (the next round tries again). No new store record." - code-only change in `collect.rs`; no format change.
- [Fork race #325] Q: "How is each race point tested?" -> Selected: "Extend the stop hooks of `crates/storage-engine/tests/fork.rs` so the collector can stop at each of the 5 points; one test case per point for `open_branch_from` and one for `publish_from`; each reads back all data and expects no `Corrupt`." - test-only.
- [Read-only lease #356] Q: "Which lease record does the read-only mount write?" -> Selected: "The same reader hold lease that a read-write reader already writes (same record kind, same renew and expiry). No new record kind." - reuses the existing record.
- [Read-only lease #356] Q: "How is the second host simulated?" -> Selected: "Two `Store` handles with different host ids on one shared backing (directory or in-memory IO), plus the existing two-machine Docker test where it fits." - test-only.
- [Worker pool #174] Q: "How is the 200 s pool limit made safe for a slow daemon that still makes progress?" -> Selected: "Each request gets one total deadline, set below the pool limits, that `wait_step`, the busy-store retries and the commit gate read lock all use. `flush_wal` (an fsync that cannot be stopped) counts as progress: the submit and drain limits measure time with no progress, not time since submit. The 200 s values do not go up." - internal timing logic.
- [Worker pool #174] Q: "Where does the busy-store retry wait (CORR-04)?" -> Selected: "Not on the worker thread. The planner chooses the mechanism after research: a parked reply that a retry timer finishes, or a pool that adds a temporary worker while all workers wait. The write order on one file must stay the same as the request order." - internal; see Claude's Discretion.
- [Worker pool #174] Q: "What happens to the #174 info items and the open #170 items?" -> Selected: "Fix the small ones in this phase (stale throttle answer, `gate_wait_ms` that includes retry sleeps, clean error for a very large `--workers`). Close the rest in the issue with a reason, or move them to a new issue." - issue text and small fixes.
- [CI #174] Q: "What `timeout-minutes` does the Linux job of `ci.yml` get?" -> Selected: "A value above the slowest green run of the last 30 days, from `gh run list` data, with the number and its source in the commit message." - one line of CI config.
- [Remount #313] Q: "How is #313 closed?" -> Selected: "Run `same_host_remount_after_a_crash_is_fast` (`crates/storage-engine/tests/takeover.rs`) on `develop`, link the run in #313, and close it. Add a test only if a gap shows." - verification only.
- [Gates] Q: "Which PRs need the crash gate?" -> Selected: "The collector change (#325), the read-only lease change (#356) and the pool or retry change (#174): `crash.yml` in both modes, 50 rounds, on the same SHA before the merge." - follows the standing owner rule.

### Claude's Discretion
- The mechanism that moves the busy-store retry off the worker thread (CORR-04). Constraint: the write order on one file stays the same as the request order, and a `--workers 1` mount answers other requests during the retry.

### Deferred Ideas (OUT OF SCOPE)
- Virtual time for `wait_step` and the pool clocks: Phase 45 (VT-01). This phase may add a `Clock` parameter where it touches the code, but does not convert all of `src`.
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| CORR-01 | Fork/adopt never loses a pack to the collector; test stops the collector at the 5 points of #325 | Step-8 order and closure proof (section "CORR-01"); stall plan for the `Sim`; red-test-first rule |
| CORR-02 | Read-only mount of an `ro_compat` store writes a hold lease only; collector on a second host respects it | Exact code path `mount.rs:976` -> `open.rs:323`; change list; ripple list; two-host test design |
| CORR-03 | Pool has a real bound below the 200 s limits; slow-but-live daemon does not abort | Wait inventory; per-request deadline; progress watchdog in `pool.rs` |
| CORR-04 | A busy-store retry does not hold a worker; `--workers 1` answers other requests | Retry-parking design (recommended), why the "extra worker" option fails for `--workers 1` |
| CORR-05 | Linux job has job-level `timeout-minutes`; #174 info items fixed or closed | The job already has `timeout-minutes: 30`; measured slowest green job 21.5 min; item list |
| CORR-06 | Crashed machine remounts its own branch with no 15 min wait; #313 closed with evidence | Two tests (same-kernel and restart); local run 29 passed; CI run 48279780999 |
</phase_requirements>

## Summary

All six items are code changes in two crates (`storage-engine`, `slicefs`) plus one CI line and two issue closures. No new external package is needed. The order that CONTEXT gives (CORR-01 first, it is the only data-loss item) is right, and CORR-01 is a collector-only change with no format change.

Three findings change the plan from the issue text. (1) The Linux job of `ci.yml` already has `timeout-minutes: 30` (added by commit `7b61f378`, Phase 21.2). Warning 3 of #174 is stale. The real work for CORR-05 is to re-check the number: the slowest green Linux job in the last 30 days took 21.5 min, and the comment above the line still says 9.9 min. (2) The `flush` and `fsync` callbacks run the busy-store retry (`busy_retrying`, with `thread::sleep`) inside `serve`, that is, while the request holds the commit gate shared. A commit that waits for the gate then blocks every new request. So the retry problem is also a gate problem, not only a worker problem. (3) With `--workers 1` there is no pool at all (`pool: None`, `mount.rs:1349`): the request runs on the fuser reader thread. A "temporary extra worker" cannot free that thread, so the parked-reply design is the only one of the two in CONTEXT that satisfies success criterion 4 without making a pool of size 1 the macOS default.

CORR-02 is small in code (the read-only branch of `mount.rs` must open the reader with `hold = true` and start the hold renew thread), but it breaks tests that assert "the store tree does not change", and the same `hold = opened.access.is_read_write()` rule appears in `scrub` and `stats`.

**Primary recommendation:** Plan in this order: (1) CORR-01: a test that is red on current code first, then the re-read of the names after the second lease read in `collect.rs` step 8. (2) CORR-02. (3) CORR-03 and CORR-04 together (they touch `handlers.rs`, `fuse_callbacks.rs`, `pool.rs`), with a `RequestScope` deadline, a progress counter in `Pool`, and a `RetryPark` service. (4) CORR-05 and CORR-06 as one small docs/CI plan (re-measured timeout value, issue comments, closures).

## Project Constraints (from CLAUDE.md and memory)

No `./CLAUDE.md` exists in the repo (`ls CLAUDE.md` failed). The rules below come from the task prompt and from the owner memory notes shown in the session. Treat them as binding.

- Do not run `cargo fmt`. [CITED: task prompt]
- FUSE only in Docker (OrbStack); never mount FUSE on the host. [CITED: task prompt, memory "Docker Linux FUSE testing"]
- Foreground commands under 10 min; background `until`/`sleep` loops need a timeout. [CITED: task prompt, memory "Bounded wait loops"]
- No `pkill -f`, `pgrep -f`, `killall`. [CITED: task prompt]
- Tests use virtual time or injected clocks where possible, no real sleeps. [CITED: memory "Virtual time in tests"] Phase 45 converts `src`; new tests in this phase should still avoid sleeps (use gates, channels, `Sim`, `VirtualClock`).
- A flake seen once gets a fix PR or an issue the same day. [CITED: memory]
- Commit trailer and "merge only when `gh pr checks N` exits 0". [CITED: memory]
- Crash gate for lease/GC/hold/shutdown PRs: dispatch `crash.yml` (both modes, 50 rounds) on the branch before merge. [CITED: memory "Crash test gate", ROADMAP.md gate text]
- Docs pages go through the `af:plain` skill (STE). [CITED: memory "Docs via /af:plain"]
- Never mention licensing in public GitHub text; never name the owner's work-side projects. [CITED: memory]
- No globals: owner wants Config + App + one store factory (DI composition root). Prefer passing a counter (`Arc<AtomicU64>`) over a `static`. [CITED: memory "DI composition root"]
- No whole file or whole map in RAM (per-file memory bounded). [CITED: memory]
- No store backward compatibility needed. [CITED: memory "No store backward compat"]

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| Collector doom decision (step 8/9), name re-read | Engine (`storage-engine` `collect.rs`) | - | The collector owns what is live; no mount code involved |
| Fork/adopt hold rule | Engine (`writer.rs`, `reader.rs`) | - | The reader hold is an engine lease record |
| Read-only mount hold | Mount layer (`slicefs` `mount.rs`, `open.rs`, `lease.rs`) | Engine (`Reader::open_*` with `hold`) | The mount decides to open with a hold and runs the renew thread; the engine writes the record |
| Per-request deadline | FS core (`slicefs` `filesystem.rs`, `handlers.rs`) | `fuse_callbacks.rs` `serve` | Waits live in `CellGuard::wait_step`, the retry loops and `hold_shared` |
| Pool progress watchdog, drain | `slicefs` `pool.rs` | `fuse_callbacks.rs` `destroy` | `submit` and `drain_and_join` own the abort |
| Busy-store retry parking | `slicefs` (new module next to `pool.rs`) | `fuse_callbacks.rs`, `handlers.rs` | Needs the fuser `Reply`, so it sits at the callback layer; the retry logic must stay free of fuser types for loom |
| CI job limit | `.github/workflows/ci.yml` | - | One line |

## Standard Stack

No new libraries. The phase uses what the workspace already has.

### Core
| Library | Version | Purpose | Why |
|---------|---------|---------|-----|
| `storage-engine` (workspace) | path | collector, leases, `Sim` test world (`conformance::sim`) | Existing; `fork.rs` already uses `Sim` |
| `slicefs` (workspace) | path | mount, pool, filesystem core | Existing |
| `chunk-store::sync::raw` (workspace) | path | `Mutex`, `Condvar`, atomics that swap to `loom` under `--cfg loom` | Pool and gate models already use it [VERIFIED: `pool.rs:18-20` imports] |
| `loom` (already a dev dependency, `--cfg loom`) | as locked | model checks of new sync code | `scripts/safety/model.sh` runs `loom_` tests of crates `chunk-store slicefs` [VERIFIED: `scripts/safety/model.sh` MODEL_CRATES default] |

### Alternatives Considered
| Instead of | Could Use | Tradeoff |
|------------|-----------|----------|
| Parked reply + retry thread | Temporary extra pool worker | Cannot help `--workers 1` (no pool); see CORR-04 |
| `try_read` poll for the gate deadline | Leave `RwLock::read` blocking, bound it by other requests' deadlines | See CORR-03 |

**Installation:** none. **Package Legitimacy Audit:** no external package is added in this phase, so no `package-legitimacy` run is needed. If the plan adds one (it should not), run the gate first.

## Architecture Patterns

### System Architecture Diagram (collector step 8 and the fork/adopt race)

```
collector round (storage-engine collect.rs)                    forker / reader (other actors)
-------------------------------------------                    -------------------------------
step 3  packs() list + tables
step 4  roots(None): L1 leases, names, L2 leases  -- (1) source commit made after this read
step 5  pick + copy
step 6  swap #2: condemned list published
step 7  wait(): leases() until each writer saw round
step 8  roots(Some(saved)):
          L1  leases()  (list lease, list branch, gets)   <-- (3) hold made after this
          names: list Space::Name, then Space::Branch     <-- (2) source name deleted before this
                 each live key -> get_tag/get_branch        <-- (4) new name made after the list passed its key
          L2  leases()                                     <-- (5) reader closed before this
          [NEW R3: re-list names; if a live name is new/changed -> skip dooming]
        mark(sure, held)
step 9  decide(): go = condemned - saved; keep best pack of each live object
        write_moved()           (records "pack X moved to Y" before the doom)
step 10 swap #3: doomed list      step 11 delete_doomed()
```
Sources: `collect.rs:283-380` (step order), `collect.rs:736-800` (`roots`: leases, then `Space::Name` and `Space::Branch` pages, then leases again).

### Recommended project structure (new or changed files)
```
crates/storage-engine/src/collect.rs        # R3 re-read of names after L2 (CORR-01)
crates/storage-engine/tests/fork.rs         # 5-point scenarios (CORR-01)
crates/slicefs/src/mount.rs                 # ro_compat arm: hold + renew thread (CORR-02)
crates/slicefs/src/open.rs                  # store_io_read_branch -> held variant (CORR-02)
crates/slicefs/src/header.rs                # docs of the ro_compat rule; messages (CORR-02)
crates/slicefs/src/pool.rs                  # progress counter; no-progress submit/drain (CORR-03)
crates/slicefs/src/request.rs (new)         # RequestScope: deadline + progress tick (CORR-03)
crates/slicefs/src/retry.rs (new)           # RetryPark: parked retries, per-inode FIFO (CORR-04)
crates/slicefs/src/handlers.rs              # retry loops return "Busy" instead of sleeping
crates/slicefs/src/fuse_callbacks.rs        # park the reply; drain parked in destroy
.github/workflows/ci.yml                    # timeout value + comment (CORR-05)
```

### CORR-01 (#325): the race and the fix

**What the code does now.** Step 8 is `roots(Some(&mut saved), ...)` (`collect.rs:361`). Inside `roots`, the order is: `self.leases()` (first lease read, L1), then `of_leases`, then the name pages (`Space::Name`, then `Space::Branch`; each live key is read with `get_tag`/`get_branch` and its head commit becomes a "sure" root), then `of_leases(&self.leases()?, ...)` (second lease read, L2) [VERIFIED: `collect.rs:758-799`]. The five conditions of #325 map onto this order exactly:

| # | Condition of #325 | Position in the collector timeline |
|---|---|---|
| 1 | Source commit newer than the read of step 4 | after step 4 `roots(None)` (`collect.rs:306`) |
| 2 | Source name deleted before step 8 lists names | before the `list name`/`list branch` pages of step 8 |
| 3 | Reader hold made after the first lease read of step 8 | after L1, before the name pages |
| 4 | New name made after the name list passed its key | after the page that would hold the key was listed |
| 5 | Reader closed before the second lease read | before L2 |

**Does "re-read the names after L2" close all 5?** Yes, for both operations. Proof sketch: a fork or adopt keeps the reader hold until `open_branch_from` / `publish_from` returns (doc comment at `writer.rs:372-374`), and the new name is written inside that call: `create_branch` swaps the branch record (`writer.rs:520`), `make_tag` calls `create_tag` (`writer.rs:1318`). So the new name exists before the reader is closed (point 5), which is before L2, which is before the re-read R3. So R3 always lists the new name. If the new name was made *after* R3, the reader was still alive at L2 and its hold is seen by L2 (point 3 puts the hold before L2). The remaining case, a hold made after L2, means the reader opened after step 6 published the condemned list; that is the protocol's own rule for readers, not part of #325. [ASSUMED: the last sentence rests on the protocol text in `docs/design/storage-many-writers.md`, not re-read here; the planner should confirm in the red test that the "hold after L2" order is refused or safe.]

For adopt (`publish_from`) the writer's lease also carries the commit in `committing` (`writer.rs:1311`) and `of_leases` seeds `committing` as a sure root (`collect.rs:749-751`). That does not close the race: `end_tag` clears `committing` (`writer.rs:1388`) before L2 can run, so the same five points apply. [VERIFIED: `writer.rs:1307-1335`, `1387-1395`]

**What must be right in the fix.**
1. The re-read must come after L2 and cover both `Space::Name` and `Space::Branch`.
2. "Changed" means: a live name (value length above `TOMBSTONE`, see `collect.rs:776`) that was not live in the first listing. A pure delete is harmless. Tombstoned keys that become live again (create-after-delete) must count as new.
3. The skip must come **before** `decide()`/`write_moved()` (`collect.rs:370-373`), so the round writes no `moved` record for packs it will not doom. After the skip, the round must end cleanly: the state `gc.condemned` stays published, so call the same path that a failed round uses (`free()`, `collect.rs:420-432`) or simply fall through with `doomed = []` and run steps 10-11 with an empty doomed list. The planner must choose one and test that the next round starts from a state that `delete_doomed` accepts. [ASSUMED: I did not trace `free()` against a skipped round; this is the part of the change with the most risk of a stuck `condemned` list.]
4. Memory: do not keep all names in RAM (owner rule, 1B+ files, no whole map). Use an order-independent digest of the live names of the first pass (count and a wrapping sum of a 128-bit hash of each key, per space) and compare it with the same digest of the second pass. A pure delete between the passes would also change the digest and cause a harmless skip; the window is only the duration of step 8's own name walk, so a false skip is rare. A precise alternative (a sorted spill of key hashes and a merge compare using the `Sorter`) exists but is more code.
5. Livelock: a store with a constant stream of new names could skip every round. Mitigation: the window is only the name walk of step 8 (not the whole round), and the next round retries. Add a counter to `Collected` (for example `skipped`) so a repeated skip is visible. [ASSUMED: acceptable to the owner; CONTEXT says "the next round tries again".]

**First task of the plan: a test that is red on the current code.** Condition 1 is the least obvious. At step 3 the packs of a live writer are `Look::OfWriter` (`collect.rs:821-826`), and a pack that a commit names after step 4 is added by `late_packs` as `OfWriter` (`collect.rs:866-890`). So a source commit made after step 4 only gets its packs condemned if a pack that was listed at step 3 had no live object at step 4 and the new commit then points at its objects. The likely way is a dedup hit: the source writer puts an object that already sits in an old pack of dead data (the `source_with(dead)` helper writes `blob(1000 + n)` as dead objects; a later put of the same blob dedups, see `store_new` `dedup` check at `writer.rs:895`). [ASSUMED: this construction is my reasoning, not run.] If the full 5-condition scenario cannot be made red on the current code, record that as an open question and ask the owner or the author of plan 41-11 before changing `collect.rs`. A fix with no failing test would not prove anything.

**Where to put the stop points (test design).** `fork.rs` stops the collector with a `Sim` plan closure that sees every store call: `Call { actor, number, op, key, change }` and returns a `Fate` (`Fate::Stall(Duration)` makes the process sleep before the call). The existing test stalls at the third swap of `gc/state` [VERIFIED: `fork.rs:187-199`; `sim.rs:24-51`]. `Sim` keys: `get` has key `"{space.dir()}/{key}"`, `list` has key `space.dir()` (`name`, `lease`, `gc`, `branch`, `moved`) [VERIFIED: `sim.rs:517-560`, `shared.rs` `Space::dir`]. The call order of the collector after the condemn swap (swap number 2 of `gc/state`) is:

1. `wait()` (step 7): `list lease`, `list branch`, then `get` for each key. With only reader leases, one pass.
2. Step 8 L1: `list lease`, `list branch`, gets.
3. Names: `list name`, `get name/<k>`; `list branch`, `get branch/<k>`.
4. L2: `list lease`, `list branch`, gets.
5. Marking reads, `moved` swap if needed, swap number 3 (doom).

So the five points reduce to three stall locations: **A** before swap 2 (point 1 and 2: do the commit, delete the name), **B** before the first `list name` after swap 2 (point 3 hold made, point 2 name deleted), **C** before the first `list lease` that follows a `list name` after swap 2 (point 4 new name, point 5 reader closed). Use a counter or flag in the plan closure (the existing test uses an `AtomicBool` and a counter). The forker actor polls flags with `clock.sleep` (virtual time) and acts in each window. This is call-order based and so it is tied to the current step order; if the owner prefers, a `#[doc(hidden)]` hook enum in `CollectOptions` (fired at step 8 start, after L1, after each name page, before L2, after L2) is more robust but adds production surface. Recommend the `Sim` plan (matches CONTEXT: "extend the stop hooks of `fork.rs`"). `conformance::model::options()` sets `dead_one_of: u64::MAX, small_packs: 4` [VERIFIED: `model.rs:38-44`], so any dead byte condemns a pack.

For "one case per point": the full race needs all five at once. Recommend one full-race scenario per operation (fork and adopt) that must be red before and green after, plus one case per point where that single condition is removed or moved (for example the hold made before L1) that must be green both before and after the fix. That gives 5 + 1 cases per operation and shows that the test, not only the fix, is sound.

### CORR-02 (#356): the read-only `ro_compat` mount

**Exact path where the lease is skipped** [VERIFIED by reading]:
- `mount.rs:976` `header::Access::ReadOnly(flag) =>` calls `header::lock_read_mount` (`mount.rs:985`) and `load_store_read_only_on` (`mount.rs:986`). It returns `(meta, io, false, None)` and sets no `held_ref`, so the renew match at `mount.rs:1082-1087` ends in `(None, None, None) => None`: no renew thread.
- `load_store_read_only_on` -> `open_read_only_branch` (`mount.rs:374`) -> `crate::open::store_io_read_branch` (`mount.rs:383`).
- `open.rs:323` `store_io_read_branch` opens with `OpenMode { front: Some(opts.clone()), ..OpenMode::bare() }` (no `lease_proof`) and `Reader::open_branch(&es, branch, false)` (hold = false) (`open.rs:328-329`). The doc comment at `open.rs:317-322` states the old rule: "The reader takes no hold ... The collector does not run beside such a mount (`header::refuse_beside_readers`)". That only holds on the same host: it uses the host-local store lock (`header.rs:1101-1113`).

**What to change:**
1. In the `ReadOnly` arm: open the branch with a hold. The helper already exists: `store_io_read_branch_held` (`open.rs:360`) calls `store_io_read_held` with `hold = true` and `lease_proof: header.node()` (`open.rs:405`). The same-branch journal read (`open_read_only_branch`, pending-log refusal) must stay as is.
2. Set `held_ref = Some(branch)` (or add an arm) so the renew match starts `RenewThread::start_hold(Arc::clone(fs.content()), name, sink)` (`lease.rs:197`). Without the renew thread the hold expires after `expire` (15 min) or, on a collector of another host, the record "does not change" and the collector ends it (`collect.rs:524-575`).
3. Keep `header::lock_read_mount` for now: `rehash` still uses it (`rehash.rs:291`) and a local `slicefs gc` still checks it. Do not remove it in this phase. Phase 49 (OBJ-05) takes no store lock, and the roadmap says its plan must show how that fits CORR-02 [CITED: ROADMAP.md line 251]; leave a note for that plan.
4. Update the rule text: `header.rs:22` ("an unknown ro_compat flag gives read-only access (a write is refused)"), `msg_mount_read_only` and the doc comments at `header.rs:1081-1103`, `open.rs:317-322`, `collector.rs:140-141,173-174`, `gc.rs:14,116`. The new rule: lease records only.
5. `scrub.rs:476` and `stats.rs:256` both compute `let hold = opened.access.is_read_write();` and say "A store that this release can only read takes no hold". With the new rule the same reasoning applies to them (a scrub on S3 beside a collector on another host has the same read error). This is not in CORR-02's text. Raise it as an open question for the owner; the change is `hold = true` in two places plus the renew thread they already start when `hold` is set.

**How a collector on host 2 judges the hold.** `Collector::look` asks `store.lease_home.judge(...)`; with no matching local proof it returns `Verdict::Unknown`, and the lease counts as dead only when its record does not change for `expire` (15 min) [VERIFIED: `collect.rs:524-575`]. So the mount's renew thread (every `renew_every`) is the proof of life for a collector on another host. A reader lease is also skipped by step 7's `wait()` (`f.lease.reader`, `collect.rs:706`), so the hold does not stall a collector round; it only protects the commit.

**Tests that change** (listed because they will go red):
- `mount.rs:1880` `ro_compat_mount_writes_nothing` compares the whole store tree before and after (`tree(&store)`) and expects equality (`mount.rs:1910-1915`). It must become: during the mount the tree differs by exactly the new lease record (`lease/<id>`, plus the lock file of the lease proof under the store's local folder, see below), and after `s.stop()` the tree equals the first tree (the hold is closed and its record is removed). The `tree()` helper walks the whole store directory, including `local/` [VERIFIED: `mount.rs:1734-1760`].
- `mount.rs:1925` `a_ro_compat_store_does_not_follow` says "takes no hold, so it cannot follow". The refusal can stay (the follow mount is a separate feature); change the comment. [VERIFIED: `mount.rs:1921-1923`]
- `mount.rs:1981` `offline_commands_see_a_ro_compat_mount`, `2099`, `2114`, `2141`, `2159` run the same mount path and compare trees or errors; re-read each. [VERIFIED: names via grep, bodies not read]
- `crates/slicefs-cli/tests/gc_cli_tests.rs:356-366`, `collector_tests.rs:283-310`, `rehash_tests.rs:397` use `lock_read_mount` as "a reader that holds nothing". They stay valid for `rehash`; reword the comments.
- `store_header_tests.rs` (`ro_compat_*`) check refusals of write commands, not the lease; expect no change but run them.

**Two-host test design (CONTEXT: two `Store` handles, different host ids, one backing).** In-process, in `slicefs` `mount.rs` tests (they already have `ro_fixture()` and `knowing()`): start the mount with the default `App` (the test flag is unknown, so access is `ReadOnly`), then open a second engine store on the same directory with `app.open_store(&location, &OpenMode::bare())` (no `lease_home`, so it cannot prove anything, like a collector on another host) and call `storage_engine::collect` directly. That bypasses `refuse_beside_readers` on purpose, which is the point: it models a host that does not see the local lock. Before the collector runs, commit a newer head on the branch so the old head is dead and its packs are condemned and doomed. Assert that the mount still reads every file (`read_all`, `mount.rs:1857`). Without the fix this test must be red (the read hits a deleted pack). For a stricter two-host proof use `HostIds::new(...)` with different ids on the two stores, as `takeover.rs` does (`DirHome::with_ids`).

### CORR-03 (#174 warning 1): bounds below 200 s

**Wait inventory in a request path** (all verified by reading unless marked):

| Wait | Where | Bound today |
|---|---|---|
| `throttle_write` / `throttle_wait` | `filesystem.rs:2180-2215`, slices of `THROTTLE_SLICE` 50 ms | `ctl.throttle_wait_ms` (about 200 ms) [VERIFIED code; value of `throttle_wait_ms` not read] |
| `gate_shared` -> `hold_shared` -> `RwLock::read` | `filesystem.rs:2141, 2221-2225` | none; waits behind a queued commit and all in-flight requests |
| Store slot wait `wait_slot` / `store_new` | `writer.rs:891-911, 967-982` | `Tuning::slot_wait` 10 s once per put (`store.rs:102` default `Duration::from_secs(10)` [VERIFIED by grep output of the line]); then `Error::Busy` |
| `CellGuard::wait_step` | `filesystem.rs:~693`; called at `1997`, `2858`, `3392`, `3431`, `4550` | slices of `STEP_WAIT` 15 s; EIO on a no-progress slice or `STEP_WAIT_MAX` 120 s **per call**; the clock `since` is local to one call |
| Loops that call `wait_step` again | `finalize_steps` (loop until no step in flight, `filesystem.rs:1995-1998`), `write` loop (`3365-3392`, up to `STEP_TRIES` 16 dropped steps in a row), `drain_lined_up` (`2765-2790`) | each turn can wait up to 120 s again; a request can sum several |
| Busy-store retry: `handle_write_retrying` | `handlers.rs:452-481` | `store_busy_limit` = `STORE_BUSY_RETRY_MAX` 60 s [VERIFIED: `filesystem.rs:296`]; new attempt starts only before the limit; each attempt can wait `slot_wait` 10 s |
| Busy-store retry: `busy_retrying` (flush, fsync) | `handlers.rs:489-518`; callers inside `serve` at `fuse_callbacks.rs:439, 492` | same 60 s, **while the gate is held shared** |
| `flush_wal` (fsync) | `handlers.rs:265, 276`; `serve` at `fuse_callbacks.rs:464, 492` | none; inside the gate |
| Write-out of log records `log_write_out` | `metadata/src/store.rs:700-717` | `is_write_wait` handling; `wait_for` with a deadline is `#[cfg(test)]` only (`wal/mod.rs:241-252`) [VERIFIED] |
| `flusher` steps (own thread) | `flusher.rs` | not a request path |

The comments in `pool.rs:27-38` and `filesystem.rs:291-296` quote "192.4 s", `BEHIND_WAIT` and `WRITE_WAIT`. Those two constants have no definition in production code (grep found none outside comments; `wait_for` is `cfg(test)`), so the comment sum is stale. Update the comments when the new bound lands.

**Recommended design.**

1. **`RequestScope` (new, `request.rs`).** A thread-local `Deadline` set when a request job starts (pool worker, or inline on the reader thread) and cleared at the end, in the same style as the existing thread-local `STORE_BUSY` (`filesystem.rs:337-368`) and `PROGRESS` (`chunk-store/src/lib.rs:94-117`). API: `RequestScope::enter(limit)`, `remaining() -> Duration`, `expired() -> bool`. Keep every time read of the new code in this one module so Phase 45 (VT-01) can convert it at one place; do not add a `Clock` parameter now.
2. **`REQUEST_MAX` = 120 s** (equal to `STEP_WAIT_MAX`). Consumers:
   - `wait_step`: clamp each slice to `remaining()`, return EIO when `expired()`. This removes the "clock restarts for each step" problem: the deadline spans the request, not the call.
   - `handle_write_retrying` and `busy_retrying`: replace `limit = fs.store_busy_limit()` by `min(store_busy_limit, remaining())`.
   - gate read lock: see point 3.
   - `STEP_TRIES` loops get the deadline through `wait_step`; no new constant.
3. **Gate.** CONTEXT says the commit gate read lock uses the deadline. `std::sync::RwLock` has no timed read. Use `try_read()` in a loop with short exponential sleeps (1 ms up to 50 ms) when the first `try_read` fails, until `remaining()` is zero, then EIO. `try_read` also fails while a writer waits, so this also covers "a queued commit blocks new readers". Keep the fast path (`try_read` succeeds) free of sleeps. `hold_shared` is modeled by loom (`filesystem.rs:7755+`); extend that model with the failing-`try_read` path. Alternative (not recommended): leave `read()` blocking and rely on the fact that it waits only for in-flight requests, each of which is deadline-bounded. That fails when an in-flight request is in `flush_wal` (not bounded).
4. **No-progress watchdog in `pool.rs`.** `submit` (`pool.rs:238-253`) and `close_and_wait` (`pool.rs:279-294`) now abort only if **no progress** was seen for `submit_wait` / `limit`. Progress is an `Arc<AtomicU64>` counter owned by the `Pool` and shared with the file system (pass it in from `mount.rs`; do not use a `static`, owner rule). It increments when: a job ends (`worker_loop`), a `wait_step` slice sees the step's progress count move, a store put or read ends (extend `chunk_store::with_progress`, which today replaces the thread-local counter in nested calls, `lib.rs:103-111`: the nested step counter hides the worker counter, so the step progress closure must also bump the pool counter), the gate is acquired, and a `flush_wal` ends. While any worker is inside `flush_wal` an `uninterruptible` counter (`AtomicUsize`) is above zero and the watchdog treats that time as progress (CONTEXT: "flush_wal counts as progress"). The 200 s values do not change. Print the existing warning every `SUBMIT_WARN` while waiting.
5. **Sum check.** With `REQUEST_MAX` = 120 s, the waits that do not obey the deadline are: one store op (at most `slot_wait` 10 s), the 0.2 s throttle, the write-out of log records, and `flush_wal`. So one request ends within about 120 + 10 + 0.2 s = 130.2 s, plus any `flush_wal`, and the watchdog covers the fsync. 130.2 s is below 200 s with margin 69.8 s. [ASSUMED: write-out of log records is short; `PerOp` writes into the journal with no disk sync per `store.rs:696-699`, which I read.]

**Open point for the owner or planner (not decided in CONTEXT):** `flush`, `fsync`, `fsyncdir` run their durability wait inside `serve`, so inside the gate shared (`fuse_callbacks.rs:463-464, 489-492`; comment "The durability wait stays inside the handler"). A slow `flush_wal` therefore blocks a queued commit and, through it, all new requests. Moving `flush_wal` outside the gate would remove that coupling but changes the commit/fsync ordering argument of Phase 20; do not change it here. The deadline design above survives it: the stuck requests get EIO after `REQUEST_MAX` while the pool does not abort, because the fsync counts as progress.

### CORR-04 (#174 warning 2): busy-store retry off the request thread

**Facts that decide the design:**
- `--workers 1` means no pool: `Pool` is built only for `n_workers >= 2` (`mount.rs:1349`), and `MountedFs::run` calls `job()` on the fuser reader thread when `pool` is `None` (`fuse_callbacks.rs:82-87`). The default on macOS is 1 (`pool.rs:100-108`). The reader of a fuser session is one thread unless `n_threads` is set; SliceFS does not set it (no `n_threads` in `crates/slicefs/src`; `vendor/fuser/src/session.rs:301` defaults to 1) [VERIFIED by grep].
- Each attempt runs inside `serve` and can itself wait up to `slot_wait` (10 s) in `store_new` (`writer.rs:907-909`). Moving only the retry sleep off the thread leaves that one 10 s wait on the reader thread for the first attempt. Today the stall is up to about 70 s (`21-REVIEW.md` WR-02). After the change it is bounded by one attempt, 10 s in the default mount.
- fuser replies are `Send + 'static` (`vendor/fuser/src/reply.rs:105`), so a reply can be sent from another thread; a reply that is dropped unsent logs a warning and sends EIO (`reply.rs:151-157`). The pool already moves replies into jobs (`fuse_callbacks.rs:681`).
- A panic on a thread whose name starts with `fuser-` or `slicefs-worker-` aborts the daemon (`pool.rs:55, 86-89`). A new retry thread that runs request code must be added to `REQUEST_THREADS` and must call `chunk_store::sync::rank::require_gate(true)` like a worker (`pool.rs:352`).
- The busy flag is thread-local (`filesystem.rs:337-368`: `clear_store_busy`, `take_store_busy`), so an attempt and the check of its flag must run on one thread.
- `reply_after_locks.rs` checks that every callback body contains `serve(` and that only `serve` and `init` take the gate (`reply_after_locks.rs:7-14`); a parked reply is sent after `serve` returns, so it fits.

**Option A (recommended): park the request, retry on a timer thread.**
- The first attempt runs as today (on the worker or the reader thread). If the result is "busy" (EIO with `take_store_busy()`), the job does not sleep: it hands a `Parked` item (the retry closure, the copied payload, the completion that sends the reply) to a `RetryPark` service and returns. The service has one thread (`slicefs-retry-0`) that, per item, waits until its next due time, runs the attempt (the same `serve(attempt)` as today, so the gate is held only for the attempt), and either completes it (reply) or reschedules it with the doubling pause (`BUSY_PAUSE_MIN` 50 ms to `BUSY_PAUSE_MAX` 1 s, `handlers.rs:434-436`). An item completes with EIO when `min(store_busy_limit, remaining())` is spent or the file system is shut down.
- Write order on one file: the service keeps a FIFO per inode. `write_job` first checks a cheap `parked_total` atomic; when it is non-zero and the inode has parked writes, the new write is queued behind them (copy of the payload) instead of being applied. The retry thread applies the head of each inode's queue, then the next. With `--workers 1` this keeps today's strict arrival order. With a pool of N the order of concurrent writes to one file is not defined today (two workers run two jobs at once), so the FIFO is not a regression and not a new promise there. [ASSUMED: no other request kind needs ordering against a parked write; a write is not acknowledged until it is applied, so a conforming app cannot have a dependent request in flight.]
- Cover the same path for `flush` and `fsync` (the `busy_retrying` callers): they also sleep, and they do it inside `serve` (gate held shared up to 60 s). Restructure them like the write: the attempt is `serve(flush_once)`, the pause is outside the gate, and a busy result parks the request. `fsync` then runs `flush_wal` after a successful flush (inside its own `serve`). In a debug build the `debug_assert!(held().is_empty())` in `busy_retrying` (`handlers.rs:510-514`) would already fire for a busy flush because `Rank::Gate` is on the rank stack inside `serve` (`filesystem.rs:2221-2225`); the unit tests of `busy_retrying` run it without the gate (`handlers.rs:827-860`), so nobody saw it. [ASSUMED: I did not run it.] The restructure fixes this.
- Shutdown: `destroy` (`fuse_callbacks.rs:197-220`) must drain the parked items before `self.shutdown()`: complete or fail each one, with the same no-progress rule as the pool drain. Dropping a parked reply would send EIO plus a warning, which is acceptable only as the last resort.
- Loom: `RetryPark` is pure sync code (a mutex, a condvar, per-inode `VecDeque`, a closed flag) built on `chunk_store::sync::raw`, with no fuser type and no `Instant` in the model path (items carry a due time that the model sets to zero, and `Condvar` waits in the model use the notify path, as the pool models do, `pool.rs:406-411`). Models to add under `#[cfg(all(test, loom))]` in the new module: (1) two items on one inode finish in order with a busy-then-ok attempt; (2) park races with close/drain: no item is lost, no item completes twice; (3) a worker parks while the reader parks another inode. Add the module to `MODEL_CRATES` coverage (it is in crate `slicefs`, already listed).
- Test of criterion 4 at the handler level (no FUSE, no Docker): extend `crates/slicefs-cli/tests/store_busy_tests.rs` (it has `rig()`, `slow_disk()`, `STORE_WAIT` 150 ms, a watchdog, and uses `MemShared` with a held backend [VERIFIED: file header and `rig()`]). With the pack backend held, submit a write through the callback layer's job function with `pool = None`, a completion that sends on a channel; assert that after the first attempt returns (about 150 ms), a `getattr` or `lookup` request is answered while the write is still parked; release the disk; assert the write completes and the file content is right and in order for two writes to one file. A real `fuser` reply object is not needed because the completion is a closure.

**Option B (extra worker while all workers wait): rejected.** It needs the retrying request to keep its thread, so it cannot free the reader thread when there is no pool. Making `--workers 1` build a pool of size 1 would add a thread hop and a payload copy to every macOS write (the inline path borrows the payload, `fuse_callbacks.rs:675-677`), a perf regression that `pool-bench-macos.yml` exists to measure, and the owner has not asked for it. B is fine for N >= 2 only, and so it cannot meet criterion 4 alone.

**Option C (answer EAGAIN/EIO sooner when one worker exists): rejected.** It changes the result of a valid write. The issue lists it as a possible direction, CONTEXT does not choose it.

**Residual limit to state in the plan:** the first attempt can still wait one `slot_wait` (10 s) on the reader thread with `--workers 1`. To remove that too, the first attempt on the inline path would need a "do not wait" mode of `store_new`; that is a per-call override of a store-wide `Tuning` value and is not worth doing now. Record it in the #174 close-out comment.

### CORR-05 (#174 warning 3 and info items)

- **Linux job limit.** `ci.yml` already has `timeout-minutes: 30` on the `linux` job (line 21) with the comment "The longest of the last 10 successful runs was 9.9 min; 1.5 times that, rounded up to 5 min, with 30 min as the least limit (Phase 21.2, D-07)" [VERIFIED: `ci.yml:16-21`; introduced by `7b61f378`]. The `macos` job has the same limit. So the requirement text "has a job-level `timeout-minutes`" is already true. The task is to re-measure and keep the rule: [see "Slowest green run" below].
- **Info items** (all from `21-REVIEW.md` IN-01 to IN-06 and the #174/#170 text):
  - IN-01 throttle answer reused for retries: fix (call `throttle_write()` before each attempt, or pay on every attempt after the first). With the parked design the attempt closure calls it each time.
  - IN-02 `gate_wait_ms` includes retry sleeps (`fuse_callbacks.rs:162-167`): fix; with parking the sleeps leave the job, so measure parked time separately (`busy_wait_ms`).
  - IN-05 a very large `--workers` panics or aborts after the replay: fix: `n.checked_mul(2)` in `Pool::new` (`pool.rs:190`) and refuse an absurd value in `run_mount` before the replay with the existing error text. [VERIFIED: `pool.rs:190, 195, 206`]
  - IN-04 the inline path never sets `require_gate(true)`: one line in the `None` branch of `MountedFs::run` and in the inline branch of `write`; optional but cheap and it matters because the macOS default is `--workers 1`.
  - IN-03 busy step marks the flusher pass stuck: close with a reason (small effect, bounded by the 200 ms throttle) or move to a new issue. [ASSUMED: owner prefers close.]
  - IN-06 `reply_after_locks` scan cannot see a reply inside the `serve` closure: move to a new issue (test hardening); the parked design adds one more reply site, so a short issue is justified.
  - #170 leftovers "fsync, release, replay and commit still map a busy store to EIO" and "the shutdown check does not fire during the pool drain": the first is partly covered by moving `flush`/`fsync` into the parking path; release, replay and commit stay: close in the issue with a reason or move to a new issue. The second: `drain_and_join` should end parked retries when the file system shuts down (`is_shut_down` already ends the retry loops, `handlers.rs:464`); cover it in the drain test.

### CORR-06 (#313)

- The named test exists and passes. `same_host_remount_after_a_crash_is_fast` in `crates/storage-engine/tests/takeover.rs:35-64` asserts the remount takes under 2 s, `Verdict::SameKernel`, and that the dead writer's marker is gone [VERIFIED: `takeover.rs:35-64`]. That test models a killed **process** (same kernel, journal flock free). A crashed **machine** reboots, so it comes back with another boot id: that is row 2 of the liveness table (`liveness.rs:1-15`: same machine id, other boot: "the open of a branch watches the record for one renew and one poll, then takes; the collector waits `expire`"). `a_restart_is_taken_over_on_a_dir_home` (`takeover.rs:694-728`) covers it: it asserts `Verdict::Restarted`, a wait of at least 1.1 s (renew 1 s + poll 100 ms) and under 5 s [VERIFIED: `takeover.rs:694-728`]. Cite **both** tests in the closing comment of #313 and say which one covers which crash type.
- Local run on `planning/phase-44` (`git diff --stat develop HEAD -- crates` is empty, so the crate code equals `develop` at `480b1400`): `cargo test -p storage-engine --test takeover` -> `test result: ok. 29 passed; 0 failed ... finished in 3.52s`, including `same_host_remount_after_a_crash_is_fast ... ok` and `a_restart_is_taken_over_on_a_dir_home ... ok` [VERIFIED: run in this session, log at `/private/tmp/claude-501/s/369519666953/scratchpad/takeover.log`].
- CI evidence on `develop`: run 48279780999 (push to `develop`, head `480b140065c265919be6927bfe7be68a4331679c`) concluded `success`, both jobs; the macOS job log has `test same_host_remount_after_a_crash_is_fast ... ok` [VERIFIED: `gh run view 48279780999 --log`]. URL: https://github.com/o2alexanderfedin/slicefs/actions/runs/48279780999
- **Caveats to put in the #313 comment (do not hide them):** (a) rows 1 and 2 need a machine id; with `HostIds::none()` a lease gets no proof and the remount waits `expire` (row 3, `liveness.rs` table). Linux reads `/etc/machine-id`; a container without it falls to row 3. (b) The collector on another host still waits `expire` for a row-2 lease (`collect.rs:540-544`); only the mount-side open is fast. (c) The two-machine Docker test from the issue (kill and remount) was not re-run; CONTEXT says "add a test only if a gap shows". The gap I see is only (a)/(b), which are by design.
- #174 and #313 close with evidence: the comment links the run, the test names, and the limits above. Use `gh issue close N --comment ...`. [Closing is an action for the executor, not done here.]

### Slowest green Linux job (CORR-05 data)

Method: `gh api repos/o2alexanderfedin/slicefs/actions/workflows/ci.yml/runs?created>=2026-11-09&status=success` gave 665 successful runs (the oldest kept run is 2026-11-15); for each, the jobs API gave the `Linux (...)` job `started_at` to `completed_at`. All 665 Linux jobs succeeded. [VERIFIED: ran in this session]

| Measure | Value |
|---|---|
| Slowest green Linux job | **21.5 min** (run 47541659624, PR `feature/41-17-head-on-branch`, 2026-12-05) |
| Next | 21.3 min (run 47543780588, push to `develop`), 18.8 min, 18.5 min |
| Median / 95th percentile | 11.3 min / 16.5 min |
| Current limit | 30 min (1.4 x the slowest) |

The rule in the comment (1.5 x the longest, rounded up to 5 min, at least 30) gives 1.5 x 21.5 = 32.3 -> **35 min**. Recommend `timeout-minutes: 35` and a new comment with the number, the window and the run id. This is a job-level number over a 30-day window of green jobs in green runs; a run that failed is excluded by design. The `macos` job is out of scope of CONTEXT (CORR-05 names the Linux job); leave it. The commit message needs the number and its source (CONTEXT).

### Which PRs need the crash gate

Rule: [CITED: ROADMAP.md line 247] a PR that changes lease, GC, journal, commit, shutdown, store-wiring or mount code needs a `crash.yml` run (both modes, 50 rounds) on its branch before merge, until the in-process suite runs in CI (Phase 46).

| PR | Crash gate | Why |
|---|---|---|
| CORR-01 collector change (`collect.rs`, tests) | Yes | GC |
| CORR-02 read-only lease (`mount.rs`, `open.rs`, `header.rs`, maybe `scrub`/`stats`) | Yes | lease and mount code |
| CORR-03/04 pool, retry, `fuse_callbacks.rs` destroy drain | Yes | shutdown and mount code |
| CORR-05 CI timeout, issue text, small fixes inside the pool PR | CI-only edit: no; the small fixes go with the pool PR and ride its gate | |
| CORR-06 verification and closures | No code | |

Command (same SHA as the merge): `gh workflow run crash.yml --ref <branch> -f mode=both -f rounds=50` (inputs: `mode` both/kill/stop/soak, `rounds` 1 to 50, `seed`, `soak_hours`) [VERIFIED: `crash.yml` `workflow_dispatch` inputs]. A push to a `ci/**` branch also starts it (and `macos-mounts.yml`). Each mode takes 1 to 2 hours; the job `timeout-minutes` is 100 [VERIFIED: `crash.yml` header]. Merge only when `gh pr checks N` exits 0 (owner rule).

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---|---|---|---|
| Sorted spill of name hashes | a new external-sort | `object_core::extsort::{Sorter, SortedFile}` already used in `collect.rs` | Bounded memory is an owner rule |
| Hold lease for the read-only mount | a new record kind or a new lease writer | `Reader::open_branch(..., hold = true)` via `store_io_read_branch_held`, renewed by `RenewThread::start_hold` | Decided in CONTEXT; the record, renew and expiry exist |
| Sync primitives for the retry service | `std` types directly | `chunk_store::sync::raw` | Swaps to `loom` under `--cfg loom` |
| Test world for the collector | a mock store | `storage_engine::conformance::sim::Sim` + `model::{store, options}` | Already has stalls, kills, virtual time |
| Time source in new code | scattered `Instant::now()` | one `RequestScope` module | Phase 45 converts one place |

**Key insight:** every piece of machinery this phase needs exists; the work is wiring a deadline and a hold into code that already waits and already leases.

## Common Pitfalls

### Pitfall 1: a skipped collector round that leaves `condemned` published
**What goes wrong:** the round returns after step 8 without steps 10-11, so the next round or a writer sees a condemned list with no doom.
**Why:** `free()` only resets state when the swaps before worked (`collect.rs:420-432`).
**How to avoid:** a test that runs a skipped round and then a normal round and checks the second dooms the packs and `delete_doomed` empties the list.
**Warning signs:** `Collected.packs == 0` for several rounds in the fork test.

### Pitfall 2: the 5-point test is green because the setup cannot reach condition 1
**What goes wrong:** the test passes before the fix, so it proves nothing.
**How to avoid:** write the test first and see it fail on current code. If it does not fail, stop and ask (open question 1).

### Pitfall 3: `tree()` equality tests of the read-only mount
**What goes wrong:** `ro_compat_mount_writes_nothing` and siblings go red with a lease record and a lock file in the tree.
**How to avoid:** change them to "tree equals the old tree plus the lease files during the mount, and equals the old tree after `stop`"; check that `stop` removes the hold (a leaked hold would keep the commit for 15 min and fail the second assertion).

### Pitfall 4: a hold that nobody renews
**What goes wrong:** the mount holds the commit but no renew thread runs, so a collector on another host ends the lease after `expire` and the next read fails.
**How to avoid:** the renew match in `mount.rs:1082-1087` must have an arm for the read-only branch case; assert in a test that the lease record version changes over time (use the engine `renew` hook or a short `Tuning`).

### Pitfall 5: thread-local busy flag and parked retries
**What goes wrong:** `take_store_busy()` reads a thread-local; if the attempt moves to the retry thread but the flag is read on the worker, the result looks like a plain EIO.
**How to avoid:** the attempt closure returns an explicit `Outcome::{Done, Busy}`; only the attempt wrapper touches the thread-local.

### Pitfall 6: gate held across a sleep
**What goes wrong:** `busy_retrying` inside `serve` sleeps with the gate shared; a queued commit then blocks every new request.
**How to avoid:** the retry loop is outside `serve`; the attempt is inside. Add a debug assertion test that no gate rank is held at the pause.

### Pitfall 7: a new thread that can panic with no abort
**What goes wrong:** a panic on `slicefs-retry-*` is not in `REQUEST_THREADS` (`pool.rs:55`), so the daemon goes on with a half-done request.
**How to avoid:** add the prefix to the list and extend `install_abort_hook`'s test if one exists.

### Pitfall 8: deadline double count
**What goes wrong:** the deadline starts at job start, and a request that waits 100 s for the gate has 20 s left; a slow-but-live daemon gets EIO on every request after a long fsync.
**How to avoid:** accepted trade (EIO for a request that cannot start within 120 s, not an abort of the daemon). State it in the plan and in the #174 close-out so the owner can change `REQUEST_MAX`.

## Code Examples

### Existing stop-hook pattern (extend this one)
```rust
// Source: crates/storage-engine/tests/fork.rs:187-199 (read this session)
let sim = Sim::new(1, move |c, _| {
    if c.actor == 1 && c.op == "swap" && c.key == "gc/state" {
        seen += 1;
        if seen == 3 {
            flag.store(true, Ordering::SeqCst);
            return Fate::Stall(30 * S);
        }
    }
    Fate::Go
});
```
For points B and C add a branch for `c.op == "list" && c.key == "name"` (after `seen == 2`) and for the next `c.op == "list" && c.key == "lease"` after that (the key of a `list` is `Space::dir()`; a `get` key is `"<dir>/<key>"`).

### Hold-open helper that the read-only arm should use
```rust
// Source: crates/slicefs/src/open.rs:360-362 (read this session)
pub fn store_io_read_branch_held(app: &(impl StoreOpener + Hashers), store: &Path, branch: &str) -> io::Result<(StoreIo, Commit)> {
    store_io_read_held(app, store, branch, true, Reader::open_branch)
}
```
and the renew thread it needs (`lease.rs:197`): `RenewThread::start_hold(Arc::clone(fs.content()), name, sink)`.

### Retry outcome shape (sketch, not existing code)
```rust
// New, in retry.rs. No fuser type: the completion is a closure.
pub enum Outcome<R> { Done(R), Busy }
pub struct Parked<R> {
    ino: u64,
    attempt: Box<dyn FnMut() -> Outcome<R> + Send>, // runs serve(...) on the retry thread
    complete: Box<dyn FnOnce(R) + Send>,            // sends the reply
    due: Instant, pause: Duration, deadline: Instant,
}
```

## State of the Art

| Old | Current | Impact |
|---|---|---|
| "One request ends within 192.4 s" (comment sum) | deadline per request + no-progress watchdog | pool aborts only a stuck daemon |
| Read-only `ro_compat` mount relies on a host-local lock | mount holds a lease like every other reader | collectors on any host respect it |

**Deprecated/outdated:** the `BEHIND_WAIT` and `WRITE_WAIT` names in `pool.rs:27-33` and `wal/mod.rs:267`; the "no hold" text of `open.rs:317-322`; warning 3 of #174.

## Runtime State Inventory

Not a rename or migration phase. One note: CORR-02 adds lease records under `lease/` for read-only mounts. A mount killed with `kill -9` leaves such a record; the collector on the same host ends it at once through the lock-file proof (row 1), a collector on another host ends it after `expire` with no change. That is the same as for any reader.

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|---|---|---|
| A1 | Condition 1 of #325 is reachable by a dedup hit on a dead object, so the 5-point test can be made red | CORR-01 | The test cannot be red; the fix has no proof. Ask the owner / author of plan 41-11 |
| A2 | "Hold made after L2" is refused or safe by the reader protocol | CORR-01 | A sixth race exists; extend the test |
| A3 | A skipped round leaves the state clean through the existing `free()`/`delete_doomed` path | CORR-01 | A stuck `condemned` list |
| A4 | A false skip on a pure name delete is rare and acceptable | CORR-01 | Collector starves in a store with heavy name churn; use the precise sorted-set compare |
| A5 | No other request kind needs ordering against a parked write | CORR-04 | Visible reorder for `truncate` or `O_APPEND` mixes; add them to the per-inode queue |
| A6 | `REQUEST_MAX` 120 s and the 130 s sum are acceptable | CORR-03 | Owner may want a lower or higher bound |
| A7 | A debug build would hit the `debug_assert!` in `busy_retrying` inside `serve` | CORR-04 | Only a note; no impact if wrong |
| A8 | IN-03 and IN-06 close or move to a new issue is acceptable to the owner | CORR-05 | Owner may want them fixed now |
| A9 | Scrub and stats on an `ro_compat` store should also take a hold | CORR-02 | Owner may want CORR-02 limited to the mount |

## Open Questions

1. **Can the 5-condition scenario be made red on current code?** What we know: the five positions map to the collector order. What is unclear: how a source commit made after step 4 can have its packs condemned (the `OfWriter` rules at `collect.rs:821-826` protect a live writer's packs). Recommendation: first task of the first plan is the red test; if it cannot be written, stop and ask.
2. **Should scrub and stats of an `ro_compat` store also hold?** `scrub.rs:476` and `stats.rs:256`. Recommendation: yes, same rule, two lines; owner confirms.
3. **Should `flush_wal` stay inside the gate?** Recommendation: leave it; document that the deadline plus the progress rule keep the daemon alive.
4. **Hard cap for "fsync counts as progress"?** CONTEXT sets no cap; a hung disk would then never abort the daemon. Recommendation: no cap, print a line every 60 s while in `flush_wal` so the operator sees it.
5. **Precise or digest compare of names?** Recommendation: digest first.

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|---|---|---|---|---|
| `cargo`/`rustc` | all tests | yes, `~/.cargo/bin` (not on the default shell PATH of the agent) | not probed | use the full path or `export PATH` |
| `gh` | issues, runs, workflow dispatch | yes (authenticated; used in this session) | not probed | none |
| Docker (OrbStack) with `/dev/fuse` | crash gate runs locally, FUSE mount tests | not probed (the gate runs on GitHub Actions) | - | `crash.yml` on Actions |
| `loom` toolchain (`scripts/safety/model.sh`) | loom models of the new sync code | not probed | - | `safety.yml` CI job |

`target/` was nearly empty at the start (3.8 MB); a first `cargo test -p storage-engine --test takeover` built and ran in under the 10 min limit.

## Validation Architecture

### Test Framework
| Property | Value |
|----------|-------|
| Framework | `cargo test` (Rust test harness), `tempfile`; `Sim` world in `storage-engine`; `loom` under `--cfg loom` |
| Config file | none (workspace `Cargo.toml`); loom via `scripts/safety/model.sh` |
| Quick run command | `cargo test -p storage-engine --test fork` |
| Full suite command | `cargo test --workspace` (CI: macOS job; Linux job via `scripts/docker-linux-test/run.sh all`) |

### Phase Requirements -> Test Map
| Req ID | Behavior | Test Type | Automated Command | File Exists? |
|--------|----------|-----------|-------------------|-------------|
| CORR-01 | 5-point race, fork and adopt, reads back whole, no `Corrupt` | integration (Sim) | `cargo test -p storage-engine --test fork` | file yes, cases Wave 0 |
| CORR-01 | skipped round leaves a clean state | integration | `cargo test -p storage-engine --test fork skipped` | Wave 0 |
| CORR-02 | read-only `ro_compat` mount writes only a lease; second-host collector does not break reads | unit/integration | `cargo test -p slicefs --lib mount::tests::ro_compat` | yes (changed) + Wave 0 |
| CORR-03 | request deadline clamps `wait_step`, retries, gate | unit | `cargo test -p slicefs --lib request` | Wave 0 |
| CORR-03 | pool does not abort while progress moves; aborts when none | unit (short limits) + loom | `cargo test -p slicefs --lib pool`; `scripts/safety/model.sh` | partly (`pool.rs` tests), Wave 0 |
| CORR-04 | `--workers 1` answers others while a write is parked; order kept | integration | `cargo test -p slicefs-cli --test store_busy_tests` | file yes, cases Wave 0 |
| CORR-04 | `RetryPark` order, drain, no lost or double completion | loom | `scripts/safety/model.sh` | Wave 0 |
| CORR-05 | `timeout-minutes` set; issue text | manual (config + `gh`) | `grep -n timeout-minutes .github/workflows/ci.yml` | yes |
| CORR-06 | takeover tests pass | integration | `cargo test -p storage-engine --test takeover` | yes (29 passed locally) |

### Sampling Rate
- **Per task commit:** the single test file the task touches (`--test fork`, `--test takeover`, `--lib pool`).
- **Per wave merge:** `cargo test -p storage-engine` and `cargo test -p slicefs --lib`.
- **Phase gate:** CI green (`gh pr checks` exit 0) and `crash.yml` both modes 50 rounds for the three PRs above; loom job green.

### Wave 0 Gaps
- [ ] `crates/storage-engine/tests/fork.rs` - the 5-point cases (red first)
- [ ] `crates/slicefs/src/request.rs` - deadline unit tests with short durations
- [ ] `crates/slicefs/src/retry.rs` - loom models and order tests
- [ ] changed assertions in `crates/slicefs/src/mount.rs` read-only tests
- [ ] a short-limit pool test: `Pool::with_limits(n, slots, bytes, submit_wait)` already takes a custom `submit_wait`; add a progress-ticking job that outlives `submit_wait` and assert no abort (the abort path calls `std::process::abort`, so test the decision function, not the abort)

## Security Domain

`security_enforcement` is not set in `.planning/config.json` (keys: mode, granularity, parallelization, commit_docs, model_profile, workflow.*), so it is enabled.

### Applicable ASVS Categories

| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no | - |
| V3 Session Management | no | - |
| V4 Access Control | partly | a read-only mount must still write nothing but its lease; test asserts the tree diff |
| V5 Input Validation | partly | `--workers` upper bound: reject absurd values with a clean error before replay |
| V6 Cryptography | no | lease proof digests exist already (`liveness.rs`); no new crypto |

### Known Threat Patterns

| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| Read-only mount writes more than a lease | Tampering | tree-diff test; the hold uses the existing record only |
| Lease leaks host ids to the shared store | Information disclosure | the existing proof stores keyed digests only (`liveness.rs` header comment); the read-only mount reuses `lease_proof` and adds no raw id (memory "IDs in shared store: keyed") |
| Resource exhaustion by a huge `--workers` | Denial of service | checked arithmetic and an upper bound in `run_mount` |
| Pool abort on a slow but live daemon | Denial of service | no-progress watchdog |

## Sources

### Primary (HIGH confidence, files read this session)
- `crates/storage-engine/src/collect.rs` (1-120, 240-515, 480-1210): step order, `roots`, `leases`, `look`, `decide`
- `crates/storage-engine/src/writer.rs` (340-625, 870-1000, 1225-1420, 1540-1620): `open_branch_from`, `adopted`, `create_branch`, `publish_from`, `make_tag`, `store_new`
- `crates/storage-engine/src/reader.rs` (20-165): hold open and lease
- `crates/storage-engine/tests/fork.rs`, `tests/takeover.rs` (35-64, 694-728)
- `crates/slicefs/src/pool.rs`, `fuse_callbacks.rs` (40-230, 640-720), `handlers.rs` (225-290, 380-520), `filesystem.rs` (270-340, 640-720, 1830-1900, 2125-2260, 3640-3730), `mount.rs` (835-1110, 1340-1360, 1700-1930), `open.rs` (300-470), `lease.rs` (150-330), `header.rs` (1-50, 370-400, 465-480, 1080-1130)
- `crates/slicefs-cli/tests/store_busy_tests.rs` (1-120), `reply_after_locks.rs` (1-60)
- `.planning/milestones/v2.2-phases/21-worker-pool/21-REVIEW.md`, `.planning/milestones/v2.5-phases/41-mount-slicefs-on-the-new-store/41-REVIEW-FIX.md`
- `.github/workflows/ci.yml` (1-120), `crash.yml` (1-80), `scripts/safety/model.sh`
- GitHub issues #325, #356, #174, #313, #170 (`gh issue view --json`)
- `gh api` job data for 665 successful ci.yml runs; run 48279780999
- Local run: `cargo test -p storage-engine --test takeover` (29 passed)

### Secondary (MEDIUM)
- `vendor/fuser/src/reply.rs` (`Reply: Send + 'static`, drop sends EIO), `session.rs` (`n_threads` default 1), read via grep and short reads only
- `.planning/ROADMAP.md` gate text (lines 232-262), `.planning/STATE.md`, `.planning/REQUIREMENTS.md`, `44-DISCUSSION-LOG.md`

### Tertiary (LOW)
- None from the web. This phase needed no external documentation; no Context7 or web search was run.

## Metadata

**Confidence breakdown:**
- Standard stack: HIGH, no new packages.
- Architecture: MEDIUM, the collector fix and the deadline design are reasoned from code, not run; the parked-retry design is not prototyped.
- Pitfalls: MEDIUM.

**Research date:** 2026-12-09
**Valid until:** 2026-12-23 (the code under `collect.rs`, `pool.rs`, `fuse_callbacks.rs` changes with each plan of this phase)
