# Phase 71: Release, replay and commit on a busy store (#422) - Research

**Researched:** 2026-12-26
**Domain:** Rust, FUSE file system. Busy-store waits in the mount: release, write-log replay, commits, the engine upload waits, one typed busy error, CLI exit code.
**Confidence:** HIGH for what the code does today (every claim below was read in this session, with file and line). MEDIUM for the designs (nothing is built or run). Two items are LOW and marked: the D-15 hand-back value (needs a spike) and whether the D-10 `Truncate` arm can see a busy open on a real store.

**Revision note (2026-12-27, develop `fe9f9a66`).** PR #850 (merge `28afd524`), #852 (`d147f979`), #857 (`f3a6f4e5`) and v2.9.2 (#858) came after this research. The plans were revised for them; where this file and a plan differ, the plan wins. The statements of this file that no longer hold:
- "D-28 finding" (below): fixed by PR #850. `finalize_locked` retires a cell only after it stored it; `test_destroy` has per-WAL branches (a usable log: no final commit, the log and the lease stay, #849; no usable log: commit what is stored and name the lost files); `final_failure()` and `StopReport::failure` (public, v2.9.2) carry the text. Plan 71-09 builds the retry on that.
- The replay arms (P2 list and the `Write` / `Truncate` lines): the `Truncate` arm skips only a gone inode (`MetaError::NotFound`, `1d05d747` and `d6c45ef2`) and fails at once on any other failed open; the `Write` arm skips only `ENOENT` (`222152d3`, R3-W1 done); the change records read the inode first (`NotFound` skips, another error stops); the error texts name the errno and the inode (`847e7633`). Phase 71 adds only the waits (Plans 71-01, 71-07).
- `StopReport` "tri-state": `StopReport` gained `failure` in v2.9.2. Phase 71 does not change its shape (Plan 71-12; a typed field is an open owner question); the busy kind is in the final-failure record (`final_failure_is_busy`, Plan 71-09).
- The stall waits: since #857 (#853) every wait reads the progress count and the clock as one snapshot (`storage_engine::progress_at`, in `Writer::slot_turn`, `request::Patience`, `pool::Watch`). Every new wait of Phase 71 does the same (mutations M43-M46).
- #843: #852 is a rig fix of `upload_slots.rs` (#851), not a cure of #843; its session eliminated the #843 window for that flake. #842 stays open (Plan 71-02).
- The coverage gate (Environment table): this phase run does not push or dispatch a workflow; Plan 71-14 runs `scripts/safety/coverage.sh` (the command of the Safety `coverage` job) on the final head.

Rules for this file: plain English (ASD-STE100), no home-directory paths, no e-mail addresses. Tags: `[VERIFIED: path:lines]` means the file was opened with Read or sed this session and the value is quoted. `[CITED: path]` means a document says it. `[ASSUMED]` means a design choice or a claim that was not run.

<user_constraints>
## User Constraints (from CONTEXT.md)

The text below is copied from `71-CONTEXT.md` as it is at this research date (it includes the D-28 line that the orchestrator added: D-28 is fixed apart on the branch `fix/destroy-busy-finalize`; Phase 71 assumes it is merged into `develop` and rebased in before execution). Headings are one level deeper than in the source.

<decisions>
### Implementation Decisions

The owner delegates reversible technical choices. Each item below is **decided (reversible)** unless it says otherwise. One-way doors are in "Open owner questions" and are not decided. The base design is the approved milestone research, `.planning/research/ARCHITECTURE.md` "Design 2: #422" (sections 2a-2e) and `PITFALLS.md` pitfalls 2-5. Line numbers in that research are stale.

#### Shared rules
- **D-01 One stop rule (decided, reversible).** Every new wait uses `Patience` / `Stall` with `mount.stall_limit` over the store progress count. A wait ends with an error only after the stall limit with no progress, or at the stop flag (exception: D-17). No new timeout, no retry count, no raised limit. A blocking caller uses `retry_busy` (`Retried::Done | GaveUp`). A request caller uses the retry park (`retry_or_park`).
- **D-02 The busy mechanism (decided, reversible). The variant that a caller sees is NOT decided (Q1).** Decided: "busy" is the busy mark of the thread plus an error that `chunk_store::is_store_busy` knows (`StoreWaitTimeout` inside `io::Error`). Each commit path tells busy from a real error with `take_store_busy()` after an `Err`, also where the error became a `MetaError::Corrupted` (`commit_cut_begin_with`: "cut: flush of open file ... failed") or lost its type in the metadata crate. Not decided: which `MetaError` variant a busy commit returns to its caller. That is Q1; it is one small task (the mapping at the commit boundary) behind the answer. Until the answer, plan with the recommended option A (the busy error inside `MetaError::Io`) and keep the mapping in one function.
- **D-03 No lock in a pause, except the head lock of `root commit` (decided, reversible).** The pause of `retry_busy` keeps its rank-stack assert. The one allowed entry is `Rank::Head`: `ctl` holds the head lock across `commit_now` and the later tag of `--snapshot` (research 2d: "rank 0, by design"; it blocks only calls that move a ref). The assert accepts exactly `[Rank::Head]` for the commit retry; all other callers keep "no lock held".
- **D-04 Public API stays (decided, reversible).** `handle_release`, `retry_busy`, `Retried`, `GiveUp` keep their signatures and meaning. New behaviour comes through new functions (additive). New helpers that only the workspace uses are `pub(crate)` or `#[doc(hidden)] pub`.

#### Release (REL-01, SC1, SC5)
- **D-05 Split the release (decided, reversible).** `release_logged` becomes two steps (research 2b, pitfall 3):
  - `release_detach(fh)`: `take_handle`, one decrement of `write_handles`, `uncount`. It runs once and is never tried again.
  - `finalize_released(ino) -> (Result<(), i32>, Option<Lsn>)`: lock the cell; retired: `Ok`; `write_handles > 0`: `Ok` (a new writer owns the cell, and its last release finalizes); else run `finalize`. It can run again: an error leaves a dirty cell in the map (WR-04).
  - `handle_release` (pub) keeps its meaning (one try, EIO on a busy store, the cell stays dirty). It is built from the two steps. The replay and the FUSE path use the two steps directly.
