# Phase 61: Several mounts, part 2 (GC cut, crash replay, unmount and root list) - Research

**Researched:** 2026-12-21
**Domain:** engine collector beside several writers of one process (sibling hits), per-branch write log replay, signal and unmount paths of the store process (`StoreHost`), local `ctl/` files, `root list` and `report` output
**Confidence:** HIGH for the code facts (read this session on `develop` at 9c47a505); MEDIUM for the design (it needs owner answers on the doors in "Owner questions")

## User Constraints

There is no `61-CONTEXT.md` (no discuss step ran). The constraints below come from `.planning/ROADMAP.md` (v2.8 section and Phase 61 entry), `.planning/REQUIREMENTS.md`, the locked Phase 60 decisions and the owner memory. Treat them as locked.

### Locked (owner)
- "store format 11 is frozen. Each layout change needs a read path for old stores, and the format-11 fixture check of Phase 52 must pass." [VERIFIED: .planning/ROADMAP.md:269]
- "Tests use virtual time (the injected `Clock`), not fixed real waits. The memory of the daemon for one file stays bounded. Each optimization is injectable through `App`. Linux FUSE tests run only through `scripts/docker-linux-test/run.sh`. Speed numbers come from interleaved A/B runs, not from a quiet machine. Each docs page goes through `af:plain`." [VERIFIED: .planning/ROADMAP.md:269]
- "Phases 60 and 61 change `--help`, the mount options and the data that `slicefs report` reads. Each change updates `commands.md` and `troubleshooting.md` in the same PR (the Phase 59 check fails if not). `slicefs report` must show each mount when several run (RPT-01 names one running mount)." [VERIFIED: .planning/ROADMAP.md:277]
- Phase 61 = MULTI-03, MULTI-04, MULTI-06, MULTI-07, MULTI-08; the GC cut "replaces the guard". [VERIFIED: .planning/ROADMAP.md:276, 385-396]
- "Not in this milestone: several processes that write one store (#92 option b) ..." [VERIFIED: .planning/ROADMAP.md:280]
- Phase 60 decisions D1-D4 stay locked (60-CONTEXT.md): D1 the first `slicefs mount` is the store process and lives until the last mount ends; a joined mount stays in the foreground. D2 `Op::Mount` under ctl schema 1, local-only files `ctl/mount-<id>.lock` and `.end`, "Nothing new goes into the shared store; format 11 does not change." D3 options of the whole store are fixed by the first mount (`--gc-interval` is one of them). D4 (a) `root commit` with no ref is refused when several roots are mounted; (b) read-only mounts counted for the guard; (c) stored once after durable; (d) the MULTI-05 text. [VERIFIED: .planning/phases/60-several-mounts/60-CONTEXT.md:5-12]

### Owner memory that applies
- Since v2.6.0 every format or layout change needs a read path; a format freeze is an owner call. Store compat since format 11.
- No whole file in RAM (per-file daemon memory bounded); DI composition root (`Config` + `App`, injectable); virtual time in tests; every background wait loop has a bound.
- Linux FUSE tests in OrbStack Docker through `run.sh`; FUSE-T/FSKit on the macOS host; a flake seen once gets a fix or an issue the same day.
- Docs via `af:plain`; no license talk; never name the owner's work-side projects ("a program that embeds SliceFS"); no e-mail in the repo.
- Merge only when `gh pr checks N` exits 0 and the PR head contains current develop; commit trailer `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`; delete a branch only after its PR is MERGED; parallel agents use their own worktree.
- Crash test (`crash.yml`) does not gate merges; the nightly develop run is the net.

### Release state of the Phase 60 parts
- Phase 60 (merge 392f8fd6) is not in `v2.7.0`: `git merge-base --is-ancestor 392f8fd6 v2.7.0` says no. [VERIFIED: git, this session] So `Op::Mount`, `ctl/mount-<id>.lock`, `ctl/mount-<id>.end` and the store process are unreleased.
- `git grep` of `REPORT_FORMAT|RECORD_SCHEMA|MOUNTS_SCOPE|JSON_SCHEMA|const SCHEMA` at the tag `v2.7.0` finds only `crates/slicefs/src/ctl.rs:80:pub(crate) const SCHEMA: u32 = 1;` and `crates/slicefs/src/roots.rs:36:const JSON_SCHEMA: u32 = 2;`. [VERIFIED: git grep v2.7.0, this session] So `slicefs report` (Phase 58), its `report: 1` format, `mounts.scope` and the record `mount-<id>.json` with `RECORD_SCHEMA` 1 are also unreleased (two-way until v2.8 ships).
- Released in `v2.7.0` and thus a contract now: the spool `SCHEMA` 1 and the `root list` / `pin list` JSON `schema` 2 with its documented keys (and the text table of `root list`).

### Deferred (OUT OF SCOPE)
- #92 option (b), #654, #688, #155, NVMe, #110 builds, prolly tree, telemetry, #657. [VERIFIED: .planning/ROADMAP.md:280]
- From Phase 60 deferred items, NOT for this phase: flake #662 (tag-cache), the nightly clippy errors in `benchmarks/prolly-bench`, the temp-branch leak of a lost role race, join start errors on stderr, the `s3.path_style`/`s3.allow_http` "given" rule. [VERIFIED: .planning/phases/60-several-mounts/deferred-items.md]

## Project Constraints (from CLAUDE.md)

There is no `CLAUDE.md` in the repository root. The user-level `~/.claude/CLAUDE.md` asks: "Avoid doing things with little to no value." The owner memory above is the binding list.

## Summary

The GC part is smaller than the roadmap text suggests. The engine collector already takes one consistent cut over all writers of a store: step 3 lists packs and then leases, step 8 reads leases, then all tags and heads, then leases again, and a round dooms nothing when a name changed. The protocol is written for many writers on many machines (`docs/design/storage-many-writers.md` "Collect", "Why this is safe"). Each mounted root is one engine writer with its own lease. So the "GC cut over all mounted roots" is the engine round; it needs no stop of the commit gates of all roots (that would break MULTI-02). What Phase 60 added that the proof does not cover by test is the in-process sibling lookup (`Siblings`, MULTI-01). The code follows the hit rules (a hit through a sibling goes through `load_pack` and is noted), but the conformance model runs with `siblings: None` and `crates/storage-engine/tests/siblings.rs` has no collector. MULTI-03 therefore needs: (1) the model and `each_step` runs with a shared sibling set and a collector, (2) one collector per store process instead of one per writable root, (3) removal of the interim guard in all its places, (4) SliceFS-level and Linux tests that write in two roots while rounds run, then read back every file by hash and run `scrub`.

Crash replay is per branch by construction: each branch has its own journal `local/<key>.journal` and lock `local/<key>.lock` [CITED: 60-RESEARCH.md Summary and Pattern 3; not re-read this session], and `start_in` replays the journal of the branch it opens. The log of A cannot be replayed into B. The phase must prove it (in-process suite with two roots on one halted host, and a `kill -9` step on Linux), and cover the case that the GC ends the dead lease of A and frees its uncommitted packs before A is mounted again. The design says replay needs only the head and the journal, so that case is safe; it must still be a named test. A new risk appears once the guard is gone: a joined root replays its log before its renew thread starts, so a host collector round waits for that lease and can end it after `expire`.

