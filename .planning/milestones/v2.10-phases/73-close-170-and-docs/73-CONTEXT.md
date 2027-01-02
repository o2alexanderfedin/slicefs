# Phase 73: Close #170 and docs - Context

**Gathered:** 2027-01-01
**Status:** Ready for planning

<domain>
## Phase Boundary

The closing phase of v2.10. Phases 67-72 changed the write path so that a wait lasts while the store makes progress and ends only at a true stall (`Stall`, `stall_limit`). This phase proves it on the real load, writes the user page about waits, and closes the loose ends.

It delivers:
- DOC-01: one S7 run after the fixes with the settings of the EVID-02 run of Phase 67, and one by-hand S7 run on a slow (throttled) disk. Both give no EIO and no flusher error. The results are in the phase folder and in a short comment on GitHub issue #170. The issue stays open (the owner closes it after the merge).
- COND-01: the decision, with evidence from both runs, whether `CreditGate` is needed. It is built only if the runs show that the per-file hard cap does not bound memory well enough.
- DOC-02: `docs/user/limits.md` says what a wait is, what can still fail and with which errno, that no errno means "busy", the floor for a slow link, and the ways out of a stuck store. Written through af:plain; the docs checks pass.
- DOC-03: no comment cites the removed `STORE_WAIT`; a test fails if the write path maps the busy mark to EIO.
- Criterion 4: a list of each wait of the write path shows that it ends through `Stall` (or on an event with no time bound of its own), not by a fixed time.

Not in this phase: new waits or new wait rules (Phases 68-72 did them); FUT-01..03; a release; a PR or a merge.

</domain>

<decisions>
## Implementation Decisions

### Decided autonomously (--auto; reversible choices, recorded here)

#### DOC-01: the S7 run
- **D-01:** The same command as the EVID-02 run of plan 67-05, on the final code head of this phase (after every code change of the phase, so the run checks what is merged): `STRESS_SEED=1795492903707110156 S7_THREADS=4 S7_FILE_MIB=2048 S7_FLUSHER=1 timeout 1800 scripts/docker-linux-test/run.sh harness s7_budget_baseline` with `SLICEFS_TARGET_VOL=slicefs-target-4026934643`, under the shared Linux lock, with all files under `crates/` touched first. Nothing is changed to force an EIO. Pass: exit 0, `flusher_errors=0`, `flusher_busy=0`, no `fails with EIO`, no `content store error:`, no `[FLUSH] step ... failed`, no `MISMATCH`. The S7 line, the busy counters (the seven `busy_*` keys and the Phase 72 step counters, if S7 prints them) and the slowest commit split are recorded. The log goes to `.planning/phases/73-close-170-and-docs/runs/s7-doc01.log`.
- **D-02:** If a S7 line key that the record needs is not printed (for example the Phase 72 `steps_dropped` / `step_fallbacks`), the harness may print it (a test-only change in `stress_harness.rs`). No production change for the run.

