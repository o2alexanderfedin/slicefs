# Phase 64: Unmount time limit at the first signal - Context

**Gathered:** 2026-12-22
**Status:** Ready for planning
**Mode:** autonomous smart discuss; one owner question answered on 2026-12-22

<domain>
## Phase Boundary

At the first stop signal (SIGTERM, SIGINT, SIGHUP), a SliceFS process with one or more mounts (the store process with joined mounts, or a single mount) ends in a bounded time: each mount either unmounts within the limit, or its FUSE session is stopped after the limit. Each root whose session ended gets its final commit. The second signal still exits at once with no final commit.

Not in scope: `slicefs unmount` (the CLI command, it has its own flow), the joined-client process (`slicefs mount` that joined a store process: its handler only unmounts its own point; keep its behavior, but give its unmount command the same per-command limit if the code path is shared), macOS signing, FSKit internals.
</domain>

<decisions>
## Implementation Decisions

### Owner decision (2026-12-22)
- **D-01:** When a mount is not unmounted within the limit (busy, or the unmount command hangs), the process stops the FUSE session of that mount anyway: the session ends, `destroy()` does the final commit, and the process exits in bounded time. Programs with files open in that mount then get I/O errors. On Linux, also do a lazy unmount (`fusermount3 -uz` / `fusermount -uz` / `umount -l`) so the mount point does not stay as a dead "Transport endpoint is not connected" entry. On macOS, stop the session (the existing `SessionStop`); a forced unmount is at planner's discretion only if it is bounded.
- **D-02:** This replaces today's E3 rule of Phase 61 ("a busy mount keeps serving until a second signal"). The message `stop_text` changes: it names each mount point that did not unmount in time and says its session was stopped after the limit with a final commit (SIGU-02). One line per such mount, with the mount point (printable form via `roots::printable`).

### Limit
- **D-03:** Default limit 5 s per mount, so a whole stop fits in Docker's default 10 s stop grace. The value is configurable: a field in the existing config/Tuning of the composition root (Config: flag + env + TOML, as the DI rule says), passed in, not a global. Name at planner's discretion (for example `unmount_limit` / `--unmount-limit SECS`); if a CLI flag adds clutter, config/env only is fine.
- **D-04:** The mounts are handled in parallel (one thread or task per mount, or all unmount commands started together), so one slow mount does not use up the limit of the others. The total stop time is then about one limit, not N limits.
- **D-05:** Within the limit, a busy mount is tried again on the clock (for example every poll interval) — an EBUSY return is quick, and the files can close within the limit. Each unmount command runs with a hard time limit (spawn, wait with limit, kill on expiry, like `stdout_within` in unmount.rs). This is a wait for a state change, not a retry of a failure that hides a cause: the stop after the limit is the bound.

### Signals
- **D-06:** The second signal exits at once (`128 + sig`), also while the limit runs (keep the Phase 61 WR-01 design: `on_stop` runs on its own thread, the reader thread stays free).
- **D-07:** The stop thread must not block forever: every wait in the new code has a bound.

### Tests
- **D-08:** Virtual time (injected clock / `ManualClock::drive`), no real sleeps. Unit tests of the decision logic with a fake `unmount` function (returns busy, returns ok later, hangs), asserting: healthy mounts stop at once; a busy mount is stopped after the limit; a hanging command does not delay the others; the lines name each late mount. Keep `signal_stop`-style injectable seams (`unmount: &dyn Fn(&Path) -> bool` exists).
- **D-09:** One Linux FUSE test only via `scripts/docker-linux-test/run.sh`, if the plan adds one (two mounts, one busy with an open file; SIGTERM; process exits within about the limit; the healthy root and the busy root both have their final commit). FSKit test only if cheap; an FSKit SKIP counts as FAIL; fresh mount names and short timeouts.

### Docs
- **D-10:** docs/user (where the signal behavior and the multi-mount stop are described) states the new rule, the default limit and the config name. Docs go through af:plain and the docs-check.

### Claude's Discretion
- Thread layout, names, where the limit lives in Config/Tuning, exact message text (plain English, no home paths).
</decisions>

<code_context>
## Existing Code Insights

- crates/slicefs/src/signals.rs: `install(on_stop)`, `start` (stop thread + reader thread), `stop_text(sig, busy)`. `on_stop` returns the busy mount points.
- crates/slicefs/src/store_host.rs:592 `signal_stop(host, own, unmount)`: sequential loop over joined sessions + own mount; `unmount(mp)` true -> `stop.stop()`, else busy.
- crates/slicefs/src/mount.rs ~1945-1965: wiring of `on_stop` for the own mount / store process; ~2296: the joined client's handler (`unmount_or_gone`).
- crates/slicefs/src/mount.rs:2037 `unmount_or_gone` = `try_soft_unmount(mp) || in_mount_table(mp) == Some(false)`.
- crates/slicefs/src/unmount.rs:159 `try_soft_unmount`: `fusermount3 -u`, `fusermount -u`, `umount` via `Command::status()` (no limit). `stdout_within` (line ~567) is the existing pattern for a command with a limit; `LSOF_LIMIT` = 5 s.
- `SessionStop` (stop of the FUSE session, #606), `StopSignal` / clock in crates/slicefs/src/stop.rs.
</code_context>

<specifics>
## Specific Ideas

- Owner rules: cure causes, no longer timeouts or blind retries; every wait bounded; per-file daemon memory bounded; optimizations DI-injectable; coverage floor 95.00.
</specifics>

<deferred>
## Deferred Ideas

- A time limit for `slicefs unmount` (the CLI command) — not asked for.
</deferred>
