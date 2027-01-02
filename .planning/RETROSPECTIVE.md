# Retrospective

## Milestone: v2.0 — Streaming Writes & Hardening

**Shipped:** 2026-11-17
**Phases:** 6 (07.1, 8-12) | **Plans:** 13

### What Was Built
- Streaming writes for sequential writes, Buffered fallback for out-of-order writes.
- statfs and snapshot lookup fixes; signal handling with a soft unmount and a final commit.
- After the phases: FastCDC + BLAKE3 chunk store, FSKit-only macOS backend, reachability and online GC, write log with replay (#20).

### What Worked
- Audits that read the code across phases found real bugs the phase verifications missed (FUSET-05 dead signal code; the unsynced re-log at a commit).
- Tests that simulate a crash in-process (`mem::forget`) caught replay bugs fast and with no mount.

### What Was Inefficient
- 12 of 21 requirements were superseded by later design changes (blockset removal, FSKit only, per-object zstd). The phase plans aged fast.
- The VERIFICATION files predate most of the later PRs, so they say little about the code that shipped.
- Mounts on macOS in tests can hang the kernel; live checks need Docker on Linux or a hand run.

### Patterns Established
- Merge on CI green; the Boost mount run is by hand or on main.
- A crash test must cover each write-log mode: the default `per-op` mode hid a bug that only `flush-on-fsync` shows.

### Key Lessons
- When a commit deletes log segments and logs records again, sync them before the commit returns.
- In-process crash tests that drop a writer flush its buffers; use `mem::forget` and a buffered log mode to see lost records.

---

## Milestone: v2.1 — Store Index & Measurements

**Shipped:** 2026-11-20
**Phases:** 5 (13-17) | **Plans:** 27

### What Was Built
- On-disk chunk index (#85): sorted runs, MANIFEST, Bloom filters, mapped lookups, background merge, GC by tombstones. RAM per object 106-196 B -> 2.2-3.3 B; 100M-object open 141 s -> 0.49 s.
- Bounded-memory random writes (#98, #93): per-file dirty limit and shared budget; 4 GiB file at VmHWM 165 MiB.
- Measurements: pack files (#8) and index baseline (#66); write log close-out (#20) with crash tests per window and per WAL mode.

### What Worked
- A benchmark before the build (Phase 16) gave fixed targets for Phase 17 and settled custom runs against fjall with numbers.
- Mutation checks on new crash tests (break the Cut-link check, see every case fail) proved the tests see the bug.
- Docker bigwrite with a VmHWM cap turned the "no whole file in RAM" rule into a pass/fail check.

### What Was Inefficient
- Phase verifications went stale as later PRs touched covered files; all 5 had to be re-run at close.
- One slow-write debug session spent many runs on host stalls (page-cache drops, fsync noise) that single runs cannot rank.
- Plan wording (column lists, "manual run" notes) aged as later work improved the scripts.

### Patterns Established
- macOS FSKit mount checks run in CI (workflow_dispatch), never on the local Mac.
- Close-out: re-run verifiers and the open-artifact audit before the milestone close.

### Key Lessons
- Keep a deferred item's status in its file current when a later commit fixes it.
- Single timing runs on a shared VM host are noise for maxima; compare medians or counters.

---

## Milestone: v2.2 — Concurrency & Store Evolution

**Shipped:** 2026-11-26 (release `v2.3.0`)
**Phases:** 9 (18-21, 21.1, 21.2, 22-24) | **Plans:** 69

### What Was Built
- Multithreaded requests: fine-grained locks with a rank checker (#21), a dirty budget with a background flusher, and a worker pool (`--workers`, #22). pjdfstest passes with 4 workers.
- Store header format 7 with feature flags and a format policy (#154).
- Safety gates in the release gate: clippy, Miri, TSan, loom, Kani, deadlock stress, coverage. The two Phase 19 races are fixed.
- Per-store FastCDC profile with a benchmark (#67); SHA-256 and an offline, crash-safe `slicefs rehash` (#62); prolly-tree prototype and decision "later" (#19).

### What Worked
- Spikes first (Phase 18): S1-S7 decided each lock step with numbers, and the stress harness was the "done" test for Phases 19-21.
- Lock-hold bars set before the runs (p99 and max per site) showed exactly which locks still did I/O; four follow-up plans (19-12..19-15) then met the bars.
- Phases 23 and 24 ran at the same time on separate branches with no conflicts, because they edit different files.
- Red-first tests for each race and each refusal proved that the tests see the bug.

### What Was Inefficient
- Phase 19 grew from 11 to 16 plans: the first measurements showed locked I/O that the plans did not expect.
- Tests that start a child process or depend on time were flaky on a loaded Mac (60 s child start, idle-merge timing). Many gate runs were repeated.
- Two phases (21.1, 21.2) were inserted during the milestone; the requirement count rose to 37.
- The GSD tool reads Phases 18-23 as stale at close, because later phases changed covered source files.
- The deferred-items scanner read the rows of a table as items; the table had to become plain text before the acknowledge.

### Patterns Established
- A new store setting line always comes with a feature flag; old releases refuse or mount read-only.
- Heavy safety checks run in the release gate (release.yml) and by hand, not on each PR.
- I/O runs in unlocked steps under a per-file step token; a step publishes only if the generation did not change.
- Benchmarks of format options (profiles, prolly) run by hand on Boost trees; the default changes only by an owner decision.

### Key Lessons
- Measure lock holds against a stated bar before closing a lock phase; code review alone missed the locked fsync and pwrite.
- Give each test that starts a child process a limit that covers a slow start on a loaded host, or make the child a small binary.
- Write scaling needs its own measurement (the single pack appender); read scaling does not show it.
- Keep deferred-item text in bullets, not tables, so the audit tools can read it.

---

## Milestone: v2.3 — Prolly Metadata & Robustness

**Archived:** 2026-11-29
**Phases:** 5 of 6 (27 deferred) | **Plans:** 34

### What Was Built
- Prolly-tree metadata maps as store format 8 (#215).
- Crash and soak tests of a live mount in Docker, in CI (#157).
- A scrub that names the damaged files and snapshots, with bounded memory (#159, #210).
- The user limits page (#158).
- After the audit: snapshot delete, and no whole `.idx` or per-pack entry list in the open, the GC or a writer (#207).

### What Worked
- Long runs moved to GitHub CI (a `ci/` branch, then a `ci/soak/` branch). The owner's time was not spent on hours of local runs.
- Heaptrack at two sizes found the real peak sites. Each fix then removed one named site.
- A second audit with verifiers and an integration checker found stale docs and two untested flows that the first audit (orchestrator only) missed.

### What Was Inefficient
- The first audit skipped the phase verifiers to save time. The second audit had to do them anyway.
- The `paths-ignore` filter made a new `ci/` branch start nothing. It took several pushes to find this.
- A whole-file read had three more copies (GC `pack_entries`, `gc_distrust`, the active pack list). Each one came to light only after the one before it was fixed.

### Patterns Established
- `PackIo::write_durable_parts` and `read_part`: stream a derived file in and out, so no file is whole in RAM.
- The external sorter for any per-pack list, in its own temp folder (`gc-tmp`, `idx-tmp`). A writable open removes the folder.
- Merge joins of sorted streams instead of sets.

### Key Lessons
- When you fix one whole-file read, search for all of them (`io.read(` of a derived file) in the same pass.
- Any "done" claim needs a memory check by heaptrack, not only the 50 ms sampler.

### Cost Observations
- Notable: the 2-hour soak and the 50-round runs cost no local time.

## Milestone: v2.4 — Commits and refs

**Archived:** 2026-12-02
**Phases:** 6 of 6 | **Plans:** 47

### What Was Built
- Store format 9: immutable commit objects with weak parents, and a ref registry outside the tree with four ref kinds (#86). Tags replace snapshots.
- `root` and `pin` commands offline (#88, #89, #90), `root commit` with `--snapshot` (#91), and all of them live on a mounted store through the `ctl/` spool.
- `mount --root`, `mount --commit --temp`, a write-log owner and a lock per root.
- GC from every ref kind, correct while refs change; rehash and scrub over refs; crash tests with a ref actor; `docs/design/registry.md`.
- Beside the milestone: #170 write-behind of the write log, and line coverage raised to 95% with a CI floor.

### What Worked
- A code review after each phase, then a fixer with tests first. The Phase 36 review found that the crash oracle could pass without proof (WR-01).
- The crash kill run with a ref actor found a real product fault in `root log` (a parent freed in part by the GC), fixed in `c394c24`.
- Docs checked against the code in every PR: verifiers and the integration check found stale texts in each phase, and each was fixed in the same PR.
- Agents in their own worktrees, and a merge only when `gh pr checks` exits 0.

### What Was Inefficient
- Four agents at once on one Mac (load average 33) made timing tests fail; the gates had to run again.
- Verification digests went stale as later phases touched the same files; each close needed a digest refresh.

### Patterns Established
- One `decide`/`act` pair per command, shared by the offline driver and the live `ctl/` server.
- One GC root function (`Registry::collect_roots`) for every GC path, rehash and scrub.
- Kill on sight: a watcher polls `ctl/` and kills the daemon while a ref command runs.

### Key Lessons
- A crash oracle must prove each acknowledged result, not only fail to find a contradiction.
- A GC that frees objects one at a time and punches whole blocks can leave a dead object in part; read paths must treat "not in the store" and "damaged" apart.

### Cost Observations
- Notable: the crash runs (10 to 20 rounds, 7 to 14 minutes) ran in Docker on the Mac; the 50-round runs stay on CI.

## Milestone: v2.5 — Storage backends

**Archived:** 2026-12-09
**Phases:** 8 of 8 closed (37 to 40 by owner decisions) | **Plans:** 69 of 72 (Phase 39 outside GSD plans)

### What Was Built
- A lab in `labs/storage-lab/`: a fault world, an NVMe 2.0 device mock, a conformance suite and an S3 emulator lane (VersityGW, RustFS). Three prototypes (A, B, C) on it.
- ADR 0001: design C, a batch object engine. The product crates `storage`, `storage-engine`, `storage-s3` and `storage-cli`.
- SliceFS on the engine (store format 10): engine packs, `sys/format`, the branch writer lease in place of the mount lock, the write log as a local journal, the `MemIo` fault switches kept or re-targeted.
- A reference S3 backend in an optional crate; two machines on one bucket in CI.
- A composition root (ADR 0002) and a public `slicefs` library crate.
- Cleanup: `cas-local` and the dead traits deleted, an inventory gate in CI, four design pages that match the code.

### What Worked
- The lab and the conformance suite came before the prototypes. The same suite then ran on the product code on two S3 emulators and on the fault backend.
- The inventories of Phase 37 (`std::fs` call sites, `MemIo` switches) were the checklist of Phase 41. `fault-ledger.sh --strict` proved each switch.
- A crash run (mode both, 50 rounds) was a gate before each merge of a lease, GC or shutdown change.
- The S3 crate stayed out of the default build, and `check-daemon.sh` proves it on each PR.

### What Was Inefficient
- The research track was heavier than the decision needed. The owner chose design C on 2026-12-03, before the rule was frozen and before the baseline was complete. The baseline queue (about 8.9 hours on a loaded host) was never complete, and BASE-01 and QUAL-02 were dropped.
- Much product code (`storage-engine`, `storage-s3`) was written outside GSD plans. The audit had to reconcile Phases 37 to 40 after the fact (`v2.5-reconcile-37-40.md`, 554 lines).
- Phase 41 grew to 36 plans after a fold of the old Phase 42 and owner orders on the way.
- Verification digests went stale again when later phases and the audit touched covered files.
- The coverage job of `safety.yml` came near its 10-minute limit.

### Patterns Established
- One store-open factory (`StoreOpener::open_store`) and `A: MountServices` for the mount; only the composition root names concrete types.
- A fault ledger: each fault switch has a row (kept, re-targeted or retired) and a test that fails when the fault is removed.
- A long test with a recorded CI run id is the proof when a local run is not possible (LAB-06, S3-02).

### Key Lessons
- When the owner can decide by judgment, ask for that decision before a long measured comparison starts. Freeze a rule only when a user of the rule exists.
- Record an owner decision in REQUIREMENTS.md and the roadmap on the day it is made. A late reconcile costs more than the change.
- Work done outside GSD plans needs a short record (PR, scope, requirement) at merge time, so that the audit can trace it.
- Frozen documents need a defined path for an amendment with a date, or they keep false lines (`PREREG.md` line 9 and line 268).

### Cost Observations
- Notable: the S3 emulator lanes and the crash runs ran on CI; the Mac ran the short gates. The coverage job needs a build cache (PR #401).

## Milestone: v2.6 — Correctness, test quality and release publishing

**Shipped:** 2026-12-15 (releases `v2.6.0` and `v2.6.1`)
**Phases:** 8 | **Plans:** 93 of 93

### What Was Built
- Engine fixes: the fork and adopt collector race (#325), the hold lease of a read-only `ro_compat` mount (#356), the worker pool bounds (#174).
- One injected `Clock` in `slicefs` and `storage-engine`, a manual test clock, and an in-process crash suite with two `App` hosts that runs on each PR.
- A `Collector` service of `App`, an index whose RAM does not grow with the object count, and a sharding note.
- The remote object-store layout: small-file packs, one metadata object per snapshot, seed into a store that exists, a fixed-commit mount with one GET, and a tar view with the same bytes each time. Store format 11.
- A release pipeline with gates, reports, SBOM and provenance, and distribution through Homebrew, `.deb`, `.rpm` and Docker. Real releases `v2.6.0` and `v2.6.1` from `main`.

### What Worked
- The owner order (correctness first, release last) kept the data-loss race at the start.
- The in-process crash suite in `ci.yml` replaced the long `crash.yml` run as a merge gate, so each PR got a crash check with no long wait.
- The dry-run mode of `release.yml` let the pipeline run in full before the first real release.

### What Was Inefficient
- VT-02 and VT-03 were marked complete in REQUIREMENTS.md, but the verification found real waits that stayed. The close had to untick them.
- Most SUMMARY files have no `requirements-completed` key, so the strict audit score (13/31) did not match the verified score (29/31).
- The ruleset bypass plan of Phase 51 failed on a GitHub limit (no Actions app bypass on a personal-account repository). The owner disabled the ruleset in its place.
- Three audits were needed before the close: the owner answers came after the first two.

### Patterns Established
- A release tag comes only from `release.yml` on `main`; a milestone close makes no tag.
- An owner override is written in the phase VERIFICATION.md with its date; a requirement without an override stays open.
- A patch release (`v2.6.1`) can carry a warning before an incompatible CLI change (#623).

### Key Lessons
- Tick a requirement only after its verification passes, not when its plans are done.
- Check a platform limit (such as a ruleset bypass actor) with a probe before the plan depends on it.
- Put the `requirements-completed` key in each SUMMARY, so that the audit score is true.

### Cost Observations
- Notable: no cost figures were recorded for this milestone.

## Milestone: v2.7 — Stable format, seed CLI and faster reads

**Shipped:** 2026-12-17 (release `v2.7.0`)
**Phases:** 5 | **Plans:** 39 of 39

### What Was Built
- A format-11 fixture store made by the `v2.6.0` binary, read in CI on each PR, and the written stability promise (#156).
- `seed` makes only named tags, a repeat changes nothing, and `seed` into a path with no store is refused (#623, #622).
- Reads R1: one batched plan for each FUSE READ, a `Buffers` pool through `App`, the hash check in place, an iovec reply and a decoded-chunk slot; the cold-read rows measured again (#648).
- The last fixed real waits in tests moved to virtual time or to events, with a CI gate for fixed waits in tests (#632, #451, #466).

### What Worked
- The format-11 fixture landed first, so the rewrite of the read path ran with a guard for the stored bytes.
- Phases 53, 54-55 and 56 ran in parallel after Phase 52; their code areas were separate.
- Interleaved A/B runs on one busy host gave a clear answer for the stress harness (PR #695) where single runs on a loaded host did not.
- The audit named each open item, and the owner decided each one in one pass before the release.

### What Was Inefficient
- No phase wrote a VERIFICATION.md, so the strict audit score was 0 satisfied, and the evidence had to come from the SUMMARY and REVIEW files.
- READ-01 had a numeric target (24-32 syscalls per MiB) that one plan for each READ could not reach without readahead. The gap showed only at the last measurement (54-07).
- The 55-04 and 55-05 measurements found real problems (macOS memory, slot hit rate, `pools = off` slowdown), so 55-07 was an extra plan with no PLAN file, and the measured rows are of the code before it.
- The VT-03 leftovers (a lock-stats exception and a `recv_timeout` wait that the gate did not see) came back as release blockers after the phase was merged.

### Patterns Established
- A store-format promise is checked by a fixture made once by the release binary, not by a fixture that the current code makes.
- A speed claim on a busy host is an interleaved A/B with pairs; the quiet-machine gate is not needed.
- The time gate reads timed waits (`recv_timeout`, `wait_timeout`, `park_timeout`, tokio `timeout`), not only sleeps.

### Key Lessons
- Check a numeric target with a quick trace before the plan depends on it; a target that needs another mechanism (readahead) belongs in its own requirement.
- Write a VERIFICATION.md for each phase, so that the audit score matches the evidence.
- When a measurement finds a problem, plan the fix and measure the rows again after it.

### Cost Observations
- Notable: no cost figures were recorded for this milestone.

## Milestone: v2.8 — Branch open at scale, several mounts, user kit

**Completed:** 2026-12-22 (in `develop`, not released yet)
**Phases:** 6 | **Plans:** 46 of 46

### What Was Built
- A store index (`sindex/`, built by GC) and lazy pack tables: `mount --branch` makes a fixed number of requests at 100 to 40,000 packs; `root create` is bounded; old binaries read an indexed store (#709).
- Upload slots by a byte budget, so large-chunk packs do not wait behind the 2 ordinary slots (BOPEN-05, partly met).
- `slicefs report` with no paths, GitHub issue forms, and a user guide under `docs/user` that CI checks against `--help` (#160, #164).
- Several mounts of one store: one store process hosts all mounts on a machine, with a gate, log and lock for each root; GC over all roots; replay per root; per-mount unmount and signals; `root list` MOUNT column; one store process per `s3://` store (#92).
- Measured chunk-index layout options (#110); the decision stays with the owner.

### What Worked
- Each phase wrote a VERIFICATION.md, so the audit had a 3-source check for all 24 requirements (the v2.7 lesson).
- Splitting #92 into two phases with a GC guard in between kept data safe while the GC cut was built.
- A code review with a fixer before the verifier caught 4 warnings in Phase 61 (signals, spaces in mount points, `lsof` limit, relative run folder).
- Proof scripts (`multi-mount.sh`, `gc-cut.sh`) on Linux and FSKit CI rounds on macOS tested the real process boundaries, not only in-process models.

### What Was Inefficient
- Executors twice ended their turn on af:plain output and had to be resumed.
- `each_step.rs` is slow (about 12 min alone on a Mac) and raises the CI job time.
- The Linux build volume grew to 58 GB during one phase, and the build cache in Docker added new hangs (#748, #749).
- Deferred items in a table could not be acknowledged by the GSD tool; they were rewritten as entries at the close.

### Patterns Established
- A one-way store change (the store index) ships optional, with a read path for stores without it and a check that older binaries read the new store.
- A public API change of the library goes into an API-notes file per phase and into the PR text.
- Per-root state (lock, log, gate) is keyed by root; the store process is the only host of shared services (collector, `ctl/`).

### Key Lessons
- Tell subagents to write af:plain output into the file and continue.
- Write deferred items as entries (heading + status), not as a table.
- Measure the CI job time on the PR run when a phase adds a slow test.

### Cost Observations
- Notable: no cost figures were recorded for this milestone.

## Milestone: v2.9 — Release v2.8 and two operator fixes

**Completed:** 2026-12-23 (release `v2.8.0` published 2026-12-23 from `main`)
**Phases:** 4 | **Plans:** 6 of 6

### What Was Built
- `slicefs gc` exits with code 3 when its store-index step fails; the collector of a mount tries again in the next round (#755).
- A time limit for each unmount at the first stop signal (`mount.unmount_limit`, default 5 s), one line for each late mount, the FUSE-T watcher fix on macOS (#759; #608 fixed).
- Release `v2.8.0` from `main` through `release.yml`, then the Homebrew formula and README; slicecache told about #716, #719 and the v2.8 API changes.
- An LRU page cache for snapshot files: the dictionary page stays in the cache (#784, #573). In `develop`, not in `v2.8.0`.
- Faster crash tests off OrbStack: the 45 s container wait runs only on OrbStack (#780).

### What Worked
- The two operator fixes went in before the release, so the first release with several mounts has them.
- Each failed release run got a cause and a fix PR, not a rerun: cache prune and a join flake (#766), the gc-cut S3 store (#767), a home-folder path in a test literal (#770), the coverage time (#774, #777).
- Virtual time in the unmount-limit tests kept them fast and stable; the live Linux and FSKit checks covered the real stop.

### What Was Inefficient
- Five release runs failed before `v2.8.0`. Most causes were visible before the run (a path literal, the coverage time, the cache prune) and a pre-run check could catch them (#771, #776, #778).
- The coverage job went over its limit while the floor passed; the owner raised the limit to 15 min as an exception.
- Phase 65 has one plan file; the merge to `main`, the release run and the formula steps have no plan or summary, so the audit is their only record. Phases 65 and 66 have no VERIFICATION.md.
- The slicecache message went to three possible sessions; no reply confirmed it (REL-04 caveat).

### Patterns Established
- A release phase lists each failed release run with its cause and its fix PR.
- A work item that the owner adds after the release (Phase 66) is marked "in `develop`, next release" in each record.
- An exit code of its own for each failure class that a script must tell apart (gc code 3 against code 1, data damage).

### Key Lessons
- Run the release-blocking checks (home-folder paths, coverage time, cache key) before the release run, not in it.
- Give each step of a release phase a plan and a summary, also the steps outside the repository (merge, run, formula).
- Run gsd-verifier on each phase, also a release phase, so the audit does not need to verify it.

### Cost Observations
- Notable: no cost figures were recorded for this milestone.

## Milestone: v2.10 — Writes do not fail under load

**Completed:** 2027-01-02 (in `develop`; no release and no tag yet)
**Phases:** 8 (67 to 73, and the inserted 73.1) | **Plans:** 63 PLAN files, 65 SUMMARY files

### What Was Built
- Busy counters for each source of EIO or `Busy` on the write path, shown by `slicefs stats` (Phase 67).
- One stall rule (`Patience`, one store-wide progress count, `mount.stall_limit`): a wait ends with an error only after the stall limit with no store progress, or at a stop (Phases 68, 69).
- The engine slot wait on the stall rule, with a 10 s hand-back to the retry park for a write, a flush and an fsync; `Tuning::slot_stall` replaces `Tuning::slot_wait` (Phase 70, #734).
- Release, write-log replay and commit wait and try again on a busy store; `MetaError::Busy`; a busy give-up exits 75 (Phase 71, #422).
- A locked-step fallback after dropped step tries (`write.step_fallback`) (Phase 72, #655).
- Docs of the wait rule and of how to leave a stuck store; #170 closed (Phase 73).
- After the first stop signal, background slot waits end at once, and the final commit ends at `mount.unmount_limit` (Phase 73.1, owner decision 2027-01-01).

### What Worked
- Evidence first: Phase 67 counted each busy source before any behavior changed, so each later phase had a named cause.
- Red tests on virtual time before each fix, and a mutation check on each phase, found weak tests before the merge.
- One primitive (`Patience`) for all waits kept the rule the same in the mount, the engine and the CLI.

### What Was Inefficient
- Phase 71 grew to 17 plans. Its first verification had gaps, and two overrides closed them.
- Many load flakes on a busy host or Linux VM (#842, #843, #864, #897, #899, #901, #902, #903) took debug time. Most causes were in test rigs that moved the manual clock while real disk work ran.
- The owner decision on the stop rule came after Phase 73, so Phase 73.1 was inserted and reopened STALL-04.
- The local gates of Phase 73.1 did not run `scripts/safety/model.sh`; the Safety job found a loom compile break, fixed in `7e6d07a3`.
- Three SUMMARY files have frontmatter that is not valid YAML, and 6 of 8 phases have no validated Nyquist report.

### Patterns Established
- A test rig holds the manual clock while real work runs on other threads (a clock track), so virtual time does not move past real work.
- A design limit that the owner must decide is recorded as an owner note, not as a gap.
- An override records who accepted it: the owner, or the orchestrator for a reversible test-record choice.

### Key Lessons
- Put `scripts/safety/model.sh` in the local gates of each phase that adds tests to a module with `--cfg loom` users.
- Ask the owner about stop and shutdown rules before the docs phase, so no phase must be inserted after it.
- Split a phase when its plan count goes above about 10.

### Cost Observations
- Notable: no cost figures were recorded for this milestone.

## Cross-Milestone Trends

| Milestone | Phases | Plans | Requirements superseded |
|-----------|--------|-------|-------------------------|
| v1.0 | 7 | 24 | - |
| v2.0 | 6 | 13 | 12/21 |
| v2.1 | 5 | 27 | 0/19 |
| v2.2 | 9 | 69 | 0/37 |
| v2.3 | 5 (+1 deferred) | 34 | 0/21 (3 deferred) |
| v2.4 | 6 | 47 | 0/32 |
| v2.5 | 8 (4 closed by owner decision) | 69 | 4/40 superseded (+2 dropped, 1 moved) |
| v2.6 | 8 | 93 | 0/31 (2 moved to the next milestone) |
| v2.7 | 5 | 39 | 0/14 (READ-01 partly met, accepted) |
| v2.8 | 6 | 46 | 0/24 (BOPEN-05 partly met, accepted) |
| v2.9 | 4 | 6 | 0/12 (REL-04 with a caveat) |
| v2.10 | 8 (73.1 inserted) | 63 (+2 follow-ups) | 0/23 (STALL-04 changed by an owner decision) |