Unmount and signals mostly work, with three defects: (a) `slicefs unmount <first mount point>` with no `--store` waits 30 s for the store process and then fails; (b) a signal after the first mount point has already ended prints "the unmount failed (busy?)" although the other roots are unmounting, and a second signal then exits with no final commit for every root; (c) the review item IN-01 (a FUSE-T server of another root can be selected by a suffix match) is a MULTI-06 risk on macOS. `root list` needs a new local link from a mount to its ref (the mount record holds no ref by design), and a mounted new branch is not a ref until its first commit (#740), so it cannot show. `report` already lists each mount record; a joined mount has no `workers`/`backend`/`fuse_t_version` facts, and MULTI-08 says "mount point" while RPT-02 forbids paths.

**Primary recommendation:** Treat the engine round as the GC cut, prove it with sibling-aware model and each-step runs, move the collector into `StoreHost` (one per store process), delete the guard, start lease renewal before a replay, fix `unmount` without `--store` through the lock file that the store process holds open, fix the signal stop return value, add a local `ctl/mount-<id>.ref` file for `root list`, and get owner answers on the six questions below before the plan step locks the output formats.

## Owner questions (ONE-WAY DOORS and criterion readings)

Each item needs an owner answer before code. The phase does not change store format 11, and it does not bump ctl `SCHEMA` 1. "Released?" says whether the thing is in `v2.7.0` (a contract now) or only becomes one when v2.8 ships.

| # | Door | Kind | Recommended option | Alternatives |
|---|---|---|---|---|
| OQ-1 | What "one consistent cut of all mounted roots" (criterion 1) means | Reading of a success criterion (no format; not released) | **The engine round is the cut** (basis: the design doc, `[CITED]`; `collect.rs` was not opened this session) (steps 3 to 8 over all leases, tags and heads). No SliceFS stop of the gates of all roots. Proof = sibling-aware model + each-step runs + SliceFS and Linux tests. | An in-process cut: take the head lock and gate of all roots in a fixed order before each round. Cost: a GC round stops every root (breaks the spirit of MULTI-02), adds a cross-root lock order, and protects nothing that the engine does not already protect. |
| OQ-2 | `root list` output (public CLI contract) | ONE-WAY DOOR (released in v2.7.0: the table and JSON `schema` 2) | Text: a new column `MOUNT` between `FLAGS` and `PROPS` (PROPS stays last because it is free text). Value: the mount points of the ref on this machine, printable-escaped, joined by `, `; `-` when none. JSON: each row gets `mounts: [{"mountpoint": "...", "access": "read-write"\|"read-only"}]` (empty list when none); `schema` stays 2 (additive key). **Second door inside OQ-2, the meaning of `mounted`:** today it means "a writer has the lease" (roots.md: "`mounted` when a writer has the lease"), and the JSON bool comes from the same lease check (`refs.is_leased`, roots.rs:130). Recommended: keep that meaning for the text flag and the JSON bool (it also covers other machines), and let the new `MOUNT` column / `mounts` list show the mounts of this machine, also tag, pin and `--read-only` mounts. | (b) Bump `JSON_SCHEMA` to 3. It is shared with `pin list`, so `pin list` changes too. (c) Keep the table, print a second block "Mounted on this machine" under it. (d) A new flag `root list --mounts`. |
| OQ-3 | The local link from a mount to its ref (`ctl/` layout after release) | ONE-WAY DOOR once v2.8 ships (local files, read across releases); not released yet, so the lock body could still change | A new local file `ctl/mount-<id>.ref`, JSON `{"schema":1,"ref_id","engine_name","kind","access"}`, mode 0600, written new and renamed, opened with `O_NOFOLLOW`. The mount point stays the body of `mount-<id>.lock` (unchanged). `prepare` keeps it for a live mount. Nothing goes into the shared store. | (b) Put the ref into the lock body. `mount_lock_of` compares the whole body with the mount point, so the lock reader and `unmount --store` change too. (c) A new request `Op::List` through the spool: needs a running server, does not see a `--read-only` mount alone, costs one or two `POLL`s. (d) Put the ref into `mount-<id>.json`: breaks the "no ref name, no id" rule of the record that `report` reads. |
| OQ-4 | MULTI-08 "each mount point" against RPT-02 "no user paths" | Reading of a requirement; `report` keys (not released: `slicefs report` is not in v2.7.0, so the keys become a contract when v2.8 ships) | **No path in the report.** One entry for each mount (`mount.N.*`, as today), plus a new key `mount.N.role: first\|joined\|alone`, and the run facts (`workers`, `backend`, `fuse_t_version`) also for joined mounts. List each mount whose `ctl/mount-<id>.lock` is live, also with no store process (a `--read-only` mount alone). Because the report is unreleased, the key set and the `mounts.scope` value can still change freely; set them now, since v2.8 freezes them. | Print the mount point (breaks RPT-02 and the bug-report template promise). Or keep the list as it is and only add tests. |
| OQ-5 | A mounted new branch is not a ref until its first commit (#740) | Public behaviour (reversible, no format change; released behaviour of v2.7.0) | The mount of a new branch makes its first commit at the start (empty tree, the note of the new branch), so it is a ref at once: `root list` shows it on every machine, and `root commit <store> <name>` finds it. Fixes #740. | (b) `root list` and `root commit` also read the local `.ref` files and show or route a mounted branch with no ref (this machine only). (c) Leave #740 out; `root list` then cannot show such a mount (criterion 5 holds only for refs). |
| OQ-6 | `unmount` with no `--store`, and the signal contract (public CLI) | ONE-WAY DOOR (help text and scripts; the single-mount signal contract is released, the several-mount part is not) | `unmount <mp>` with no `--store` waits for the end of that one mount (its final commit), not for the store process, also for the first mount point. A signal to the store process unmounts every mount of it with a final commit for each root; the message names each mount point that is busy; a second signal still ends the process at once with no final commit for any root. A signal to a joined `slicefs mount` ends only its own mount (as built). | Keep the 30 s wait and the doc rule "give `--store`" (today's limit in `limits.md`). Or make a second signal retry the busy unmounts instead of an exit. |

Not one-way doors (Claude's discretion, recommendations in the sections below): the collector owner (host-owned, one per store process), the lease renewal during a replay, how `unmount` finds the lock (the open files of the daemon), the test files.

**Resolved by the guard removal:** owner questions 1 and 2 of the Phase 60 review (the `s3://` `--local-dir` count and the no-`flock` refusal of `slicefs gc`) no longer apply, because `slicefs gc` no longer counts mounts. Question 3 (the fast renew answer only for folder stores) stays as decided.

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| MULTI-03 | A GC while both roots are mounted frees nothing that either root uses. | The engine round is the cut (Pattern 1); sibling-aware model and each-step runs (Pattern 2); one collector per store process (Pattern 3); guard removal list (Pattern 4); SliceFS and Linux tests (Validation) |
| MULTI-04 | After a crash with both roots mounted, each root replays its own write log and has its own state. | Journal per branch key (Pattern 5); GC between crash and remount (Pitfall 2); renewal during replay (Pitfall 1); in-process two-root crash round and Linux `kill -9` step (Validation) |
| MULTI-06 | The unmount of one mount point does not affect the others. A signal to the process unmounts all of them cleanly. | `unmount` with no `--store` (Pattern 6); signal stop fixes (Pattern 7); IN-01 FUSE-T server match (Pitfall 5) |
| MULTI-07 | `slicefs root list` shows which roots are mounted, and where. | `.ref` local file (OQ-3, Pattern 8); output (OQ-2); new branches (OQ-5, #740) |
| MULTI-08 | `slicefs report` lists each mount point of the store process and its mount options. | Existing list (Pattern 9); run facts of joined mounts; no paths (OQ-4) |
</phase_requirements>

## Architectural Responsibility Map

The tiers of a web app do not fit a file system daemon. The map uses the parts of SliceFS.

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| GC cut over all writers | Engine collector (`storage_engine::collect_until`, steps 3-8) | — | Only the engine deletes; the cut covers leases, tags and heads of all writers on all machines |
| Cross-root dedup safety (sibling hits) | Engine `Writer` (`locate` -> `Siblings::find` -> `load_pack`, noted hit) | Conformance model | A sibling hit must follow the hit rules (A7, A21) |
| Collector thread | `StoreHost` (one per store process) | `mount::start` for a single root / embedding | D3 makes `--gc-interval` a whole-store option; N threads would only contend on `gc/state` |
| Write log replay | Per root (`start_in` -> `recover_pending`, journal `local/<key>`) | Engine lease and journal lock | The journal is keyed by branch; no shared log |
| Lease renewal during replay | Per root (renew of the branch writer) | — | The collector waits for each writer lease to change |
| Signal stop | Store process (`run_mount` `on_stop`, `StoreHost::begin_stop`) | Joined client (its own handler) | `signals::install` is once per process |
| Unmount wait | `slicefs unmount` (client) | `ctl/mount-<id>.lock` | The per-mount lock is the end signal of one mount |
| Mount to ref link | Local `ctl/` (new `.ref` file) | — | The shared store must not change; the record has no ref by design |
| `root list` mount column | `roots::print_refs` | `ctl` reader | Reads lease (any machine) and local files (this machine) |
| `report` mount list | `report::mounts_part` | `ctl::mount_records` | No paths (RPT-02) |

## Standard Stack

No new external crate. Everything is in the workspace.

| Component | Version | Purpose | Source |
|-----------|---------|---------|--------|
| `storage_engine` | workspace | leases, writers, `Siblings`, collector, conformance model | [VERIFIED: crates/storage-engine/src/store.rs:555-627] |
| `slicefs` `StoreHost` | workspace | store process, registry, join, signal stop | [VERIFIED: crates/slicefs/src/store_host.rs:1-560] |
| `ctl` spool | `SCHEMA` 1 | requests, local mount files | [VERIFIED: crates/slicefs/src/ctl.rs:109 `pub(crate) const SCHEMA: u32 = 1;`] |
| `fuser` (vendored) | 0.19.0 + local patches | FUSE sessions | [CITED: 60-RESEARCH.md, Standard Stack] |
| `libc` | workspace dep | `kill(pid,0)`, `proc_pidinfo` already used by `unmount::runs` | [VERIFIED: crates/slicefs/src/unmount.rs:415-425 doc of `runs`] |

**Installation:** none.

## Package Legitimacy Audit

No external package is added in this phase. Packages removed: none. Packages flagged: none.

## Architecture Patterns

### System Architecture Diagram

```
 slicefs mount A (first)        slicefs mount B (join)        slicefs gc / other machine
        |                               |  Op::Mount via ctl/            |
        v                               v                                 v
 StoreHost (store process) ---- join thread B: start_in(B) ------>  engine collector round
   | registry: A, B, tag T             | lease B, journal B,          (own lease, gc/state)
   | ONE collector thread (new) ------>| [renew B before replay: new] step 2 expire  <-- waits for each writer lease
   |                                   | replay journal B -> commit    step 3 list packs, then leases
   v                                   v                               step 4 live from holds, tags, heads
 root A: writer A (lease A)      root B: writer B (lease B)            step 5 pick, copy
   |  put miss -> Siblings::find(B) -> load_pack -> noted hit          step 6 condemn (gc/state round n)
   v                                   v                               step 7 wait: each lease saw n
 renew A (answers round)         renew B (answers round)  ---------->  step 8 leases, names, leases again
   \_______________________ shared store (pack/, branch/, lease/, gc/) ___/
                                        |
                                 step 9-11 keep saved / doom / delete

 crash (kill -9): every lease stays; journals local/<keyA>, local/<keyB> stay
   -> next mount of A: takeover row 1 (same kernel, lock free) -> replay journal A only
   -> next mount of B (join or first): takeover row 1 -> replay journal B only
 signal to store process: begin_stop -> unmount each joined session -> unmount own point
   -> each root: destroy -> final commit -> Started::stop -> .end -> lock free -> host ends
 unmount <mp> (no --store): find daemon -> its open ctl/mount-<id>.lock with body <mp> -> wait lock free
 root list: refs (leases: mounted anywhere) + live ctl/mount-<id>.lock + .ref (where, this machine)
```

### Recommended Project Structure

```
crates/storage-engine/src/conformance/model.rs  # host-shared Siblings for writers of one sim host
crates/storage-engine/tests/each_step.rs        # runs with two branch writers of one host + collector
crates/storage-engine/tests/siblings.rs         # collector cases (condemn after hit, A dies, B commits)
crates/slicefs/src/store_host.rs                # collector slot; signal stop result per mount
crates/slicefs/src/mount.rs                     # no collector per joined root; renew before replay; on_stop
crates/slicefs/src/collector.rs, gc.rs, ctl.rs  # guard removal
crates/slicefs/src/ctl.rs                       # .ref file write/read/keep
crates/slicefs/src/unmount.rs                   # find the mount lock through the open files of the daemon
crates/slicefs/src/roots.rs                     # MOUNT column, mounts JSON field
crates/slicefs/src/report.rs                    # role key, list without mounted.lock gate
crates/slicefs-cli/tests/crash_inproc/          # two-root round
scripts/docker-linux-test/multi-mount.sh        # GC beside two roots, crash step, signal step, unmount first
scripts/macos-mount-test/multi-mount.sh         # signal and unmount-first steps on FSKit
```

### Pattern 1: The engine round is the GC cut (MULTI-03, OQ-1)

**Facts:**
- "This module takes no lock of SliceFS" and the engine deletes only "by the protocol of `docs/design/storage-many-writers.md` (condemn, doom, grace, lease checks), which is safe beside live writers of this and of other machines." [VERIFIED: crates/slicefs/src/collector.rs:10-13]
- The round: step 3 "List packs. **After that** list leases (and branches). A pack of a live writer is not looked at when its number is at the floor or higher." Step 7 "Wait until each of them is gone, is ended, or says that it saw this round." Step 8 "Read all leases (saved packs, `Committing`, holds), **then** all tags and branch heads, **then** all leases again ... When they are not the same as in this step ... doom nothing in this round". [CITED: docs/design/storage-many-writers.md "Collect", steps 3, 7, 8]
- "Why this is safe" proves it for any writer W: lease before condemn (the collector waits) or lease after condemn (no hit in a condemned pack). [CITED: docs/design/storage-many-writers.md "Why this is safe"]

**Conclusion:** each mounted root is one writer with its own lease, and a tag or pin root is a hold. The round already is "one consistent cut of all mounted roots", also of roots in other processes and on other machines. A SliceFS cut over all gates is not needed and would stop every root during a round. [ASSUMED: owner accepts this reading, OQ-1]

**What the cut does not see by design, and why that is safe:** data only in the RAM of a root (not in the store, so nothing to delete); data in a pack of a live root at or above its floor (step 3 skips it); data in the journal (replay re-puts it, Pattern 5).

### Pattern 2: Prove the sibling path with the model (MULTI-03)

**Gap (verified):** the conformance store has `siblings: None` [VERIFIED: crates/storage-engine/src/conformance/model.rs:98 `siblings: None,`], and `crates/storage-engine/tests/siblings.rs` has five tests (`durable_pack_of_a_sibling_gives_a_hit`, `ram_pack_gives_no_hit`, `no_siblings_no_hit`, `b_commit_names_the_pack_of_a`, `a_closed_writer_leaves_the_set`) and no collector. [VERIFIED: grep of `fn ` in that file] So no test runs a collector round beside sibling hits.

**The code path to cover:**
- `locate` asks the map, the bases, the store index, then `self.sibling.as_ref().and_then(|m| m.set.find(&self.core, id))`. [VERIFIED: crates/storage-engine/src/writer.rs:1366-1385]
- `Core::durable_pack` answers only for a pack in the index of places (write ended), never for an id in `fresh`, and not for a pack that the collector excluded and this writer did not note: `if st.excluded.contains_key(&pack) && !st.noted(&pack) { return None; }`. [VERIFIED: crates/storage-engine/src/writer.rs:3004-3015]
- The caller then reads the table (`load_pack`) and the hit is noted like any other hit (60-REVIEW summary). [CITED: .planning/phases/60-several-mounts/60-REVIEW.md "60-06 sibling lookup and GC"]

**Tests to add (engine):**
1. Model: let two branch writers of one sim `Host` share one `Arc<Siblings>` (a host kill kills both, as a process crash does). Run `model.rs` seeds and `each_step.rs` with that host and a collector, with the existing checker ("Nothing live is deleted").
2. `siblings.rs` collector cases on a `ManualClock`: (a) B hits A's durable pack P, then a round condemns P before B sees the round: P stays (B saves it in its renewal), B commits, P is live by B's head; (b) the same, but A closes or dies after B's hit: P stays; (c) B opens after the condemn (it read the condemned list): B gets no hit in P and stores its own copy; (d) A deletes the file and commits, so P is dead for A, while B's noted hit keeps it until B commits.

### Pattern 3: One collector per store process

**Fact:** each writable root starts its own collector thread: `let collector_store = if mount_writable && args.gc_interval_secs != 0 { Some(crate::open::collector_store(app, store_path)?) } else { None };` [VERIFIED: crates/slicefs/src/mount.rs:1406], in `start_in`, which serves the first root and each joined root. A joined root gets the `gc_interval_secs` of the first mount: `MountJoiner::args_of` sets only the per-root fields and ends with `..self.base.clone()`, where `base` is "The setup of the first mount: the values of the whole store." [VERIFIED: crates/slicefs/src/mount.rs:2225-2226, 2246-2264] `Started::stop` stops it with its root. [VERIFIED: crates/slicefs/src/mount.rs:1638-1641 "The collector ends first"]

**Problem after the guard goes:** N writable roots give N collector threads on one `gc/state`. One wins; the others get `CollectorBusy` and print `BUSY_NOTE` ("gc: another collector runs; this round is skipped") each interval [VERIFIED: crates/slicefs/src/collector.rs:35 `pub const BUSY_NOTE: &str = "gc: another collector runs; this round is skipped";`]. Each also holds a collector store.

**Recommendation (discretion):** a collector slot in `StoreHost`. The first writable root that registers with `gc_interval_secs != 0` starts it (D3: the interval is the same for all roots). It stops when the last writable root leaves (stop it outside the registry lock; the `reg` lock is a leaf except `reg -> thread`, [VERIFIED: crates/slicefs/src/store_host.rs:26-31]). A bare `start()` (private host, a program that embeds SliceFS) keeps one collector for its one root. The check closure keeps `header::refuse_beside_readers` and drops the root count.

### Pattern 4: Remove the interim guard (everything it touches)

| Place | What | Action |
|---|---|---|
| `crates/slicefs/src/mount.rs:1030` | `fn guard_of` (count `roots_here` and `host.root_count`, then `refuse_beside_readers`) | Keep only `refuse_beside_readers` |
| `crates/slicefs/src/gc.rs:180`, `:209` | `crate::ctl::refuse_more_roots(app, store_path)?;` and `let check = \|\| crate::ctl::refuse_more_roots_in(&ctl, store_path);` | Remove; `run_rounds` or a check with `refuse_beside_readers` only |
| `crates/slicefs/src/ctl.rs:1337`, `:1429`, `:1434` | `roots_here`, `refuse_more_roots`, `refuse_more_roots_in`, `probe_counted` | Remove (keep `live_mount_locks` at `:1375` for `root list` and `report`) |
| `crates/slicefs/src/store_host.rs:193`, `:308` | `MORE_ROOTS_SKIP`, `root_count` | Remove |
| `crates/slicefs/src/collector.rs` | `GuardCheck`, `guarded`, `run_rounds_checked` | Keep or simplify; the reader check can use it. Fix the docs that name "the interim GC guard" |
| Tests | `store_host.rs` `gc_is_refused_while_two_roots_are_mounted`, `gc_is_refused_beside_two_read_only_mounts_alone`, `no_gc_with_two_roots`, `a_tag_root_beside_a_writable_root_stops_gc`, `read_only_first_then_writable`; `ctl.rs` `roots_here_counts_live_locks_and_live_records` | Rewrite as "GC runs beside two roots and frees nothing they use" (do not just delete) |
| `scripts/docker-linux-test/multi-mount.sh` step 5 | `gc-refused-two-roots`, `gc-refused-ro-then-writable`, `gc-refused-two-read-only` | Replace by GC-beside-two-roots steps |
| Docs | `docs/user/limits.md:171-178` and `:191-196`, `docs/user/troubleshooting.md:213-221`, `docs/user/troubleshooting.facts` F46, F47, F48, `docs/design/limits.md`, `docs/design/store-format.md` (spool text "thus the GC guard counts it") | Rewrite via `af:plain`; remove the three facts rows |

[VERIFIED: line numbers by grep this session; texts quoted where read: store_host.rs:193 `pub(crate) const MORE_ROOTS_SKIP: &str = "more than one root is mounted; the timer skips its GC rounds until one root is left (#92)";`, troubleshooting.facts F46-F48 rows]

### Pattern 5: Per-root crash replay (MULTI-04)

- The journal is per branch: "Each branch has a journal on the local disk of its machine." Takeover row 1: "`kernel_file` is equal ... The old writer is dead. Take the branch at once." [CITED: docs/design/storage-many-writers.md "The journal of a machine", "Takeover of the own branch after a crash"]
- `start_in` replays the journal of the branch it opened: `if state.pending > 0 { ... let recovered = recover_pending(store_path, &io, &log, &state, &opts)?; out(Stream::Out, &recovered.line); ... }` [VERIFIED: crates/slicefs/src/mount.rs:1302-1314]. So the log of A is never read by the start of B.
- Replay needs only the head and the journal: "Replay needs no other record. A `Write` on a file with content switches the replay handle to an overlay on the root in the manifest." Records carry the data (`Op::Write { ino, offset, data }`). [CITED: docs/design/write-log.md "Overlays"; VERIFIED: crates/slicefs/src/oplog.rs:41 `Write { ino: u64, offset: u64, data: Vec<u8> },`]
- After a crash of the store process, a joined client sees `server.lock` free and says that "the next mount of this root replays its write log" (Phase 60 design). Its mount point is a dead FUSE mount until `umount -l`/`fusermount -u`. [CITED: 60-RESEARCH.md Pattern 2]

### Pattern 6: `unmount` of one mount point with no `--store` (MULTI-06, OQ-6)

**Fact:** with no `--store`, `waits` finds daemons by `ps` command lines that name the mount point. [VERIFIED: crates/slicefs/src/unmount.rs:369-374, 382-393] For the first mount point that is the store process, which lives on (D1), so `wait_exit` runs to `EXIT_WAIT` (`const EXIT_WAIT: Duration = Duration::from_secs(30);` [VERIFIED: unmount.rs:312]) and fails with "the SliceFS daemon (pid ...) still runs 30 s later". The help says so today. [VERIFIED: crates/slicefs-cli/src/cli.rs:392-398]

**Recommendation (discretion):** before the unmount, for each daemon pid found, look at its open files for a `ctl/mount-<32 hex>.lock` whose body is the canonical mount point plus `\n` (the body format: `want.push(b'\n')` in `mount_lock_of` [VERIFIED: crates/slicefs/src/ctl.rs:1261-1286]). Linux: `readlink /proc/<pid>/fd/*` (same user). macOS: `proc_pidinfo(PROC_PIDLISTFDS)` + `proc_pidfdinfo(PROC_PIDFDVNODEPATHINFO)` [ASSUMED: available through the `libc` crate on macOS], else `lsof -p <pid> -Fn` (`lsof` is already used by step 2 [VERIFIED: unmount.rs:6-8]). When found, wait for that lock and skip the wait for that daemon while it still holds `mounted.lock`, as `--store` does today (`serving` logic [VERIFIED: unmount.rs:570-571]). No new state, no change of `ctl/`.

### Pattern 7: Signal stop of several mounts (MULTI-06, OQ-6)

**Facts:**
- `on_stop` calls `begin_stop`, soft-unmounts each joined session, then its own mount point, and returns only the result of its own: `let unmounted = crate::unmount::try_soft_unmount(&mp); ... unmounted` [VERIFIED: crates/slicefs/src/mount.rs:1876-1891].
- The signal thread prints "Signal {sig}: the unmount failed (busy?). Close the open files, or send the signal again to exit without a final commit." when `on_stop` returns false, and on a second signal "exit now, without a final commit." with `std::process::exit(128 + sig)`. [VERIFIED: crates/slicefs/src/signals.rs:138-150]
- After its own session ends, the store process waits in `host.wait_end()` and prints "SliceFS serves more mounts of {}; it ends after the last one." [VERIFIED: mount.rs:1950-1954]. The handler stays installed.

**Defect:** a signal in that state finds its own mount point already gone, so `try_soft_unmount` fails (it returns `true` only when `fusermount3 -u`, `fusermount -u` or `umount` exits with success [VERIFIED: crates/slicefs/src/unmount.rs:154-175]; that these tools exit with an error for a path that is not mounted is [ASSUMED]), the thread prints "the unmount failed (busy?)" although the joined roots are unmounting, and a user who then signals again ends every root with no final commit. Also one busy joined mount point is not reported at all.

**Recommendation:** `on_stop` returns a per-mount result; an own root that already ended counts as done; the message names each busy mount point; true when every unmount started. Keep the second-signal exit (documented contract), but name in the help that it ends all roots of the store process. Tests: `store_host.rs` with `begin_stop` after the first root ended (unit); Linux `kill -TERM` of the store process with A and B mounted and B written, then each root's `root log` shows its final commit and both clients exit 0; the same on FSKit (macOS host script).

### Pattern 8: `root list` mounts (MULTI-07, OQ-2, OQ-3, OQ-5)

**Facts:**
- `mounted` is the lease of a branch: `let mounted: Vec<bool> = shown.iter().map(|(e, _)| refs.is_leased(e)).collect::<Result<_, _>>()?;` [VERIFIED: crates/slicefs/src/roots.rs:130]. A tag or pin mount (a hold) is not `mounted`.
- Columns: `["ID", "KIND", "NAME", "TARGET", "PARENT", "CREATED", "EXPIRES", "WRITER", "FLAGS", "PROPS"]`. [VERIFIED: roots.rs:156]
- `const JSON_SCHEMA: u32 = 2;` "The version of the JSON that `root list` and `pin list` print." [VERIFIED: crates/slicefs/src/roots.rs:35-36]
- The record has no ref: "Typed values only ... No path, no ref name, no host or user name." and `RefKindWord` "never its name or its id". [VERIFIED: crates/slicefs/src/ctl.rs:912, 975-977]
- The lock body is the canonical mount point. [VERIFIED: ctl.rs:1261-1286; store-format.md "The request spool"]
- Mount IDs are random: "32 hex digits of 16 random bytes". [VERIFIED: ctl.rs:1095-1098] So name order is not start order.
- A mounted new branch is not a ref until its first commit (#740, open). [VERIFIED: gh issue view 740]

**Design (with the recommended OQ answers):** each mount that holds `ctl/mount-<id>.lock` also writes `ctl/mount-<id>.ref` (OQ-3) before it answers; `prepare` keeps it for a live mount (today it keeps `.lock` and `.json` of live mounts and young `.end` [VERIFIED: ctl.rs:310-320]). `root list` reads the refs as today, then the live locks (`live_mount_locks`) and their `.ref` files, and joins by `ref_id` (or `engine_name`). For an `s3://` store, `ctl/` is under `--local-dir`, so `root list` sees local mounts only with the same `--local-dir` (document it). A lease with no local mount shows `mounted` and `MOUNT` `-` (another machine or another `--local-dir`).

### Pattern 9: `report` mount list (MULTI-08, OQ-4)

**Facts:**
- `report` already lists one entry per record (`mounts: N`, `mount.N.*`); the Linux step `report-two-mounts` checks `mounts: 2`. [VERIFIED: crates/slicefs/src/report.rs:1446; scripts/docker-linux-test/multi-mount.sh:106]
- The list is read only while `mounted.lock` is live (`if !live()? { return Some(Vec::new()); }`). [VERIFIED: report.rs:1037-1058] `pub const MOUNTS_SCOPE: &str = "locked-only";` [VERIFIED: report.rs:448] So a `--read-only` mount alone (which since Phase 60 holds `mount-<id>.lock` and its record) is not listed.
- Only `run_mount` calls `record_run_facts` (`workers`, `workers_from`, `backend`, `fuse_t_version`). [VERIFIED: grep: one caller, crates/slicefs/src/mount.rs:1824] A joined mount's record lacks these facts.
- `pub const REPORT_FORMAT: u32 = 1;` [VERIFIED: report.rs:38]

**Design:** list each record whose `mount-<id>.lock` is live, with no `mounted.lock` gate (keep the probe-list-probe order of WR-06); add `mount.N.role`; fill the run facts for a joined mount on its join thread (it knows the worker count of the host, D3, and on macOS the FUSE-T version). No path (RPT-02 test stays).

### Anti-Patterns to Avoid
- **A SliceFS stop-the-world cut:** taking the gates of all roots for a round stops all writes and adds a cross-root lock order for no gain (OQ-1).
- **Deleting the guard tests:** rewrite them into "GC runs and frees nothing used"; they hold the setup of two roots and read-only roots.
- **A ref name or id in `mount-<id>.json`:** that file is what `report` reads; keep it free of names.
- **Parsing `--store` from the daemon command line:** the store can come from the config file or a variable; the open lock file is exact.
- **Real sleeps:** the GC and replay tests run on the `ManualClock` (`clock.drive`), as `store_host.rs` and `crash_inproc` do.

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| Cut over roots | a freeze of all gates | the engine round (steps 3-8) | proven for many writers and machines |
| Proof of sibling safety | ad hoc two-writer tests only | the conformance model + `each_step` with a shared `Siblings` | the checker finds any live object that is deleted, at each single-call fault |
| Mount to ref link | a socket or a new spool op | a local `ctl/mount-<id>.ref` file | readable with no server; also for a `--read-only` mount alone |
| Liveness of a mount | `ps` text | the flock of `ctl/mount-<id>.lock` (`probe_file`) | exact; already the end signal of one mount |
| Crash of two roots in tests | real kill in unit tests | `HostFault` halt + `ManualClock` (`crash_inproc`) | deterministic seeds |

## Common Pitfalls

### Pitfall 1: A long replay of a joined root loses its lease to the host collector
**What goes wrong:** `start_in` replays a pending log before the renew thread starts (replay at mount.rs:1302-1315; renew threads start at mount.rs:1461-1472). [VERIFIED: code order] The collector waits in step 2 until "every writer lease changes", and step 7 until each lease saw the round; a lease that does not change for `expire` is ended. With the guard gone, the host collector runs while a join replays. A replay longer than `expire` gives `LeaseLost` at the commit after the replay ("commit after replay failed"), and the round waits up to `expire`. No data is lost (the journal stays), but the mount fails. [ASSUMED: the effect; before Phase 61 only a collector of another process or machine could do this]
**How to avoid:** renew the branch lease from a thread from the branch open to the start of the renew thread (or start the renew thread before the replay). ManualClock test: a replay that takes more than `expire` of virtual time beside host collector rounds keeps its lease.

### Pitfall 2: GC between a crash and the remount of one root
**What goes wrong (feared):** after a crash, B mounts first; its collector (or `slicefs gc`, which ends dead branch leases with row 1 only [VERIFIED: crates/slicefs/src/gc.rs:224 `end_dead_leases`]) ends A's dead lease at once and frees A's packs above its old floor before A replays.
**Why it is safe:** replay needs only the head and the journal (Pattern 5). [CITED: docs/design/write-log.md]
**How to avoid a regression:** a named test (in-process and Linux): crash with A and B written (some files only fsynced, not committed), mount B, run GC until idle, then mount A: A's `Replayed` line, every file of A with the right hash, `scrub` clean.

### Pitfall 3: Several collector threads in one process
See Pattern 3. Warning sign: `gc: another collector runs; this round is skipped` lines from a store process with two writable roots.

### Pitfall 4: The signal stop after the first mount point ended
See Pattern 7. Warning sign: "the unmount failed (busy?)" while no mount point is busy.

### Pitfall 5: The FUSE-T server of another root (IN-01, macOS)
**What goes wrong:** `own_servers` matches a `go-nfsv4` command line by suffix, so a mount point with a space can select the server of another root, and the unmount watcher of one root then kills it. [CITED: 60-REVIEW.md IN-01, "skipped"] This is the MULTI-06 promise "does not affect the others".
**How to avoid:** match the exact last argv element (macOS `sysctl KERN_PROCARGS2`). [ASSUMED: API choice] Test with a mount point name that holds a space.

### Pitfall 6: `root list` of an `s3://` store with another `--local-dir`
`ctl/` of a URL store is in the journal folder of `--local-dir` (Phase 60 WR-02). `root list` then shows the lease (`mounted`) but no mount point. Document it; do not fail.

### Pitfall 7: Lines and docs that still name the guard
F46-F48 fact rows, `limits.md`, `troubleshooting.md`, `store-format.md` and the `report`/`unmount` help. The Phase 59 docs check fails when `commands.md` differs from `--help`; each changed page goes through `af:plain` and gets a row in the phase af:plain table.

### Pitfall 8: Real time in the new tests
The spool and real mounts use real time by design (annotated); the GC and replay logic must use the App clock (`ManualClock`). Each shell wait has a bound (`timeout`), and the `gc` step bound must cover two rounds (CR-02 history: a 60 s bound failed with 2-3 rounds; after the fast renew answer a round took 6.3-6.5 s [CITED: 60-REVIEW.md Fix Status CR-02]).

## Code Examples

### Collector slot in the host (shape)
```rust
// Source: pattern of crates/slicefs/src/mount.rs:1483-1485 (CollectorThread::start_with)
// One slot per StoreHost; started by the first writable root (D3: one --gc-interval).
fn ensure_collector(&self, app: &impl MountServices, store: &Path, every: Duration, sink: Sink) -> std::io::Result<()> {
    let mut slot = self.inner.collector.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if slot.is_none() {
        let cs = crate::open::collector_store(app, store)?;
        *slot = Some(CollectorThread::start_with(app.collector(), cs, every, CollectOptions::default(), sink, Some(readers_only(app, store))));
    }
    Ok(())
}
```
[ASSUMED: names `ensure_collector`, `readers_only` and the field `collector` are proposals]

### Two writers of one sim host share siblings (model shape)
```rust
// Source: crates/storage-engine/src/conformance/model.rs:85-99 (store() builds Store with `siblings: None`)
// Proposal: a host-level Arc<Siblings> passed to each Store that one sim Host opens.
siblings: host.siblings(), // Some(Arc<Siblings>) for the "one process, two roots" runs
```
[ASSUMED: `Host::siblings` does not exist yet]

## State of the Art

| Old Approach | Current Approach | When Changed | Impact |
|--------------|------------------|--------------|--------|
| One mount per store on a machine (`mounted.lock` refusal) | One store process, several roots (Phase 60) | develop, after v2.7.0 | Unreleased; local `ctl/` files can still change |
| No GC while more than one root is mounted (interim guard) | Engine round as the cut (this phase) | Phase 61 | Removes refusals and docs; resolves review questions 1-2 |
| One collector per writable mount | One per store process (proposal) | Phase 61 | No `BUSY_NOTE` noise |

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | The owner accepts the engine round as "one consistent cut" | OQ-1, Pattern 1 | The plan needs a cross-root gate protocol and lock order |
| A2 | A replay longer than `expire` beside host rounds loses its lease | Pitfall 1 | If the engine renews on puts, the fix is not needed (harmless) |
| A3 | `proc_pidfdinfo` / `PROC_PIDFDVNODEPATHINFO` are in the `libc` crate for macOS | Pattern 6 | Fall back to `lsof -p <pid> -Fn` |
| A4 | `KERN_PROCARGS2` gives the exact argv of a `go-nfsv4` child | Pitfall 5 | Keep the suffix match and document the limit |
| A5 | Consumers of `root list --json` ignore an unknown key, so schema 2 can stay | OQ-2 | A strict consumer breaks; bump to 3 instead |
| A6 | A first commit at the mount of a new branch is acceptable (one more commit in `root log`) | OQ-5 | Use option (b), local rows only |
| A7 | The proposed names in the code examples | Code Examples | None; the planner names them |

## Phase 60 carry-overs

| Item (source) | In Phase 61? | Where |
|---|---|---|
| `unmount <first mount point>` with no `--store` waits 30 s (deferred-items 60-02) | IN | Pattern 6, OQ-6 |
| #740 a mounted new branch is not a ref until its first commit (deferred-items 60-04) | IN (recommended, owner OK) | OQ-5, Pattern 8 |
| Flake #662 tag-cache (deferred-items 60-02) | OUT (own issue) | — |
| Nightly clippy `nonminimal_bool` in prolly-bench (deferred-items 60-02) | OUT (before Phase 60, CI pin clean) | — |
| Temp branch left by a lost role race (deferred-items 60-03) | OUT (rare; expiry removes it) | — |
| Lines of a failed join start all on stderr (deferred-items 60-03) | OUT (schema 1 error reply has no line list) | — |
| `s3.path_style` / `s3.allow_http` count as given only when on (deferred-items 60-03) | OUT (public `Config` change, owner call) | — |
| IN-01 FUSE-T server selected by suffix match (review, skipped) | IN (MULTI-06 "does not affect the others") | Pitfall 5 |
| IN-03 `BadCopies` not shared between roots (review, skipped) | OUT unless cheap (no criterion) | Open Question 4 |
| IN-05 `App::siblings` keeps one entry per location (review, skipped) | OUT (bounded per store) | — |
| Review owner questions 1-2 (guard count for `s3://`, no `flock`) | Resolved by the guard removal | Owner questions note |
| CI step "Multi-mount check (fskit)" never ran in CI (60-08-SUMMARY) | IN as a check: the new macOS steps depend on it | Key risk, Validation |

## Open Questions

1. **(RESOLVED: 61-04 Task 2)** **Two-root host B in `crash_inproc`.** Host B uses the public `mount::start`, which makes a private host that refuses a join; `start_in` is `pub(crate)`. Recommendation: open the second root of host B with the same mount-lite pattern as host A plus `recover_pending` through a public test helper, or move the two-root round into a `slicefs` crate test. The planner picks one. Decision: the two-root rounds stay in `crash_inproc` (ROADMAP criterion 2 names the in-process crash suite); host A is two mount-lite roots on one App and one fault, host B mounts each root in turn through `mount::start` with a branch in `StartArgs`.
2. **(RESOLVED: 61-04 Task 2, the comment is fixed)** **The `hosts.rs` header comment** says `start` "refuses a second mount of the same store in this process" (before Phase 60). Check it against `start()` now (private host) and fix the comment if stale.
3. **(RESOLVED: 61-04 Task 3, the `kill -9` steps go into `multi-mount.sh`)** **`crash.sh` with two mounts:** the driver and `crash_load` drive one mount (`SLICEFS_BRANCH=main`). A two-root `kill -9` step fits better in `multi-mount.sh` (smoke gate) than in `crash.sh` (nightly, does not gate merges).
4. **(RESOLVED: out of scope for Phase 61; no criterion needs it)** **IN-03 (`BadCopies` per `Store`):** with one host collector it is still one set per `Store`. Optional; small risk (review). Not required by any criterion.
5. **(RESOLVED: 61-01 Task 3, 61-10 Task 3 and 61-13 Task 3 dispatch `macos-mounts.yml` on the pushed phase branch and check both FSKit steps of the run whose head SHA is HEAD)** **The FSKit CI step has not run in CI.** 60-08-SUMMARY: "The CI step "Multi-mount check (fskit)" has not run in CI yet (nothing was pushed). It passed on this host only." [VERIFIED: .planning/phases/60-several-mounts/60-08-SUMMARY.md:119] It still has not: `gh run list --workflow macos-mounts.yml` shows the last runs on `main` on 2026-12-17 (before Phase 60 merged on develop). [VERIFIED: gh, this session] The new macOS signal and unmount steps build on that script. Recommendation: confirm a green CI run of the step (or its known state) in the first plan, before new macOS steps are added to it.

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| Rust toolchain | build, tests | yes (`~/.cargo/bin/cargo`) | cargo 1.95.0-nightly | — |
| Docker (OrbStack) | Linux FUSE via `run.sh` | yes | server 29.8.2, context orbstack | — |
| FUSE-T | macOS FSKit host script | yes | `/usr/local/lib/libfuse-t-1.2.9.dylib` | — |
| macOS | FSKit | yes | 26.2 | — |
| python3 | `docs-check.py` | yes | 3.9.6 | — |

[VERIFIED: probes this session] Missing with no fallback: none.

## Validation Architecture

### Test Framework
| Property | Value |
|----------|-------|
| Framework | Rust test harness (`cargo test`); shell scripts for real mounts |
| Config file | `scripts/docker-linux-test/nextest.toml` (Docker); none on the host |
| Quick run command | `~/.cargo/bin/cargo test -p slicefs --lib -- store_host:: collector:: ctl:: roots:: report::` and `~/.cargo/bin/cargo test -p storage-engine --features conformance --test siblings --test each_step` |
| Full suite command | `scripts/docker-linux-test/run.sh all`, `run.sh multi-mount`, `run.sh pjdfstest`, `run.sh fixture-v11`; host: `cargo test --workspace`; macOS: `scripts/macos-mount-test/multi-mount.sh target/debug/slicefs` |

### Phase Requirements -> Test Map
| Req ID | Behavior | Test Type | Automated Command | File Exists? |
|--------|----------|-----------|-------------------|-------------|
| MULTI-03 | Sibling hits + collector + faults: nothing live deleted | engine model / each-step | `cargo test -p storage-engine --features conformance --test each_step` (new two-writer host case) | partly (file exists, case is new) |
| MULTI-03 | Condemn after a sibling hit; A dies; B commits; late open gets no hit | engine unit (ManualClock) | `cargo test -p storage-engine --features conformance --test siblings` | partly |
| MULTI-03 | Two writable roots + a tag root write; host collector rounds run (copies and frees); every file reads back by hash; scrub clean; `gc_report` from another App runs | slicefs unit (ManualClock) | `cargo test -p slicefs --lib -- store_host::tests::gc_beside_two_roots` | ❌ Wave 0 |
| MULTI-03 | One collector thread per store process; no `BUSY_NOTE` from the own process | slicefs unit | `cargo test -p slicefs --lib -- store_host::tests::one_collector_per_host` | ❌ Wave 0 |
| MULTI-03 | Linux: A and B written, `slicefs gc` runs (exit 0) during writes, sha256 of every file, `scrub` clean | Linux FUSE | `scripts/docker-linux-test/run.sh multi-mount` (replaces step 5) | partly |
| MULTI-04 | Halt of one host with two roots; each root replays its own log; no name of A in B | in-process crash suite | `cargo test -p slicefs-cli --test crash_inproc -- two_roots` | ❌ Wave 0 |
| MULTI-04 | GC between crash and remount of A (Pitfall 2) | in-process + Linux | same target; `run.sh multi-mount` step `crash-gc-then-a` | ❌ Wave 0 |
| MULTI-04 | Long replay keeps its lease beside host rounds (Pitfall 1) | slicefs unit (ManualClock) | `cargo test -p slicefs --lib -- mount::tests::replay_keeps_its_lease` | ❌ Wave 0 |
| MULTI-04 | Linux: `kill -9` of the store process with A and B written and fsynced; remount B first, then A; each prints its own `Replayed` line; files by sha256 | Linux FUSE | `run.sh multi-mount` step `crash-two-roots` | ❌ Wave 0 |
| MULTI-06 | `unmount <first mp>` with no `--store` returns when A ended; B reads and writes; process ends after B | unit + Linux + FSKit | `cargo test -p slicefs --lib -- unmount::tests`; `run.sh multi-mount`; macOS script | partly |
| MULTI-06 | SIGTERM/SIGINT/SIGHUP of the store process: every root final commit, clients exit 0; message after the first root ended | unit + Linux + FSKit | `store_host` tests; `run.sh multi-mount` step `signal-all`; macOS script | ❌ Wave 0 |
| MULTI-06 | FUSE-T server match by exact argv (IN-01) | unit (macOS) | `cargo test -p slicefs --lib -- unmount::tests::only_the_server_of_the_mount_point_is_selected` (new case with a space) | partly |
| MULTI-07 | `root list` text and JSON show mount points of local mounts; tag mount `mounted`; new branch visible (OQ-5) | slicefs unit + Linux | `cargo test -p slicefs --lib -- roots::`; `run.sh multi-mount` step `root-list-mounts` | ❌ Wave 0 |
| MULTI-08 | Report lists each live mount lock with run facts and role; no path, no ref name | unit + Linux | `cargo test -p slicefs-cli --test report_tests`; `run.sh multi-mount` `report-two-mounts` | partly |
| gate | single root unchanged; format-11 fixture; pjdfstest; docs checks | regression | `run.sh test`, `run.sh fixture-v11`, `run.sh pjdfstest`, `python3 -I scripts/docs-check.py commands|facts|index|pages|summary` | ✅ |

### Sampling Rate
- **Per task commit:** the quick command of the touched module.
- **Per wave merge:** `run.sh test` and `run.sh multi-mount` (Linux), `cargo test --workspace` (host).
- **Phase gate:** `run.sh all`, `run.sh pjdfstest`, `run.sh multi-mount`, the macOS host script, `crash_inproc` with 18 seeds, the docs checks; all green before `/gsd-verify-work`.

### Wave 0 Gaps
- [ ] `Host`-shared `Siblings` in `conformance/model.rs` and a two-writer host case in `each_step.rs`.
- [ ] Collector cases in `crates/storage-engine/tests/siblings.rs`.
- [ ] `store_host.rs` tests: GC beside two roots, one collector, signal stop after the first root ended.
- [ ] `crash_inproc` two-root round (see Open Question 1).
- [ ] `multi-mount.sh` steps: gc beside two roots, crash two roots, crash then gc then A, signal all, unmount first mount point with no `--store`, root list mounts; and the same signal and unmount steps in `scripts/macos-mount-test/multi-mount.sh`.

## Security Domain

`security_enforcement` is not set in `.planning/config.json`, so it is on.

### Applicable ASVS Categories
| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no | — |
| V3 Session Management | no | — |
| V4 Access Control | yes | `ctl/` mode 0700 and owner check (existing); `.ref` files mode 0600; `unmount` reads the fds of a process of the same user only |
| V5 Input Validation | yes | `.ref` JSON with `schema`, size cap like `MAX_RECORD`, unknown values read as `unknown`; mount point text printed through `printable` |
| V6 Cryptography | no | — |
| V12 Files and Resources | yes | `O_NOFOLLOW`, write new + rename for `.ref` (as for records) |

### Known Threat Patterns
| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| A planted `.ref` names another ref | Spoofing | Read only a `.ref` whose `mount-<id>.lock` is live and owned by the user; `ctl/` is 0700 |
| Mount point path leaks into a public report | Information disclosure | `report` never reads `.ref` or the lock body; the RPT-02 test stays |
| Control characters in a mount point in `root list` | Tampering (terminal) | `roots::printable` escapes them |
| `unmount` follows a symlink in `/proc/<pid>/fd` | Tampering | Accept only targets inside the `ctl/` folder named `mount-<32 hex>.lock`; open with `O_NOFOLLOW` |

## Sources

### Primary (HIGH confidence)
- Code read this session on develop 9c47a505: `crates/slicefs/src/{store_host.rs, collector.rs, gc.rs, ctl.rs, mount.rs, mount_target.rs, oplog.rs, roots.rs, report.rs, signals.rs, unmount.rs}`, `crates/storage-engine/src/{writer.rs, store.rs, conformance/model.rs}`, `crates/storage-engine/tests/{siblings.rs, each_step.rs}`, `crates/slicefs-cli/tests/crash_inproc/hosts.rs`, `crates/slicefs-cli/src/cli.rs`.
- `docs/design/storage-many-writers.md` (rule of coordination, leases, journal, takeover, Collect, Why this is safe), `docs/design/write-log.md` (commit changes, overlays, crash tests), `docs/design/store-format.md` (request spool, Stability, Format policy), `docs/user/{limits.md, troubleshooting.md, roots.md, reporting-bugs.md}`, `docs/user/troubleshooting.facts`.
- `.planning/ROADMAP.md`, `.planning/REQUIREMENTS.md`, Phase 60 `60-CONTEXT.md`, `60-RESEARCH.md`, `60-REVIEW.md`, `60-VERIFICATION.md`, `60-08-SUMMARY.md`, `deferred-items.md`.
- `gh issue view 740` (open), `741` (closed), `92` (open); `git merge-base` against `v2.7.0`.

### Secondary / Tertiary
- None. No web source was needed: every question is about this code base.

## Metadata

**Confidence breakdown:**
- Standard stack: HIGH (no new crate)
- Architecture: MEDIUM (code facts verified; the output formats and the cut reading need owner answers)
- Pitfalls: HIGH for 3, 4, 7 (code); MEDIUM for 1 (code order verified, effect assumed); HIGH for 2 (design doc), MEDIUM for 5 (review text)

**Research date:** 2026-12-21
**Valid until:** 2027-01-20 (recheck line numbers in `mount.rs`, `ctl.rs` and `store_host.rs` before planning)
