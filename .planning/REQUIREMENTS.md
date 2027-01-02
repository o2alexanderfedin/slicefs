# Requirements: SliceFS v2.10 Writes do not fail under load

**Defined:** 2026-12-23
**Core Value:** High-ratio data deduplication that works transparently as a real, daily-driver POSIX filesystem
**Issues:** #170, #655, #422, #734
**Research:** `.planning/research/SUMMARY.md`

**Rule for the whole milestone:** every wait ends. A wait ends with an error only after the stall limit (default 60 s, on the injected `Clock`) with no progress from the store. A fixed time limit on a store that still makes progress is removed. No timeout is raised and no retry is added to hide a cause. Each fix comes with a virtual-time test that fails before the fix.

## v2.10 Requirements

### Evidence (EVID)

- [x] **EVID-01**: Each source of EIO or `Busy` on the write, flusher, release, replay and commit paths has an always-on counter, visible in `slicefs stats`. The sources are: slot wait, step wait, step tries, request deadline, gate deadline, parked-queue space and the 60 s busy limit (`busy_limit`, added 2026-12-24).
- [x] **EVID-02**: One S7 run on current code (seed `1795492903707110156`, 4 writers x 2 GiB, flusher on, Docker Linux, stderr and counters kept) is recorded. It names the source of each EIO and flusher error, and splits the commit time into gate, cut and finish (`cs.sync`, journal sync, `commit_branch`).
- [x] **EVID-03**: A red test shows whether replay loses data when its final release meets a busy store (`oplog.rs` `Replayer::finish` and `Truncate` drop the release error). If the loss is real, a separate bug issue is opened. Done 2026-12-23: the loss was real (#792); fixed by #793 and released in v2.8.1.
- [x] **EVID-04**: A red test shows whether a busy manifest-page put can install a ZERO digest. If it can, a separate bug issue is opened. Done 2026-12-24: it could (#830); fixed by #831 and released in v2.9.1.

### Stall limit (STALL)

- [x] **STALL-01**: One no-progress detector (`Stall`) on the injected `Clock`, with a store-wide progress count that goes up at each finished pack upload, is the only time rule that a wait uses.
- [x] **STALL-02**: `stall_limit` is set through `Config` (flag, env, TOML), default 60 s. A start check refuses values that break the pool watchdog bound (`SUBMIT_WAIT > 3 x stall_limit`).
- [x] **STALL-03**: The busy mark is set where the store wait ends, so the commit and other callers can still tell "busy" from a real error.
- [ ] **STALL-04**: A stop signal (first signal, or `destroy`) ends each wait at once, with no wait for the stall limit. Slot waits (owner decision 2027-01-01, supersedes Phase 70 decision D-04): after the first stop signal, background slot waits (the flusher, the timer commit, and other background callers whose data the final commit covers) end at once and leave their data dirty; the final commit slot wait and the unmount upload waits (store sync, flush and close, the store of open files at unmount) end when no upload finishes for `mount.unmount_limit` (default 5 s), not at the stall limit; a write, flush or fsync in a slot wait at the stop waits no longer than that. Reopened 2027-01-01 for Phase 73.1.

### Waiters in the mount (WAIT)

- [x] **WAIT-01**: A writer that waits for another writer's step does not get EIO while the store makes progress, also when one pack upload takes longer than 15 s. `STEP_WAIT_MAX` is removed.
- [x] **WAIT-02**: The request deadline, the commit-gate wait and the parked-queue space wait do not end in EIO while the store makes progress.
- [x] **WAIT-03**: Replay, commit and the test harness use one blocking busy-retry on `Stall`. The pool watchdog sees progress from these waits. Partly done in Phase 69 (the harness, the flush retry and the parked write); the production commit and replay Write and Release move in Phase 71. Done in Phase 71 (2026-12-29).

### Engine slot wait (ENG, #734)

- [x] **ENG-01**: A put of a pack of many objects does not fail with `Busy` while uploads finish, also on a slow disk or link. `slot_wait` (10 s) is replaced by the stall limit for all three cases of `store_in`.
- [x] **ENG-02**: A slot waiter wakes when an upload ends, when an upload fails, when the lease is lost and at `close()`. Lease renewal is not blocked by a waiting put. The global `WINDOW` lock is not held during the wait.
- [x] **ENG-03**: The mount can set a 10 s hand-back (`slot_yield`): the request goes to the retry queue and its thread is freed. The call does not fail. The engine default has no hand-back.

### Release, replay, commit (REL, #422)

- [x] **REL-01**: A `release` on a busy store keeps its dirty data and finishes it later through the retry queue. The handle is freed once. Only the finalize step runs again, in order per inode, with no request deadline.
- [x] **REL-02**: Write-log replay at mount waits on a busy store and does not stop. A record whose inode could not be finished is not marked as replayed. Partly done 2026-12-23 (#793, v2.8.1): a failed release now stops the replay and nothing is marked as replayed. The wait on a busy store is done in Phase 71 (2026-12-29).
- [x] **REL-03**: `root commit`, the commit after replay and the final commit at unmount try again on a busy store, outside the exclusive gate. A crash test shows that a whole-commit retry after a made cut is safe.

### Step fallback (STEP, #655)

- [x] **STEP-01**: After K dropped steps (default 3, `write.step_fallback` in `Config`, injected through `App`), the write runs its step with the cell locked and always finishes, unless the store has a real error. All four `STEP_TRIES` sites use it.
- [x] **STEP-02**: `slicefs stats` shows the dropped steps and the fallbacks.
- [x] **STEP-03**: Tests show that a reader of another file is not blocked by a fallback, and that a real contender (a writer plus an fsync loop) gives no EIO.

### Close and docs (DOC)

- [x] **DOC-01**: An S7 run after the fixes and a by-hand check on a slow disk (throttled device, Docker volume) give no EIO. The results are recorded in #170.
- [x] **DOC-02**: `docs/user/limits.md` (through af:plain) says:
  - A wait lasts while the store makes progress.
  - What can still fail, and with which errno.
  - No errno means "busy".
  - The floor for a slow link: one whole pack within the stall limit.
  - The ways out of a stuck store: the stop signal, `umount -f`, the FUSE connection abort, and the pool watchdog, which ends the daemon with `ENOTCONN`.
- [x] **DOC-03**: Comments that cite the removed `STORE_WAIT` are fixed. A test checks that the write path never maps the busy mark to EIO.

## Future Requirements

- **FUT-01**: Count progress per uploaded part, not per whole pack, if a real slow-link case is measured.
- **FUT-02**: Support the kernel's FUSE interrupt request (Ctrl-C ends a wait with EINTR).
- **FUT-03**: A graded write delay (like the ZFS write delay), if S7 shows burst stalls after the fixes.
- **FUT-04**: Behavior of a long-unanswered request on macOS (FUSE-T and FSKit).

## Conditional

- **COND-01**: A byte reservation against the dirty budget (`CreditGate`), built only if EVID-02 or DOC-01 shows that the per-file hard cap does not bound memory well enough. It may fail with EIO only at a true stall (owner decision 2026-12-23).

## Out of Scope

| Item | Reason |
|------|--------|
| Raising any timeout or retry count | Owner rule: cure causes |
| Store format change | Format 11 is frozen |
| FUSE interrupt support | Owner decision 2026-12-23: the watchdog and the docs are enough for v2.10 (FUT-02) |
| Final-commit stop timeout on an `s3://` store | Tracked in #760 |
| A loop for the commit timer | The timer already tries again at its interval |

## Owner decisions (2026-12-23)

- A no-progress limit, not a time limit on a working store.
- Progress is a whole finished pack in v2.10.
- `CreditGate` may give EIO at a true stall.
- The 10 s `slot_yield` hand-back is kept, mount only.
- A stuck store ends through the progress-only pool watchdog (`ENOTCONN`) plus the documented ways out; no FUSE interrupt.

## Traceability

| Requirement | Phase | Status |
|-------------|-------|--------|
| EVID-01 | Phase 67 | Complete |
| EVID-02 | Phase 67 | Complete |
| EVID-03 | Phase 67 | Complete (#793) |
| EVID-04 | Phase 67 | Complete (#830, #831) |
| STALL-01 | Phase 68 | Complete |
| STALL-02 | Phase 68 | Complete |
| STALL-03 | Phase 68 | Complete |
| STALL-04 | Phase 68, 73.1 | Pending (reopened 2027-01-01) |
| WAIT-01 | Phase 69 | Complete |
| WAIT-02 | Phase 69 | Complete |
| WAIT-03 | Phase 69, 71 | Complete |
| ENG-01 | Phase 70 | Complete |
| ENG-02 | Phase 70 | Complete |
| ENG-03 | Phase 70 | Complete |
| REL-01 | Phase 71 | Complete |
| REL-02 | Phase 71 | Complete |
| REL-03 | Phase 71 | Complete |
| STEP-01 | Phase 72 | Complete |
| STEP-02 | Phase 72 | Complete |
| STEP-03 | Phase 72 | Complete |
| DOC-01 | Phase 73 | Complete |
| DOC-02 | Phase 73 | Complete |
| DOC-03 | Phase 73 | Complete |
| COND-01 (conditional) | Phase 73 | Not needed (73-COND-01.md) |

**Coverage:**
- v2.10 requirements: 23 total
- Mapped to phases: 23
- Unmapped: 0
- Conditional: COND-01 is attached to Phase 73 and is not one of the 23.
- Phase 67: 4 (EVID-01..04). Phase 68: 4 (STALL-01..04). Phase 69: 3 (WAIT-01..03). Phase 70: 3 (ENG-01..03). Phase 71: 3 (REL-01..03). Phase 72: 3 (STEP-01..03). Phase 73: 3 (DOC-01..03).
- STALL-01 ("the only time rule that a wait uses") is built in Phase 68 and applied in Phases 69-72; Phase 73 checks that no fixed-time wait is left.
- WAIT-03 builds the shared busy-retry in Phase 69; REL-02 and REL-03 (Phase 71) use it for the new replay and commit cases.
- The fix for a ZERO manifest digest (if EVID-04 proves it) has no requirement ID; it is a conditional item of Phase 71 and is tracked by the bug issue.

---
*Requirements defined: 2026-12-23*
*Last updated: 2026-12-23 after roadmap creation (Phases 67-73)*
