# Phase 67: Evidence, counters and red tests - Context

**Gathered:** 2026-12-24
**Status:** Ready for planning

<domain>
## Phase Boundary

This phase adds evidence only. It does not change behavior.

It delivers:
- An always-on counter for each of the six sources of EIO or `Busy` on the write, flusher, release, replay and commit paths: slot wait, step wait, step tries, request deadline, gate deadline and parked-queue space. The counters are visible in `slicefs stats` for a live mount (EVID-01).
- One S7 run on current code, with a record that names the source of each EIO and each flusher error and splits the slowest commit into gate, cut and finish (EVID-02).
- A red test for EVID-04: can a busy manifest-page put install a ZERO digest?

EVID-03 is already done. The replay loss was real (#792). #793 fixed it, and v2.8.1 released the fix. The test is `a_busy_store_at_the_last_release_of_a_replay_loses_no_data` in `crates/slicefs/src/mount.rs`. Do not plan a second test for EVID-03. Only record the result in the phase summary.

</domain>

<decisions>
## Implementation Decisions

### Transport of live counters to `slicefs stats`
- A new ctl request `stats` in the existing ctl spool (`crates/slicefs/src/ctl.rs`, schema 1, the same pattern as `Op::Mount`). When a mount of the store is live, `slicefs stats` sends the request and prints a "Live mount counters" section. An older mount answers "does not parse", and `stats` then says that live counters are not available. With no live mount, `stats` prints no live section. — **Reversibility:** costly — it adds an op to the ctl protocol, which other releases of the mount and of the client must understand.
- The counters stay in memory. The mount writes nothing on a timer. Disk is touched only when a user runs `slicefs stats` on a live mount: one small request file and one small reply file, not synced, and removed at once. This is an owner constraint ("in-memory, SSD-friendly"). No periodic counters file.

### JSON shape
- `slicefs stats --json` gets a nested object `"live": {"busy_sources": {"slot_wait": n, "step_wait": n, "step_tries": n, "request_deadline": n, "gate_deadline": n, "parked_queue_space": n, "busy_limit": n}}`. The `live` key is missing when no mount is live. Later live counters (for example the Phase 72 `steps_dropped` and `step_fallbacks`) go under `live` next to `busy_sources`. — **Reversibility:** costly — `--json` output is a public contract for scripts.

### Seventh counter `busy_limit`
- A seventh counter `busy_limit` counts the 60 s busy-retry exit (`STORE_BUSY_RETRY_MAX`, `handle_write_retrying` and `busy_retrying`). Research found that this exit likely gives most write EIOs, and the six named sources do not cover it. Where one condition covers both the request deadline and the 60 s limit, exactly one counter goes up, by the attribution rule in RESEARCH.md. Decided 2026-12-24 by Claude on the owner's instruction "use your best judgement and industry best practices": every exit that gives an error gets a counter. Adding a key inside `busy_sources` does not break a reader of the JSON.

### Decided autonomously
- [Counters] Q: "Where do the counters live?" → Selected: "Plain atomics in one struct that is injected through `App` (no globals, owner DI rule); every path that can give one of the six EIO/Busy results adds 1 at that point" — an internal type with a few call sites.
- [EVID-04] Q: "How does the test reach a busy manifest-page put?" → Selected: "Through the existing busy-store test seams (for example the seams of `store_busy_tests.rs`), on virtual time (`ManualClock` or events), no real sleeps" — test code only.
- [EVID-02] Q: "How is the S7 run set up?" → Selected: "As the criterion says: `scripts/docker-linux-test/run.sh harness s7_budget_baseline`, seed `1795492903707110156`, `S7_THREADS=4 S7_FILE_MIB=2048 S7_FLUSHER=1`, `LOG_SYNCS` on, stderr and counters kept; the record is appended to `.planning/debug/170-eio-under-load.md`" — a run and a record only.

### Claude's Discretion
- The names of the Rust items for the counters and the ctl op, provided that the JSON keys above stay as they are.
- How the slowest commit is split into gate, cut and finish (`cs.sync`, journal sync, `commit_branch`). The log lines that exist (`commit_timer.rs:158`, `filesystem.rs:4742`, `[commit-cut] finish_ms`, `[pack] sync`) are the first choice. Add a line only where a part is not yet timed.

</decisions>

<code_context>
## Existing Code Insights

### Reusable Assets
- `crates/slicefs/src/ctl.rs`: the request spool (`Op::Commit`, `Op::Mount`, `Responder`, `mount_live`). The new stats request goes here.
- `crates/slicefs/src/stats.rs`: `run_stats` and `store_stats`. Today they read the last commit offline and print "stats reflect the last commit of the branch only" on a mounted store.
- `crates/slicefs/src/filesystem.rs`: `STEP_TRIES` (line 288) and the three sites that give EIO after it (about lines 3135, 3853, 4038), and `FlusherStats` (line 1123).
- The test seams for a busy store, the `ManualClock`, and the drop-steps hook (`test_drop_steps`).

### Established Patterns
- DI through `App` and `Config`, with no globals (owner rule).
- Tests on virtual time. `time-inventory.sh --gate` stays green.
- The ctl protocol grows by adding an op. An older server answers an unknown op with "does not parse".

### Integration Points
- Sources (per research SUMMARY.md and ARCHITECTURE.md): the slot `Busy` in the engine (`writer.rs` about 1852-1867), the `wait_step` slice and max, `request::expired`, the gate deadline, `STEP_TRIES`, and the parked-queue space wait (`pool.rs`).
- `slicefs stats` (offline command) to the ctl client, and the ctl server thread of the mount.

</code_context>

<specifics>
## Specific Ideas

- `.planning/debug/170-eio-under-load.md` exists. Its status is `awaiting_human_verify`, and it holds old evidence from 2026-12-01. Append the EVID-02 record to it. Never overwrite or remove the old evidence.
- That file says that a quiet host did not reproduce the EIO. "No EIO and no flusher error were seen" is a valid EVID-02 result. Do not change the run (throttle the disk, change the seed or the sizes) to force an EIO. Record what the run on current code shows.
- The S7 run uses `scripts/docker-linux-test/run.sh` only (owner rule for Linux FUSE tests). Each wait is bounded.
- If the EVID-04 test is red (a ZERO digest can be installed): stop, tell the owner, and open a separate bug issue. Do not merge a failing test, and do not defer it without telling the owner. #792 went out as a patch release.
- Code changes go through a branch and a PR into `develop`, with the merge gate (`gh pr checks N` exits 0 and the head contains develop).

</specifics>

<deferred>
## Deferred Ideas

- A Unix socket for live stats (writes zero bytes). It was considered and not chosen, because the ctl op is enough.
- A periodic counters file in `ctl/`. Rejected because of the owner's SSD-friendly constraint.

</deferred>
