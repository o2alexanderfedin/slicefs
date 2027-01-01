# Phase 73: Close #170 and docs - Research

**Researched:** 2027-01-01
**Domain:** write-path waits of a FUSE file system on a chunk store (Rust workspace); a by-hand Docker load run; one user page; test and comment cleanup
**Confidence:** HIGH for the code facts (every value below was read in a source file this session); MEDIUM for the Docker/OrbStack method (no Docker command was run here); the "would turn red" predictions are `[ASSUMED]` until the plan's mutation logs exist.

<user_constraints>
## User Constraints (from CONTEXT.md)

### Locked Decisions

**Decided autonomously (--auto; reversible choices, recorded here)**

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

### Deferred Ideas (OUT OF SCOPE)
- FUT-01 (progress per uploaded part), FUT-02 (FUSE interrupt), FUT-03 (graded write delay): future requirements, not this phase.
- A slow-disk check in CI: out of scope (by hand only).
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description (verbatim from `.planning/REQUIREMENTS.md:52-59,70`) | Research Support |
|----|-------------|------------------|
| DOC-01 | "An S7 run after the fixes and a by-hand check on a slow disk (throttled device, Docker volume) give no EIO. The results are recorded in #170." | Section "DOC-01 method": exact commands, new `run.sh` knobs, S7 keys, pass greps, risk of the journal burst, what S7 does not exercise |
| DOC-02 | "`docs/user/limits.md` (through af:plain) says: a wait lasts while the store makes progress; what can still fail, and with which errno; no errno means "busy"; the floor for a slow link: one whole pack within the stall limit; the ways out of a stuck store: the stop signal, `umount -f`, the FUSE connection abort, and the pool watchdog, which ends the daemon with `ENOTCONN`." | Section "DOC-02 facts": the errno table from the reply code, the numbers with file and line, the sentences of `limits.md` that are right or missing, the anchors |
| DOC-03 | "Comments that cite the removed `STORE_WAIT` are fixed. A test checks that the write path never maps the busy mark to EIO." | Section "DOC-03": every `STORE_WAIT` hit, the stale comments beyond D-12, the mark consumers, the tests that already cover each one, the mutations to run |
| COND-01 (conditional) | "A byte reservation against the dirty budget (`CreditGate`), built only if EVID-02 or DOC-01 shows that the per-file hard cap does not bound memory well enough. It may fail with EIO only at a true stall." | Section "COND-01": the numbers of the EVID-02 run, the hard-cap arithmetic, the keys to compare |
| SC4 (ROADMAP) | "No wait on the write path ends in EIO or `Busy` by a fixed time while the store makes progress: a list of each wait of the write path shows that it goes through `Stall`." | Section "Criterion 4": a draft wait table (W1-W22) with two rulings the owner must see (`SLOT_YIELD`, `THROTTLE_WAIT`) |
</phase_requirements>

## Project Constraints (from CLAUDE.md and the owner's rules)

There is no `CLAUDE.md` in the worktree (checked). The global instructions say: avoid work with little or no value. The owner rules that bind this phase (from the memory index and from CONTEXT.md):

- Docs pages go through `af:plain` (STE). The phase summary keeps an `## af:plain` table (`file | kind | af:plain | same-facts`), as 70-07 and 71-13 did; `docs-check.py summary` reads it (not a CI check).
- Every change gets unit, integration, regression and e2e tests where a path exists, and a mutation check. Tests use the injected clock or tokio pause, never real sleeps (`time-inventory.sh --gate` fails on a fixed test wait).
- Cure causes: no raised timeout, no added retry (D-07).
- A flake seen once is recorded and reported the same day (72-10 did this for `the_gate_of_a_is_not_the_gate_of_b`, a 30 s real-time wait in a develop test).
- Background waits need a timeout (`timeout`, bounded `until`). Never `pgrep -f`.
- No home path, no e-mail, no license text, no name of the work-side programs or of the build-delivery product in any file or in the #170 comment. Use `<worktree>` / `<home>` in logs (72-10 did this).
- Commit trailer: the owner's memory note `commit-trailer-opus.md` wins over the session reminder; the executor must read it before the first commit. This research did not commit.
- Linux Docker only under `/tmp/slicefs-linux-run.lock`, one tree at a time; `SLICEFS_TARGET_VOL` named; do not set `RUSTC_WRAPPER`.
- No PR, no merge, no release in this phase (D-16).

## Summary

The code already does what Phase 73 must prove. Every wait of the write path is on `Stall` / `Patience` / the engine `slot_turn`, except two deliberate fixed-time exits (the 200 ms dirty-budget throttle that ends in "the writer pays", and the 10 s `SLOT_YIELD` hand-back that ends in an internal `Busy` that a park turns into a retry). Neither reaches the application as an errno. The busy store reaches the application only as `EIO` after `stall_limit` with no progress, as the design says. The write-behind wait (`BEHIND_WAIT` of the old segment writer) no longer exists in any source file; `limits.md` already says "The journal of the write log has no write-behind". That absence is also the main risk of the throttled run: the E2 kernel write-back burst (about 1 GiB, 26 s at 40 MB/s) can come back, held off only by the 60 s stall limit.

`STORE_WAIT` is now three things: two test-local constants of 150 ms (`patient_waits.rs:35`, `store_busy_tests.rs:52`) with nine comment lines, and the dead harness variable `S7_STORE_WAIT_MS` (`stress_harness.rs:2824-2830`, the `store_wait_ms=` key at `:2993`, `run.sh:29` and `:142`). No script parses the key. The S7 line already prints the two Phase 72 counters as `busy_steps_dropped` and `busy_step_fallbacks` (`stress_harness.rs:2994`), so D-02 needs no harness change. Two stale comments beyond D-12 were found: `crates/slicefs-cli/tests/common/mod.rs:173` (a `store_wait` option that `Options` does not have) and `crates/metadata/src/wal/mod.rs:271` (`WRITE_WAIT`, a removed fixed wait; its function `wal::wait_for` is `#[cfg(test)]` only).

For DOC-03 a test that fails when busy becomes EIO already exists at three levels, but no mutation of the mark consumers was ever recorded in Phases 67-72 (I read the bodies of the mutation logs: the tokens `take_store_busy` and `is_eio` appear only as context lines of unrelated diffs). The plan should run a set of consumer mutations (M62 onward) and add a test only where a mutant survives. The `limits.md` sentence "a write retries up to 60 s and then gives EIO" that D-10 expects is already gone (Phases 69-71 rewrote it); what `limits.md` lacks is the dedicated section, the errno table and the ways out. ENOSPC is never returned by the write path (a full disk is `StorageFull`, then EIO).

**Primary recommendation:** order the work so that every edit of `crates/`, `scripts/` and `docs/` is finished first; run the mutations, the warm-up, the fast S7 run, the throttled S7 run, the gates, `run.sh all` and coverage on that one head; afterwards commit only `.planning` files. Record the longest gap between pack-upload ends in the throttled run and pre-register the D-07 branch, because the journal burst is the known way to make a 60 s stall.

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| Turn a busy store error into "wait, then try again" | Request layer (`crates/slicefs/src`: `handlers.rs::retry_busy_with`, `retry.rs::retry_or_park`, `request.rs::Patience`) | Engine (`storage-engine`: `slot_turn`, `Stall`) | The engine only says `Busy`; the caller decides to wait (`[VERIFIED: crates/slicefs/src/filesystem.rs:438-445]` doc of `note_store_busy`: "The caller still maps `e` to EIO, as every other store error.") |
| Progress count and stall rule | Engine (`storage-engine/src/stall.rs`, `Store::activity`) | Request layer (`Patience`) | One rule on the injected clock |
| Errno to the application | FUSE callbacks (`fuse_callbacks.rs`, `handlers.rs`) | Kernel (ENOTCONN / ECONNABORTED after the daemon ends) | SliceFS answers EIO, EROFS, EBADF, EFBIG on the write path; the kernel answers after an abort |
| Ways out of a stuck store | OS / operator (signal, `umount -f`, `fusectl` abort) | Pool watchdog (`pool.rs`) | The watchdog is the last resort inside the daemon |
| Slow-disk throttle | Docker host (cgroup io.max through `--device-write-bps`) | `run.sh harness` knob | Test tooling only; not a product feature |
| Waits list, COND-01 record, S7 record | Planning artifacts in the phase folder | GitHub issue #170 (comment) | Evidence, not code |

## Standard Stack

No new package is needed. The phase edits existing test code, one shell script (`run.sh`), comments and Markdown.

| Tool | Version | Purpose | Source |
|------|---------|---------|--------|
| Rust toolchain for gates | `1.101.0` | `scripts/safety/clippy.sh` | `[VERIFIED: .github/workflows/safety.yml:42]` `RUST_STABLE: "1.101.0"`; `scripts/safety/toolchains.sh` reads it from there |
| cargo test / nextest | as in the repo | tests; coverage uses nextest inside Docker | `[VERIFIED: .planning/phases/72-pessimistic-step-fallback-655/72-10-linux.log]` "Summary ... tests run" |
| Docker (OrbStack) | Docker 29.8.2 on this host | harness runs, throttle | `[VERIFIED: docker --version]`; no Docker command was run for this research |
| `python3 -I scripts/docs-check.py` | stdlib only | docs checks | `[VERIFIED: scripts/docs-check.py:1-21]` |
| `gh` | present | the #170 comment | not probed; the executor checks `gh auth status` first |

### Package Legitimacy Audit

None. The phase installs no external package. The invariant of 72-10 is the check: `git diff --quiet <base> -- Cargo.lock crates/*/Cargo.toml scripts/safety/coverage-floor.txt` exits 0 `[VERIFIED: 72-10-gates.log line "git diff --quiet c4c6b90c -- Cargo.lock ..."]`.

## Architecture Patterns

### The busy pipeline (what the DOC-03 test must protect)

