# Phase 28: Crash and soak tests - Context

**Gathered:** 2026-11-28 (autonomous run; owner not asked — every choice below is test tooling and can be undone)
**Status:** Ready for planning

<domain>
## Phase Boundary

Random crash rounds and a long soak of a **live mount** on a prolly store (store format 8), in Docker Linux, with an oracle that checks that synced data survives, that no file holds content that was never written, and that the daemon memory stays under its cap (CRSH-01..04, #157). Docs: a "Crash tests" section in `docs/design/write-log.md`.

Not in this phase: the commit-cut crash test (done in Phase 26, PMAP-08), power loss of the drive (LazyFS, see Deferred), store migration (Phase 27, deferred by the owner on 2026-11-28), the limits page (Phase 30 uses these results).

</domain>

<decisions>
## Implementation Decisions

### Facts found in the code (constraints, not choices)
- `slicefs snapshot create` refuses a mounted store (`crates/slicefs-cli/src/snapshot.rs`, `mount.lock`). `mount --auto-snapshot` takes one at a clean unmount. So a snapshot cannot be an operation inside the live load.
- Docker shares the host kernel: `docker stop`/`docker kill` kills every process in the container and drops the FUSE connection, but it does **not** drop the kernel page cache of the backing disk. The container-stop mode therefore tests "all processes die at once, FUSE connection cut, mount namespace gone", not power loss. The doc must say this.
- `fsync` syncs the whole write log up to the call (`docs/design/write-log.md`), so after an fsync reply every earlier change of that process is durable, metadata included.
- Existing assets: `scripts/docker-linux-test/run.sh` (cases, shared `slicefs-target` volume, 45 s wait before the first FUSE mount, private mount namespace), `panic-replay.sh` (mnt/umnt helpers, remount and check), `verify-phases.sh` (VmHWM check, `CAP_MIB=512`), `scripts/power-loss/` (LazyFS, seeded loop, failed-point output dir).

### Load and oracle
- [Load] A seeded load generator written in Rust (a test tool in the workspace, for example an example binary of `slicefs-cli`), not bash: it must keep an exact model of the expected tree. — reversible
- [Load] P processes (default 4), each with its own subtree on the mount; operations: create, write in place, append, truncate, rename (inside its subtree, also across its own directories), unlink, mkdir/rmdir, fsync. Mix and sizes from the seed; sizes cover small files and files of several MiB (several chunks, overlay paths). Some files share content so dedup paths are hit. — reversible
- [Oracle] Each process appends a journal of its operations to a file **outside** the mount (on a Docker volume so it survives container stop), with an fsync of the journal before each operation starts and after each fsync reply. — reversible
- [Check rule] After a crash and remount, each process subtree must equal the model after its operation k for some k with `k_last_fsync <= k <= k_last_started` (the durable part of the log is a prefix; one process runs its operations in order). This gives both checks of CRSH-01: synced content is there, and no state exists that the process never made. A state that matches no such k is a failure; the round's store, journal and mount log are kept. — reversible
- [Check] `slicefs scrub` exits 0 after each remount, and `slicefs stats` runs.

### Rounds and modes
- [Modes] Mode `kill`: `kill -9` of the daemon at a random time (uniform in a seeded range, for example 2–20 s after the load starts). Mode `stop`: a host-side driver runs `docker kill` of the container that runs mount and load; the store and journals are on a named volume; a new container remounts and checks. — reversible
- [Rounds] N rounds (default 50) from one base seed; each round's seed is derived from it and printed, so one round can be re-run alone (like `PL_ONLY` in `scripts/power-loss`). The store carries over from round to round, so later rounds run on a store that has been through earlier crashes.
- [Snapshots] Between rounds (store unmounted after a clean check), every few rounds the driver takes an offline snapshot and records the expected tree of that snapshot. Each later check also compares every snapshot (mount `--snapshot`, read-only) against its record. This covers "snapshot" from the issue within the code fact above. — reversible
- [Mount options] Default workers (Linux default) and the default commit interval; the round log records them. — reversible
- [Log] Each run writes a short log: mode, base seed, rounds, per-round seed, kill time and result, total result. The accepted 50-round logs (both modes) and the 2-hour soak log are committed under `runs/crash/`.

### Soak
- [Soak] The same load for a set time (default 2 h) with a clean unmount and mount every 10 minutes; after each cycle: the full check (no crash, so every journal entry must be there), scrub, and the daemon VmHWM. — reversible
- [Memory cap] Pass if every VmHWM is at most the cap of the existing rule (`CAP_MIB=512` in `verify-phases.sh`, which covers the dirty budget, the 64 MiB node cache and the rest). Also record VmHWM per cycle; a rise over the cycles is reported in the log (a leak sign) but does not fail the run by itself. — reversible

### CI
- [CI] A new workflow (for example `.github/workflows/crash.yml`): `workflow_dispatch` (inputs: mode, rounds, seed, soak hours), push to `main` and `ci/**`, and a nightly `schedule`. GitHub runs a schedule only on the default branch, so the nightly job checks out `develop` and runs both modes with 50 rounds. The soak runs only by hand. Not on PRs. — reversible

### Docs
- [Docs] `docs/design/write-log.md` gets a "Crash tests" section: what each mode checks, the check rule, what container stop does not test (page cache), how to run and re-run one round, where logs go.

### Claude's Discretion
- Exact operation weights, file size mix, kill-time range, how the host driver and the container share the volume, the journal format, the tool name and place.
- If a round fails: that is a real finding. Keep the failed round's files, debug it (systematic debugging), fix with a failing test first, and rerun the full 50 rounds.

</decisions>

<code_context>
## Existing Code Insights

### Reusable Assets
- `scripts/docker-linux-test/run.sh`: case dispatch, volumes, `unshare -m --propagation private`, 45 s FUSE wait.
- `scripts/docker-linux-test/panic-replay.sh`: `mnt`/`umnt` helpers, daemon-exit check, remount-and-check pattern after an abort.
- `scripts/docker-linux-test/verify-phases.sh`: `hwm()` from `/proc/<pid>/status`, `CAP_MIB=512`.
- `scripts/power-loss/`: seeded loop with a deadline, one-point re-run, failed-case output dir.
- `crates/slicefs-cli/tests/stress_harness.rs`: an existing stress harness (check what it can share).

### Integration Points
- `slicefs mount --store <s> <mnt>`, `slicefs unmount`, `slicefs scrub`, `slicefs stats`, `slicefs snapshot create`, `mount --snapshot`.

</code_context>

<specifics>
## Specific Ideas

- Success needs: a 50-round pass in each mode and one 2-hour soak pass, with logs committed.

</specifics>

<deferred>
## Deferred Ideas

- Power-loss mode of the live mount on LazyFS (drop unsynced pages of the backing disk), like `scripts/power-loss` does for rehash. Stronger than container stop; not in CRSH-01..04.
- Live (online) snapshots, so a snapshot can be part of the load.
- Crash rounds on macOS FSKit.

</deferred>