#### DOC-01: the slow-disk check (by hand, not in CI)
- **D-03:** The method of E2/E4 of the #170 record (cgroup write limit of the Docker VM disk with `docker run --device-write-bps <dev>:40mb`, which throttles both the container file system and the volumes on that disk). The store of S7 is on a Docker volume for this run (TMPDIR on a named volume), so the check is "a throttled Docker volume". Settings: seed `1795492903707110156`, flusher on, 4 writers x 512 MiB (the E2 size: at 40 MB/s the 4 x 2 GiB form would write about 16 GiB with the write log and take more than 400 s of disk time; 512 MiB already gave the ~1 GiB write-back burst and the EIO before the #170 fix), default commit interval.
- **D-04:** The build must not run under the limit (the E8 lesson in the #170 record: a rebuild under the limit spoiled the numbers). So: touch `crates/`, then one short unthrottled harness run builds the test binary (for example 1 writer x 64 MiB, the warm-up of 67-05), then the throttled run starts at once with no further touch, inside the same lock hold.
- **D-05:** `run.sh harness` gets an opt-in for the throttle (a script variable, for example `HARNESS_WRITE_BPS=40mb` plus the device, and the volume for TMPDIR). Without the variable the mode is byte-for-byte as today. It is a by-hand knob of a test script, documented in the usage header of `run.sh` like the other `S7_*` variables. The planner picks the exact names; the report lists them (they are not product names). The device path is found and checked before the run (a `dd conv=fsync` probe in a throttled container shows about 40 MB/s, as in E2); the probe result is recorded.
- **D-06:** Pass for the slow disk: as D-01 (no EIO, no flusher error, no mismatch, exit 0). Slow writes and long commits are expected and are recorded, not failures. The run is bounded (foreground less than 600 s per command; a longer run goes to the background with a bounded wait).
- **D-07:** If either run gives an EIO or a flusher error: that is a possible bug. Record the facts (log, counters, source), reproduce, and report it with evidence; do not raise a limit or add a retry. The phase then stops short of the #170 comment and reports to the owner.

#### DOC-01: the #170 comment
- **D-08:** After both runs pass, post one short comment on #170 with `gh issue comment 170`: the head sha, the two commands, the result lines (EIO 0, flusher errors 0, the busy counters, slowest write, slowest commit, peak RSS against the cap), and that the issue stays open for the owner. The text goes through af:plain. No license text, no home path, no e-mail, no name of the build-delivery product. Do not close the issue.

#### COND-01
- **D-09:** Evidence for the decision: `peak_rss_mib`, `vmhwm_mib`, `cap_mib`, `within_cap`, `max_dirty_mib` against the dirty budget (64 MiB), and `throttled` / `throttle_wait_max_ms` of the EVID-02 run (67-05: 247 MiB of 320, within the cap, max dirty 65 MiB) and of both Phase 73 runs. Rule: if both runs stay within the cap and max dirty stays near the budget (the hard cap bounds it), the decision is "not needed", recorded in `73-COND-01.md` with the numbers. If a run goes over the cap or max dirty grows with the file size or the run length, report it to the owner with the numbers before any build (a new type in the write path is a larger change; the owner decision 2026-12-23 says it may fail with EIO only at a true stall).

#### DOC-02
- **D-10:** Extend the existing `docs/user/limits.md` (it exists: Status, Crash guarantees, Limits, Platforms, Scrub, Known issues). Add one section about waits (working title "Waits under load"), with: a wait lasts while the store makes progress (a finished pack upload is progress), and ends at `mount.stall_limit` (default 60 s) with no progress; what can still fail and with which errno (the researcher makes the table from the code: for example EIO at a true stall or a real store error, ENOSPC, EROFS on a read-only mount, ENOTCONN after the watchdog or an abort); no errno means "busy" (a busy store makes the caller wait, it never returns EAGAIN/EBUSY); the floor for a slow link (one whole pack upload must finish within the stall limit, so the link must carry at least the pack size per `stall_limit`; give the number for the default pack size and 60 s); the ways out of a stuck store (the stop signal, `umount -f`, the FUSE connection abort through `/sys/fs/fuse/connections/<n>/abort` on Linux, and the pool watchdog that ends the daemon so the mount gives `ENOTCONN`). Also fix the "Known issues" text that still says a write retries up to 60 s and then gives EIO, if it is now wrong. Every fact is checked against the code (no invented numbers).
- **D-11:** The page text goes through the af:plain skill (owner rule: every docs page written or rewritten goes through af:plain). Links to `config.md` (for `mount.stall_limit`, `write.step_fallback`) and to `commands.md` (for `slicefs stats` busy rows) use anchors that exist. `python3 scripts/docs-check.py` (and whatever the docs CI runs) passes.

#### DOC-03
- **D-12:** The production `STORE_WAIT` (the old fixed store wait) is gone. The remaining hits are: two test-local constants named `STORE_WAIT` (the hand-back of a `HandBack` in `patient_waits.rs` and `store_busy_tests.rs`) and their comments, and the harness variable `S7_STORE_WAIT_MS` (read, printed and ignored) with its comment and its line in `run.sh`. Rename the test constants to a name that says what they are (for example `HAND_BACK`), and remove the dead `S7_STORE_WAIT_MS` variable (the harness read, the `store_wait_ms=` key of the S7 line, the `-e` in `run.sh` and its usage text). Then `grep -rn STORE_WAIT crates docs scripts` is empty, except the history in `.planning`. Comments that describe a fixed 10 s store wait as current behavior are also fixed (the researcher finds them: "waited 10 s" strings in tests are test data of a 10 s limit and stay if they test a real message).
- **D-13:** The test "the write path never maps the busy mark to EIO": the researcher first checks whether Phases 68-72 already have one (for example a write that meets a busy store error and must wait, not return EIO). If one exists, name it in the plan and prove with a mutation that it fails when the write path maps busy to EIO. If none exists, add it at the unit level (manual clock) and at the integration level (real `Store`/`ChunkStore`), red first against a mutated mapping. Test levels per the owner rule (unit, integration, regression, e2e where a path exists) and a mutation check.

#### Criterion 4: the list of waits
- **D-14:** A file `73-WAITS.md` in the phase folder lists each wait of the write path (write request, stream step, step wait, slot wait of the engine, parked-queue space, request deadline, commit gate, busy-retry of release/replay/commit, flusher, write-behind of the write log, lock waits) with its file and function, what ends it (`Stall` at `stall_limit`, the stop flag, or an event that has its own bounded holder), and the test that covers it. It is made from the code and from `scripts/time-inventory.sh` output, not from memory. Any wait that ends by a fixed time while the store makes progress is a finding: report it (possible bug); do not fix it silently in this phase without a plan.

#### Gates and closing
- **D-15:** At the end, on the final head: `scripts/safety/clippy.sh` (toolchain 1.101.0), `scripts/storage-inventory.sh --gate`, `scripts/time-inventory.sh --gate`, `scripts/fault-ledger.sh --strict`, the docs check, `scripts/safety/coverage.sh` (must print `COVERAGE floor=95.00 result=ok`), and a Linux `run.sh all`. Logs go to the phase folder with no home path.
- **D-16:** Commit summaries and push the branch `gsd/phase-73-close-170-docs`. No PR, no merge, no safety.yml run.

### Claude's Discretion
- The names of the `run.sh` throttle variables and the TMPDIR volume.
- The exact section title and order in `limits.md`.
- The new name of the test constants.
- Whether the waits list also becomes a script check (optional; the list is the deliverable).

</decisions>

<canonical_refs>
## Canonical References

**Downstream agents MUST read these before planning or implementing.**

### Phase scope
- `.planning/ROADMAP.md` — "Phase 73: Close #170 and docs" (goal, SC1-SC4, COND-01)
- `.planning/REQUIREMENTS.md` — DOC-01, DOC-02, DOC-03, COND-01
- GitHub issue #170

### Evidence and method
- `.planning/debug/170-eio-under-load.md` — E1-E8 (the throttle method, the build-under-limit lesson), the EVID-02 record
- `.planning/phases/67-evidence-counters-and-red-tests/67-05-SUMMARY.md` and `67-05-PLAN.md` — how the EVID-02 run was run and recorded
- `.planning/phases/67-evidence-counters-and-red-tests/runs/s7-evid02.log` — the baseline log

### Prior phases (what the waits are now)
- `.planning/phases/68-stall-primitive-and-progress-sources/68-CONTEXT.md` and SUMMARYs — `Stall`, `StopFlag`, `stall_limit`, the busy mark
- `.planning/phases/69-patient-waiters-in-the-mount/69-CONTEXT.md` and SUMMARYs — step wait, request deadline, gate, parked queue, `retry_busy`
- `.planning/phases/70-engine-slot-wait-734/70-CONTEXT.md` and SUMMARYs — engine slot wait on `Stall`
- `.planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-CONTEXT.md` and SUMMARYs — release, replay, commit busy cases; `slot_stall`
- `.planning/phases/72-pessimistic-step-fallback-655/72-CONTEXT.md` and SUMMARYs — step fallback, `steps_dropped`, `step_fallbacks`

### Code and docs
- `crates/chunk-store/src/lib.rs` — `StoreWaitTimeout`, the busy mark, `is_store_busy`
- `crates/slicefs/src/filesystem.rs`, `crates/slicefs-cli/src/` (mount, flusher, pool watchdog) — the write path waits
- `crates/slicefs-cli/tests/stress_harness.rs` (`s7_budget_baseline`), `patient_waits.rs`, `store_busy_tests.rs`
- `scripts/docker-linux-test/run.sh` (harness mode), `scripts/time-inventory.sh`, `scripts/docs-check.py`, `scripts/safety/coverage.sh`
- `docs/user/limits.md`, `docs/user/config.md`, `docs/user/commands.md`

</canonical_refs>

<code_context>
## Existing Code Insights

### Reusable Assets
- `s7_budget_baseline` prints the S7 line with the seven busy counters and per-commit timing lines (67-05).
- `run.sh harness` runs one stress-harness test in release in Docker with no mount.
- `scripts/time-inventory.sh` lists every timed wait of production code with a class.

### Established Patterns
- Owner rules: cure causes, no raised timeouts or added retries; virtual time in tests; per-file memory bounded; store format 11 frozen; DI, no globals; tests at every level plus a mutation check for a code change; coverage floor 95.00; a flake seen once is recorded and reported the same day.
- Logs in the phase folder, no home or tmp paths, no e-mail.

### Integration Points
- S7 (in-process, no FUSE) is the load test of #170; the slow-disk run uses the same test.

</code_context>

<specifics>
## Specific Ideas

- The EVID-02 run of Phase 67 already saw no EIO on a quiet host before the fixes. So the slow-disk run is the check that shows the fixes matter; record both clearly, and do not claim more than they show.

</specifics>

<deferred>
## Deferred Ideas

- FUT-01 (progress per uploaded part), FUT-02 (FUSE interrupt), FUT-03 (graded write delay): future requirements, not this phase.
- A slow-disk check in CI: out of scope (by hand only).

</deferred>

---

*Phase: 73-close-170-and-docs*
*Context gathered: 2027-01-01*
