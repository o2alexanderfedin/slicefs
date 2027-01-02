# Phase 71: Release, replay and commit on a busy store (#422) - Context

**Gathered:** 2026-12-26 (discuss step, auto mode)
**Status:** Ready for planning. The owner answered Q1-Q3 on 2026-12-27 (see "Owner answers").

<domain>
## Phase Boundary

A release, the write-log replay at mount and the commits that the phase names (`root commit`, the commit after replay, the final commit at unmount) wait on a busy store and try again, as write, flush and fsync do. No acknowledged data is lost on the way.

It delivers:
- REL-01 (SC1): a `release` on a busy store frees its handle once, keeps its dirty data, returns with no request deadline, and finishes later through the retry park. Only the finalize runs again, in order per inode.
- REL-02 (SC2): replay at mount waits on a busy store while the store makes progress. A record whose inode could not be finished is not marked as replayed. After the store is free, or after a crash and a new mount, the content is complete.
- REL-03 (SC3, SC4): `root commit`, the commit after replay and the final commit at unmount try again on a busy store, outside the exclusive gate. With progress they succeed. With no progress the caller gets the typed busy error, not `Corrupted`. A test in `crash_inproc/fault.rs` shows that a whole-commit retry after a made cut loses no acknowledged data and leaves no damaged commit.
- SC5: the gate wait of `release` and `releasedir` has the stall limit and ends at the stop flag.
- SC6: a busy-retry pause on a manual clock cannot wait for a clock that nobody moves (the final commit of the stress harness).
- SC7: the cause of the `g839` failures under load (#842) is found and fixed; a loop of at least 120 module runs at 6 in parallel is green.

Conditional item of the roadmap (ZERO manifest digest, EVID-04): already done by #831 and released in v2.9.1. Nothing to do in this phase.

Out of this phase: a retry loop for the commit timer (REQUIREMENTS "Out of Scope": the timer tries again at its interval), the first commit of a new branch (`mount.rs:1498`, not named in the phase), the final-commit stop timeout on `s3://` (#760), the step fallback (Phase 72), the user page about waits (Phase 73), #843 (unless the SC7 debug session proves it is the cause).

</domain>

<decisions>
## Implementation Decisions

The owner delegates reversible technical choices. Each item below is **decided (reversible)** unless it says otherwise. One-way doors are in "Open owner questions" and are not decided. The base design is the approved milestone research, `.planning/research/ARCHITECTURE.md` "Design 2: #422" (sections 2a-2e) and `PITFALLS.md` pitfalls 2-5. Line numbers in that research are stale.

### Shared rules
- **D-01 One stop rule (decided, reversible).** Every new wait uses `Patience` / `Stall` with `mount.stall_limit` over the store progress count. A wait ends with an error only after the stall limit with no progress, or at the stop flag (exception: D-17). No new timeout, no retry count, no raised limit. A blocking caller uses `retry_busy` (`Retried::Done | GaveUp`). A request caller uses the retry park (`retry_or_park`).
- **D-02 The busy mechanism (decided, reversible). The variant that a caller sees is NOT decided (Q1).** Decided: "busy" is the busy mark of the thread plus an error that `chunk_store::is_store_busy` knows (`StoreWaitTimeout` inside `io::Error`). Each commit path tells busy from a real error with `take_store_busy()` after an `Err`, also where the error became a `MetaError::Corrupted` (`commit_cut_begin_with`: "cut: flush of open file ... failed") or lost its type in the metadata crate. Not decided: which `MetaError` variant a busy commit returns to its caller. That is Q1; it is one small task (the mapping at the commit boundary) behind the answer. Until the answer, plan with the recommended option A (the busy error inside `MetaError::Io`) and keep the mapping in one function.
- **D-03 No lock in a pause, except the head lock of `root commit` (decided, reversible).** The pause of `retry_busy` keeps its rank-stack assert. The one allowed entry is `Rank::Head`: `ctl` holds the head lock across `commit_now` and the later tag of `--snapshot` (research 2d: "rank 0, by design"; it blocks only calls that move a ref). The assert accepts exactly `[Rank::Head]` for the commit retry; all other callers keep "no lock held".
- **D-04 Public API stays (decided, reversible).** `handle_release`, `retry_busy`, `Retried`, `GiveUp` keep their signatures and meaning. New behaviour comes through new functions (additive). New helpers that only the workspace uses are `pub(crate)` or `#[doc(hidden)] pub`.

### Release (REL-01, SC1, SC5)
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

### Replay (REL-02, SC2)
- **D-10 Replay on the shared retry (decided, reversible).** Replay runs before the pool and the park, so it uses the blocking `retry_busy` (research 2c):
  - `Op::Write`: `handle_write_retrying` (a busy write applied nothing, so it can run again).
  - `Op::Flush`: already on `busy_retrying`.
  - `Op::Release`, `Op::Truncate` (its release half) and `Replayer::finish`: `release_detach` once, then `retry_busy(finalize_released(ino))`.
  - Every other arm that can put or wait for the store is on the same retry. Two named checks, each with a red test first: (1) the `Op::Truncate` arm counts a failed `handle_open(O_TRUNC)` as `skipped` and returns `Ok`; if that open can end busy, the truncate is not applied and the log is still marked as replayed (a loss). A busy open must retry, and a busy give-up must fail the replay. (2) The `Op::Setattr` arm (a size change can put) stops the replay at any error; a busy setattr must retry. If a red test shows a loss today, open a bug issue the same day.
- **D-11 What "not marked as replayed" means (decided, reversible).** It stays all or nothing, as after #793: if any inode cannot be finished, the replay returns an error, `note_replayed` is not called, and the whole log stays for the next mount. A mark for each inode or record would change what the journal keeps (format 11 is frozen; see Deferred). The error names the inode and the reason: "the store made no progress for <stall_limit>" (`GaveUp::Stalled`) or "the replay was stopped; the write log replays at the next mount" (`GaveUp::Stopped`, pitfall 5).
- **D-12 The mount start (decided, reversible).** A replay that gives up fails the mount start, as today, but only after the stall limit with no progress, not at the first busy result. The stop flag of the store ends the replay at once (pitfall 5: a signal during the start). The lease is renewed during the wait (`replay_keeps_its_lease` shows it). `retry_busy` prints one line at the first busy try, so a slow start is visible.
- **D-13 Recovery path test (decided, reversible).** `recover_pending` passes `opts.stall_limit` to its file system. The behaviour test that the 69 review left open (WR-05) is done here, on the #793 rig: a busy replay waits with the configured stall limit, and a mutation that passes the default is caught.

### Commit (REL-03, SC3, SC4)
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

### Test rigs (SC6, SC7)
- **D-21 The harness final commit (SC6) (decided, reversible).** The fix is in the stress harness, not in the clock: the final commit runs under a driver that moves the `ManualClock` (`ManualClock::drive` with a bound) while it waits, so a busy pause moves the clock. A test forces a busy final commit in the harness: busy for N tries then free gives `Ok`; with no progress it ends with the busy error at the stall limit, and the stall watchdog does not fire. No change to `ManualClock` (a public test helper; a change is a release-note item).
- **D-22 `g839` under load (SC7, #842) (decided, reversible: method only, the cause is not decided here).**
  - Open a GSD debug session (`.planning/debug/842-g839-under-load.md`). Get red evidence first: a loop of the whole `patient_wait_tests` module at 6 module processes in parallel, with the failure state printed (clock waits, gate state, threads).
  - Fix the cause in the rig or in the product. Do not raise the 10 s real-time bounds (`rt::EVENT`, `rt::within`).
  - Proof: at least 120 module runs at 6 in parallel with 0 `g839` failures, plus a mutation check of the fix.
  - Candidate causes to check (not conclusions): work in the rig that is off the clock or makes real disk syncs (the lessons of `69-stress-harness-abort.md` and `70-eng03-big-chunk-flake.md`), a lost wake of `GateWake`, and the #843 window.
  - #843 is in scope only if the session proves it is the cause.
  - The other two #842 tests are watched in the same loops. A failure that is seen gets a fix or its own issue the same day (owner rule). #842 closes only when all three tests are explained.
- **D-23 Order of work (decided, reversible).** SC7 goes early (its loop is the proof of each later rig change). The red tests of D-28 and of the two replay arms of D-10 go first of all: they can show a data loss on the base. SC5 and the release split come before the release park. The commit retry comes before the SC4 crash test.

### Counters, docs, gates
- **D-24 No new stats key (decided, reversible).** The exits count where Phase 69 put them: a parked release counts `busy_limit` once for each stall period with no progress (it does not end there, D-06), the release gate wait at the stall counts `gate_deadline`, a commit or replay retry that gives up at the stall counts `busy_limit`, the cut hand-back counts `slot_wait`. Tries count `store_busy_retries`. A new JSON key is a public addition; see Deferred.
- **D-25 Docs (decided, reversible).** Through `af:plain`: `docs/design/request-handling.md` (the hand-back callers, the bounds, the release gate wait), the module text of `retry.rs`, `docs/user/limits.md` (the sentences on release, replay and commit that this phase makes false; the full page stays Phase 73, DOC-02), the design text of the commit retry, and `docs/releases/whats-new.md` (the visible changes: release on a busy store, replay waits at mount start, commit errors; and the answers to Q1-Q3).
- **D-26 Tests at every level (owner rule 2026-12-25).** Each change has unit tests (manual clock, fake backend that holds, releases and fails single uploads), integration tests (real `ChunkStore` / `SliceFsFilesystem`, `store_busy_tests.rs`), regression tests (each red on the phase base and saved as a log), an end-to-end test (`mount::start` with `SlowBackend`, read back after a new mount; the `slow_mount` rig of `patient_wait_tests.rs`), and a mutation check of each new rule. Virtual time only; no real sleeps.
- **D-27 Gates before each push (decided, reversible).** `scripts/storage-inventory.sh --gate`, `scripts/time-inventory.sh --gate`, `scripts/fault-ledger.sh --strict`; the Linux suite only through `SLICEFS_TARGET_VOL=slicefs-target-4026934643 scripts/docker-linux-test/run.sh ...`; the loom models (`scripts/safety/model.sh`) when the park or the gate wake changes.

### Claude's Discretion
- Rust names of the new functions and types (`release_detach`, `finalize_released`, `commit_retrying` are the research names), provided that the public names and the JSON keys stay.
- The form of the commit wait scope of D-16 (a new scope type, or a field of an existing scope).
- Whether `releasedir` parks or takes no gate wait (D-08), after research reads `release_dir_handle`.
- The shape of the busy injection in the crash rig (D-19), provided that the busy comes from a real engine stall.

### Already covered by the requirements (no owner action, for information)
- A release on a busy store no longer replies EIO: it replies `Ok` and finishes its work later in the park (REL-01). The kernel does not give the release reply to a program.
- A commit of a mount (the timer commit and the final commit too) that waits for uploads now ends with the busy error after the stall limit with no store progress, where it waited with no limit before (D-16, needed by SC3). A program that embeds SliceFS and calls the engine directly sees no change (Q3).
- A mount start whose replay meets a busy store now waits while the store makes progress, where it failed before (REL-02).
- `root commit` and the final commit wait and try again where they failed before (REL-03).

</decisions>

## Owner answers (2026-12-27)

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

<canonical_refs>
## Canonical References

**Downstream agents MUST read these before planning or implementing.**

### Requirements and roadmap
- `.planning/ROADMAP.md` lines 390-407: Phase 71 goal, the conditional item and success criteria 1-7
- `.planning/REQUIREMENTS.md`: REL-01..REL-03 (lines 40-42), WAIT-03 (the shared retry, partly done in Phase 69), "Out of Scope" (no timer loop, no format change, #760), owner decisions 2026-12-23
- `gh issue view 422`: the problem, where release, replay and commit fail today; `gh issue view 842`: the three tests and the loop data; `gh issue view 843`: the upload-thread clock window

### Research (approved, the base design)
- `.planning/research/ARCHITECTURE.md` "Design 2: #422" (2a shared retry, 2b release, 2c replay, 2d commit, 2e exclusive-gate sections), the lock table ("Replay / commit timer / ctl commit"), Phase "E" row and research flag E (crash-suite proof)
- `.planning/research/PITFALLS.md` pitfall 2 (a wait under the gate), 3 (a release retry that wraps the handler), 4 (a swallowed replay release), 5 (a wait during replay at mount)

### Prior phases
- `.planning/phases/69-patient-waiters-in-the-mount/69-CONTEXT.md` and "Planning decisions": `retry_busy`, `Retried` / `GiveUp`, the counters rule
- `.planning/phases/69-patient-waiters-in-the-mount/69-VERIFICATION.md` lines 60-80, 145-152: the four items deferred to Phase 71
- `.planning/phases/69-patient-waiters-in-the-mount/69-REVIEW-FIX.md` line 172 (WR-05, recovery path test) and `69-REVIEW.md` line 215 (`pause` vs `pause_watch`)
- `.planning/phases/70-engine-slot-wait-734/70-CONTEXT.md`: D-04 (the slot wait does not read the stop flag), D-10 (the hand-back belongs to a caller with a park; "release has no hand-back"), D-12 (the request bounds), D-13 (counters), D-14 (no new error variant), Deferred ("Unbounded waits of `Writer::flush`")
- `.planning/phases/70-engine-slot-wait-734/70-07-SUMMARY.md` items (d), (h) and the Phase 71 notes; `70-REVIEW-FIX.md` (WR-01 bound of `slot_stall`, IN-04 busy texts); `deferred-items.md` (D70-04-2)

### Debug sessions (rig lessons)
- `.planning/debug/resolved/839-gate-wait-clock-stops.md`: `GateWake`, clock stops that follow events, the loom model M3c
- `.planning/debug/resolved/69-stress-harness-abort.md`: the latent hazard "retry_busy of the harness commit" (SC6), journal syncs of the rig, the watchdog line
- `.planning/debug/resolved/70-eng03-big-chunk-flake.md`: work off the clock under parallel load, the #843 window

### Code
- `crates/slicefs/src/handlers.rs`: `handle_release` 333, `handle_flush` 347, `GiveUp` / `Retried` / `retry_busy` 550-680, `pause_ends`, `handle_write_retrying`, `busy_retrying`
- `crates/slicefs/src/filesystem.rs`: `release_write` / `leave` 2250-2272, `finalize` / `finalize_steps` 2288-2370, `finalize_locked` 2435, `gate_shared_bounded` 2492, `gate_exclusive` 2537, `hold_shared_until` 2663, `GateWake` 2727, `release_logged` 4603, `commit_cut*` 4860-5010, `shutdown` 4479, `test_destroy` 6569, `note_store_busy` / `manifest_err` 318-340, `hold_head` 1916
- `crates/slicefs/src/fuse_callbacks.rs`: `release_request` 158, `releasedir_request` 164, the park callers 178/235/315, destroy (stop flag) 388
- `crates/slicefs/src/retry.rs`: module rules 1-50, `Item`, `admit`, `retry_or_park` 815
- `crates/slicefs/src/oplog.rs`: `replay_log` 236, `Replayer::finish` 311, the `Write` / `Flush` / `Release` / `Truncate` arms 405-440
- `crates/slicefs/src/commit_timer.rs`: `timed_commit`, `commit_now`, `commit` 91-130
- `crates/slicefs/src/mount.rs`: `recover_pending` 311-345, the final-commit message 1005, the unmount limit 1960-2000 and 2101
- `crates/slicefs/src/ctl.rs` ~572-615: `root commit` on a mount
- `crates/slicefs/src/request.rs`: `Patience` 270-380, `without_deadline` 204, `pause_watch`
- `crates/chunk-store/src/lib.rs` 70-110 (`slot_busy`, `StoreWaitTimeout`, `is_store_busy`), `crates/chunk-store/src/sync.rs` 214 (`Rank::Head`)
- `crates/storage-engine/src/writer.rs`: `flush` (the waits with no limit), `HandBack`
- `crates/slicefs-traits/src/metadata.rs` 15-50: `MetaError` (public, exhaustive)
- `crates/slicefs-cli/tests/crash_inproc/` (`fault.rs`, `control.rs`, `oracle.rs`), `crates/slicefs-cli/tests/stress_harness.rs`, `crates/slicefs-cli/tests/store_busy_tests.rs`, `crates/slicefs/src/patient_wait_tests.rs` (`SlowBackend`, `slow_mount`, the `g839_*` tests)

### Docs to change (through `af:plain`)
- `docs/design/request-handling.md`, `docs/user/limits.md` (release, replay, commit sentences only), `docs/releases/whats-new.md`, the module text of `crates/slicefs/src/retry.rs`

</canonical_refs>

<code_context>
## Existing Code Insights

### Reusable Assets
- `retry_busy` (blocking, `Retried::Done | GaveUp`), `handle_write_retrying`, `busy_retrying` (Phase 69).
- The retry park: `retry_or_park`, per-inode FIFO, `Patience` per item, `close_and_drain`, `slot_yield()` (Phases 44, 69, 70).
- `Patience` / `Stall` / `Deadline`, `request::pause_watch` (a pause that a stop ends), `SyncWait::wait_on_until`.
- `GateWake` and `gate_shared_bounded` (#839): the turn that the release gate wait reuses.
- `HandBack::enter` (Phase 70): the thread scope that D-07 and D-15 use; the model for the D-16 scope.
- `Tuning::slot_stall` / `StoreOpener::slot_stall` and `check_slot_stall` (Phase 70 WR-01).
- The busy mark (`mark_store_busy`, `take_store_busy`, `clear_store_busy`) and `is_store_busy`.
- Rigs: the #793 replay rig (`mount.rs`, `replay_keeps_its_lease`, `ReplayHook`), `SlowBackend` / `slow_mount` / `Helpers`, `MemShared::hold_writes`, `store_busy_tests.rs`, the crash suite `HostFault` (`StopAt::Visit`, `Class::CommitSwap`, `Class::PackWrite`), `ManualClock::drive`, `ManualClock::stops`.

### Established Patterns
- Owner rules: cure causes, never raise a timeout or add a retry as a band-aid; virtual time in tests; DI, no globals; per-file daemon memory bounded; format 11 frozen (this phase changes no on-disk byte and no log record); no data loss; tests at every level plus mutation checks; docs through `af:plain`; never name the company of the build-delivery product; a flake seen once gets a fix or an issue the same day.
- A restartable attempt (flush, finalize, whole commit) leaves the state as it was or finished; the retry wrapper never needs to know the step.
- An attempt runs in its own `serve`, so no gate is held between two attempts.
- Lock order: `Rank::Head` (0), `Rank::Gate`, then cells; writer lock order `tag`, `listing`, `open`, `flight`, `uploads`, `held`, `state`.

### Integration Points
- `release_request` / `releasedir_request` (FUSE), `Replayer` (mount start, `recover_pending`), `ctl` `root commit`, `test_destroy` (final commit), the stress harness final commit, the crash-suite round.

</code_context>

<specifics>
## Specific Ideas

- SC1 test shape: the `slow_mount` rig, a file written and closed while uploads are held; the release returns (parked); uploads end every 59 s for several rounds; the parked finalize retires the cell; a new mount reads the full content. A twin with two handles of one inode checks the order.
- SC2 test shape: the #793 rig with held uploads during the final release of the replay; the replay waits through several stall periods with progress and ends; and a twin with no progress: the mount start fails with the stall text, `note_replayed` is not called, and the next mount (store free) gives the full content.
- SC3 test shape: one test for each caller (ctl `root commit`, the commit after replay, the final commit) with progress (success) and with no progress (busy error at exactly the stall limit, `is_store_busy`). For `root commit` a reader and a writer of another file finish with no clock move while the retry waits.
- SC5 test shape: a release whose gate wait meets a held exclusive gate with no progress ends at the stall limit (`gate_deadline` +1) and its release is parked; a stop ends the wait at once with no clock move; in both, no byte is lost after destroy and a new mount.
- SC6 test shape: in `stress_harness.rs`, a final commit that meets a busy store (held uploads) ends: `Ok` after the uploads end, or the busy error at the stall limit, with the watchdog not fired.

</specifics>

<deferred>
## Deferred Ideas

- **A mark for each inode or record in the replay** (pitfall 4, last item). It changes what the journal keeps. Not in v2.10 (format 11 frozen). The all-or-nothing rule of D-11 meets REL-02.
- **The first commit of a new branch** (`mount.rs:1498`, #740) on `commit_retrying`. It is not named in SC3. It can use the same function later.
- **The cut of the commit timer under the exclusive gate** (Phase 70 D-10 known effect, research 2e). The timer keeps the slot wait under the gate. If S7 (Phase 73) shows slot waits under the gate, a pre-flush pass under the shared gate is the research mitigation.
- **The engine-wide bound of the `Writer::flush` waits** (Q3, option B).
- **New stats keys** for parked releases or commit retries, and `slot_yields` (Phase 70 Deferred): public JSON additions; Phase 73 if the owner wants them.
- **#843** (upload threads hold no clock track between the queue and the write): only if the SC7 session proves it is the cause.
- **#760** (final-commit stop timeout on `s3://`): REQUIREMENTS "Out of Scope".

</deferred>

---

*Phase: 71-release-replay-and-commit-on-a-busy-store-422*
*Context gathered: 2026-12-26*