- **D-06 A busy release goes to the park as background work (decided, reversible).** `release_request` runs its first attempt on the request thread: `serve(detach + finalize_released)`. If that attempt is busy (a busy finalize, or a gate wait that ended, D-08), the release work is parked:
  - The reply goes out at once, when the work is parked: `Ok` (nothing failed yet; the dirty bytes are in the cell and in the write log). The kernel does not give a release reply to the program (`close(2)` returns the result of `flush`). The request thread is free at once, and no caller waits for the item, so the item is not a wait that must end with an error.
  - Parked attempt: `serve(detach if not done yet + finalize_released(ino))`, with the gate released between attempts. The item keeps a flag "detached", so the handle is freed exactly once (REL-01).
  - The item has weight 0 (the dirty bytes stay in the cell; they are already counted by the dirty budget, so per-file memory stays bounded; the count of items is bounded by the open handles). It goes into the FIFO of its inode, so the order per inode holds and a later write of the same inode waits behind it.
  - The item has no deadline (`without_deadline` stays, PR #408), and the stall limit does not end it: at each stall period with no progress it counts `busy_limit` once and prints one line with the inode, then goes on. It ends when the cell is finalized (or a new writer owns it), or at a stop or a park close (one last attempt, as for other items). This is the rule "a release always frees its handle" (PR #408), not a new time limit.
  - When the item ends without a finalize (stop, park close), the dirty cell stays in the map and its write-log records stay; destroy then handles it under D-28. A crash replays the log.
  - The `Release` log record is appended when the cell is retired, in that hold, with the time of the release request (captured at the first attempt).
  - Research checks that the park can hold an item with no reply and no time end (the loom seam `patience: None` exists) and that `close_and_drain` still ends: at the close every item gets its last attempt.
- **D-07 A release now hands back (decided, reversible).** Phase 70 D-10 gave the hand-back (`SLOT_YIELD`, 10 s) to the callers that have a park. A release now has one, so its first attempt and each parked attempt hand back like write, flush and fsync. This frees a FUSE thread (`--workers 1` on macOS) during a slot wait. Rewrite, do not delete, the Phase 70 tests and text that say "a release has no hand-back": the caller list in `docs/design/request-handling.md`, the module text of `retry.rs` (lines 1-50), the 120.2 s bound (now for a truncate only) and the release case of the SC4 e2e test of Phase 70.
- **D-08 The gate wait of release and releasedir (SC5) (decided, reversible).** `gate_shared_bounded` with no deadline no longer does a plain hold. It runs the same `GateWake` turn with a `Patience` that has the stall limit and the stop flag and no deadline. At the stall it counts `gate_deadline` (as the other gate waits); at a stop it counts nothing. When the gate wait ends:
  - release: nothing was detached yet. The result is busy, so the whole release goes to the park as background work (D-06), with "detached" false. On a live mount the item does not end at the stall: it detaches and finalizes when it gets the gate, so the handle is freed once and `write_handles` goes down once, at that time. Until then the handle stays in the table and counts as a write handle, so the cell is not finalized by anyone else. At a stop the item gets its one last attempt; if the gate is still not free, the handle stays in the table, and destroy handles the cell under D-28.
  - releasedir: the same park rule. If research shows that `release_dir_handle` changes no state that the cut reads, the planner can instead let releasedir free its handle with no gate wait (Claude's discretion).
- **D-09 Tests of SC1 (decided, reversible).** A store busy for several tries and then free gives the full file content after a new mount. Two releases of one inode finish in order. Pitfall 3 test: a release on a busy store, then a new open and write of the same file during the wait; check the bytes and `write_handles`. A handle is freed once (a second detach is a no-op that a test sees). Each test is red on the phase base.

#### Replay (REL-02, SC2)
- **D-10 Replay on the shared retry (decided, reversible).** Replay runs before the pool and the park, so it uses the blocking `retry_busy` (research 2c):
  - `Op::Write`: `handle_write_retrying` (a busy write applied nothing, so it can run again).
  - `Op::Flush`: already on `busy_retrying`.
  - `Op::Release`, `Op::Truncate` (its release half) and `Replayer::finish`: `release_detach` once, then `retry_busy(finalize_released(ino))`.
  - Every other arm that can put or wait for the store is on the same retry. Two named checks, each with a red test first: (1) the `Op::Truncate` arm counts a failed `handle_open(O_TRUNC)` as `skipped` and returns `Ok`; if that open can end busy, the truncate is not applied and the log is still marked as replayed (a loss). A busy open must retry, and a busy give-up must fail the replay. (2) The `Op::Setattr` arm (a size change can put) stops the replay at any error; a busy setattr must retry. If a red test shows a loss today, open a bug issue the same day.
- **D-11 What "not marked as replayed" means (decided, reversible).** It stays all or nothing, as after #793: if any inode cannot be finished, the replay returns an error, `note_replayed` is not called, and the whole log stays for the next mount. A mark for each inode or record would change what the journal keeps (format 11 is frozen; see Deferred). The error names the inode and the reason: "the store made no progress for <stall_limit>" (`GaveUp::Stalled`) or "the replay was stopped; the write log replays at the next mount" (`GaveUp::Stopped`, pitfall 5).
- **D-12 The mount start (decided, reversible).** A replay that gives up fails the mount start, as today, but only after the stall limit with no progress, not at the first busy result. The stop flag of the store ends the replay at once (pitfall 5: a signal during the start). The lease is renewed during the wait (`replay_keeps_its_lease` shows it). `retry_busy` prints one line at the first busy try, so a slow start is visible.
- **D-13 Recovery path test (decided, reversible).** `recover_pending` passes `opts.stall_limit` to its file system. The behaviour test that the 69 review left open (WR-05) is done here, on the #793 rig: a busy replay waits with the configured stall limit, and a mutation that passes the default is caught.

#### Commit (REL-03, SC3, SC4)
- **D-14 One whole-commit retry (decided, reversible).** `commit_timer::commit_retrying` runs a whole commit inside `retry_busy`. A failed try (also after a made cut) is followed by a new whole commit; the research says a failed `begin_commit_with` or relog drops `prepared`, and SC4 proves the case after a made cut. Between tries no gate is held. Callers:
  - `root commit` on a mount (`ctl.rs`, through `commit_now`), with the head lock kept (D-03);
  - the commit after replay (`recover_pending`: `begin_commit_with` + `finish_commit_outcome` as one try; it has no gate, because the recovery file system has no requests);
  - the final commit at unmount (`test_destroy`: the finalize of the live cells and `meta.commit()` as one unit; see D-17 and D-28).
  - Not the commit timer (out of scope: its interval is its retry) and not the first commit of a new branch (`mount.rs:1498`, not named; see Deferred).
- **D-15 How a try leaves the gate (decided, reversible; the value is a research item).** Phase 70 D-10 left the cut under the exclusive gate able to wait for a slot up to the stall limit, so every request waited behind it. For a commit that retries (`root commit`), the cut runs in a hand-back scope: with the slots full, the cut ends busy after the hand-back time, drops the gate, and `retry_busy` waits outside the gate. Each try starts with the pre-gate `content().sync()`, which waits for the uploads outside the gate. The hand-back counts `busy.slot_wait` (Phase 70 D-13). The commit timer keeps the Phase 70 behaviour (no retry loop; S7 saw no slot wait in a commit, `busy_slot_wait=0`, `commit_hold_max_ms=181.8`).
  - The value of the hand-back is a research item: zero (the cut never waits under the gate) or `SLOT_YIELD` (10 s, as the park; research 2d assumed a yield). Risk of zero: with steady writes the slots can be full at every cut while the store makes progress, so the retry never ends. Risk of `SLOT_YIELD`: requests wait up to 10 s behind the cut. Research picks the value, and a test under sustained writes on a manual clock shows that the `root commit` retry ends with success while writers keep the slots busy.
- **D-16 The upload waits of a commit end at the stall (decided, reversible, but see Q3).** Phase 70 deferred the waits of `Writer::flush` with no limit to Phase 71 or 73. SC3 needs them: with held uploads, the pre-gate sync of a commit waits for ever, so "no progress gives the typed busy error" cannot be true. Decision: the waits of a mount commit for uploads (the pre-gate sync, the sync in the finish, and the flush and close of the final path) end with the busy error after the stall limit with no store progress. The mechanism is a thread scope that the commit caller enters, like `HandBack` (DI; the caller gives the value). The engine default does not change, so a program that embeds SliceFS sees no change. This scope applies to every commit of a mount, the timer too (a bound, not a loop). Research checks each wait of `Writer::flush` on these paths. The engine-wide form is question Q3.
- **D-17 The final commit and the stop flag (decided, reversible).** `destroy` sets the own stop flag before the final commit (fuse_callbacks.rs:388). A retry that ends at the flag would make one try only. So the final-commit retry uses a `Patience` that does not read the stop flag: it ends at the stall limit with no progress (Phase 70 D-04 precedent for the engine slot wait). A second signal still ends the process at once (owner decision 2026-12-21). `mount.unmount_limit` bounds the FUSE session, not the final commit, before and after this phase (#760). A final commit that gives up keeps the write log, and the mount prints the existing line (`mount.rs:1005`): "the next mount replays a write log".
- **D-28 A busy finalize at destroy must not lose bytes (decided, reversible; red test first).** Today `test_destroy` runs `finalize_locked` for each live cell, only prints an error, and `finalize_locked` always retires the cell. `meta.commit()` then runs and covers the write log. If a finalize there ends busy, the bytes of that cell are in no commit and the log is covered: the same shape as #792. This phase sends more dirty cells to destroy (D-06, D-08), so:
  - First a red test: a destroy whose finalize of a dirty cell meets a busy store; check the content after the next mount. If it shows a loss on the phase base, open a bug issue the same day.
  - The finalize of the live cells at destroy is inside the retried final unit (D-17): finalize, then commit, tried again together while the store makes progress.
  - If the unit gives up, the final commit is not made, so the write log stays and the next mount replays it. The mount prints the existing line (`mount.rs:1005`) and exits non-zero (`final_commit_ok` false).
  - The "no byte is lost" statements of D-06 and D-08 depend on this decision and on its test.
  - Fixed apart on branch fix/destroy-busy-finalize; Phase 71 builds on it. (Orchestrator scope change: the D-28 red test and the D-28 fix are not Phase 71 work. Phase 71 assumes that fix is merged into develop and rebased in before execution starts, and keeps only the part on top of it: the final finalize+commit as one unit inside the retry (D-14/D-17), with its own tests.)
- **D-18 What the caller sees at a give-up (decided, reversible, but see Q2).** `root commit` returns the busy error. Its message says that the store made no progress for the stall limit and that the commit can be tried again. The exit code does not change (Q2). The commit after replay fails the mount start with the same text. The counters: `retry_busy` counts `busy_limit` at the stall (Phase 69 rule).
- **D-19 SC4 crash test (decided, reversible).** In `crates/slicefs-cli/tests/crash_inproc/` (`fault.rs` hook, `control.rs` round, `oracle.rs`):
  - The busy comes from a real engine stall (held pack writes on the shared `ManualClock` for the stall limit), not from a forged error type. It hits the finish of a commit after its cut is made.
  - The whole-commit retry then runs. The stop of the round fires at a visit of the second try (seeded over the visits of the finish: pack writes and the branch swap).
  - The oracle checks after a new open: each acknowledged byte (fsync or commit returned `Ok`) is there, the branch head is a whole commit that reads back, and the next mount replays with no error.
  - Red first: the retry is not there yet, so the test that needs a second try fails on the phase base.
- **D-20 Tests of SC3 (decided, reversible).** On a manual clock: a store busy for several stall-limit periods with progress (an upload ends every 59 s) gives success for each of the three callers; with no progress each caller gets the busy error at the stall limit, and `is_store_busy` holds for it (not `Corrupted`). A reader and a writer of the mount are not blocked while a `root commit` retry waits (they finish with no clock move).

#### Test rigs (SC6, SC7)
- **D-21 The harness final commit (SC6) (decided, reversible).** The fix is in the stress harness, not in the clock: the final commit runs under a driver that moves the `ManualClock` (`ManualClock::drive` with a bound) while it waits, so a busy pause moves the clock. A test forces a busy final commit in the harness: busy for N tries then free gives `Ok`; with no progress it ends with the busy error at the stall limit, and the stall watchdog does not fire. No change to `ManualClock` (a public test helper; a change is a release-note item).
- **D-22 `g839` under load (SC7, #842) (decided, reversible: method only, the cause is not decided here).**
  - Open a GSD debug session (`.planning/debug/842-g839-under-load.md`). Get red evidence first: a loop of the whole `patient_wait_tests` module at 6 module processes in parallel, with the failure state printed (clock waits, gate state, threads).
  - Fix the cause in the rig or in the product. Do not raise the 10 s real-time bounds (`rt::EVENT`, `rt::within`).
  - Proof: at least 120 module runs at 6 in parallel with 0 `g839` failures, plus a mutation check of the fix.
  - Candidate causes to check (not conclusions): work in the rig that is off the clock or makes real disk syncs (the lessons of `69-stress-harness-abort.md` and `70-eng03-big-chunk-flake.md`), a lost wake of `GateWake`, and the #843 window.
  - #843 is in scope only if the session proves it is the cause.
  - The other two #842 tests are watched in the same loops. A failure that is seen gets a fix or its own issue the same day (owner rule). #842 closes only when all three tests are explained.
- **D-23 Order of work (decided, reversible).** SC7 goes early (its loop is the proof of each later rig change). The red tests of D-28 and of the two replay arms of D-10 go first of all: they can show a data loss on the base. SC5 and the release split come before the release park. The commit retry comes before the SC4 crash test.

#### Counters, docs, gates
- **D-24 No new stats key (decided, reversible).** The exits count where Phase 69 put them: a parked release counts `busy_limit` once for each stall period with no progress (it does not end there, D-06), the release gate wait at the stall counts `gate_deadline`, a commit or replay retry that gives up at the stall counts `busy_limit`, the cut hand-back counts `slot_wait`. Tries count `store_busy_retries`. A new JSON key is a public addition; see Deferred.
- **D-25 Docs (decided, reversible).** Through `af:plain`: `docs/design/request-handling.md` (the hand-back callers, the bounds, the release gate wait), the module text of `retry.rs`, `docs/user/limits.md` (the sentences on release, replay and commit that this phase makes false; the full page stays Phase 73, DOC-02), the design text of the commit retry, and `docs/releases/whats-new.md` (the visible changes: release on a busy store, replay waits at mount start, commit errors; and the answers to Q1-Q3).
- **D-26 Tests at every level (owner rule 2026-12-25).** Each change has unit tests (manual clock, fake backend that holds, releases and fails single uploads), integration tests (real `ChunkStore` / `SliceFsFilesystem`, `store_busy_tests.rs`), regression tests (each red on the phase base and saved as a log), an end-to-end test (`mount::start` with `SlowBackend`, read back after a new mount; the `slow_mount` rig of `patient_wait_tests.rs`), and a mutation check of each new rule. Virtual time only; no real sleeps.
- **D-27 Gates before each push (decided, reversible).** `scripts/storage-inventory.sh --gate`, `scripts/time-inventory.sh --gate`, `scripts/fault-ledger.sh --strict`; the Linux suite only through `SLICEFS_TARGET_VOL=slicefs-target-4026934643 scripts/docker-linux-test/run.sh ...`; the loom models (`scripts/safety/model.sh`) when the park or the gate wake changes.

#### Claude's Discretion
- Rust names of the new functions and types (`release_detach`, `finalize_released`, `commit_retrying` are the research names), provided that the public names and the JSON keys stay.
- The form of the commit wait scope of D-16 (a new scope type, or a field of an existing scope).
- Whether `releasedir` parks or takes no gate wait (D-08), after research reads `release_dir_handle`.
- The shape of the busy injection in the crash rig (D-19), provided that the busy comes from a real engine stall.

#### Already covered by the requirements (no owner action, for information)
- A release on a busy store no longer replies EIO: it replies `Ok` and finishes its work later in the park (REL-01). The kernel does not give the release reply to a program.
- A commit of a mount (the timer commit and the final commit too) that waits for uploads now ends with the busy error after the stall limit with no store progress, where it waited with no limit before (D-16, needed by SC3). A program that embeds SliceFS and calls the engine directly sees no change (Q3).
- A mount start whose replay meets a busy store now waits while the store makes progress, where it failed before (REL-02).
- `root commit` and the final commit wait and try again where they failed before (REL-03).

</decisions>

### Owner answers (2026-12-27)

The owner asked for "the right thing to do", with no limit on how much code or how many tests change. These answers replace the recommendations of the first draft. They are decided.

- **Q1: a new typed variant `MetaError::Busy`.** A busy store is a temporary state that the caller must handle in a different way (try again later). It is not an I/O fault and not damage. A caller must not need a downcast (`is_store_busy` on an `io::Error`) to see it. So:
  - Add `MetaError::Busy` with the facts of the stall (the stall limit, and the source if it is known). Its text says that the store made no progress for the stall limit and that the call can be tried again.
  - Mark `MetaError` `#[non_exhaustive]` in the same change, so that later variants do not break programs again.
  - Map the busy result to `MetaError::Busy` in one function at the metadata boundary, on every path (also where it became `Corrupted` before). `is_store_busy` stays for the engine and chunk-store layers.
  - Every place in the workspace that matches `MetaError` handles `Busy` on purpose (FUSE errno, CLI exit code, retry). Audit each match; no wildcard arm hides it.
  - The release note says: a program that embeds SliceFS gets a compile error on an exhaustive `match` of `MetaError` once; add a `Busy` arm (and a wildcard arm, because the enum is now non-exhaustive).
- **Q2: exit code 75 for "the store is busy, try again".** 75 is `EX_TEMPFAIL` of `sysexits.h`, the standard code for a temporary failure where the caller is invited to try again. It is apart from 1 (a real failure), 2 (usage) and 3 (`slicefs gc`).
  - `root commit` that gives up on a busy store exits 75. A mount start whose replay gives up on a busy store exits 75 (the write log stays). Each other command that ends with `MetaError::Busy` exits 75.
  - A stop by a signal is not busy and keeps its current code.
  - The exit-code tables of the user docs list 75. Tests check the code for each command that can give it.
- **Q3: the engine default.** A wait with no limit is a hang, and the owner rule is that every wait is bounded. The rule is the same as the Phase 70 slot wait: the wait ends with the busy error only when no upload of the store ends for the stall limit. A slow store that makes progress never fails. So:
  - Every wait of the engine for uploads (`Writer::flush`, `sync`, `close` and the other waits that the research finds) ends with the busy error after `Tuning::slot_stall` with no store progress, for every caller. One knob, `slot_stall`, for all upload waits.
  - The mount scope of D-16 is not needed for the bound. D-16 changes: the bound is in the engine; a mount gets it through `slot_stall` (from `mount.stall_limit`, as in Phase 70).
  - The waits must keep their wakes (upload end, upload failure, lost lease, close), as in Phase 70.
  - The release note says: `sync`, `flush` and `close` of a program that embeds SliceFS now give the busy error after `slot_stall` with no store progress, where they waited with no limit before.

D-02, D-16 and D-18 follow these answers. Where they say otherwise, these answers win.

<deferred>
### Deferred Ideas

- **A mark for each inode or record in the replay** (pitfall 4, last item). It changes what the journal keeps. Not in v2.10 (format 11 frozen). The all-or-nothing rule of D-11 meets REL-02.
- **The first commit of a new branch** (`mount.rs:1498`, #740) on `commit_retrying`. It is not named in SC3. It can use the same function later.
- **The cut of the commit timer under the exclusive gate** (Phase 70 D-10 known effect, research 2e). The timer keeps the slot wait under the gate. If S7 (Phase 73) shows slot waits under the gate, a pre-flush pass under the shared gate is the research mitigation.
- **The engine-wide bound of the `Writer::flush` waits** (Q3, option B).
- **New stats keys** for parked releases or commit retries, and `slot_yields` (Phase 70 Deferred): public JSON additions; Phase 73 if the owner wants them.
- **#843** (upload threads hold no clock track between the queue and the write): only if the SC7 session proves it is the cause.
- **#760** (final-commit stop timeout on `s3://`): REQUIREMENTS "Out of Scope".

</deferred>
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| REL-01 | A `release` on a busy store keeps its dirty data, finishes later through the retry queue, handle freed once, order per inode, no request deadline | Sections "Release design" and "Gate wait of release and releasedir"; pitfalls P8, P9, P10 |
| REL-02 | Replay at mount waits on a busy store; a record whose inode could not be finished is not marked as replayed | Section "Replay design"; EVID-03 status; D-10 red tests; pitfall P11 |
| REL-03 | `root commit`, the commit after replay, the final commit try again on a busy store outside the exclusive gate; crash test of a whole-commit retry after a made cut | Sections "Commit design", "D-15", "SC4 crash test"; Q1, Q2, Q3; pitfalls P1 to P7 |
</phase_requirements>

## Summary

The code already has most parts. `retry_busy` (blocking, `Retried::Done | GaveUp`), the park (`retry_or_park`, per-inode FIFO, `Patience`), `GateWake`, `HandBack`, `Stall` and `Tuning::slot_stall` exist. Phase 71 wires them into release, replay and three commits, and removes the places where a busy result loses its type. The hard parts are not the retry loops. They are: (1) five places where the final or commit paths cannot run `retry_busy` as it is today (a held gate in `shutdown`, the `ShutDown` and `Stopped` exits, the stop-first `Patience::check`, the rank assert, a swallowed sync error); (2) the type path from the engine up to a process exit code (`MetaError::Busy`, the control-socket reply, `recover_pending` strings, `StopReport`); (3) two engine waits that have no limit and no wake for the lost lease (`Writer::flush`); (4) a release item in the park that must not end at the stall limit; (5) the #842 flake, whose most likely cause is real disk syncs in the `rig()` of `patient_wait_tests.rs`.

The data-safety base is good: a failed finalize leaves a dirty cell in the map (WR-04), a failed replay keeps the whole log (#793), and a commit that fails before `commit_head` leaves the old head (a `PreparedCommit` that is dropped re-queues its trees). The one place where bytes can be lost today is `test_destroy` (D-28), which another agent fixes apart.

**Primary recommendation:** build in the order of D-23, with the rig fix for #842 first (it is one line plus a guard test: `dir_store_with(.., FileSync::Skip)` in `rig()`), then the typed busy error and the exit code (Q1, Q2, one function each), then the bounded `Writer::flush` (Q3), then the release split and park item, replay, and last the commit retry with the crash test. Use a zero hand-back for the retrying cut, with the sustained-writes test as the proof and `SLOT_YIELD` as the named fall-back (see D-15).

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| Bound of upload waits (`flush`, `sync`) | storage-engine (`Writer`) | chunk-store (`ChunkStore::sync/close` map the error) | The wait loop is in the engine; `slot_stall` is an engine `Tuning` field |
| One busy error type | slicefs-traits (`MetaError::Busy`) | metadata (the one mapping function), chunk-store (`is_store_busy` stays) | The metadata crate is the boundary where `chunk_store::Error` becomes `MetaError` |
| FUSE errno of busy | slicefs `filesystem.rs` (`meta_error_to_errno`, `meta_error_to_fuse_errno`) | - | Both mapping functions live there |
| Release retry | slicefs `retry.rs` park + `filesystem.rs` split | `fuse_callbacks.rs` request entry | The park already orders items per inode |
| Replay retry | slicefs `oplog.rs` + `handlers::retry_busy` | `mount.rs recover_pending` | Replay runs before the pool and park exist |
| Commit retry | slicefs `commit_timer.rs` (`commit_retrying`) | `ctl.rs`, `mount.rs`, `filesystem.rs shutdown/test_destroy` | One function, three callers |
| Exit code 75 | slicefs-cli `cmd/` (`fail` and one `exit_code` function) | slicefs `ctl.rs` (wire), `mount.rs` (`StopReport`) | `cmd::fail` is the only exit point of the CLI |
| Crash proof of whole-commit retry | slicefs-cli `tests/crash_inproc` | - | The suite has the halt hook and the oracle |

## Standard Stack

No new package. This phase changes only workspace crates and adds no external dependency.

### Core (existing, reused)
| Part | Where | Purpose |
|------|-------|---------|
| `handlers::retry_busy`, `Retried`, `GiveUp` | `crates/slicefs/src/handlers.rs:546-672` (`GiveUp` 548, `Retried` 562, `retry_busy` 606) | blocking busy retry on `Stall` |
| `retry::RetryPark`, `retry_or_park`, `Item`, `Parked` | `crates/slicefs/src/retry.rs` | park with per-inode FIFO |
| `GateWake`, `gate_shared_bounded`, `hold_shared_until` | `crates/slicefs/src/filesystem.rs:2492-2540, 2663, 2727` | gate wait that ends at stall or stop |
| `storage_engine::HandBack`, `Stall`, `StopFlag` | `crates/storage-engine/src/stall.rs` | hand-back scope, no-progress rule, stop flag |
| `Tuning::slot_stall` | `crates/storage-engine/src/store.rs` | the one knob for upload waits |
| `ManualClock::drive`, `advance_until`, `stops` | `crates/storage-engine/src/manual_clock.rs:370, 420, 284` | virtual time in tests |

### Package Legitimacy Audit

No external package is installed or changed by this phase. `Package Legitimacy Gate`: not applicable. Packages removed (SLOP): none. Flagged (SUS): none. `thiserror` is already a dependency of `slicefs-traits` (`crates/slicefs-traits/Cargo.toml`: `thiserror.workspace = true`) and is used for the new variant. [VERIFIED: crates/slicefs-traits/Cargo.toml]

## Q1: `MetaError::Busy` (every match, every busy-to-Corrupted path, the one mapping function, errno)

### The enum today
`crates/slicefs-traits/src/metadata.rs:14-47`: `#[derive(Error, Debug)] pub enum MetaError` with variants `NotFound(InodeId)`, `AlreadyExists(InodeId)`, `NotADirectory(InodeId)`, `IsADirectory(InodeId)`, `NotEmpty(InodeId)`, `InvalidName(String)`, `NameTooLong(usize)`, `Corrupted(String)`, `Io(#[from] std::io::Error)`. No `#[non_exhaustive]`. [VERIFIED: metadata.rs:13-47]

Suggested shape [ASSUMED]: `#[error("the store is busy: no pack upload of the store ended for {stall:?}; try the call again")] Busy { stall: Option<Duration>, #[source] source: Option<std::io::Error> }`. The `source` keeps the `StoreWaitTimeout` io error, so `chunk_store::is_store_busy(source)` still works on it. The stall limit is not in the chunk-store error today: `StoreWaitTimeout(String)` holds only text (`crates/chunk-store/src/lib.rs:73-100`). Add a `limit` field to it and a small accessor in `chunk-store` (for example `store_busy_limit(&dyn Error) -> Option<Duration>`), so the mapping function can fill `stall`. [VERIFIED: lib.rs:64-100]

### Every place that matches `MetaError` (all crates, tests, examples, benches)

Found by `grep` for `MetaError::` in arms and `if let`, then opened. Exhaustive matches (the only ones that break at compile time) are marked **EXH**.

| # | Place | What it does | What `Busy` must do |
|---|-------|--------------|---------------------|
| 1 | `crates/slicefs/src/filesystem.rs:2941-2951` `meta_error_to_fuse_errno` (**EXH**) | all 9 variants, no wildcard | add `Busy => Errno::EIO` (see errno table), plus a last `_ => Errno::EIO` arm (non_exhaustive forces it in another crate) [VERIFIED: filesystem.rs:2941-2951] |
| 2 | `filesystem.rs:2957-2967` `meta_error_to_errno` (**EXH**) | same, returns `libc` ints | add `Busy => libc::EIO` and `_ => libc::EIO` [VERIFIED: filesystem.rs:2957-2967] |
| 3 | `filesystem.rs:2984-2998` `getxattr_errno`, `xattr_errno` | `NotFound`/`NameTooLong` then `e => ...` | no change (falls to `meta_error_to_errno`) |
| 4 | `filesystem.rs:335-340` `manifest_err` | `if let MetaError::Io(e) = &e { note_store_busy(e) }` | add: `MetaError::Busy{..}` sets the busy mark too (the mark is already set at the source, but the typed error must not depend on it) [VERIFIED: filesystem.rs:332-340] |
| 5 | `filesystem.rs:3110, 5244, 5805, 6323` | `Err(MetaError::NotFound(_))`, `NameTooLong` arms with `Err(e)` fall-through | no change |
| 6 | `crates/slicefs/src/import.rs:401, 499`; `tar/tree.rs:192, 471` (`#[from] MetaError`) | `NotFound` arm; `text(e)`; `Meta(#[from])` | no change; `import` and `tar` print `e` (the `Busy` text) |
| 7 | `crates/slicefs/src/mount.rs:508` `load_error` | `Corrupted(s) if ...` then `_ =>` | no change (wildcard exists and is right) |
| 8 | `crates/slicefs/src/commit_timer.rs:63-96` | returns `Result<_, MetaError>` | the retry (`commit_retrying`) reads `Busy` here |
| 9 | `crates/metadata/src/inode.rs:85` | `Corrupted(m) => ..., e => e.to_string()` | no change |
| 10 | `crates/metadata/src/closure.rs:63` | `Corrupted(m) => Corrupted(format!(..)), e => e` | no change: `Busy` passes through |
| 11 | `crates/metadata/src/rehash/mod.rs:494-498` | `MetaError::Io(io) => RehashError::Io(io), e => RehashError::Corrupt(format!(..))` | add a `Busy` arm. Without it a busy rehash reports `Corrupt` [VERIFIED: rehash/mod.rs:494-498]. Map to `RehashError::Io(io::Error::other(e))` or a new busy variant so that the CLI can give 75 |
| 12 | `crates/metadata/tests/node_crash_tests.rs:97,105`, `raw_names_tests.rs:86`, `dir_prolly_tests.rs:87-137`, `xattr_prolly_tests.rs:100,172`, `crates/slicefs-cli/tests/multi_handle_posix.rs:83` | `matches!(e, MetaError::X(..))` | no change (not exhaustive) |
| 13 | `crates/slicefs-cli/tests/coverage_boost_tests.rs:194-216` | one assert for each variant of both errno functions | add `Busy` asserts for both functions |
| 14 | `benchmarks/prolly-bench/src/main.rs:96-99` | `impl From<MetaError> for Fail` (`format!("metadata: {e}")`) | no change (no match) |
| 15 | `crates/*/examples`: no use of `MetaError` found | - | none |

**First task of Q1 (the audit is done by the compiler, not by grep):** my grep finds only arms with `=>` on the same line. Add `Busy` to the enum with **no** attribute, run `~/.cargo/bin/cargo check --workspace --all-targets`, fix each exhaustive match the compiler names, then add `#[non_exhaustive]` and run it again (the `slicefs` crate and the other crates then need the wildcard arms). Record the compiler's list in the plan summary; it replaces the table above if it differs.

`#[non_exhaustive]` note: it only binds crates other than `slicefs-traits`. Rows 1 and 2 are in the `slicefs` crate, so after the change they need a wildcard arm. This is in tension with "no wildcard arm hides it". The way to keep the owner rule: an explicit `Busy` arm above the wildcard, and a unit test that names every variant (row 13), so a future variant that falls into `_` is a conscious choice. [ASSUMED: the planner should state this once in the plan; it is not a choice the owner can avoid]

### Where a busy store result becomes `Corrupted` or a plain `Io` today

Read in `crates/metadata/src/`:

| Site | Error that comes in | Becomes | Evidence |
|------|--------------------|---------|----------|
| `store.rs:1337` node write of the commit (`w.result()`) | `io::Error::other(chunk_store::Error)` (type kept inside) | `Corrupted("commit: node write failed: {e}")` | [VERIFIED: store.rs:1337; store_io.rs:160-163, 188-191] |
| `store.rs:1360-1361` `begin_put_sync()` (kept put error) | `io::Error` (type kept inside) | `Corrupted("commit: object sync failed: {e}")` | [VERIFIED: store.rs:1360-1361, 1010-1016] |
| `store.rs:1362-1363` `begin_commit_sync()` (kept `StoreIo` put error) | `io::Error` | `Corrupted(...)` | [VERIFIED: store.rs:1362-1363; store_io.rs:331-337] |
| `store.rs:1364` `cs.sync()` | `chunk_store::Error::Io(busy)` | `Corrupted("commit: object sync failed: {e}")` | [VERIFIED: store.rs:1364] |
| `store.rs:1370-1372` `pre_root_sync` (the `Writer::flush` of the front) | `io::Error::other(chunk_store::Error)` (`filesystem.rs:1609`, `seed.rs:506`, `import.rs:154`) | `Corrupted("commit: content sync failed: {e}")` | [VERIFIED: store.rs:1370-1372; filesystem.rs:1609] |
| `store.rs:1387` `wal.commit_head` | a journal error | `Corrupted("commit: head write failed")` | [VERIFIED: store.rs:1385-1388]. A journal is not a pack, so it is not busy; keep as is |
| `filesystem.rs:4909` `commit_cut_begin_with` prefix flush | `errno` only (the mark is set on this thread) | `Corrupted("cut: flush of open file {} failed: errno {e}")` | [VERIFIED: filesystem.rs:4900-4911] |
| `begin_commit_with` (`store.rs:1176-1260`, map-tree flushes) | `MetaError::Io(busy io)` from `pmap.rs:155` | stays `Io` (type inside the `io::Error`) | [VERIFIED: pmap.rs:154-156; store_io.rs:120-124] |
| `xattr.rs:159` | `chunk_store::Error` | `Io(io::Error::other(e.to_string()))`: **type lost** | [VERIFIED: xattr.rs:159] |
| `testkit.rs:134` | any | `Io(other(e.to_string()))` (test helper) | [VERIFIED: testkit.rs:133-135] |
| `closure.rs:74, 86, 131`, `store_io.rs:122`, `pmap.rs:155` | `chunk_store::Error::Io(io)` | `MetaError::Io(io)` (type kept) | read paths, never busy (reads wait for no slot) |

Path to the user for the three commits: `commit_cut_finish_outcome` returns the `MetaError` of `finish_commit_outcome` straight (`filesystem.rs:4877-4883`), so the `Corrupted` rows are what a busy `root commit` shows today.

### The ONE mapping function

Put it in `crates/metadata/src/store_io.rs` next to `node_err` (line 120), because every row above is in the metadata crate and the crate already depends on `chunk_store` and `slicefs_traits`. [ASSUMED: name `store_err`]

```rust
// One function: a store error that is a busy store becomes MetaError::Busy;
// the other kinds keep their old mapping (the caller passes it).
pub fn busy_or(e: &(dyn std::error::Error + 'static), other: impl FnOnce() -> MetaError) -> MetaError {
    if chunk_store::is_store_busy(e) { /* build Busy {stall: limit_of(e), source: Some(io)} */ } else { other() }
}
```

Use it at: `store.rs:1337, 1361, 1363, 1364, 1371` (build `other` = today's `Corrupted(format!(..))`), `store_io.rs:122` (`node_err`), `pmap.rs:155`, `closure.rs:74, 86, 131`, `xattr.rs:159`. In `slicefs` the one cut site `filesystem.rs:4909` has only an errno: `if take_store_busy() { MetaError::Busy{ stall: None, source: None } } else { Corrupted(..) }`. That is the second constructor; keep it behind `MetaError::busy_unknown()` so only one place builds the variant. [ASSUMED]

Pitfall for this site: clear the busy mark right before each `flush_cell` of the cut, then take it only after that call's `Err`. A mark that an earlier swallowed busy set (see P6) would turn a real error into `Busy`. [VERIFIED: the mark is thread-local and set at the source, chunk-store `lib.rs:114-135`]

### FUSE errno of `Busy` per request kind

Today every busy store result ends as `EIO`: `meta_error_to_errno` maps `Corrupted` and `Io` to `EIO` (`filesystem.rs:2965-2966`), and the write, flush and fsync paths return `libc::EIO` with the busy mark set (`handlers.rs:347-360`, `retry.rs:763-768`). No `EAGAIN` or `EBUSY` is produced for a busy store anywhere in `crates` outside `signals.rs` tests. [VERIFIED: grep for EAGAIN/EBUSY in crates; filesystem.rs:2957-2967; docs/user/limits.md:284-311 say `EIO`] REQUIREMENTS DOC-02 (line 56) says "No errno means 'busy'". CONTEXT decides no errno. So:

| Request | Can meet busy? | Errno at a give-up | Note |
|---------|----------------|--------------------|------|
| write, flush, fsync | yes (put) | `EIO` after the retry gives up at the stall | unchanged; parked or `retry_busy` |
| release | yes (finalize) | reply `Ok` at once when parked (D-06); `EIO` only for a non-busy error | kernel does not show the release reply to the program |
| releasedir | no | `Ok` | frees `dir_cursors` only |
| create, mkdir, mknod, symlink, link, unlink, rmdir, rename, setattr (size), setxattr, removexattr, open (`O_TRUNC`) | yes (map-tree flush or manifest page put) | `EIO` through `meta_error_to_errno(Busy)` | not retried today; out of scope except the replay arms |
| lookup, getattr, read, readdir, readlink, statfs, access | no (reads wait for no upload slot) | `EIO` if it ever happens | `Busy => EIO` is the safe arm |
| ctl / commit | n/a | not an errno | typed error to the CLI (Q2) |

Recommendation: `Busy` maps to `EIO` in both functions [ASSUMED, reversible, needs a one-line owner confirmation in the plan]. `EAGAIN` is wrong for a `write(2)`: applications treat it as "non-blocking, try again" and `cp` and many libraries do not retry on a blocking descriptor.

## Q2: CLI exit code 75

### How exit codes are made today
- One exit point: `cmd::fail(json, name, e, code) -> !` prints the error and calls `std::process::exit(code)` [VERIFIED: crates/slicefs-cli/src/cmd/mod.rs:34-47]. All commands call it with a literal: `1` for seed, import, rehash, stats, report, store create, mount, unmount, root and pin; `gc_exit_code(&*e)` for gc (3 for `gc::IndexStepFailed`, else 1); `scrub` 1 for `DamageFound`, else 2 [VERIFIED: cmd/offline.rs:24-101; cmd/mount.rs:19-24; cmd/refs.rs:25-27; cmd/store.rs:22]. Clap exits with 2 for usage. A broken pipe on `root`/`pin` exits 0 (`cmd/refs.rs:23-26`). The mount process exits with 1 when the final commit failed (`StopReport::result`, `mount.rs:998-1004`).
- The final commit failure is a bool (`final_commit_failed`, `StopReport` `mount.rs:988-1004`; `fs.final_commit_ok()` `filesystem.rs:4495-4497`). It carries no reason.

### Which commands can end with a busy store

| Command | Busy source | Typed today? | Needed for exit 75 |
|---------|-------------|--------------|--------------------|
| `slicefs root commit` (online) | mount `ctl::commit` -> `commit_now` | **No**: `Outcome::Error(String)` on the wire (`ctl.rs:222-249`, `roots.rs:660-668`) | a typed reply (additive `Outcome::Busy(String)` or a flag); the client returns a typed error |
| `slicefs root commit` (offline) | `recover_pending_log` -> `recover_pending` | **No**: `recover_pending` returns `format!("... failed: {e}").into()` (`mount.rs:326-343`) | return a typed error that keeps `MetaError::Busy` as its source |
| `slicefs mount` start (first mount, store process) | replay and the commit after replay (`mount.rs:1355`) | No (same strings; `replay_log` returns `Result<_, String>`, `oplog.rs:236`) | keep the busy fact through `String` returns (a small `Busy` marker error), exit 75 |
| `slicefs mount` start of a **joined** mount (a later mount of another root joins the store process: `run_joined`, `mount.rs:2486`; `ctl::join`, `ctl.rs:1700-1720`) | the start runs in the store process; its error goes back as `failed(responder, String)` (`mount.rs:2640, 2650`) -> `Outcome::Error(String)` -> `send` -> `Err(Box<dyn Error>)` in the client | **No** (a string on the wire) | the same `Outcome::Busy` as `root commit`; `join` returns the typed busy error; without it a replay give-up on a joined mount exits 1 |
| `slicefs mount` end of a **joined** mount (final commit give-up) | the store process writes `MountEnd { schema, error, lines }` (`ctl.rs:1654-1666`, schema `END_SCHEMA`) to `<mount>.end`; the client reads it (`ctl.rs:1735-1747`) and `run_joined` returns `Err(e.into())` (`mount.rs:2539-2542`) | **No** | add an additive field `busy: bool` (`#[serde(default)]`) to `MountEnd`; `Joined.error` becomes a typed error when it is set |
| `slicefs mount` end (final commit give-up) | `final_commit_ok` false | No (bool) | a tri-state: `StopReport::result` returns a busy-typed error when the give-up was busy |
| `slicefs seed`, `import` | `Writer::flush` / commit / close | `Box<dyn Error>` from `MetaError` / `chunk_store::Error` | after Q3 the flush gives `chunk_store::Error::Io(busy)`; `exit_code` must find it by `is_store_busy` on the chain |
| `slicefs gc` | flush / commit; store-index step | boxed errors | busy -> 75; `IndexStepFailed` stays 3 (keep 3 first) |
| `slicefs rehash` | `cs_dst.sync()`/`close()` (`rehash.rs:979, 1020, 1030`), `RehashError` | `RehashError::{Io,Corrupt}` | add a busy path (row 11 of Q1) |
| `slicefs root create/keep/delete/clone`, `pin` | ref writes (values, small) | boxed | no slot wait expected; covered by the generic function |
| `slicefs store create` | first commit | boxed | generic |
| `slicefs unmount` | waits for the daemon; reports its failure | string | exits 1 today; the daemon's own exit code is 75 when the final commit gave up busy (the client does not need it) |
| `stats`, `scrub`, `report` | read only | - | never busy (no put) |

### Design
One function `exit_code(e: &(dyn Error + 'static), default: i32) -> i32` in `cmd/mod.rs` [ASSUMED]: walk `source()`; `MetaError::Busy` or the busy marker -> 75; `gc::IndexStepFailed` -> 3; else `default`. Each `fail(..., code)` call site passes `exit_code(&*e, <today's literal>)`. `fail`'s signature does not change. A stop by a signal is not busy: `GiveUp::Stopped` must not become `Busy`; only `GiveUp::Stalled` does (D-18). Constant: `pub const EX_TEMPFAIL: i32 = 75;` with a comment that cites `sysexits.h`.

Tests: one per command in the table that can give it, on a manual clock and a held store (`store_busy_tests.rs` style, `Rig`). The unit test of `exit_code` needs no process: assert on the returned int, then one `std::process::Command` e2e test for `root commit` against a held store (D-26).

### Docs and help text that list exit codes (update through `af:plain`)
- `docs/user/README.md:290-297` general "Exit status" table (rows 0, 1, 2, 3): add row 75.
- `docs/user/roots.md:383-410` ("Exit status of `slicefs gc`", "Exit status" table): add 75; gc text.
- `docs/user/scrub.md:227-237`: unchanged (scrub never busy); check the text of `docs/user/commands.md` is generated.
- `docs/user/commands.md`: generated from `--help` (`scripts/docs-check.py commands --write`, `scripts/docs-check.py:14, 243-268`). Change the consts in `crates/slicefs-cli/src/cli.rs:32-57` (`REPORT_EXIT_HELP`, `SCRUB_EXIT_HELP`, `GC_EXIT_HELP`) and add a 75 line for each command that can give it, then regenerate and run `docs-check.py commands target/debug/slicefs`. There are `help` unit tests that pin the lines (`cli.rs:1590-1608`): update them.
- `docs/user/limits.md:278-311` (known issues, "A release or a commit that meets a busy store loses no data"): rewrite the sentences that this phase makes false (D-25).
- `docs/user/install.md:118-122` (docker stop: exit code 0 text): check for a final-commit give-up sentence.
- `docs/design/request-handling.md` and `docs/releases/whats-new.md` (D-25).
[VERIFIED: grep of `docs` for "exit code|exit status"]

### Wire format (control socket)
Two wires carry a string error today: the reply of a request (`Outcome` is `Ok(Reply) | Error(String)`, schema constant `SCHEMA = 1`, `ctl.rs:110, 222-249`) and the end record of a joined mount (`MountEnd.error: Option<String>`, `END_SCHEMA`). Both need the busy fact (see the two joined-mount rows above). There is a precedent for additive changes: `Op::Stats` says "the schema stays 1 (an older store process answers that the request does not parse)" (`ctl.rs:158-159`). Add `Outcome::Busy(String)` (serde `snake_case` -> `"busy"`). An older client that reads it fails to parse, which prints a parse error and exits 1: acceptable and to be named in the release note. [ASSUMED: planner may prefer an extra field on `Error`; both keep the schema]

## Q3: engine-wide upload-wait bound by `slot_stall`

### Every engine wait for uploads
Searched `.wait(`, `wait_timeout`, `Condvar` in `crates/storage-engine/src` and `crates/chunk-store/src`.

| # | Wait | Where | Limit today | Verdict |
|---|------|-------|-------------|---------|
| 1 | `Writer::flush` waits for a slot of an ordinary pack while the open pack must seal | `writer.rs:2335-2343` `flush_wait_slot`: `self.core.slot.wait(fl)` | **none** (the doc comment says: "reads no stall, no hand-back and no clock") | bound it (this research) |
| 2 | `Writer::flush` waits until every pack sealed before the call is uploaded | `writer.rs:2594-2597`: `fl = self.core.slot.wait(fl)` inside `while fl.packs.iter().any(|s| s.seq < upto)` | **none** | bound it |
| 3 | `Writer::close` joins the upload threads (`Uploads::stop`) | `writer.rs:471-480` (`t.join()`) | waits for each running upload (a backend call) | not a wait for progress: a thread cannot be taken back. Keep; document. After a flush that is bounded, `close` has no queued job left to wait for |
| 4 | `ChunkStore::close` = flush, then `slot.write()` | `crates/chunk-store/src/engine.rs:925-953` | the flush (rows 1, 2) and the lock that waits for readers of the slot (puts, which Phase 70 ends with `Stopped` at `set_closing`) | bounded once row 1 and 2 are |
| 5 | `Writer::upload(job)` on the calling thread (a flush or a put claims a failed or sealed pack) | `writer.rs:2347, 2351` -> `Core::upload` | the backend call itself | out of scope (a hung backend call; the same family as #760); no engine wait loop to bound |
| 6 | `store_in` slot wait (puts) | `slot_turn`, `writer.rs:2381-2415` | `slot_stall` (Phase 70) | done |
| 7 | `store_index.rs:695`, `build.rs:524/579/603`, `tasks.rs:200`, `slots.rs:216` | single-flight, renewer and task queues, read fetch | - | not waits for pack uploads; no change |
| 8 | `Writer::wait_for_slots` | `writer.rs:1395` | sets a flag only | no change |

[VERIFIED: writer.rs:2330-2343, 2354-2415, 2554-2603, 3361-3400, 471-480; engine.rs:925-953]

### How to bound rows 1 and 2
One shared turn function next to `slot_turn`, for example `flush_turn(&self, w: &mut SlotWait, scope, fl) -> Result<()>` [ASSUMED name]. It does the same steps as `slot_turn` that apply:
1. A failed pack: claim and upload again on this thread (already in `flush_wait_slot` and in the final loop through `Self::claim`). Keep.
2. Lease lost (`self.core.lost`): return `Err(Error::LeaseLost)`. **Today `flush` does not read it.** A lost lease wakes the slot waiters (Phase 70 `wake_slot_waiters`), but the flush loop then looks at `fl.packs` again and waits again. After the change, a flush that waits must end at the lost lease. [VERIFIED: writer.rs:2594-2597 has no read of `lost`; slot_turn at 2392-2394 does]
3. Stall: one `Stall` for the whole `flush` call (both waits and all classes), made at the first turn from `store.progress` and `store.clock`, `observe(progress, now)`; on stall add 1 to a busy counter and return `Err(Error::Busy(slot_stall))`. Slice the condvar wait with `SliceScope` and `slot_wake()` as `slot_turn` does (`writer.rs:2413`), so a manual clock moves it.
4. `closing`: **do not read it in `flush`.** `ChunkStore::close` sets `closing` first and then calls `flush` itself (`engine.rs:941-943`); a flush that ended at `closing` would end its own close with `Stopped`. A flush of another thread that waits during a close is ended by the stall and by the lock order (`close` waits for the slot read lock). Test this case. [VERIFIED: engine.rs:936-948] If the planner wants the flush of other threads to end at `closing` too, give `close` a private `flush_for_close` that ignores it.
5. Hand-back: not read (D-10 of Phase 70: only a caller with a park). But the mount's park callers that run `flush` through `fsync` get Busy at the stall only.

Counter: no new stats key (D-24). The existing key `slot_wait` is the engine's stall exit for puts; count the flush stall there too [ASSUMED], because it is the same knob and the same exit; the planner confirms and the stats doc says "Slot wait" already covers waits for a free upload slot.

Wakes: the flush waits on `core.slot`. Each upload end (ok or error) goes through `Core::upload`, which counts progress and `notify_all`s the slot condvar [VERIFIED: writer.rs `Core::upload` 3472-3504 (notify_all at 3504), `wake_slot_waiters` 3411-3416]; a lost lease calls `wake_slot_waiters`; `set_closing` notifies. Keep each. A loom-free manual-clock test is the proof (Phase 70 tests `eng02_*` in `crates/storage-engine/tests/upload_slots.rs` are the model).

### What stays durable when a wait gives up
- Engine: sealed packs stay in `Flight::packs` for the next `flush` ("the failed pack stays sealed for the next flush", `writer.rs` flush doc 2550-2553); objects of the open pack stay in RAM. Nothing is dropped by a `Busy` return. `ChunkStore::fail` sets the failed flag only for `LeaseLost` (`engine.rs:486-491`), so a busy `sync` or `close` leaves the front usable; `close` calls `set_closing(false)` before it returns the error (`engine.rs:943-946`). [VERIFIED]
- Mount: the bytes are in the write log (journal). A commit that gives up busy does not call `commit_head`, so the log is not cut and the old head stays. The next mount replays the log (existing message `mount.rs:1005`).
- Embedders with no write log (seed, import, rehash). Read this session: seed and import set `set_pre_root_sync(.. sync.sync() ..)` (`seed.rs:506`, `import.rs:154`), so the commit calls `Writer::flush` before `commit_head` (`store.rs:1370-1372`, then the head write at 1385); a flush that gives `Busy` fails the commit before any head or tag is made. `seed.rs finish` (`seed.rs:253-262`) calls `cs.close()` after the work and returns the error. Rehash calls `cs_dst.sync()` (`rehash.rs:979`) before the switch `commit_branch` (`rehash.rs:988`); its message says "the copy is not done; run the same command again". So a give-up fails the run before anything is published; the written packs are garbage for GC and the user runs the command again. No acknowledged data exists in that case. [VERIFIED: seed.rs:253-262, 498-506; import.rs:148-154; rehash.rs:970-995] Note for Q2: `rehash.rs:979` turns the error into text (`.map_err(|e| fail(&e))`), which loses the type; exit 75 needs the typed error kept there.

### Callers whose behaviour changes (wait with no limit -> Busy after `slot_stall` with no progress)
Workspace callers of `ChunkStore::sync` / `close` / the commit `pre_root_sync`:
- Mount commit path: `commit_timer.rs:104` (`let _ = fs.content().sync()`), `filesystem.rs:4861` (`commit_cut`), `filesystem.rs:1609` (`set_pre_root_sync` closure, runs inside `finish_commit_outcome`), `filesystem.rs:6595` (`content.close()` in `test_destroy`), `follow.rs:108`.
- Metadata: `store_io.rs:320` (`StoreIo` sync), `store.rs:1364, 1371`.
- Seed and import: `seed.rs:257` (`cs.close()`), `seed.rs:506`, `import.rs:154` (`pre_root_sync`).
- Rehash: `rehash.rs:979, 1020, 1030`.
- Others: `roots.rs:858`, `mount_target.rs:124`, `mount.rs:1255, 1259`, `header.rs:1203` (`writer.close()`), `crates/chunk-store/examples/first_commit_ab.rs:491`, `chunk_profile_bench.rs:363, 580, 584`.
[VERIFIED: git grep this session]

Tests that assume "flush waits for ever" (Phase 70 `flush_wait_*` guards, `crates/storage-engine/tests/upload_slots.rs`) must be rewritten, not deleted.

## D-15: the hand-back value of the `root commit` cut

### What the code does
- `commit()` (`commit_timer.rs:91-130`): pre-gate `fs.content().sync()` (result ignored), `gate_exclusive()`, then `commit_cut_begin_with(message)` under the gate, then the gate is dropped, then `commit_cut_finish_outcome`. [VERIFIED]
- Under the gate, store puts happen in `flush_cell(FlushIo::Locked)` for each open cell (`filesystem.rs:4900-4911`) and in `begin_commit_with` (map-tree flush under the apply lock, `store.rs:1176-1260`). Relog (journal) is not a pack put.
- `HandBack` is a thread scope; `slot_turn` returns `Busy(y)` when `now >= from + y` (`writer.rs:2402-2409`). `HandBack::enter(Some(Duration::ZERO))` gives Busy at the first turn that has to wait (a put that finds a free slot never reaches a turn). `SLOT_YIELD` is 10 s (`retry.rs:230`).

### Analysis (LOW until spiked)
While the cut holds the gate exclusively, no request is inside the store. So slots are freed only by in-flight uploads, and no writer competes for a freed slot except the flusher and the timer, which also need the gate or are stopped.
- **`SLOT_YIELD` (10 s):** the cut waits up to 10 s with every request blocked on the gate. If uploads end every 59 s (the test cadence), a try that starts at a random time sees a slot freed in its 10 s window about one time in six. Retries follow after pauses of at most 1 s (`PAUSE_MAX`), so the gate is exclusive for about 10 of each 11 s: writers and readers are starved while the commit "retries". That violates SC3 ("readers and writers are not blocked while the retry waits") in practice.
- **Zero:** the gate is held for the cheap part of the cut only. Livelock risk: slots full at every cut. Why it is unlikely: the pre-gate `content().sync()` of each try waits, outside the gate and event-driven, until the packs sealed before the call are uploaded. It returns right after an upload end, when a slot has just been freed, and the exclusive gate then queues and (on Linux, std `RwLock`) blocks new shared requests, so only requests already inside can take that slot. A writer parked in a slot wait holds the shared gate until its own hand-back, so the exclusive request waits for it, and that writer takes the freed slot first. The probability that the cut meets a full slot is therefore real under saturated writes but not 1 on each try; tries are independent and each ends at least one upload later.

### Recommendation
Zero for the retrying cut, as D-15's first option, with two conditions [ASSUMED]:
1. The pre-gate `sync()` result must not be swallowed any more: a `Busy` from it returns `MetaError::Busy` at once, outside the gate (see P6). Today `let _ =` hides it and the cut then waits under the gate.
2. The sustained-writes test (below) is red on a naive version if it livelocks. If it livelocks, switch the value to `SLOT_YIELD` for that caller only and record the measured gate hold in the summary. Make the value an injected parameter of `commit_retrying` (DI, no global) so the spike is one argument.

Scope of the scope: `HandBack::enter(Some(ZERO))` must wrap `commit_cut_begin_with` only (the gate part) and be dropped before `commit_cut_finish_outcome` (outside the gate, which waits by the stall rule). The commit timer keeps the Phase 70 behaviour (no hand-back; D-15 text).

### The sustained-writes test (design)
Name: `commit_retry_ends_with_success_while_writers_keep_the_slots_busy` in `crates/slicefs/src/patient_wait_tests.rs` (rig: `slow_mount`, `SlowBackend`, `Helpers`; all virtual time). Setup: a mount on `ManualClock` with `pack_objects: 4` style tuning so a few puts fill the ordinary slots; a writer thread (tracked on the clock) writes in a loop and stops only when the test sets a flag; uploads are held by the backend and released one at a time every 5 s of virtual time (progress, below the stall limit). `root commit` runs on its own thread through `commit_retrying`. Assert: (a) the commit returns `Ok` within a bound of virtual time (for example 10 upload intervals) while the writer is still running (the flag is still false); (b) the writer wrote at least N MiB during the retry (it was not starved: its progress count moved while the retry paused); (c) `gate_exclusive` hold time per try (the existing `[commit-cut]` line has `hold_ms`; read `ManualClock` stamps around the cut) is below one upload interval; (d) counters: `busy.slot_wait` +1 for each hand-back, `store_busy_retries` > 0; (e) a reader of another file finishes with no clock move while the retry is in a pause. Mutation: hand-back `SLOT_YIELD` instead of zero -> (c) is red; no hand-back -> (e) is red; the retry removed -> (a) is red.

## D-28 finding (handled by `fix/destroy-busy-finalize`; Phase 71 assumes it is merged into `develop` and rebased in before execution)

Can `test_destroy` lose bytes on the base today? **Yes, by reading the code (not run):** `test_destroy` (`filesystem.rs:6569-6603`) runs `finalize_locked` for each live cell and only prints an error; `finalize_locked` (`filesystem.rs:2435-2440`) sets `g.retired = true` and removes the cell from the map **whatever `destroy_steps` returned**. Then `self.meta.commit()` runs, which cuts the write log. A busy put in `destroy_steps` (`settle_locked`, `rebase_step`, `flush_cell(FlushIo::Locked)`, `filesystem.rs:2444-2461`) returns an error, the cell is gone, and the commit covers the log: the bytes of that cell are in no commit. The Phase 70 engine wait does not read the stop flag, so this needs a real stall with no progress to show (60 s of virtual time), or the hand-back (none at destroy). The branch `fix/destroy-busy-finalize` exists in this repository with no commit on it yet (`git log develop..fix/destroy-busy-finalize` is empty at this time). The same-day bug issue is that agent's job. **Do not plan its red test or its fix here.**

Kept for Phase 71 (on top of that fix): the final finalize + `meta.commit()` + `content.close()` as one unit inside the retry (D-14, D-17). Design notes:
- `shutdown()` (`filesystem.rs:4479-4486`) holds `self.gate_shared()` across the whole `test_destroy` and sets `shut_down` first. The retry cannot run inside that hold: `retry_busy` asserts "no lock held" (`handlers.rs:646-650`: `chunk_store::sync::rank::held().is_empty()`), and the gate hold has a `Rank::Gate` entry. Restructure: `loop { let _op = gate_shared(); one try of the unit; drop(_op); pause }` through a new variant of `retry_busy` (see P2).
- The unit must be restartable: `finalize_locked` always retires, so after the D-28 fix a failed try must leave the dirty cell in the map (the other agent's change). The retried unit relies on that. State this dependency in the plan.

## Release design (REL-01, SC1)

### Current code (read)
- FUSE: `release()` runs `self.run(0, ..)` -> `release_request(&fs, ino, fh)` = `without_deadline(|| serve(fs, || handle_release(fs, ino, fh)))` (`fuse_callbacks.rs:158-160, 583-604`). Result `EIO` -> `reply.error(EIO)`.
- `handle_release` -> `release_logged` (`filesystem.rs:4603-4627`): for a non-follow mount `take_handle(fh)`, then `release_write(h.ino, time)`, then `uncount(h.ino)`. `release_write` (`2263-2276`): lock cell; retired -> `Ok`; `leave` (`2251`: `write_handles -= 1`, if 0 `finalize`); append the `Release` record when `g.retired`.
- `finalize` (`2288-2297`): `finalize_steps`, then retire only if the cell is clean (WR-04): a dirty cell stays in the map. [VERIFIED]

### Split (D-05), details found
- `release_detach(fh) -> Option<Handle>`: `take_handle`, lock cell, `write_handles -= 1` (no finalize), release the cell, `uncount(ino)`. Note the order change: `uncount` today runs after the finalize. `uncount` reclaims an orphan inode when the open count reaches 0 (`filesystem.rs:3059-3080`, `reclaim_inode` 3092-3108 retires the cell if `write_handles == 0`). After the split, an unlinked-while-open file with a busy finalize is reclaimed at detach and its dirty cell is dropped, which is right (its content belongs to a deleted inode). `finalize_released` then sees `retired` and returns `Ok`. Add a test (orphan + busy release). [VERIFIED: 3059-3108]
- `finalize_released(ino) -> (Result<(), i32>, Option<Lsn>)`: as D-05. The `Release` record is appended in the hold that retires the cell, with the time of the first attempt (captured once).
- `handle_release` keeps its meaning (one try, EIO on busy); built from the two steps. `test_release` / `release_logged(ino, fh, time)` keep their signatures.
- A read-only handle: detach only (no cell).
- `follow` (view) mounts: the early return at `4605-4620` stays.

### The park item (D-06) - what the park cannot do today
Read `retry.rs`:
- An `Item` ends at `Patience` `Deadline | Stalled` (`retry_loop` 632: `give_up_head` at 652 and 680). `Stopped` makes the head due at once with one last attempt (`pick`, 565-575). A park **close** alone does not make an item due and does not end it; `close_and_drain` waits for the queue to empty and aborts the process after `DRAIN_WAIT` with no progress (`fuse_callbacks.rs:400-410` -> `std::process::abort()`). [VERIFIED]
- So a release item needs an `endless` mode [ASSUMED: a `Parked::endless(&self) -> bool`, default false, or an `Item` field]: on `Stalled`, count `busy_limit` once, print one line with the inode, and restart the `Patience` (`Patience::start(...)`; there is no reset method) instead of `give_up_head`; on `Stopped` keep the existing one last attempt and then `give_up()` (which for a release only prints a line and leaves the dirty cell); on `closed` treat the item as stopped (one last attempt then end) so `close_and_drain` ends. Weight 0 means `admit` never blocks (`retry.rs:343`).
- The reply goes out at once when the item is parked (D-06): add a variant of `retry_or_park` (or a flag) where the first attempt's busy result calls `reply.ok()` first and parks an item whose `done` is a no-op. For the `park_behind` branch (the inode already has parked items) the reply is also `Ok` at once. `serve` cannot tell a gate-wait `EIO` from a handler `EIO` (`serve` returns `T::fails(EIO)`, `fuse_callbacks.rs:140-150`): the release first attempt must call `fs.gate_shared_bounded()` itself and treat `Err(_)` as "busy, nothing detached yet", the `Ok(guard)` path runs `detach (once) + finalize_released` and decides busy by `r.is_eio() && take_store_busy()`.
- "Detached" flag: the item keeps `detached: bool`; the parked attempt runs `if !detached { release_detach; detached = true }` then `finalize_released(ino)`. A test makes the detach a no-op second time (pitfall 3).
- Hand-back: D-07: `HandBack::enter(park.slot_yield())` around the first attempt and each parked attempt, as `retry_or_park` does (`retry.rs:856-860`; the parked attempt at `retry.rs:763-766`). The release sentences to rewrite are listed in D-07 and in `retry.rs:1-50`, `docs/design/request-handling.md`.
- Loom: the park has loom models at the end of `retry.rs`; `scripts/safety/model.sh` must run when `pick`, `retry_loop` or `close` change (D-27).

### Gate wait of release and releasedir (SC5)
`gate_shared_bounded` (`filesystem.rs:2492-2535`): with no deadline it returns early `hold_shared_until(&self.commit_gate, &self.gate_wake, None)`, a plain wait (comment: "a release that gives up would leave its handle open"). Change: remove the early return; make `deadline` an `Option` passed to `Patience::start(self.content(), self.stall_limit(), deadline)` (the signature already takes `Option<Deadline>`, `request.rs:299`). At the stall it counts `gate_deadline`, at a stop nothing (same tail, 2523-2532). The caller of a no-deadline wait then gets `Err(EIO)` and parks the whole release (nothing detached yet). [VERIFIED]

`release_dir_handle` (`filesystem.rs:6131-6143`) touches `dir_cursors` (a `Rank::Short` mutex, `1424, 1622`) and, on a `follow` mount, `handles.dir_views` and a view drop. The commit cut never reads `dir_cursors` (grep: only `filesystem.rs:6106, 6124, 6142`). Cell and stripe locks are the only ranks that need the gate (`sync.rs:18`). So: keep the gate wait (it now has the stall limit and the stop flag, as SC5 says), and when it ends with no gate, **free the handle with no gate** (no park, no leak). This is the discretion choice of CONTEXT, and the test is: a `releasedir` with a held exclusive gate ends at the stall limit (`gate_deadline` +1) and the handle is gone; a stop ends it at once, no clock move. [VERIFIED: grep dir_cursors; ASSUMED: the follow-view drop is safe with no gate, because a follow mount is read-only (`refuses_changes`); the planner should read `follow.rs` once before using it]

### Tests of SC1 (D-09) - names and rig
In `patient_wait_tests.rs` (rig `slow_mount_with(Tuning{..})`, `Helpers`, `upload_script`):
1. `rel01_a_release_on_a_busy_store_frees_its_handle_once_and_finishes_later` - file written and closed while uploads are held; `release_request` returns at once (reply `Ok`, no clock move); the park holds one item; uploads end every 59 s for several rounds; the item finalizes; a new mount reads full content. Red on base: reply is `EIO` and the cell stays dirty.
2. `rel01_two_releases_of_one_inode_finish_in_order` (two handles; park FIFO; the `Release` record count).
3. `rel01_a_release_then_a_new_open_and_write_of_the_same_file` (pitfall 3: bytes and `write_handles`).
4. `rel01_a_second_detach_is_a_no_op` (unit, `filesystem.rs` tests).
5. `rel01_orphan_release_on_a_busy_store` (unlink while open).
6. `sc5_*`: gate wait stall and stop for release and releasedir (above).
Retry-queue unit tests in `retry.rs` tests with the `Fake` parked type: an endless item survives the stall and is counted once per period; a stop gives one last attempt; a close ends it.

## Replay design (REL-02, SC2)

### Today (read, `oplog.rs`)
- `replay_log` -> `Replayer::feed/step`, `finish`, then `note_replayed(last)` (`oplog.rs:236-258, 311-324, 330+`). Arms: `Create`, `Mkdir`, `Mknod`, `Symlink`, `Link`, `Unlink`, `Rmdir`, `Rename`, `Setattr`, `Setxattr`, `Removexattr`, `Write`, `Flush`, `Release`, `Truncate`.
- `Write` arm: `handle_open(O_RDWR)` failing counts `skipped` and returns `Ok`; `handle_write` failing is `Err(bad("write"))` (no retry). `Flush` uses `handle_flush`, which is already `busy_retrying`. `Release`/`Truncate`/`finish` call `handle_release` with no retry (`finish` collects the error, #793).
- Replay runs before the pool and park (`mount.rs:311-345`), so it uses `retry_busy`.

### Design
- `Op::Write`: `handle_write_retrying`-style loop around `handle_write` (a busy write applied nothing: [CITED: ARCHITECTURE.md Design 2c, handlers.rs:684-689 doc of `handle_write_retrying`]).
- `Op::Release`, `Op::Truncate` (release half), `finish`: `release_detach` once, then `retry_busy(.., |r| finalize_released(ino) is a busy EIO)`; at a give-up return an error that names the inode and the reason (`GaveUp::Stalled`: "the store made no progress for <stall_limit>"; `Stopped`: "the replay was stopped; the write log replays at the next mount"; D-11, D-12). `finish` must handle all handles before it returns the first error, as today.
- Every other arm that can put gets the same retry; a busy error today is `Err(bad(..))`, which fails the mount start at the first busy result. After the change it fails only at the stall.
- A nuance that limits what the retry adds in production: after Phase 70, the engine put already waits while uploads end and returns `Busy` only after the stall limit (or at a hand-back, which replay has not). `retry_busy` starts its `Patience` before the first attempt (`handlers.rs:610`), so when an attempt waited a whole stall limit with no progress the retry gives up at once; when progress came in the middle of a long attempt, one more try runs. So in production the visible change is: the mount start no longer fails on a hand-back or a short busy result, and a give-up is typed and counted. [VERIFIED: handlers.rs:606-672, retry_or_park/`Patience::start`] The planner must not promise more than this in the docs.
- `replay_log` returns `Result<_, String>`; to carry "busy" for exit 75 return a small typed error (the busy marker of Q2) or keep the `String` and add a `busy: bool` field next to it in an error struct [ASSUMED].

### The two named checks of D-10
1. `Op::Truncate` arm: `handle_open(fs, ino, O_RDWR | O_TRUNC)`; any non-`Ok` result is `skipped += 1; return Ok(())` (`oplog.rs:437-441`). `open_logged` with `O_TRUNC` calls `setattr_size_open(&mut g, 0)`, which runs `g.run_step(|| self.meta.prepare_manifest(&[]).map_err(manifest_err))` (`filesystem.rs:5339-5347`). `manifest_err` maps a busy put to `EIO` with the busy mark. So an open that ends busy is counted `skipped`: the truncate is **not applied**, the following `Write` records apply on the old content, and `note_replayed` marks the log replayed. By reading this is a data-corruption path. Whether the put of the empty manifest node can wait for a slot on a real store is **not known**: the node `[]` is probably deduplicated by earlier puts. [VERIFIED: oplog.rs:437-441, filesystem.rs:5339-5347; ASSUMED: dedup] Red test, `crates/slicefs/src/mount.rs` tests next to `a_busy_store_at_the_last_release_of_a_replay_loses_no_data` (line 4791): `a_busy_open_with_o_trunc_in_a_replay_truncate_record_is_not_skipped`. Log: create, write 3000 noise bytes, release, `open(O_TRUNC)` + write 10 bytes, crash. Rig as #793 (`ReplayHook`, `crash_with_an_open_file`-style helper that also does the truncate, `fill_to_the_cap`). Expected after the fix: the replay waits and the final content is the 10 bytes; red on base: the old bytes survive. If the empty-node put never waits, make the arm strict instead of only retrying: a failed `O_TRUNC` open with `ENOENT` is skipped, any other errno (EIO) fails the replay. Test that part with a forced error (a `ReplayHook` pack write that fails). If a red test shows a loss on the phase base, open a bug issue the same day (owner rule).
2. `Op::Setattr` arm: `handle_setattr(..)` not `AttrResult::Ok` is `Err(bad("setattr"))` (`oplog.rs:395-402`). A size change can put. A busy setattr fails the start at once today; it must retry. Red test: `a_busy_setattr_size_in_a_replay_waits` (same rig; size change after writes).

### EVID-03 / EVID-04 status
- EVID-03: test `mount::tests::a_busy_store_at_the_last_release_of_a_replay_loses_no_data` exists and passes (`crates/slicefs/src/mount.rs:4791`). The loss was real (#792), fixed by #793, released in v2.8.1. [VERIFIED: mount.rs:4780-4800; 67-VERIFICATION.md line 61]
- EVID-04: the test `a_busy_manifest_page_put_installs_no_zero_digest` exists in this worktree at `crates/slicefs-cli/tests/store_busy_tests.rs:514`. The ZERO-digest bug was issue #830, fixed by PR #831, merged 2026-12-24, released in v2.9.1. The conditional item of the roadmap is done: **nothing to do in this phase.** `manifest_err` still sets the busy mark for `Io` (`filesystem.rs:335-340`). [VERIFIED: store_busy_tests.rs:514; 67-VERIFICATION.md line 62]

### Tests of SC2 (D-13, D-20 style)
`rel02_a_replay_waits_on_a_busy_store_through_five_rounds` (held uploads end every 59 s; the start finishes; full content). `rel02_a_replay_with_no_progress_fails_at_the_stall_and_keeps_the_log` (error text names the inode and the stall; `note_replayed` not called; next start with a free store gives full content: reuse the structure of the #793 test). `rel02_recover_pending_waits_with_the_configured_stall_limit` (WR-05: `stall_limit = 7 s` in `RecoverOpts`; a mutation that passes the default is red). `rel02_a_stop_ends_the_replay_at_once_and_keeps_the_log` (pitfall 5; `stop_flag().stop_process()`).

## Commit design (REL-03, SC3)

### What each caller does today
- `root commit` on a mount: `ctl.rs:commit` takes `fs.hold_head()` at the start (`ctl.rs:592`), calls `commit_timer::commit_now(fs, &fs.commit_gate(), message, &head)` (`ctl.rs:610`) and maps `Err(e)` to `format!("commit failed: {e}")` (a string). [VERIFIED]
- The commit after replay: `recover_pending` calls `meta.begin_commit_with(..).and_then(|p| meta.finish_commit_outcome(p))` directly (`mount.rs:326-334`); no cut of the file system, no gate (the recovery file system has no requests).
- The final commit: `shutdown()` -> `test_destroy` -> `meta.commit()` (`filesystem.rs:4479-4486, 6569-6603`); `final_commit_ok` bool.
- Timer: `timed_commit` (`commit_timer.rs:63`), no retry (out of scope).

### `commit_retrying` design
`commit_timer::commit_retrying(fs, what, unit) -> Result<T, MetaError>` [ASSUMED name]: a loop around `retry_busy`-like logic, `failed = |r| matches!(r, Err(MetaError::Busy{..}))` plus the busy mark. Gives up with `MetaError::Busy` only at `GaveUp::Stalled` (and `Deadline` is not used: no request scope). `Stopped` and `ShutDown` give-ups are not `Busy` for a `root commit`; for the final commit they do not occur (see P2).

Pitfalls found that block a plain `retry_busy(.., timed_commit, Result::is_err)` (the stress harness does exactly that, `stress_harness.rs:1088`):
- **P1 `shutdown()` holds the gate across the final unit.** Restructure (above).
- **P2 `retry_busy` gives up at `ShutDown` and at `Stopped`.** `give_up` checks `fs.is_shut_down()` first (`handlers.rs:616-619`: `if fs.is_shut_down() { return Some(GiveUp::ShutDown) }`), and `Patience::check` reads the stop flag before the count (`request.rs:326-331`). `shutdown()` sets `shut_down` before the unit and `destroy` sets the own stop flag before the drains (`fuse_callbacks.rs:388-390`). So the final-commit retry needs a variant that ignores both: a flag on `Patience` (`heed_stop: false`, new constructor) and a parameter on `retry_busy`'s give-up closure [ASSUMED]. Keep `retry_busy`'s public signature (D-04): add `retry_busy_with(fs, what, opts, attempt, failed)` and make `retry_busy` call it with the default options. `pause_ends` must also ignore the stop for this caller (`handlers.rs:674`).
- **P3 rank assert.** `retry_busy` asserts `held().is_empty()` before a pause (`handlers.rs:646-650`). `root commit` holds `Rank::Head` (`sync.rs:209-214`). The option struct carries `allow: &[Rank]`; the assert accepts exactly `[Rank::Head]` for the commit caller (D-03).
- **P4 swallowed pre-gate sync.** `let _ = fs.content().sync();` (`commit_timer.rs:104`; also `filesystem.rs:4861`). After Q3 this sync can return Busy at the stall. Return `MetaError::Busy` from it (via the one mapping function), non-busy errors stay swallowed as today.
- **P5 `MetaError::Busy` must come out of the commit** (Q1 table), else `failed(&r)` never matches and the typed busy error is `Corrupted`.
- **P6 stale busy mark.** A busy that was swallowed (`let _ = sync()`) leaves the thread mark set; a later real error would look busy. Classify the commit by the typed variant, and clear the mark at the start of each try (`retry_busy` does that: `clear_store_busy()` at the loop head, `handlers.rs:634`).
- **P7 the three results lose their type on the way out:** `ctl.rs` string reply, `recover_pending` strings, `StopReport` bool (Q2 table).

### Whole-commit retry after a made cut: why it should be safe, and what to prove (SC4)
`PreparedCommit` has a `Drop`: `if !self.done { self.store.requeue_all(self.installed) }` (`store.rs:226-232`), so a prepared commit that is dropped re-queues the taken trees for the next commit. A try that fails before `commit_head` leaves the old head. The second try cuts the journal again: `begin_commit_with` calls `wal.cut()` (`store.rs:1198-1205`) and relogs RAM-only bytes into the new generation (`filesystem.rs:4940-4990`). So after two tries the journal holds the relog of try 1 (generation N+1) and of try 2 (N+2). A crash between them replays N, N+1 and N+2 in order: `Write` and `Setattr` records are idempotent by offset and size, but this is the point to prove, not to assume (research flag E of the milestone). [VERIFIED: store.rs:226-232, 1176-1205; filesystem.rs:4915-4990]

### SC4 crash test (D-19) - design
Where: `crates/slicefs-cli/tests/crash_inproc/` (`fault.rs` hook, `control.rs` round shape, `oracle.rs` check, `main.rs` `run_round`).
- Today `HostFault` halts after a stop (`halt` loops on `clock.sleep(poll)` until `release`, `fault.rs:150-160`); it has no "hold then let go" mode. Add `HostFault::hold_packs(bool)` (new, test code only): while on, a pack write of host A (`packs.write`, `packs.write_shared`, `fault.rs:262-270`) sleeps on the shared `ManualClock` in `poll` steps and then goes on to the inner object when the hold ends (the halt returns an error; the hold must not). This is a real engine stall: the put waits for a slot while the held writes keep both slots full, and `slot_stall` ends it with `Busy` on the shared manual clock (virtual time only).
- Round `commit_retry_after_a_made_cut_loses_no_acknowledged_data` (new function in `main.rs` or a new `commit_retry.rs` module): (1) host A writes files, fsyncs one (acknowledged); (2) hold pack writes; the load calls `commit_retrying` directly on A's file system (public in `slicefs_cli::commit_timer`) on its own tracked thread; (3) the pre-gate sync and the cut pass (the cut is made: use `Pause::CommitGateReleased` as the signal, `filesystem.rs` pause hook, as the g839 commit test does); the finish needs pack writes, so it meets the hold and ends `Busy` at `slot_stall`; (4) the hold ends after `slot_stall` + 1 s; the retry runs the second whole commit; the stop fires at a visit of the second try: `StopAt::Visit { class: Class::PackWrite | Class::CommitSwap, n }` seeded over the visits of the finish (the `seeds.rs` plan style); (5) host B takes over after `expire` (`HostB::start`), replays, and `oracle::check_tree` checks the tree against the journal; add the explicit asserts: each fsynced byte reads back, the branch head is a whole commit (B's `mount::start` has no error and a `root list` shows a commit that reads), and the next mount replays with no error.
- Red first: before `commit_retrying` exists the first busy ends the commit with an error and no second try happens; the assertion "a second try's pack write was visited" is red on the base.
- Linux: `SLICEFS_TARGET_VOL=slicefs-target-4026934643 scripts/docker-linux-test/run.sh crash-inproc [test-args]` (run.sh header, VT-04). [VERIFIED: run.sh usage lines]

## SC6: the manual-clock pause of the stress harness final commit
`commit_loop_every` ends with one more commit after the stop (`stress_harness.rs:1064-1126`): `stop.wait(every)` returns `stopped = true`, then the loop runs `retry_busy(&self.fs, "commit", || timed_commit(..), Result::is_err)`. On the manual clock a busy pause is `pause_watch` on a clock nobody moves; the workers are already done and the main thread is in `committer.join()` (`stress_harness.rs:1416-1428`). The debug session recorded this as a latent hazard (`69-stress-harness-abort.md`, "latent_hazard_not_fixed"). Fix (D-21, test code only): replace `committer.join()` of the final stage by `manual.advance_until(STEP, bound, || committer.is_finished())` when the clock is manual (`ManualClock::advance_until`, `manual_clock.rs:420`: it checks the condition first and moves the clock only while the thread runs, so a free store costs zero clock movement and the existing assert `virtual_time < SLOT_YIELD` is unaffected because `virtual_time` is read before the stop, line ~1385). Use the real `join` for real-time runs. Test (new, `stress_harness.rs`): a run with a backend wrapper that holds pack writes at the final commit and releases them after N virtual seconds (use the style of `SlowBackend`/`MemShared::hold_writes` wrappers; do not add a switch to `MemShared`, the storage inventory counts them): (a) busy for N tries then free -> `Ok`; (b) no progress -> `Busy` at the stall limit; (c) the stall watchdog does not fire (`stall_watchdog` line, `stress_harness.rs:339`). Mutation: remove the driver -> the test times out at its real-time bound (virtual `advance_until` never runs) and the watchdog line names "stage FinalCommit".

## SC7: `g839` under load (#842)

### What the tests are
`g839_the_end_of_a_commit_wakes_a_gate_wait_behind_it_with_no_clock_move` (`patient_wait_tests.rs:1044-1086`): a shared hold on the test thread; a thread runs the real `timed_commit`; the test waits `rt::until(.. gate.try_read().is_err())` (10 s real, `rt::EVENT` = 10 s, `patient_wait_tests.rs:52`) for the commit to queue; a gate waiter; the shared hold drops; the test waits `rt::within(&rx)`; then lets the commit go (`got_tx`) and waits `rt::within(&commit_rx)` (10 s). Failure texts seen (D70-04-2): "no event: the commit waits for the gate (no new reader gets in)" and "the commit ran: Err(Timeout)". Rate at 6 module processes in parallel: 17 of 114 and 16 of 120; at 4 in parallel: 2 to 3 in 120 to 160 (`deferred-items.md`, table). [VERIFIED: patient_wait_tests.rs:1044-1086; deferred-items.md]

### Candidate causes (MEDIUM, to be proved; there are two arms and the first text needs its own explanation)
The rig of that module is `rig()` (`patient_wait_tests.rs:127-139`): `chunk_store::engine::dir_store(dir.path())`. `dir_store` is `dir_store_with(path, FileSync::Full)` (`crates/chunk-store/src/engine.rs:264-273`), which makes real disk syncs. The commit in this test is a real `timed_commit` on that store, so its pre-gate `content().sync()`, its object sync and its head write (`finish_commit_outcome`: `cs.sync()`, `pre_root_sync`, `commit_head`) run real `fsync` calls on the thread of the commit, off the clock, under the load of 6 module processes. This is the same class as `69-stress-harness-abort.md` (cause (1): `common::new_fs_on` opened the journal with `FileSync::Full` while the App said `FileSync::Skip`; the cure was `FileSync::Skip` and a per-thread sync count that the run asserts is zero, `stress_harness.rs:1452-1465`) and `70-eng03-big-chunk-flake.md` (work of the rig that is off the clock under parallel load). Both failure texts fit: the commit thread's work before the gate and its whole commit are bounded by `rt::EVENT` (10 s) in real time, and disk syncs on a loaded macOS disk take seconds. **This arm explains the second text (`Err(Timeout)` on `commit_rx`) well: the commit's finish does real object syncs and a head write. It explains the first text ("no event: the commit waits for the gate") only if the pre-gate `content().sync()` has a pack to write.** Whether it has one is not known: the commit thread does `hold_head`, `is_shut_down`, `content().sync()` (a flush of the open packs; nothing to do when no object was put), `pause`, `clock.now()` and then `gate_exclusive()`. The rig puts content only if `DictMetadataStore::new` or `SliceFsFilesystem::new` stores an object (not read). The instrumentation in step 3 must tell.

**Arm B (CPU starvation).** The module has 79 functions and 41 `#[test]`s; libtest runs them in parallel threads, and `rt::until` / `rt::within` busy-wait with `std::thread::yield_now()` for up to 10 s of real time (`patient_wait_tests.rs:55-62`). 6 module processes at the default thread count can saturate the CPUs with spinning waiters, so a spawned thread (the commit thread) can need seconds to reach its gate queue. This explains the first text with no disk work at all. The ENG-03 session also shows that on this host not only `fsync` but `open`, `mkdir`, `pwrite`, `close` and `rename` took seconds under 4 to 6 processes (`70-eng03-big-chunk-flake.md`, evidence lines 70-80), so `FileSync::Skip` alone may not cure it: a rig with **no disk at all** (an in-memory `MemShared` backend wrapped in the test file) is the second falsification arm. The other tests of the module that use `slow_mount` already use `FileSync::Skip` (`patient_wait_tests.rs:1604`) and a clock track around the inner pack write (the ENG-03 fix).

Why the other two g839 tests and the other 5 tests of the module do not fail as often: they never run a real commit.

### How to prove it (red evidence first, D-22)
1. Open the debug session `.planning/debug/842-g839-under-load.md` (GSD debug, the format of `839-gate-wait-clock-stops.md`).
2. Build the module test binary once; run the loop with a bounded runner (no unbounded `until`): `xargs -P 6` over 120 or more runs of `<bin> patient_wait_tests:: --test-threads=<default>`; each run in its own temp dir; collect the failing test names and texts; wall-clock cap per run (a `timeout`), and a total cap. Record machine load. Expected on the base: failures in the 10-15% range.
3. Instrument (temporary, removed after): in the commit thread of the failing test record `std::time::Instant` at spawn, at the end of `content().sync()`, at the gate queue, and `storage::syncs_on_this_thread()` before and after (`crate::storage::syncs_on_this_thread`, `crates/storage/src/local.rs:39-47`), and print them at the failure. If the real time inside those calls is above 5 s in each failing run and `syncs > 0`, the cause is proved.
4. Falsification arms, each its own 120-run loop at 6 in parallel: (a) `rig()` with `dir_store_with(dir.path(), FileSync::Skip)`; (b) `rig()` on an in-memory backend (no disk); (c) arm (b) plus blocking event waits in place of the `yield_now` spin of `rt::until` for this module (a `Condvar` or channel wait with the same 10 s `rt::EVENT` bound). The arm that gives 0 failures names the cause; if (a) gives 0 failures, the disk sync is the cause; if only (b) or (c) does, the cause is real file I/O or CPU starvation. If none does, the hypothesis is false: sample the threads (`sample` on macOS) at a failure as the ENG-03 session did.
5. Guard test (red on base): `rig_a_commit_makes_no_disk_sync`: run `timed_commit` on the rig on one thread and assert `storage::syncs_on_this_thread()` delta is 0 (the pattern of `stress_harness.rs:1452-1465`).
6. Mutation: restore `dir_store(..)` -> guard test red.
7. Proof of SC7: at least 120 whole-module runs at 6 in parallel, 0 failures of any g839 test; the other two #842 tests (`e2e_a_parked_write_on_a_mount_with_slow_uploads_completes_and_reads_back`, `store_host::tests::a_commit_with_no_ref_is_refused_while_several_roots_are_mounted`) are watched in the same loops; a failure seen gets a fix or its own issue the same day.
Do not raise `rt::EVENT`. #843 is in scope only if step 3 shows the wait is in the upload-thread window.
Check first: does any test of the module need `FileSync::Full` or a real disk (a crash or durability test)? `rig()` is used by `Rig` consumers only. [ASSUMED: read the `rig()` users before changing]

## Architecture Patterns

### System Architecture Diagram

```
FUSE request thread ──release──► release_request
   │                              ├─ gate_shared_bounded (stall + stop, no deadline)  ── Err ─┐
   │                              ├─ release_detach(fh)  (once)                               │
   │                              └─ finalize_released(ino)  ── busy ─► reply Ok ──► RetryPark item (weight 0, FIFO per inode,
   │                                                                                 endless: counts busy_limit per stall period,
   │                                                                                 ends when finalized / stop / park close)
   │                                                                                 gate wait gave up ◄───────────────────────────────┘ (item with detached=false)
ctl `root commit` ──hold_head──► commit_retrying ──► loop { pre-gate content().sync() (Busy ► typed)
final commit (shutdown) ───────►        │              gate_exclusive { cut with HandBack(zero) } drop gate
commit after replay (mount start) ─►     │              finish (sync, node puts, commit_head) }
                                         │   Busy ► pause_watch (no lock; Head allowed) ► whole commit again
                                         └── give up at stall ► MetaError::Busy ► (ctl Outcome::Busy | StopReport busy | recover error)
                                                                                      ► CLI exit_code ► 75
mount start ─► replay_log ─► per record retry_busy (Write, Release, Truncate, Setattr, finish) ─► give up ► error keeps the log
Writer::flush ─► flush_turn (claim failed pack | LeaseLost | stall ► Error::Busy) ─► chunk-store slot_busy ─► MetaError::Busy (one mapping fn)
```

### Recommended structure of the change
```
crates/slicefs-traits/src/metadata.rs      MetaError::Busy + #[non_exhaustive]
crates/chunk-store/src/lib.rs              StoreWaitTimeout keeps the limit; one accessor
crates/storage-engine/src/writer.rs        flush_turn (bound of flush waits)
crates/metadata/src/store_io.rs            the one mapping function; used at store.rs, pmap.rs, closure.rs, xattr.rs
crates/slicefs/src/filesystem.rs           release_detach / finalize_released; gate_shared_bounded; errno arms; shutdown loop
crates/slicefs/src/retry.rs                endless release item; closed makes it due
crates/slicefs/src/fuse_callbacks.rs       release_request / releasedir_request
crates/slicefs/src/handlers.rs             retry_busy_with options (heed_stop, shut-down, allowed ranks)
crates/slicefs/src/commit_timer.rs         commit_retrying
crates/slicefs/src/oplog.rs, mount.rs      replay on retry_busy; recover_pending
crates/slicefs/src/ctl.rs                  Outcome::Busy
crates/slicefs-cli/src/cmd/mod.rs          exit_code + EX_TEMPFAIL
```

### Don't hand-roll
| Problem | Don't build | Use instead | Why |
|---------|-------------|-------------|-----|
| No-progress rule | a new timer or counter | `Stall` / `Patience` | one rule (D-01) |
| Blocking retry | a loop with a retry count | `retry_busy` (with options) | pause, counters, shared |
| Request retry | a thread of its own | `RetryPark` | FIFO per inode and `close_and_drain` exist |
| Gate wake | a poll loop | `GateWake` | #839: a poll costs 35,000 clock stops |
| Hand-back | a field in the error | `HandBack` scope | DI, thread-local, RAII |
| Exit code | a `match` on the error text | a typed error walk | text is not an API |

## Common Pitfalls (new ones found; P1-P7 are in the commit section above)

- **P8 order change of `uncount`** (release section): detach before finalize reclaims an orphan early; test it.
- **P9 `serve` cannot tell a gate-wait EIO from a handler EIO.** The release entry needs the gate result. Two source-scan tests restrict who may take the gate: `crates/slicefs-cli/tests/reply_after_locks.rs` (`GATE_FNS = ["serve", "init"]`, `REQUEST_CALLBACKS: usize = 31`; it matches `gate_shared(` and `gate_shared_bounded(` text in `fuse_callbacks.rs`) and `crates/slicefs-cli/tests/no_take_out.rs`. So put the "gate gave up" result into a `serve` variant (for example `serve_or_gave_up` that returns `Result<T, GateGaveUp>`; add its name to `GATE_FNS`) or call a helper that lives inside `serve`; do not take the gate in `release_request` directly, or update those two tests on purpose. [VERIFIED: reply_after_locks.rs:1-30, 59-64]
- **P10 the park never ends an item at a park close without a stop flag** and `close_and_drain` aborts the process after `DRAIN_WAIT`: the endless release item needs "closed means last attempt".
- **P11 replay `Patience` starts before the first attempt**: an attempt that already waited a whole stall gives up at once; do not claim more wait than that.
- **P12 `ChunkStore::close` sets `closing` before its flush**: a `flush` that reads `closing` ends its own close with `Stopped`.
- **P13 `rig()` real disk syncs** (SC7).
- **P14 the commit trailer.** The owner rule (memory: commit trailer Opus 5.5, every commit, also by subagents) and Phase 70 plans end each commit with the `Co-Authored-By: Claude Opus 5.5` line that `70-01-PLAN.md:87` gives (with its noreply address; copy that line). The system reminder of this session shows another model name. The owner rule wins: the planner states the Phase 70 trailer in the Tooling facts block. [CITED: 70-01-PLAN.md:87]
- **P17 a zero hand-back makes a busy put under the cut the normal case, and `NodeWriter::put_with` returns `ObjectKey::ZERO` on an error** (`store_io.rs:181-191`: it keeps the first error in `failed` and gives `ObjectKey::ZERO` to the caller). The commit fails at `w.result()?` (`store.rs:1337`) before any install, so a ZERO key does not reach a root today, but this is the #830 class (a ZERO digest installed). Every new busy exit must keep that order: check `result()` before an install. Add to the sustained-writes test a full read-back of every file after the commit and after a new mount (content equal, no ZERO digest: the `a_busy_manifest_page_put_installs_no_zero_digest` check of `store_busy_tests.rs:514` as a model). [VERIFIED: store_io.rs:181-191; store.rs:1337]
- **P15 no raised timeouts or retry counts**; `rt::EVENT` stays 10 s.
- **P16 docs generated from `--help`**: change `cli.rs` consts, regenerate `commands.md`, and update the help unit tests (`cli.rs:1590-1608`).

## Code Examples

```rust
// The final-commit unit, outside the gate between tries (sketch, names are [ASSUMED]).
let opts = RetryOpts { heed_stop: false, heed_shutdown: false, allow_ranks: &[], ..RetryOpts::default() };
match handlers::retry_busy_with(fs, "final commit", opts,
    || { let _op = fs.gate_shared(); fs.final_unit_once() },   // gate taken inside the try, dropped before the pause
    |r| matches!(r, Err(MetaError::Busy { .. }))) {
    Retried::Done(r) => r,
    Retried::GaveUp { last, why: GiveUp::Stalled, .. } => last, // already MetaError::Busy; `busy_limit` was counted
    Retried::GaveUp { last, .. } => last,
}
// Source of the loop shape: crates/slicefs/src/handlers.rs:606-672 (retry_busy).
```

## State of the Art
| Old | Current | When | Impact |
|-----|---------|------|--------|
| a busy store was `Corrupted` inside a commit | typed `MetaError::Busy` | this phase | exit 75, no downcast |
| `flush` waits for ever | `flush` ends with Busy after `slot_stall` with no progress | this phase (Q3) | release note item |
| release gives EIO on busy | release replies Ok and finishes in the park | this phase | `limits.md` sentence changes |
| replay fails the start at the first busy result | waits while the store makes progress | this phase | |

## Runtime State Inventory
Not a rename or migration phase. Omitted. (No store format change: format 11 is frozen. The only new wire value is `Outcome::Busy` on the control socket; no on-disk byte and no write-log record changes.)

## Environment Availability
| Dependency | Required by | Available | Version | Fallback |
|------------|-------------|-----------|---------|----------|
| cargo | all tests | yes | `~/.cargo/bin/cargo` | none |
| docker (OrbStack) | Linux suite, `crash-inproc` | yes (`/usr/local/bin/docker`) | not probed | none (needed for D-27) |
| gh | `gh workflow run safety.yml` | yes | not probed | none |
| python3 | `scripts/docs-check.py` | yes | system | none |
| rustup on PATH for `scripts/safety/*.sh` | clippy, model | needs `PATH="$HOME/.cargo/bin:$PATH" RUST_STABLE=stable` | - | none |

## Validation Architecture

### Test Framework
| Property | Value |
|----------|-------|
| Framework | Rust `cargo test` (libtest); loom models (`scripts/safety/model.sh`); the in-process crash suite (`crates/slicefs-cli/tests/crash_inproc`) |
| Config | none; `Cargo.toml` per crate |
| Virtual time | `storage_engine::ManualClock` (`advance`, `advance_until`, `drive`, `stops`); no real sleeps (owner rule). A real-time wait needs a `// real time: <class>: <reason>` line (`watchdog`, `event-poll`, `event-wait`) on the line before it |
| Quick run (per unit) | `~/.cargo/bin/cargo test -p slicefs --lib patient_wait_tests::<name>` and `... -p slicefs --lib retry::tests` |
| Full per crate (each < 600 s, never one four-crate command) | `~/.cargo/bin/cargo test -p storage-engine`; `-p chunk-store`; `-p metadata`; `-p slicefs` (background with a bounded wait if above 600 s); `-p slicefs-cli` |
| Specific binaries | `-p storage-engine --test upload_slots`; `-p chunk-store --test upload_slots`; `-p slicefs-cli --test store_busy_tests --test patient_waits --test stress_harness --test crash_inproc --test coverage_boost_tests` |
| Linux | `SLICEFS_TARGET_VOL=slicefs-target-4026934643 scripts/docker-linux-test/run.sh test > <log> 2>&1; echo "exit=$?" >> <log>` with `run_in_background` and a bounded wait (cap 120 min); `... run.sh crash-inproc`; `... run.sh cli-test <file>` |
| Gates before each push | `scripts/time-inventory.sh --gate`; `bash scripts/storage-inventory.sh --gate`; `scripts/fault-ledger.sh --strict`; `PATH="$HOME/.cargo/bin:$PATH" RUST_STABLE=stable scripts/safety/clippy.sh`; `PATH="$HOME/.cargo/bin:$PATH" RUST_STABLE=stable scripts/safety/model.sh` (when `retry.rs`, the gate wake or the park change) |
| Docs gates | `python3 -I scripts/docs-check.py selftest`; `python3 -I scripts/docs-check.py pages docs/user/*.md README.md`; `python3 -I scripts/docs-check.py index`; `python3 -I scripts/docs-check.py facts`; `~/.cargo/bin/cargo build -q -p slicefs-cli && python3 -I scripts/docs-check.py commands target/debug/slicefs`; `bash scripts/release/make-notes.sh --self-test` |
| Coverage gate | `gh workflow run safety.yml --ref "$(git branch --show-current)"`, then `gh run list --workflow safety.yml --branch "$(git branch --show-current)" --limit 1 --json databaseId,headSha,status,createdAt` (its `headSha` must equal `git rev-parse HEAD`); the log must show `COVERAGE floor=95.00 result=ok`; never lower `scripts/safety/coverage-floor.txt` |
| Tooling rules | no `cargo fmt`, no bare `git stash`, no `pkill -f`; foreground < 600 s; `bash` for `storage-inventory.sh` (no execute bit); `git grep` for tree-wide checks; if `target/debug/deps` has hundreds of thousands of files, `cargo clean -p <crate>` before suspecting a hang; do not add a fault switch to `MemShared` (inventories count them): wrap it in the test file. [CITED: 70-01-PLAN.md:85-95] |
| Commit trailer | the `Co-Authored-By: Claude Opus 5.5` line of `70-01-PLAN.md:87` (owner rule; see P14) |

### Phase Requirements -> Test Map
| Req | Behaviour | Level | Command | Exists |
|-----|-----------|-------|---------|--------|
| REL-01 | release frees handle once, keeps data, replies at once, finishes in park, order per inode | unit (`retry.rs` Fake item, `filesystem.rs` detach) | `cargo test -p slicefs --lib retry::tests` | no (Wave 0) |
| REL-01 | busy for several tries then free gives full content after a new mount | e2e (`slow_mount`) | `cargo test -p slicefs --lib patient_wait_tests::rel01_` | no |
| REL-01 / SC5 | gate wait of release and releasedir ends at stall and at stop | integration | `... patient_wait_tests::sc5_` | no |
| REL-02 | replay waits through rounds; no progress fails at the stall and keeps the log; next start full content | integration (#793 rig) | `cargo test -p slicefs --lib mount::tests::rel02_` | no |
| REL-02 | Truncate open busy not skipped; Setattr busy retried | regression (red on base) | `... mount::tests::a_busy_open_with_o_trunc_`, `a_busy_setattr_size_in_a_replay_waits` | no |
| REL-02 | `recover_pending` uses `opts.stall_limit` (WR-05) | integration | `... mount::tests::rel02_recover_pending_` | no |
| REL-03 | three callers: progress gives success, no progress gives `MetaError::Busy` (typed, not `Corrupted`) | integration | `cargo test -p slicefs --lib patient_wait_tests::rel03_` and `-p slicefs-cli --test store_busy_tests` | no |
| REL-03 | reader and writer not blocked while the retry waits; sustained-writes test | integration | `... patient_wait_tests::commit_retry_ends_with_success_while_writers_keep_the_slots_busy` | no |
| REL-03 / SC4 | whole-commit retry after a made cut loses nothing | crash suite | `cargo test -p slicefs-cli --test crash_inproc -- --exact commit_retry_after_a_made_cut_loses_no_acknowledged_data` | no |
| SC6 | busy final commit of the harness ends, watchdog silent | integration | `cargo test -p slicefs-cli --test stress_harness -- <name>` | no |
| SC7 | g839 green: 120 runs at 6 in parallel; rig makes no disk sync | loop + guard | `scripts/` loop runner (a script in the scratch area, not committed) + `cargo test -p slicefs --lib patient_wait_tests::rig_` | guard no |
| Q1 | `MetaError::Busy` from every commit path; errno arms; `coverage_boost_tests` asserts | unit + integration | `cargo test -p metadata`; `-p slicefs-cli --test coverage_boost_tests` | partly |
| Q2 | exit 75 per command; docs tables | unit (`exit_code`) + e2e (`root commit` process) | `cargo test -p slicefs-cli --lib cmd::`; `--test store_busy_tests` | no |
| Q3 | flush and sync end with Busy after the stall with progress waits; wakes keep (upload end, upload fail, lost lease, close) | engine integration | `cargo test -p storage-engine --test upload_slots flush_`; `-p chunk-store --test upload_slots` | no |

### Mutation list (each must turn one named test red; save output in a `71-NN-mutations.log` as Phase 70 did, with `# break:` lines and `RESULT M<n>: red`)
| # | Mutation | Expected red test |
|---|----------|-------------------|
| M1 | `release_detach` run twice (retry re-detaches) | `rel01_a_second_detach_is_a_no_op`, `rel01_a_release_then_a_new_open_and_write...` |
| M2 | `finalize_released` ignores `write_handles > 0` | `rel01_a_release_then_a_new_open_and_write...` |
| M3 | the release item ends at the stall (no `endless`) | `rel01_a_release_on_a_busy_store_frees_its_handle_once_and_finishes_later` (retry.rs unit: endless survives) |
| M4 | the release reply waits for the item | `rel01_...` (no clock move: reply at once) |
| M5 | park close does not make an endless item due | retry.rs unit: close ends it; destroy test |
| M6 | `gate_shared_bounded` keeps the early return for no deadline | `sc5_*` |
| M7 | releasedir gate-wait give-up leaves the handle | `sc5_releasedir_*` |
| M8 | replay `Write` arm without retry | `rel02_a_replay_waits_on_a_busy_store_through_five_rounds` |
| M9 | `Truncate` open busy counted `skipped` | `a_busy_open_with_o_trunc_...` |
| M10 | `note_replayed` called after a give-up | `rel02_a_replay_with_no_progress_fails...` |
| M11 | `recover_pending` passes the default stall limit | `rel02_recover_pending_waits_with_the_configured_stall_limit` |
| M12 | mapping function missing at `store.rs:1371` (content sync) | `rel03_*` typed busy for the commit (`Corrupted` seen) |
| M13 | pre-gate `sync()` busy swallowed again | `rel03_` no-progress case holds the gate (reader blocked) |
| M14 | cut hand-back `SLOT_YIELD` in place of zero | sustained-writes test (gate hold) |
| M15 | retry holds the gate between tries | `rel03_a_reader_and_a_writer_are_not_blocked...` |
| M16 | final-commit retry reads the stop flag or `shut_down` | `rel03_final_commit_retries_after_the_stop_flag` |
| M17 | `Busy` -> `Corrupted` again in `exit_code` input | exit-code unit test |
| M18 | `flush_turn` does not read `lost` | `flush_a_lost_lease_ends_the_waiting_flush` |
| M19 | `flush_turn` reads `closing` | `close_with_a_waiting_sync_ends_both` / close test |
| M20 | `Stall` restarts at no progress (limit off) | `flush_ends_with_busy_at_the_stall` |
| M21 | harness final commit without the driver | SC6 test |
| M22 | `rig()` back to `FileSync::Full` | `rig_a_commit_makes_no_disk_sync` |
| M23 | `Outcome::Busy` mapped to `Error` on the wire | root commit exit-code e2e |
| M24 | errno `Busy => EIO` arm removed (wildcard) | `coverage_boost_tests` variant asserts |

### Sampling Rate
- Per task commit: the named quick test of the task.
- Per wave merge: `cargo test -p <changed crate>` for each changed crate, one command per crate, each under 600 s; the gates script block above.
- Phase gate: Linux suite `exit=0` and no `test result: FAILED`; `COVERAGE floor=95.00 result=ok` on the final head; SC7 loop (120+ runs at 6 parallel) green on the final head; `docs-check` all modes.

### Wave 0 gaps
- [ ] `patient_wait_tests.rs`: `rel01_*`, `sc5_*`, `rel03_*`, `commit_retry_ends_with_success_while_writers_keep_the_slots_busy`, `rig_a_commit_makes_no_disk_sync` (red logs saved under `71-01-red-*.log`).
- [ ] `mount.rs` tests: `rel02_*`, `a_busy_open_with_o_trunc_...`, `a_busy_setattr_size_in_a_replay_waits`.
- [ ] `crash_inproc`: `HostFault::hold_packs` and the SC4 round.
- [ ] `stress_harness.rs`: the SC6 test and its backend wrapper.
- [ ] `storage-engine/tests/upload_slots.rs`: `flush_*` tests (stall, progress, lost lease, close, failed pack).
- [ ] `cli` tests of the exit code per command.
- [ ] The SC7 loop runner (a shell script kept outside the repo or under `scripts/` if the owner wants it).

## Security Domain
`security_enforcement` is not set to false in `.planning/config.json` (only `nyquist_validation: true` is present), so it applies.
| ASVS category | Applies | Control |
|---------------|---------|---------|
| V2/V3 auth, session | no | - |
| V4 access control | yes (ctl socket) | the existing request-owner check (`ctl.rs`, "belongs to another user"); the new `Outcome::Busy` adds no new input |
| V5 input validation | yes | the ctl reply is parsed by `serde`; an unknown variant fails the parse, never a panic. The busy text goes to stderr as a message only |
| V6 cryptography | no | no hash or key change |
| Data integrity | yes | whole-commit retry must not move a head over a damaged commit (SC4); a replay give-up keeps the whole log (D-11) |

Threat patterns: a denial of service by a held store (bounded by the stall rule and the stop flag); loss of acknowledged data on give-up (the write log keeps it; D-28 fix for destroy); information in the error text (the busy text names the limit and no path).

## Assumptions Log
| # | Claim | Section | Risk if wrong |
|---|-------|---------|---------------|
| A1 | `Busy` maps to `EIO` at the FUSE boundary, no `EAGAIN` | Q1 errno | low; one arm; owner can change |
| A2 | The `MetaError::Busy` field shape `{ stall: Option<Duration>, source: Option<io::Error> }` | Q1 | low |
| A3 | The mapping function lives in `metadata::store_io` | Q1 | low |
| A4 | The flush stall counts `slot_wait` (no new key) | Q3 | low; stats text |
| A5 | `flush` must not read `closing`; a private `flush_for_close` if other flushes should | Q3 | medium; needs the close test |
| A6 | Zero hand-back for the retrying cut ends in practice; fall back to `SLOT_YIELD` if the sustained-writes test livelocks | D-15 | **medium; spike decides** |
| A7 | The empty manifest node put of an `O_TRUNC` open can wait for a slot on a real store | D-10 check 1 | medium; if false, make the arm strict only |
| A8 | `release_dir_handle` on a `follow` mount can run with no gate | SC5 | low; read `follow.rs` first |
| A9 | Older clients fail to parse `Outcome::Busy` and exit 1 | Q2 wire | low; release note |
| A10 | The g839 cause is real disk syncs of `rig()` (`FileSync::Full`) | SC7 | medium; the loop with `FileSync::Skip` decides |
| A11 | `commit_head` write errors are never busy | Q1 table | low |
| A12 | Two relogs of a retried commit replay idempotently | SC4 | **the crash test is the proof** |

## Open Questions
1. **D-15 value** (zero or `SLOT_YIELD`): decided by the sustained-writes spike; make it a parameter.
2. **errno of `Busy`** (EIO, A1): confirm in the plan in one line.
3. **Does a real `O_TRUNC` open in replay wait for a slot** (A7)? Try with the #793 rig in Wave 0; if no, only the strict-arm test remains.
4. **`gc` exit when both the index step failed and a busy happened**: 3 wins in this research (the index step is its own contract); the planner confirms.
5. **Unmount client exit code** when the daemon gave up busy at its final commit: the client prints the daemon's error; no change planned.

## Sources
### Primary (HIGH: files read this session)
- `71-CONTEXT.md`, `71-DISCUSSION-LOG.md`, `.planning/REQUIREMENTS.md`, `.planning/ROADMAP.md` (Phase 71), `.planning/STATE.md`, `.planning/research/ARCHITECTURE.md` (Design 2), `.planning/research/PITFALLS.md` (2 to 5, 12)
- `.planning/debug/resolved/839-gate-wait-clock-stops.md`, `69-stress-harness-abort.md`; `70-eng03` (via `deferred-items.md`), `70-RESEARCH`-family files in `.planning/phases/69-*` and `70-*` (`69-VERIFICATION.md`, `69-REVIEW.md`, `69-REVIEW-FIX.md`, `70-01-PLAN.md` tooling block)
- Code: `crates/slicefs-traits/src/metadata.rs`; `crates/chunk-store/src/lib.rs`, `engine.rs`; `crates/storage-engine/src/writer.rs`, `stall.rs`, `manual_clock.rs`; `crates/metadata/src/store.rs`, `store_io.rs`, `pmap.rs`, `closure.rs`, `xattr.rs`, `commit.rs`, `rehash/mod.rs`; `crates/slicefs/src/filesystem.rs`, `handlers.rs`, `retry.rs`, `request.rs`, `fuse_callbacks.rs`, `oplog.rs`, `commit_timer.rs`, `ctl.rs`, `roots.rs`, `mount.rs`, `patient_wait_tests.rs`; `crates/slicefs-cli/src/cmd/*.rs`, `cli.rs`; `crates/slicefs-cli/tests/crash_inproc/*.rs`, `stress_harness.rs`, `common/mod.rs`; `scripts/docker-linux-test/run.sh`, `scripts/safety/coverage-floor.txt`
- Docs: `docs/user/limits.md`, `README.md`, `roots.md`, `scrub.md`, `commands.md`, `install.md`

### Secondary / Tertiary
None. No web source was used; nothing in this phase depends on an outside library.

## Metadata
**Confidence breakdown:**
- Standard stack: HIGH (no new package).
- Q1 / Q2 / Q3 inventories: HIGH (read) with MEDIUM on the exact sites that the planner will find at edit time (grep again before editing).
- Designs (release park, commit retry, flush bound): MEDIUM.
- D-15 value and the SC7 cause: LOW to MEDIUM until the spike and the loop run.
- Pitfalls: HIGH for P1 to P4, P9, P10, P12 (read in code).

**Research date:** 2026-12-26
**Valid until:** line numbers drift with every merge (`fix/destroy-busy-finalize` will change `filesystem.rs` near `finalize_locked` and `test_destroy`); re-read before editing. 30 days for the design.