```
 put in the engine ──slot_turn──> storage_engine::Error::Busy(limit)        (stall exit, or hand-back exit)
        │                                   │
        │   chunk-store lib.rs:71  slot_busy() ─ mark_store_busy() (thread mark) + TimedOut io::Error(StoreWaitTimeout)
        ▼
 write step  stream_step_in  filesystem.rs:3609: note_store_busy(&e); return Err(EIO)    <- busy IS mapped to EIO here, on purpose
        │                                                     (same for manifest_err, meta_read_err: EIO + mark)
        ▼
 handle_write_admitted -> WriteResult::Error(EIO)   with the busy mark still set on this thread
        │
        ├─ blocking caller (S7, tests, replay):  handlers.rs:651 retry_busy_with   is_busy = failed(&r) && take_store_busy()   (:688)
        └─ FUSE write job:  retry.rs:950 retry_or_park   first attempt: `if !(r.is_eio() && take_store_busy())` (:997) else park
                              parked attempts:  retry.rs:896 Req::attempt   `if r.is_eio() && take_store_busy()` (:903) -> Step::Busy
 flush/fsync: same two consumers; release: fuse_callbacks.rs:225 (busy = !ran || EIO && take_store_busy());
 flusher: filesystem.rs:5100 `Err(_) if take_store_busy() => FlushStep::Busy`; commit: MetaError::Busy typed.
```

The invariant to test is therefore not "busy never becomes EIO" (it does, inside an attempt) but "EIO that carries the busy mark never reaches a reply while the store makes progress". Each mark consumer above is one place where a wrong edit turns a wait into an EIO at once.

### Hand-back sites (the second half of the proof)

A `HandBack` makes a put give `Busy` after 10 s, so each site that enters one must pair with a consumer above, else a busy put would be final. Production sites `[VERIFIED by grep]`: `crates/slicefs/src/fuse_callbacks.rs:214` (release attempt, consumer :225), `crates/slicefs/src/retry.rs:900` (`Req::attempt`, consumer :903), `crates/slicefs/src/retry.rs:994` (`retry_or_park` first attempt, consumer :997), `crates/slicefs/src/commit_timer.rs:241` (the cut of a retrying commit; the consumer is `retry_busy_with` through `commit_retrying`, with `MetaError::Busy` typed).

### Recommended order of work (one code head)

```
Wave 1  DOC-03 edits (rename, remove S7_STORE_WAIT_MS, stale comments), run.sh knobs      -> crates/, scripts/
        mutations M62.. (consumer mutations), red/green records                            -> logs only
Wave 2  73-WAITS.md ; docs/user/limits.md through af:plain ; docs checks                   -> docs/, .planning
Wave 3  head H fixed: gates (clippy, inventories, docs, fault-ledger), then Linux lock:
        touch crates/ ; warm-up ; S7 fast run ; touch NOT repeated ; warm-up ; throttled run
Wave 4  run.sh all, coverage.sh on H (same lock hold rule as 72-10) ; invariant diff H..HEAD empty for crates scripts docs
Wave 5  #170 comment (only if both runs pass), 73-COND-01.md, summary, push
```

### Anti-patterns

- Editing `crates/` after the runs: the runs then no longer test "the final head" (D-01). 72-10 used `git diff --quiet <code head> HEAD -- crates scripts docs Cargo.lock` to show that later commits were `.planning` only.
- Running the throttled container with a stale binary: cargo then compiles under the limit (E8).
- Claiming S7 covers the FUSE park, the request deadline or the gate deadline: it does not (see Pitfall 4).

## DOC-03: facts

### Every `STORE_WAIT` hit (`grep -rn STORE_WAIT crates docs scripts`, case-sensitive, this session)

| Kind | Where | Action |
|---|---|---|
| Test constant, 150 ms | `crates/slicefs-cli/tests/store_busy_tests.rs:52` `const STORE_WAIT: Duration = Duration::from_millis(150);` and uses at :179 :226 :314 :320 :410 :450 :498 :584 :636 :917 :1078 :1109 :1149 :1251 :1307 :1388 :1402 | rename the constant and every use |
| Comment cites the name | `store_busy_tests.rs:15` "a short hand-back (`STORE_WAIT`)", :407 "waits `STORE_WAIT` for a slot", :448 "`STORE_WAIT` (its hand-back)", :1360 | reword to the new name |
| Test constant, 150 ms | `crates/slicefs-cli/tests/patient_waits.rs:35` (same value); uses :155 :193 :273 :478 | rename |
| Comment cites the name | `patient_waits.rs:5`, :270 | reword |
| Dead harness variable | `crates/slicefs-cli/tests/stress_harness.rs:2824-2830` (comment, `env_num("S7_STORE_WAIT_MS", 0, 0, 60_000)`, `eprintln!("S7_STORE_WAIT_MS is ignored: the engine front has no store wait")`) and the print key `store_wait_ms={store_wait_ms}` at :2993 | delete the read, the eprintln, the comment and the key |
| `run.sh` | `scripts/docker-linux-test/run.sh:29` (usage text "S7_STORE_WAIT_MS=n is read, printed and ignored: the engine front has no such wait") and :142 (`-e S7_STORE_WAIT_MS`) | delete both |
| docs | none (`grep` of `docs/` is empty) | none |

Precedent for the new name: `crates/slicefs-cli/tests/busy_exit_codes.rs:40` has `const RIG_HAND_BACK: Duration = Duration::from_millis(150);` (same value, same meaning). Use `RIG_HAND_BACK` in both files. No other `HAND_BACK` const exists in those two files.

Nothing else reads the `store_wait_ms=` key: `grep` over `crates docs scripts .github` finds only `stress_harness.rs`; the other hits are historical logs under `.planning` (phases 21, 25, 67, 70, 71; they stay as history).

### Stale comments beyond D-12 (same class: a removed fixed wait cited as current)

- `crates/slicefs-cli/tests/common/mod.rs:173` "`new_fs_with` with chunk store options (for example a short `store_wait`, which makes a slow background sync a busy store)". `chunk_store::Options` has fields `zstd_level, scratch, read_only, hasher, profile, refs` only `[VERIFIED: crates/chunk-store/src/engine.rs:64-86]`; there is no `store_wait`. Fix the example.
- `crates/metadata/src/wal/mod.rs:271` "reached `WRITE_WAIT` (issue #170)" in the doc of `is_write_wait`. `wal::wait_for` (`:250`) is `#[cfg(test)]` and its doc says "the strategies of the branch journal wait for no such write, so only the tests of the store make this error". `grep WRITE_WAIT crates docs scripts` finds only this line. `metadata/src/store.rs:717` still has the `is_write_wait` arm, reachable only from test code; leave the code (out of scope, no test gain), fix the comment.
- The strings "waited 10 s for a free upload slot of a pack" at `crates/chunk-store/src/lib.rs:62`, `:345` and `crates/chunk-store/src/engine.rs:1206` are the live text of a hand-back exit (`busy_error`, `lib.rs:80-87`: `"the chunk store waited {secs} for a free upload slot of a pack"`); the hand-back on a mount is 10 s (`retry.rs:255`). They stay.
- The production docs that named `STORE_WAIT` were fixed in Phase 70-07 (`.planning/phases/70-engine-slot-wait-734/70-07-PLAN.md:75`); `grep` finds none now.

### The mark consumers and the tests that already cover each (predictions are `[ASSUMED]`)

No mutation of any mark consumer is in the Phase 67-72 records `[VERIFIED: grep of the bodies of all *-mutations.log files; the tokens appear only inside context lines of the 69-04, 69-05 and 70-02 diffs]`. So the proof D-13 asks for does not exist yet. Proposed mutations (number them from M62; 72-10 ended at M61 with "phase total 65 red records"):

| Mut | Site and edit | Unit test that should fire | Integration / e2e test that should fire | Assert that fires (`[ASSUMED]` from reading the body) |
|---|---|---|---|---|
| M62 | `handlers.rs:688` `is_busy = false` | `handlers::tests::a_busy_store_makes_a_flush_try_again_and_a_real_error_does_not` (`handlers.rs:1083`) | `store_busy_tests::a_write_waits_for_a_busy_store_and_succeeds` (:354); `patient_waits::a_blocking_write_retry_waits_while_real_uploads_end` (:400) | `assert_eq!(n, 3)`; `panic!("write {i} ... failed with errno")`; `assert_eq!(failed, None, ...)` |
| M63 | `retry.rs:903` `if r.is_eio() && false` | `retry::tests::a_parked_flush_completes_once` (:1759) | `patient_waits::a_parked_write_waits_while_real_uploads_end` (:475); `store_busy_tests::a_parked_write_lets_other_requests_run` (:1247); e2e `patient_wait_tests::e2e_a_parked_write_on_a_mount_with_slow_uploads_completes_and_reads_back` (:2339) | `matches!(rx.recv_timeout(..), EmptyResult::Ok)`; "the parked write {tag} failed with errno" |
| M64 | `retry.rs:997` always `done(r); return;` | `retry::tests::a_busy_first_attempt_parks_with_the_deadline_of_the_request` (:1359) | `patient_waits::a_parked_write_waits_while_real_uploads_end` (`write_until_parked` panics "write {i} failed with errno") | `assert!(rx.try_recv().is_err(), "the request is parked: no reply yet")` |
| M65 | `fuse_callbacks.rs:225` `let busy = !ran;` | `patient_wait_tests::rel01_a_release_on_a_busy_store_frees_its_handle_once_and_finishes_later` (:4373) | e2e `e2e_eng03_a_release_on_a_mount_hands_back_parks_and_reads_back` (:2750) | the release replies an error or finishes at once |
| M66 | `filesystem.rs:5100` remove the `take_store_busy() => FlushStep::Busy` arm | none at unit level | `store_busy_tests::a_flusher_step_that_meets_a_busy_store_is_not_an_error_and_goes_again` (:473) | `assert_eq!((st.errors, stats.errors), (0, 0))`, `assert_eq!((st.busy, stats.busy), (1, 1))` |
| M67 | `chunk-store/src/lib.rs:131` `is_store_busy` returns `false` | `chunk_store::store_busy_tests::a_store_wait_timeout_sets_the_busy_mark_for_any_error_type` (`chunk-store/src/lib.rs:296`) | every test above | the busy source itself |
| M68 | `chunk-store/src/lib.rs:72` delete `mark_store_busy()` in `slot_busy` | none expected | expected to survive on the stream path because `note_store_busy(&e)` at `filesystem.rs:3609` marks again | if it survives, document it as an equivalent mutant with that reason (71-05 did this for M2); if some path goes red, good |
| M69 | `filesystem.rs:3609` remove `note_store_busy(&e)` in `stream_step_in` | as M68 | as M68 | equivalent for slot waits (source marks), not for a typed `MetaError::Busy` path |

`manifest_err` (`filesystem.rs:456`) and `meta_read_err` (`:473`) already have mutation records from Phases 71 and 72 (`X-busyread`, `rename-busy-extra`, M54); do not repeat them.

Minimal new test only if a mutant of M62-M67 survives: a unit test in `crates/slicefs/src/handlers.rs` (next to `retry_busy_on_a_commit_shaped_result`, manual clock) that runs `handle_write_retrying` with an attempt that marks busy and returns `WriteResult::Error(EIO)` twice then `Ok`, and asserts `Ok` with `fs.store_busy_retries() == 2`; and an integration test in `crates/slicefs-cli/tests/store_busy_tests.rs` using `rig()`, `slow_disk` and `request_write` (the pattern of `a_write_waits_for_a_busy_store_and_succeeds`). `a_store_that_stays_busy_ends_the_write_with_eio_at_the_limit` (:400) is the control: it asserts EIO only after `took >= limit` and `busy_limit` +1, so a fix that never gives EIO also turns red.

## Criterion 4: the wait list (draft for `73-WAITS.md`)

Every row was read in the code this session. The executor re-checks each line number (they move) and the covering test name (`grep -rn "fn <name>"`). Ends: `Stall` = `mount.stall_limit` / `Tuning::slot_stall` (both default 60 s) with no progress; "event" = ends when a holder releases, and the holder is bounded by another row.

| # | Wait | File : function | Ends by | Error at the end | Covering tests |
|---|---|---|---|---|---|
| W1 | The reader waits for space in the request queue | `crates/slicefs/src/pool.rs:488` `Pool::submit` (`wait_timeout` at :515) | space, or `SUBMIT_WAIT` (200 s) with no pool progress (`Watch::check_now`) | none to the caller; `std::process::abort()` (:509) | `pool::tests::watch_no_progress_for_the_limit_aborts` (:674) + loom models |
| W2 | Writer over the dirty budget | `filesystem.rs:2817` `throttle_wait` | budget free, flusher stop, no room, or `THROTTLE_WAIT` 200 ms (`filesystem.rs:190`) | none: the writer "pays" (stores its own part). Fixed time, no EIO, no Busy | S7 keys `throttled`, `throttle_timeouts`; loom `loom_throttle_*` (:10295, :10331); plan greps `test_set_throttle_wait` users |
| W3 | Commit gate, shared (every request) | `filesystem.rs:2719` `gate_shared_bounded` -> `hold_shared_until` + `GateWake::wait` (:3019) | gate free, or `Patience`: deadline / `stall_limit` with no progress / stop | `EIO`, counts `gate_deadline` (stop counts nothing) | `patient_wait_tests::w02_the_gate_wait_waits_while_the_store_makes_progress_and_ends_60_s_after_the_last`, `i02_the_gate_wait_waits_while_real_uploads_end`, `s04_a_stop_ends_a_gate_wait_at_once`, `sc5_*`, `g839_*` |
| W4 | Step wait (another request's step on the same file) | `filesystem.rs:862` `CellGuard::wait_step` (callers :2546 :3817 :4505 :4554 :5946) | step ends, or `Patience` on the key (store count, step token) | `EIO`, counts `step_wait` / `request_deadline` | `w01_a_step_waiter_gets_no_eio_while_the_holder_upload_takes_40_s`, `w01_*five_rounds*`, `filesystem::tests::wait_step_ends_at_the_stall_limit_and_counts_step_wait` (:7697) |
| W5 | Cell lock (waits for a holder) | `filesystem.rs:2406` `lock_cell` (plain mutex, gauge `cell_waiters`) | event: holder releases. Longest holder: a locked fallback step that does I/O with the cell locked (`stream_step_fallback`), bounded by W6 (`Stall`, or `StopEnds` at a stop) | none | `step_fallback_spike_a_a_locked_step_with_no_store_progress_ends_at_the_stall_limit` (:6824), `in06_a_stop_during_a_wait_behind_a_locked_step_ends_by_the_stall_limit` (:7398), `review72_a_stop_ends_the_slot_wait_of_a_locked_step_with_no_move_of_the_clock` (:7472) |
| W6 | Engine slot wait of a put (stream step, big-chunk cut, flusher, commit finish) | `crates/storage-engine/src/writer.rs:2517` `slot_turn`; callers `wait_slot_free` :1736, `wait_slot_event` :1753; front `chunk-store/src/file.rs:352,366` | slot free (upload end event), `Stall` on `Store::activity` for `slot_stall`, lost lease, closing, `StopEnds` scope; for a caller with a park also the hand-back (W12) | `Busy(slot_stall)` counts `slot_wait`; the caller maps it to EIO + mark | `upload_slots.rs`: `sc1_case1_a_put_gives_busy_at_exactly_the_stall_limit_with_no_progress`, `sc1_case1_a_put_waits_through_ten_rounds_of_store_progress`, `eng01_the_slot_wait_does_not_end_at_the_stop_flag`, `eng01_a_stop_ends_the_slot_wait_in_a_scope_of_the_stop_rule`, `gu01..gu08` |
| W7 | `Writer::flush` waits for slots and sealed packs | `writer.rs:2595` `flush_turn` | `Stall` from the first turn of the call; lost lease | `Busy(slot_stall)`, counts `slot_wait` | `upload_slots.rs`: `eng01_a_flush_waits_while_uploads_end_and_gives_busy_at_the_stall`, `flush_upload_wait_ends_with_busy_at_exactly_the_stall_limit_with_no_progress`, `flush_waits_through_ten_rounds_of_store_progress` |
| W8 | Request deadline | `request.rs` `Deadline::extend`, `Patience::check` | slides: `stall_limit` after the last progress | `EIO`, counts `request_deadline` | `request::tests::a_deadline_never_moves_back`, `patience_deadline_wins_a_tie_with_the_stall`, `w02_store_progress_before_the_first_wait_of_a_request_moves_its_deadline` |
| W9 | Blocking busy retry (S7 writes, blocking flush/fsync, commit retry, replay) | `handlers.rs:651` `retry_busy_with` | `Patience` stall, deadline, stop, shutdown; pauses `PAUSE_MIN` 50 ms .. `PAUSE_MAX` 1 s are pauses, not ends | last EIO / `MetaError::Busy`; counts `busy_limit` or `request_deadline` | `w03_the_blocking_busy_retry_waits_through_five_rounds_of_store_progress`, `handlers::tests::retry_busy_gives_up_at_exactly_the_stall_limit`, `store_busy_tests::a_commit_on_a_busy_store_waits_in_retry_busy_while_uploads_end` (:1042) |
| W10 | Parked request (retry thread) | `retry.rs:736` `retry_loop`, `Req::attempt` :896, `Item::check` | per item `Patience`; a stop gives one last attempt | `EIO` from `give_up` (:912), counts `busy_limit` / `request_deadline` | `retry::tests::a_parked_item_gives_up_at_exactly_its_stall_limit`, `w02_a_parked_write_waits_through_five_rounds_of_store_progress`, `s04_a_stop_ends_a_parked_item_at_once` |
| W11 | Space in the park queue (8 MiB) | `retry.rs:351` `admit` (wait :393) | `Patience`: stall / deadline / stop | `EIO`, counts `parked_queue_space` | `w02_a_write_that_waits_for_park_space_waits_through_five_rounds`, `i02_a_write_that_waits_for_park_space_waits_while_real_uploads_end`, `s04_a_stop_ends_a_wait_for_park_space_at_once` |
| W12 | Hand-back of the first and of each parked attempt | `retry.rs:255` `SLOT_YIELD` = 10 s; entered at :900, :994, `fuse_callbacks.rs:214`, `commit_timer.rs:241` | **fixed time** 10 s inside `slot_turn` (`writer.rs` "A caller with a park gets the busy result at the end of its hand-back") | internal `Busy(hand-back)`, counts `slot_wait`; the park retries. Not an errno to the application | `eng03_a_put_in_a_hand_back_scope_gives_busy_at_exactly_the_hand_back`, `gu03_a_hand_back_is_no_give_up`, `retry::tests::the_first_attempt_and_each_parked_attempt_run_in_the_hand_back_of_the_park`, `e2e_eng03_*` |
| W13 | Release on a busy store | `fuse_callbacks.rs:212` `release_attempt`, `ReleaseItem` (`endless()`) | the file is stored, a stop, or park close; never the stall limit (each stall period counts `busy_limit` once and prints one line) | none: the reply is `Ok` at once | `rel01_a_release_on_a_busy_store_frees_its_handle_once_and_finishes_later`, `an_endless_item_survives_the_stall_and_counts_busy_limit_once_per_period` (`retry.rs:1871`) |
| W14 | fsync durability step | `fuse_callbacks.rs` `file_fence` -> `pool::uninterruptible`, `flush_wal` | the kernel sync; counts as pool progress while in flight (`pool.rs:40-43`) | `EIO` on a log error | `store_busy_tests::a_busy_destroy_syncs_the_write_log_before_the_finalize_waits` (:1994) and the fsync tests of `patient_wait_tests` |
| W15 | Flusher | `flusher.rs:107` `flusher_loop` (pass interval wait `wait_for` :158); `filesystem.rs:5083` `flush_step`; back-off `note_failed` | the interval / kick / stop (a pace); a busy step is `FlushStep::Busy`, no error; the put inside waits as W6 | none (`flusher_errors` only for a non-busy error) | `store_busy_tests::a_flusher_step_that_meets_a_busy_store_is_not_an_error_and_goes_again` |
| W16 | Commit (timer, `root commit`) | `commit_timer.rs:191` `commit` (pre-gate sync, exclusive gate, cut with hand-back when retrying, finish) and `commit_retrying` | `Stall` in each store wait; the timer has no retry, `root commit` retries on W9 | `MetaError::Busy`, exit code 75 | `rel03_*`, `wr01_*`, `store_busy_tests::a_commit_whose_store_sync_meets_a_stalled_store_gives_meta_error_busy` (:728) |
| W17 | Replay at mount start | `oplog.rs:531`, `:603`; `mount.rs` REL-02 retry on W9 | `Stall` | replay fails, mount exits 75 | `store_busy_tests::a_busy_record_with_no_progress_fails_the_replay_at_the_stall_limit` (:1663), `mount.rs` tests from :5698 |
| W18 | Unmount drain and final commit | `retry.rs:497` `close_and_drain`, `pool.rs:573` `drain_and_join`; final commit `retry_busy_with` with `heed_stop: false` | drain: `DRAIN_WAIT` 200 s with no progress (abort); final commit: `Stall` | exit 75, write log stays | `rel03_the_final_commit_retries_after_the_stop_flag_while_the_store_makes_progress`, `rel03_the_final_commit_with_no_progress_gives_up_at_the_stall_and_keeps_the_write_log` |
| W19 | Write-behind of the write log (`BEHIND_WAIT`) | **none**: `grep -rn "BEHIND_WAIT\|WRITE_WAIT\|BEHIND_CAP" crates docs scripts` finds only the comment `metadata/src/wal/mod.rs:271`. `log_write_out` -> `wal.write_out` is a write into the branch journal with no sync and no wait (`store.rs:705-711`); `wal::wait_for` is `#[cfg(test)]` | n/a | n/a | n/a. `limits.md:297-299` already says "The journal of the write log has no write-behind." |
| W20 | Backend call bounds (real errors, not busy) | `storage-s3/src/lib.rs:61` `CALL_LIMIT` = 120 s per S3 call; `storage-engine/src/store.rs:651` `TRIES` = 4 with `clock.sleep(20 ms * tried)` (:741); `writer.rs:3800` `write_pack` 4 tries with 20 ms sleeps | a fixed time or count of one call / a count of tries, on a transient or unclear answer | a real store error, so EIO; not "busy" | `storage-s3/src/answer.rs` tests; store.rs `again` is documented: "The limit does not apply to one backend call: a write that never returns is not bounded by it" (`store.rs` doc of `slot_stall`) |
| W21 | Step tries with `write.step_fallback = off` | `step_policy.rs:20` `STEP_TRIES` = 16 | a count of dropped steps, not time | `EIO`, counts `step_tries` | `policy_off_in_order_drop_16_gives_eio` (`crates/slicefs-cli/tests/step_fallback.rs:264`), M3 of 72 |
| W22 | Lease renewal and task workers | `build.rs:603`, `tasks.rs:200` (idle worker leaves after 60 s) | timers of the engine, not a write wait | none | not write path |

`scripts/time-inventory.sh` (run with no argument this session, exit 0, `total prod=55 ... unclassified=0 fixed-wait=0 busy-wait=0`) is a partial cross-check only: it sees the timed waits of `slicefs/src`, `storage-engine/src` and `chunk-store/src/sync.rs`, classes them by clock use, and by its own header misses a sleep through a `Clock` value, an untimed wait, and `wait_for` in other crates. Its 15 `clock` prod hits map to: `sync.rs:782,829` (the `SyncWait` of W3, W4, W9 pauses), `filesystem.rs:2851` (W2), `:3036` (W3), `flusher.rs:158` (W15), `pool.rs:515,563` (W1, W18), `retry.rs:393,510,832` (W11, W18, W10), `stop.rs:169` (timers), `build.rs:603`, `tasks.rs:200` (W22), `writer.rs:2564,2616` (W6, W7). The extra prod sleeps it cannot see are `store.rs:741` and `writer.rs:3840` (W20). Its `other-process` hits (`unmount.rs`, `ctl.rs`, `header.rs`) are flock retries and process waits, not write-path waits.

### The two rulings the owner must see (D-14: report, do not fix)

SC4 says "No wait ... ends in EIO or `Busy` by a fixed time while the store makes progress".

1. **W12 `SLOT_YIELD` (10 s).** It is a fixed time, it counts `slot_wait`, and the engine gives `Error::Busy` while uploads still end. It is an owner decision ("owner decision 2026-12-23, mount only", `retry.rs:250-254`) and it gives the application no errno: the park retries. Record it in `73-WAITS.md` as a named exception with that citation, not as a defect. Under a literal reading it is a finding.
2. **W2 `THROTTLE_WAIT` (200 ms).** A fixed time that ends with "the writer pays", not an error. Same treatment.

Not fixed-time in the sense of SC4: W1 and W18 abort only after 200 s with no progress; W20 and W21 are count or per-call bounds of real errors. The S3 `CALL_LIMIT` of 120 s gives a link floor of about 32 MiB / 120 s = 280 KiB/s for one call, looser than the stall floor, so the stall floor governs.

## DOC-02 facts

### Values, each read in its source

- `mount.stall_limit` default and range: `crates/slicefs/src/config.rs:315` `pub const STALL_LIMIT_DEFAULT: Duration = Duration::from_secs(60);` `:321` `pub const STALL_LIMIT_MAX: u64 = (crate::pool::SUBMIT_WAIT.as_secs() - 1) / 3;` With `pool.rs:61` `pub const SUBMIT_WAIT: Duration = Duration::from_secs(200);` the maximum is 66. `docs/user/config.md:101` says "The range is 1 to 66. The default is 60." Key, variable, flag: `config.md:84` `mount.stall_limit | SLICEFS_MOUNT_STALL_LIMIT | --stall-limit | 60`.
- `SUBMIT_WAIT`, `DRAIN_WAIT`: both `Duration::from_secs(200)` (`pool.rs:61`, `:66`). `QUEUE_BYTES: usize = 8 << 20` (`pool.rs:75`).
- Pack size: `storage-engine/src/store.rs:420` `pack_bytes: 32 << 20,`; profile with larger chunks: `Tuning::for_chunk_max` gives `pack_bytes` = max(32 MiB, 4 x max chunk), at most `MAX_PACK_BYTES` 64 MiB (`store.rs:500-519`). `seals_in_flight: 2` (`store.rs:432`): two upload slots.
- Slow-link floor: 32 MiB / 60 s = 33,554,432 / 60 = 559,240 bytes/s = 546 KiB/s (about 0.53 MiB/s). `limits.md:319` says "about 550 KiB/s" and is right. For a 64 MiB pack: 1.07 MiB/s. The stall counts the return of a pack write and each upload end as progress (`Store::activity`, #851 gap, `writer.rs` doc of `slot_turn`); one whole pack is the unit because part-level progress is FUT-01.
- Hand-back: `retry.rs:255` `pub const SLOT_YIELD: Duration = Duration::from_secs(10);` Throttle: `filesystem.rs:190` `const THROTTLE_WAIT: Duration = Duration::from_millis(200);`
- Upper bound of one job: `pool.rs:44-55` doc: write/flush/fsync job `stall_limit` + 10 s + 0.2 s = 70.2 s; a job with no park: up to 120.2 s.

### The errno table (from the reply code, not from the D-10 examples)

| Errno | When | Source |
|---|---|---|
| `EIO` | a wait ended at `stall_limit` with no progress (step, gate, park space, busy retry, slot wait of a job with no park); a real store error of a put or of a manifest read (every `io::Error` of a step is flattened: `stream_step_in` returns `Err(libc::EIO)`, `meta_error_to_errno` maps `Io`, `Corrupted`, `Busy` to `EIO`); a failed store (`refuses_changes`: `else if self.content().is_failed() { Some(libc::EIO) }`); a stop during a wait; the end of a park at unmount; `flush` and `fsync` always answer `Errno::EIO` for any error (`fuse_callbacks.rs` `flush_request`, `fsync_request`) | `filesystem.rs:3609-3611, 3191-3212, 2353-2361`; `fuse_callbacks.rs:351-368, 397-431` |
| `EROFS` | the mount is read-only (`refuses_changes`: `if self.read_only { Some(libc::EROFS) }`) | `filesystem.rs:2353-2355` |
| `EBADF` | the handle is not open for writing, or its cell was retired | `filesystem.rs:4450-4461` |
| `EFBIG` | offset + length above `MAX_FILE_SIZE = 1 << 40` (1 TiB) | `filesystem.rs:48`, `:4456` |
| `ENOTCONN` / `ECONNABORTED` | made by the kernel, not by SliceFS, after the daemon ends or the connection is aborted: new requests get `-ENOTCONN`, requests in flight `-ECONNABORTED` | `[CITED: github.com/torvalds/linux fs/fuse/dev.c, read through a page summary]`; the crash checker of this repo accepts both: `crates/slicefs-cli/examples/crash_load/check.rs:14-15,230-231` and `docs/design/write-log.md:581-582` "An `E` record is correct after a crash only with ENOTCONN or ECONNABORTED (the mount went away)." `limits.md:312` says only `ENOTCONN`: add `ECONNABORTED` for a request that was in flight |
| `ENOSPC` | **never returned.** No production code returns `libc::ENOSPC`; the one hit is a unit test (`filesystem.rs:360`). A full disk is mapped to `io::ErrorKind::StorageFull` (`chunk-store/src/engine.rs:225`) and then to `EIO` by the step. D-10 lists ENOSPC: do not put it in the table, say "a full disk gives EIO" `[VERIFIED by grep of raw_os_error and ENOSPC over slicefs, slicefs-cli, chunk-store, metadata, storage-engine, storage, slicefs-traits]` | |
| `EAGAIN`, `EBUSY`, `EWOULDBLOCK`, `ETIMEDOUT`, `EINTR` | **never returned** by any of those crates. The one `EAGAIN` hit is the errno-save test of the signal handler (`signals.rs:299-304`). So "no errno means busy" is true `[VERIFIED by grep over slicefs, slicefs-cli, chunk-store, metadata, storage-engine, storage, storage-s3, slicefs-traits]` | |

The write path can also return the namespace errnos for other requests (`ENOENT`, `EEXIST`, `EISDIR`, `EINVAL` for a non-UTF-8 name and so on); the new section should limit itself to write, flush, fsync, release and commit.

### The ways out of a stuck store (facts for the last bullet)

1. Wait. Each wait ends by itself at most `stall_limit` after the last progress; a job with no park can take up to about 120 s (`pool.rs:44-55`).
2. The first stop signal (`SIGTERM`, `SIGINT`, `SIGHUP`): `signals.rs:1-15` "A second signal ends the process at once, also while `on_stop` still runs." After it, waits on `Patience` end at once; the engine slot wait does not read the stop flag, except in a locked step (`config.md:109`: "The stop signal does not end the wait for a free upload slot. There is one exception."). `mount.unmount_limit` default 5 s (`store_host.rs:639` `UNMOUNT_LIMIT: Duration = Duration::from_secs(5)`).
3. A second signal: the process ends at once; no final commit; the next mount replays the write log.
4. `slicefs unmount <mountpoint>`: soft, then force (`docs/user/README.md:184-188`: "on Linux `fusermount3 -uz`, `fusermount -uz`, then `umount -l`").
5. Linux `umount -f`: the kernel FUSE document lists "Use forced umount" as an abort method "only if filesystem is still attached (it hasn't been lazy unmounted)" `[CITED: docs.kernel.org/filesystems/fuse/fuse.html]`.
6. The fusectl abort: "Writing to it will abort the filesystem connection. All waiting requests are aborted, and an error is returned for both aborted and new requests." `[CITED: docs.kernel.org/filesystems/fuse/fuse.html]`. The directory name is `fc->dev` as an unsigned number `[CITED: torvalds/linux fs/fuse/control.c, `sprintf(name, "%u", fc->dev)`]`. In this repo the number is found with `stat -c %d <mountpoint>` `[VERIFIED: scripts/docker-linux-test/s4-waiting.sh:105-107]`. `fusectl` may need `mount -t fusectl none /sys/fs/fuse/connections` (same script, :94) and root.
7. The pool watchdog: `pool.rs:505-509` prints "[pool] the request queue stayed full for {} s with no progress: abort; the write log replays at the next mount" and calls `std::process::abort()` after `SUBMIT_WAIT` (200 s) with no progress. A daemon that ends (abort, panic of a request thread `pool.rs:280-291`) leaves the mount answering `ENOTCONN` until it is unmounted (`umount -l` on Linux, `limits.md:211`).

### `limits.md`: what is right, what is missing

Read in full (369 lines). The text of "Known issues" #170 (`:279-312`) and #734 (`:313-324`) already matches the code after Phases 69-71: busy means "no pack upload ends for `mount.stall_limit` (default 60 s)"; the first try "can wait up to 10 s" (`SLOT_YIELD`); "The parked data is limited to 8 MiB" (`QUEUE_BYTES`); the stop rule; release never fails; replay and commit wait; exit 75; the floor "about 550 KiB/s". **The sentence "a write retries up to 60 s and then gives EIO" is not in the file any more** (it survives only in the stale debug record `.planning/debug/170-eio-under-load.md:43`). Nothing in "Memory (mount options)" is wrong (`--dirty-budget` 64M, `--dirty-limit` 32M match `filesystem.rs:170,150`); it does not mention the 200 ms throttle.

Missing, so the new section must add: a plain definition of a wait and of "progress"; the errno table above; the sentence "no EAGAIN or EBUSY"; the ways out; `ECONNABORTED`; and that a full disk gives `EIO`, not `ENOSPC`. Suggested shape: one `### Waits under load` section inside "## Limits" (so the anchor is `#waits-under-load`), and shrink the two Known-issues bullets to a short statement plus a link, so that no fact lives twice. Keep `#734`'s floor sentence in the new section.

Anchors that exist (`scripts/docs-check.py:120-135` slug: lowercase, backticks removed, non-word characters removed, spaces to `-`): `config.md#the-keys` (config.md has only `## The keys`, `## The order of precedence`, `## The file`, `## The environment variables`, `## Settings that are not keys`, `## Errors`); `README.md#look-at-a-store-slicefs-stats` and `README.md#unmount-slicefs-unmount` (`docs/user/README.md:176,199`; the busy rows `Live mount counters`, `Steps dropped`, `Step fallbacks` are described there at :228-234). **`commands.md` has no busy rows**: its `slicefs stats` block is generated `--help` text and is compared with the binary by `docs-check commands`. D-11's "commands.md for busy rows" must use `README.md#look-at-a-store-slicefs-stats`. Do not link to a key anchor in `config.md`: there is none.

Docs checks in CI `[VERIFIED: .github/workflows/ci.yml:170-179]`: `cargo build -q -p slicefs-cli`; `python3 -I scripts/docs-check.py selftest`; `pages docs/user/*.md README.md`; `index`; `facts docs/user/troubleshooting.facts docs/user/troubleshooting.md`; the same for `reporting-bugs`; `commands target/debug/slicefs`. Baseline this session (no code built): `selftest`, `pages docs/user/*.md README.md`, `index` all print ok. `pages` also checks flags (`FLAGS_OTHER` allows `--device`, `--cap-add`, `--rm`, but not `--device-write-bps`): keep docker flags out of `docs/user`. `make-notes.sh --self-test` (108 cases) was part of 72-10's docs gate.

## DOC-01 method

### What `run.sh harness` does today

`scripts/docker-linux-test/run.sh:131-145`: one `docker run --rm -v "$REPO":/src:ro -v <target vol>:/target -v <cargo vol>:/usr/local/cargo/registry -e CARGO_TARGET_DIR=/target ... slicefs-fusetest bash -c 'rustc -V; cargo test -q --release -p slicefs-cli --features "extended-tests..." --test stress_harness -- --exact --nocapture "$@"'`. No mount, no FUSE device. The S7 store is `tempfile::TempDir::new()` (`stress_harness.rs:2222`), so it is under `std::env::temp_dir()`; "On Unix, returns the value of the `TMPDIR` environment variable if it is set, otherwise ... `/tmp`" `[CITED: doc.rust-lang.org/std/env/fn.temp_dir.html]`. With no variable it is `/tmp` on the container's overlay (the store and its journal `store.join("local")`, `common/mod.rs:140`, are both inside it). The `-e` list passes `S7_*` variables from the host.

### Proposed opt-in variables (names are discretion; defaults off; byte-identical when unset)

Use the bash-array pattern that `run.sh:35-37` already has for `CACHE` (`${CACHE[@]+"${CACHE[@]}"}`, safe under `set -u`):

```bash
# in the harness case, before docker run
THROTTLE=()
if [ -n "${HARNESS_WRITE_BPS:-}" ]; then
  [[ "$HARNESS_WRITE_BPS" =~ ^[0-9]+[kKmMgG]?[bB]?$ ]] || { echo "run.sh: HARNESS_WRITE_BPS '$HARNESS_WRITE_BPS' is not a size" >&2; exit 2; }
  [[ "${HARNESS_THROTTLE_DEV:-}" =~ ^/dev/[A-Za-z0-9]+$ ]] || { echo "run.sh: HARNESS_WRITE_BPS needs HARNESS_THROTTLE_DEV=/dev/<disk>" >&2; exit 2; }
  THROTTLE=(--device-write-bps "$HARNESS_THROTTLE_DEV:$HARNESS_WRITE_BPS")
fi
TMPVOL=()
[ -z "${HARNESS_TMPDIR_VOL:-}" ] || TMPVOL=(-v "$HARNESS_TMPDIR_VOL":/s7tmp -e TMPDIR=/s7tmp)
docker run --rm ${THROTTLE[@]+"${THROTTLE[@]}"} ${TMPVOL[@]+"${TMPVOL[@]}"} -v "$REPO":/src:ro ...   # rest unchanged
```

With both unset the two arrays are empty and the command line is the one of today. Document the three names in the usage header next to `S7_*` (line 29), and delete `S7_STORE_WAIT_MS` there. Quote and validate as above (a value from the environment reaches `docker run`; no `eval`).

### Finding the device and proving the limit (plan step 1, `[ASSUMED]` for today's host)

The #170 record used `/dev/vdb` on OrbStack and measured 38.7 MB/s with `dd conv=fsync` at a 40 MB limit (`.planning/debug/170-eio-under-load.md`, E2) `[CITED]`. The device can differ, so the probe is the check. Use the image `slicefs-fusetest` (`run.sh` builds it; it has `dd`) so nothing is pulled:

```bash
docker run --rm -v s7-probe-vol:/v slicefs-fusetest sh -c 'grep " /v " /proc/self/mountinfo'      # the source device of the volume
docker run --rm --device-write-bps /dev/vdb:40mb -v s7-probe-vol:/v slicefs-fusetest \
  dd if=/dev/zero of=/v/probe bs=1M count=200 conv=fsync                                          # expect about 38-40 MB/s
docker run --rm -v s7-probe-vol:/v slicefs-fusetest dd if=/dev/zero of=/v/probe bs=1M count=200 conv=fsync  # the unthrottled control
docker volume rm s7-probe-vol
```

Record both rates in `runs/`. The cgroup limit is per container and per block device; it applies to the writes of that container to that device, on the overlay and on a volume alike. Overlayfs makes `sync_file_range` a no-op (E-record), which no longer matters now that the write-behind is gone, but the named volume also keeps the store off the container layer.

### Exact commands

Warm-up and the fast run (D-01, one lock hold; the touch is the E-record method and the reason a shared target volume is safe: `run.sh:41-44` warns that trees must not share a target volume because cargo compares paths and dates, and all trees are `/src`):

```bash
export SLICEFS_TARGET_VOL=slicefs-target-4026934643 STRESS_SEED=1795492903707110156
find crates -type f -exec touch {} +                                   # then record HEAD and git status --short (empty)
S7_THREADS=1 S7_FILE_MIB=64 S7_FLUSHER=1 timeout 590 scripts/docker-linux-test/run.sh harness s7_budget_baseline    # warm-up, builds
S7_THREADS=4 S7_FILE_MIB=2048 S7_FLUSHER=1 timeout 1800 scripts/docker-linux-test/run.sh harness s7_budget_baseline > runs/s7-doc01.log 2>&1   # background, bounded wait
```

Throttled run (D-03/D-04): warm-up unthrottled, **no touch**, then

```bash
HARNESS_WRITE_BPS=40mb HARNESS_THROTTLE_DEV=/dev/vdb HARNESS_TMPDIR_VOL=s7-slow-vol \
S7_THREADS=4 S7_FILE_MIB=512 S7_FLUSHER=1 timeout 1800 scripts/docker-linux-test/run.sh harness s7_budget_baseline > runs/s7-doc01-slow.log 2>&1
```

Expected duration: about 2.5 GiB of random data through packs and the same through the journal at 40 MB/s is about 130-160 s of disk time (E2 took 156 s); allow 600 s with host load. Run it in the background with `timeout`, poll with a bounded loop (owner rule: every loop has a timeout). Remove `s7-slow-vol` at the end.

Lock: `/tmp/slicefs-linux-run.lock` is a shared file; 72-10 wrote HEAD, PID and the phase into it and removed it with a trap; waits of up to 4238 s happened in 72-09 (`72-09-linux.log` line 2). Host load was 45-108 then and is 335 now (`uptime` this session): budget for long waits and slow builds, and record the load averages at the start and end of each run.

### What the S7 line prints now

`stress_harness.rs:2993-2994` (read this session). Keys: `threads serialize flusher cap_checked file_mib write_mib store_wait_ms peak_rss_mib vmhwm_mib cap_mib within_cap slowest_write_ms rebase_steps max_dirty_mib rss_start_mib rss_after_writes_mib commit_every_s commits commit_hold_max_ms commit_total_max_ms commit_gate_wait_max_ms flusher_passes flusher_steps flusher_published flusher_drops flusher_skips flusher_errors flusher_busy throttled throttle_timeouts throttle_wait_max_ms write_busy_retries mmap_threshold heap_live_at_peak_rss_mib malloc_free_at_peak_rss_mib save_steps freed_bytes busy_slot_wait busy_step_wait busy_step_tries busy_request_deadline busy_gate_deadline busy_parked_queue_space busy_limit busy_steps_dropped busy_step_fallbacks`. **D-02 is already satisfied**: the Phase 72 counters are printed as `busy_steps_dropped` and `busy_step_fallbacks`. After D-12 the key `store_wait_ms=` is gone, which also proves that the new binary ran (a stale binary from another tree would still print it). `CAP_MIB = 320` (`:2811`). The per-commit lines `S7 commit n=.. gate_wait_ms=.. hold_ms=.. total_ms=..` and the `[commit-finish]` / `[commit-head]` / `[pack] sync` lines print because S7 turns `LOG_SYNCS` on (`:2787-2795`).

### Pass greps (fix D-01's list)

S7 writes through `handle_write_retrying` (`stress_harness.rs:2892`), i.e. the blocking `retry_busy`, and fsync through `busy_retrying`, not through `retry_or_park`. The give-up line of that loop is `"... the chunk store stayed busy for {:.1} s ({tries} new tries); it gives up ({why:?}) with the last error"` (`handlers.rs`), not "it fails with EIO" (that text is the park's, `retry.rs:912`). So D-01's "no `fails with EIO`" alone would miss a give-up of S7. Use:

```bash
! grep -nE 'MISMATCH|it gives up \(|it fails with EIO|content store error:|\[FLUSH\] step of ino=[0-9]+ failed|errno 5' LOG
grep -E '^S7 .*flusher_errors=0( |$)' LOG ; grep -E 'test result: ok\. 1 passed' LOG ; # exit status 0 of run.sh
```

`flusher_busy=0` is a pass condition of the fast run (D-01). For the throttled run D-06 lists only "no EIO, no flusher error, no mismatch, exit 0", and the flusher counts a busy step as `FlushStep::Busy` (`flusher.rs:309-311`: "met a busy chunk store ... the file keeps its dirty data"), which is not an error. So `flusher_busy > 0` and lines "the chunk store is busy ... it waits and tries again" are expected on a slow disk. Say so in the plan, so the executor does not call it a failure.

### What S7 does not exercise (the #170 comment must not claim more)

From the EVID-02 record (`.planning/debug/170-eio-under-load.md:166`): S7 has no request scope, no retry park, and takes the commit gate with no bound, so `busy_request_deadline`, `busy_gate_deadline` and `busy_parked_queue_space` are 0 by construction. No FUSE mount is involved, so W1, W3, W10-W13 are not in the run. Their evidence is the virtual-time tests and the e2e tests of Phases 69-72. Write this sentence in the comment.

### The risk of the throttled run: the journal burst

The #170 root cause was an unbounded kernel backlog of write-log bytes that one write-back burst drains (E2: Dirty 1008 MiB, then 26 s at 40 MiB/s). The fix (write-behind of the segment) is gone with the segment writer (W19): the write log is now the branch journal (`crates/metadata/src/wal/journal.rs`, `storage-engine/src/branch_log.rs`), `limits.md:297-299` says it "has no write-behind", and S7's store and journal share one TempDir, so both sit on the throttled device. Per-op records carry the write bytes. A burst of about 1 GiB at 40 MB/s is 26 s, under the 60 s stall, and all waits are patient now, so no EIO is expected; a slower limit or a bigger dirty ceiling on the VM could push a pack upload end more than 60 s apart. Plan for it:

- Record the longest gap between upload ends, from the `[t=...][pack] sync of N bytes took M ms` lines (they print with `LOG_SYNCS`), the kernel `Dirty`/`Writeback` from `/proc/meminfo` if sampled, and `slowest_write_ms`, `commit_total_max_ms`, the commit split of 67-05's record.
- Pre-register the D-07 branch: an EIO or a flusher error in either run stops the phase before the #170 comment; the record lists the log, the counters and the source of the error (the seven counters name it). A stall longer than 60 s in a run that still ends 0 is a success for DOC-01 and a finding for the owner.

### Phase-71 hand-over items that S7 can answer

`71-CONTEXT.md:228`: "If S7 (Phase 73) shows slot waits under the gate, a pre-flush pass under the shared gate is the research mitigation." The record should therefore report `busy_slot_wait`, `commit_hold_max_ms` and `commit_gate_wait_max_ms` for the timer commit (which has no hand-back, `commit_timer.rs` `hand_back: None`, so its cut waits by the stall rule under the exclusive gate). Two items are asked of the owner by Phases 70-71 and are not decided here: a `slot_yields` key in `slicefs stats` (`70-CONTEXT.md:209`), and `WINDOW` as a process global (`70-CONTEXT.md:210`). See Open Questions.

## COND-01: the decision inputs

- EVID-02 line (`.planning/debug/170-eio-under-load.md:151`): `peak_rss_mib=247 vmhwm_mib=247 cap_mib=320 within_cap=true max_dirty_mib=65 throttled=535 throttle_timeouts=455 throttle_wait_max_ms=367`.
- Budget: `filesystem.rs:170` `pub const DIRTY_BUDGET: usize = 64 << 20;` per-file limit `:150` `pub const DIRTY_LIMIT: usize = 32 << 20;` hard cap of one file `hard_cap_of` (`:963`): `limit.saturating_add(limit / crate::overlay::GROW_DIV).saturating_add(2 * REBASE_STEP)` with `overlay.rs:25` `pub const GROW_DIV: usize = 8;` and `filesystem.rs:155` `pub const REBASE_STEP: usize = 1 << 20;` = 32 + 4 + 2 = 38 MiB per file; four files at most 152 MiB. So `max_dirty_mib` can legitimately go above 64 on a slow disk (up to 152), and the comparison in D-09 ("near the budget") needs that ceiling written next to it: a value between 65 and 152 does not by itself show a failure of the hard cap.
- `throttle_timeouts=455` of `throttled=535` in the fast run means 85 % of throttled writes ended at the 200 ms limit and paid; record the same ratio for both new runs.
- S7 asserts `VmHWM <= CAP_MIB` when `cap_checked` (`:2780-2785` doc), so a run that passes is within the cap by construction; the numbers are still recorded.
- Write `73-COND-01.md` with a three-row table (EVID-02, DOC-01 fast, DOC-01 slow), the rule of D-09, and the decision sentence.

## Don't Hand-Roll

| Problem | Don't build | Use instead | Why |
|---|---|---|---|
| Throttle a disk | a FUSE slow layer, dm-delay, a loop device | `docker run --device-write-bps` (cgroup io.max) | The method of E2/E4; proven; D-03 |
| Check the docs | a new lint | `scripts/docs-check.py` (`pages`, `index`, `selftest`, `commands`) | CI runs it |
| Check the waits list against the code | a parser of Rust | a `for t in ...; do grep -rn "fn $t" crates; done` loop over the test names in `73-WAITS.md` | optional, cheap (Claude's discretion in CONTEXT) |
| Find the FUSE connection number | parse `/sys/fs/fuse/connections` | `stat -c %d <mountpoint>` (`s4-waiting.sh:105`) | in-repo method |
| Locked Linux runs | a new lock | `/tmp/slicefs-linux-run.lock` | shared with other trees |
| Mutation runner | a framework | the log format of Phase 70-72 (below) | reviewers read it |

### Mutation log format (from 72-10, 71-xx, 70-02)

`## Mn: <the edit> -> <test> (-p <crate>)`, then the command `$ cargo test -p <crate> --lib <test>` or `--test <file>`, the `FAILED` line and the assert text, `rc=101 secs=N`, and `RESULT Mn: red`. An equivalent mutant is `RESULT Mn (literal): survived` followed by the reason and a second, stronger mutation (71-05 M2). Phase 70 logs also print the `git diff` of the break and "tree under crates/ clean after restore: True". Use one cargo per target under `timeout 590`.

## Runtime State Inventory

The rename of a test constant and the removal of an environment variable trigger this section.

| Category | Items found | Action |
|---|---|---|
| Stored data | None. No store, index or database keyed by `STORE_WAIT` or `store_wait_ms` (the key only exists in a printed line). | none |
| Live service config | None. GitHub issue #170 gets a new comment; nothing is renamed there. | none |
| OS-registered state | None (no task, unit or launchd entry names these). | none |
| Secrets and env vars | `S7_STORE_WAIT_MS` is read by `stress_harness.rs` and passed by `run.sh:142`; no CI file sets it (`grep .github` empty). New: `HARNESS_WRITE_BPS`, `HARNESS_THROTTLE_DEV`, `HARNESS_TMPDIR_VOL` (discretionary names), unset by default. | code edit only |
| Build artifacts | The Docker target volume `slicefs-target-4026934643` holds a stale `stress_harness` binary of Phase 72's tree (and it is shared across trees, all mounted at `/src`). The touch of `crates/` forces a rebuild; the absence of `store_wait_ms=` in the S7 line shows the new binary ran. New Docker volumes `s7-slow-vol` and the probe volume must be removed after the run. | touch, then verify by the S7 line; `docker volume rm` |

## Common Pitfalls

### Pitfall 1: a rebuild under the limit (E8)
**What goes wrong:** cargo sees a stale binary and compiles inside the throttled container; the build output is written back at 40 MB/s and spoils every number (`.planning/debug/170-eio-under-load.md`, E8: Dirty+Writeback 2165 MiB).
**Why:** `cargo test -q` prints no "Compiling" line, so a rebuild is invisible; all trees mount at `/src`, so mtimes decide.
**How to avoid:** touch once, run the unthrottled warm-up, then no touch and no edit; log the time from `docker run` start to the first `running 1 test` line (a build takes minutes; a fresh run takes seconds); optionally pass `--no-run` in the warm-up and compare the binary's mtime before and after the throttled run.
**Warning signs:** `Dirty` far above the E4 level, the first S7 line minutes after the start.

### Pitfall 2: the phase "final head" moves
**What goes wrong:** a clippy or docs fix after the runs changes `crates/` and the runs no longer test the merged code.
**How to avoid:** run the cheap gates first (clippy, inventories, fault ledger, docs) on head H, then the Docker runs; afterwards only `.planning` commits, shown with `git diff --quiet H HEAD -- crates scripts docs Cargo.lock`.

### Pitfall 3: calling a busy flusher step a failure
`flusher_busy > 0` is normal on a slow disk. The pass rule for the slow run is `flusher_errors=0` (D-06).

### Pitfall 4: claiming more than S7 shows
S7 is in-process: no FUSE, no park, no request deadline, unbounded gate. The #170 comment says what the two runs cover and what the virtual-time suites cover (W1, W3, W10-W13).

### Pitfall 5: a fast quiet run proves little
The EVID-02 run had no EIO before the fixes either (`.planning/debug/170-eio-under-load.md:170`). Only the throttled run can show that the fixes matter; CONTEXT's "Specific Ideas" says the same. Record both and state that the fast run is a regression check.

### Pitfall 6: mutation that is really equivalent
M68/M69 (drop a second mark) may survive because `slot_busy` already marks on the same thread. Write the reason down instead of adding a test for nothing.

### Pitfall 7: a docs link that `docs-check` rejects
`config.md` has no per-key anchors and `commands.md` has no busy rows. Use `config.md#the-keys` and `README.md#look-at-a-store-slicefs-stats`; keep `--device-write-bps` out of `docs/user/*.md`.

### Pitfall 8: home paths and names in logs
Logs from Docker print the worktree path and the home folder. Replace with `<worktree>` and `<home>` before commit (72-10 did). The #170 comment and every file keep out of license text, e-mail, the build-delivery product name and the names of work-side programs.

### Pitfall 9: the lock and the host load
The shared lock can hold you for more than an hour, and a run inside it at host load above 100 makes real-time assertions flaky (72-10's `the_gate_of_a_is_not_the_gate_of_b`). A test that fails once on the final head is a same-day flake report (owner rule), not a retry.

## Code Examples

### The mutation pattern (M63, `crates/slicefs/src/retry.rs:903`)

```rust
// before  [VERIFIED: retry.rs:903]
if r.is_eio() && take_store_busy() {
// mutation M63: busy becomes a final EIO
if r.is_eio() && false {
```

Run `cargo test -p slicefs --lib a_parked_flush_completes_once` and expect `FAILED` (the reply is `EmptyResult::Error(5)` where `matches!(.., EmptyResult::Ok)` is asserted). Then restore and confirm `git status --short` shows no change under `crates/`.

### The gates as 72-10 ran them (`72-10-gates.log`)

```bash
timeout 590 cargo check --workspace --all-targets
timeout 590 scripts/safety/clippy.sh                    # RUST_STABLE comes from safety.yml = 1.101.0; prints CLIPPY ... result=ok and UNSAFE files=.. result=ok
timeout 590 scripts/safety/model.sh                     # loom models (72-10 ran it; D-15 does not list it; run it, retry.rs has loom models)
timeout 590 scripts/time-inventory.sh --gate            # unclassified=0 fixed-wait=0 busy-wait=0
timeout 590 bash scripts/storage-inventory.sh --gate    # store-path=0 unclassified=0
timeout 590 scripts/fault-ledger.sh --strict            # LEDGER ok rows=22 ... pending=0
timeout 590 cargo build -q -p slicefs-cli
python3 -I scripts/docs-check.py commands target/debug/slicefs
python3 -I scripts/docs-check.py selftest
python3 -I scripts/docs-check.py pages docs/user/*.md README.md      # 72-10 listed the 13 pages of docs/user explicitly
python3 -I scripts/docs-check.py index
python3 -I scripts/docs-check.py facts docs/user/troubleshooting.facts docs/user/troubleshooting.md
python3 -I scripts/docs-check.py facts docs/user/reporting-bugs.facts docs/user/reporting-bugs.md
bash scripts/release/make-notes.sh --self-test          # 108 cases
git diff --quiet <base> -- Cargo.lock crates/*/Cargo.toml scripts/safety/coverage-floor.txt   # no package, floor unchanged
```

Linux (under the lock, after a touch of `crates/`, `SLICEFS_TARGET_VOL=slicefs-target-4026934643`): `scripts/docker-linux-test/run.sh all` (runs `cargo test -q --workspace`, the vendored `fuser` tests, then the FUSE smoke scripts; 72-10: exit 0, 224 test results ok), then `scripts/safety/coverage.sh`, which `exec`s `scripts/docker-linux-test/run.sh coverage` and must print `COVERAGE floor=95.00 result=ok` (floor file `scripts/safety/coverage-floor.txt`: `95.00`; 72-10 turn 2: `COVERAGE tests workspace=95.71`). Both run in Docker; coverage took about 13 minutes of test time plus the build. `rustup` toolchains present here: `1.101.0`, `1.100.x`, `stable`, several nightlies; the default is a nightly, so pass `cargo +1.101.0` for local builds.

## State of the Art

| Old approach | Current approach | When changed | Impact |
|---|---|---|---|
| Fixed 10 s `STORE_WAIT` on a put, then EIO | `Stall` on the store activity count (`slot_stall`, 60 s) | Phase 70 | A busy store makes a caller wait |
| Write retried up to 60 s, then EIO | wait while the store makes progress; EIO only at `stall_limit` with no progress | Phases 69, 71 | `limits.md` already says it |
| Write-behind of the write-log segment (`BEHIND_WAIT`, `BEHIND_CAP`) | the branch journal, no write-behind, no wait | the journal replaced the segment writer | the journal burst is the open risk of the slow-disk run |
| Step dropped 16 times then EIO | locked fallback step after `write.step_fallback` (3) drops | Phase 72 | `busy_steps_dropped`, `busy_step_fallbacks` in S7 |

**Deprecated:** the variable `S7_STORE_WAIT_MS` (read, printed, ignored).

## Assumptions Log

| # | Claim | Section | Risk if wrong |
|---|---|---|---|
| A1 | The OrbStack VM data disk is `/dev/vdb` today | DOC-01 method | the throttle does not bite; the `dd` probe catches it before the run |
| A2 | The "would turn red" predictions of M62-M67 | DOC-03 | a mutant survives; then add the unit and integration test named there |
| A3 | M68 and M69 are equivalent mutants (the second mark is redundant) | DOC-03 | a path that only the second mark covers is untested; a red result would be a gain |
| A4 | The throttled S7 run takes 130-600 s | DOC-01 method | use the 1800 s `timeout` and a bounded background wait |
| A5 | A 1 GiB journal burst at 40 MB/s stays under the 60 s stall | DOC-01 risk | a D-07 stop; the record and the owner report are the answer |
| A6 | `tempfile::TempDir::new()` uses `std::env::temp_dir()` (so `TMPDIR`) | DOC-01 method | the store stays on the overlay; the probe of `/proc/self/mountinfo` inside the run or the `Dirty` numbers show it |
| A7 | In-flight requests of an aborted FUSE connection get `ECONNABORTED`, new ones `ENOTCONN` | DOC-02 | the wording of the new section; the repo's own crash checker accepts both, so writing "ENOTCONN or ECONNABORTED" is safe either way |
| A8 | `umount -f` on a FUSE mount aborts the connection (stated as a method by the kernel FUSE document) | DOC-02 | the operator reads a wrong way out; the document text is cited |
| A9 | The S7 slowdown under the limit is disk-bound, not CPU-bound at host load 335 | DOC-01 | wall times are noisy; record load averages |

## Open Questions

1. **`SLOT_YIELD` and SC4's literal wording.** W12 ends a slot wait in `Busy` at a fixed 10 s while the store makes progress. It is an owner decision of 2026-12-23. Recommendation: list it in `73-WAITS.md` as a named exception with the citation, and say so in the report. The owner may want SC4 reworded.
2. **`slot_yields` in `slicefs stats` and `WINDOW` as a global.** Phase 70 and 71 left both "for Phase 73 if the owner wants" (`70-CONTEXT.md:209-210`, `71-CONTEXT.md:230`). Both are public-JSON or memory-model changes and outside D-01..D-16. Recommendation: list them in the report as not done.
3. **What if the slow run shows a stall above 60 s and ends 0?** DOC-01 is met; record it as a finding with the gap length from the `[pack]` lines, and leave the question of a journal write-behind to the owner (new work, not this phase).
4. **Does the owner want `73-WAITS.md` checked by a script?** Discretion says optional; the test-name loop under "Don't Hand-Roll" is the cheap form.

## Environment Availability

| Dependency | Required by | Available | Version | Fallback |
|---|---|---|---|---|
| Docker (OrbStack) | S7 runs, `run.sh all`, coverage | yes (binary found) | 29.8.2 | none; blocking if the daemon is down |
| Image `slicefs-fusetest` | harness, probe | built by `run.sh` (`docker build -q`) | n/a | none |
| `/dev/vdb` in the VM | throttle | not probed (no Docker run here) | n/a | probe `/proc/self/mountinfo`; else report to the owner |
| cargo `+1.101.0` | local gates | yes | 1.101.0 (also 1.100.x) | `RUST_STABLE` override |
| `target/` in the worktree | local tests | no (`ls target` fails): first build is cold | n/a | budget time; run one cargo per target under `timeout 590`; host load average is about 335 |
| `gh` | #170 comment | binary not probed | n/a | `gh auth status` first; else hand the text to the owner |
| python3 | docs-check | yes | stdlib only | none |
| `timeout` | every bounded command | used in every prior log | n/a | none |
| Shared lock `/tmp/slicefs-linux-run.lock` | Linux runs | free now (`ls` fails) | n/a | wait |

**Blocking if missing:** Docker daemon, the VM device for the throttle. **With fallback:** none.

## Validation Architecture

Nyquist validation is enabled (`.planning/config.json`: `workflow.nyquist_validation: true`).

### Test framework

| Property | Value |
|---|---|
| Framework | `cargo test` (nextest in the coverage run); loom models via `scripts/safety/model.sh`; shell/grep checks for logs and docs |
| Config | `.github/workflows/safety.yml` (toolchain pin), `scripts/safety/coverage-floor.txt` (95.00) |
| Quick run (unit + integration, virtual time) | `timeout 590 cargo +1.101.0 test -p slicefs --lib retry::tests` ; `timeout 590 cargo +1.101.0 test -p slicefs --lib handlers::tests` ; `timeout 590 cargo +1.101.0 test -p slicefs-cli --test store_busy_tests` ; `timeout 590 cargo +1.101.0 test -p slicefs-cli --test patient_waits` |
| e2e on a mount model | `timeout 590 cargo +1.101.0 test -p slicefs --lib patient_wait_tests::e2e_` |
| Full suite | Linux `scripts/docker-linux-test/run.sh all` and `scripts/safety/coverage.sh`; local per-target list of 72-10 |

### Phase requirements to test map

| Req | Behavior | Test type | Automated command | Exists? |
|---|---|---|---|---|
| DOC-03 (a) | no `STORE_WAIT` in `crates docs scripts` | grep | `! grep -rn "STORE_WAIT" crates docs scripts` | add in Wave 1 |
| DOC-03 (b) | `S7_STORE_WAIT_MS` and `store_wait_ms` gone | grep | `! grep -rnE "S7_STORE_WAIT_MS\|store_wait_ms" crates docs scripts .github` | Wave 1 |
| DOC-03 (c) | stale comments fixed | grep | `! grep -rnE "WRITE_WAIT\|a short .store_wait" crates` | Wave 1 |
| DOC-03 (d) | busy with progress never reaches a reply as EIO, at the blocking retry | unit | `cargo test -p slicefs --lib handlers::tests::a_busy_store_makes_a_flush_try_again_and_a_real_error_does_not` | yes |
| DOC-03 (e) | same, parked first attempt and parked retry | unit | `cargo test -p slicefs --lib retry::tests::a_busy_first_attempt_parks_with_the_deadline_of_the_request retry::tests::a_parked_flush_completes_once` | yes |
| DOC-03 (f) | same on a real `Store` | integration | `cargo test -p slicefs-cli --test store_busy_tests a_write_waits_for_a_busy_store_and_succeeds` ; `--test patient_waits a_blocking_write_retry_waits_while_real_uploads_end a_parked_write_waits_while_real_uploads_end` | yes |
| DOC-03 (g) | EIO only at the limit (control) | integration | `cargo test -p slicefs-cli --test store_busy_tests a_store_that_stays_busy_ends_the_write_with_eio_at_the_limit` | yes |
| DOC-03 (h) | flusher busy step is no error | integration | `cargo test -p slicefs-cli --test store_busy_tests a_flusher_step_that_meets_a_busy_store_is_not_an_error_and_goes_again` | yes |
| DOC-03 (i) | e2e on a mount model | e2e | `cargo test -p slicefs --lib patient_wait_tests::e2e_a_parked_write_on_a_mount_with_slow_uploads_completes_and_reads_back` | yes |
| DOC-03 (j) | each consumer mutation turns a test red | mutation | M62-M69, one cargo per target; log `runs/73-0x-mutations.log` with `RESULT Mn: red` | Wave 1 |
| SC4 | each wait of the write path has a covering test that exists | grep loop | for each test name in `73-WAITS.md`: `grep -rn "fn <name>" crates` exits 0 | Wave 2 |
| DOC-02 | page passes the checks | script | `python3 -I scripts/docs-check.py selftest && ... pages docs/user/*.md README.md && ... index && ... commands target/debug/slicefs` | yes |
| DOC-02 | each number agrees with the code | review table | a table "claim, file:line, value" in the summary (as 72-06 did) | Wave 2 |
| DOC-02 | af:plain done | record | `## af:plain` table in the summary | Wave 2 |
| DOC-01 (fast) | no EIO, no flusher error, exit 0 | by-hand run + grep | the greps of "Pass greps" on `runs/s7-doc01.log` | Wave 3 |
| DOC-01 (slow) | same on the throttled volume, with the probe record | by-hand run + grep | same greps on `runs/s7-doc01-slow.log`; `runs/probe-dd.log` shows about 40 MB/s | Wave 3 |
| COND-01 | decision with numbers | record | `73-COND-01.md` has the three-row table and the decision | Wave 5 |
| Gates | clippy, inventories, ledger, docs, coverage, `run.sh all` | scripts | commands above; logs `73-0x-gates.log`, `73-0x-linux.log` | Wave 4 |

### Sampling rate

- Per task commit: the grep checks of DOC-03 (a-c) and the one touched test target.
- Per wave merge: the quick-run list plus `scripts/time-inventory.sh --gate` and `docs-check` for docs waves.
- Phase gate: the full gate list on head H, Linux `run.sh all`, coverage, and both S7 logs.

### Wave 0 gaps

- None for test infrastructure (all named tests exist). New artifacts: `runs/` logs, `73-WAITS.md`, `73-COND-01.md`, the three `run.sh` knobs and their usage text.

## Security Domain

`security_enforcement` is not set to false in `.planning/config.json`, so it applies. The phase changes a test script, tests, comments and Markdown; it adds no product code path.

| ASVS category | Applies | Control |
|---|---|---|
| V2/V3/V4 auth, session, access control | no | none touched |
| V5 input validation | yes (small) | the new `run.sh` variables reach `docker run`: validate with a regex, pass as array elements, no `eval` (see the sketch) |
| V6 cryptography | no | none |
| V8 data protection / V14 configuration | yes | no home path, no e-mail, no license text, no product or work-program name in logs, the #170 comment or docs; docker flags stay out of user docs |

Known threat patterns: a throttled container with `--device-write-bps` is not privileged and adds no capability; the harness mode already runs without `--privileged` and without `/dev/fuse`. The named volumes hold only test data and are removed after the run. A log pasted to GitHub can leak a path: sanitize first.

## Sources

### Primary (HIGH confidence) - read in this session
- `.planning/phases/73-close-170-and-docs/73-CONTEXT.md`, `.planning/REQUIREMENTS.md`, `.planning/ROADMAP.md` (Phase 73), `.planning/debug/170-eio-under-load.md`, `.planning/research/PITFALLS.md` (Pitfall 18)
- Phase 72 `72-10-SUMMARY.md`, `72-10-gates.log`, `72-10-linux.log`, `72-10-mutations.log`; the mutation logs of Phases 69-71 (headings and bodies)
- `crates/slicefs/src/{config,handlers,retry,request,filesystem,fuse_callbacks,commit_timer,flusher,pool,signals}.rs`, `crates/storage-engine/src/{stall,busy,store,writer}.rs`, `crates/chunk-store/src/lib.rs`, `crates/metadata/src/wal/mod.rs`, `crates/metadata/src/store.rs`, `crates/slicefs-cli/tests/{stress_harness,store_busy_tests,patient_waits,common/mod}.rs`
- `scripts/docker-linux-test/run.sh`, `scripts/docker-linux-test/s4-waiting.sh`, `scripts/safety/{clippy,coverage,toolchains}.sh`, `scripts/time-inventory.sh` (run with no argument), `scripts/docs-check.py`, `.github/workflows/ci.yml`, `.github/workflows/safety.yml`
- `docs/user/limits.md`, `config.md`, `commands.md`, `README.md`; `docs/design/request-handling.md`, `write-log.md`

### Secondary (MEDIUM confidence)
- docs.kernel.org/filesystems/fuse/fuse.html (fusectl, `abort`, forced umount)
- github.com/torvalds/linux `fs/fuse/control.c` and `fs/fuse/dev.c` (read through a page summary: the directory name is `fc->dev`; ENOTCONN and ECONNABORTED)
- doc.rust-lang.org/std/env/fn.temp_dir.html (`TMPDIR` on Unix)

### Tertiary (LOW confidence)
- The OrbStack device name and the run-time estimates (A1, A4): from the #170 record, not re-measured.

## Metadata

**Confidence breakdown:**
- Standard stack and gates: HIGH. They are the 72-10 commands; the only new code is three shell variables.
- Architecture (waits, mark consumers): HIGH for the list and the lines; MEDIUM for "would turn red" (A2).
- DOC-02 facts: HIGH for every number and errno (read in code); MEDIUM for the kernel wording (A7, A8).
- DOC-01 method: MEDIUM. Docker and OrbStack were not run.
- Pitfalls: HIGH (from the #170 record and 72-10).

**Research date:** 2027-01-01
**Valid until:** the next change under `crates/slicefs/src`, `crates/storage-engine/src` or `scripts/docker-linux-test/run.sh` (line numbers above move); about 30 days for the rest.
