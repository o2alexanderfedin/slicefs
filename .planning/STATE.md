---
gsd_state_version: "1.0"
milestone: v2.10
milestone_name: Writes do not fail under load
current_phase: "73.1"
current_phase_name: A stop bounds every slot wait
status: verified (Phase 73.1 passed 7/7; not merged, no PR)
stopped_at: Completed 73.1-10 (all gates again on the code head 73137a44, no PLAN file)
last_updated: "2027-01-02T10:55:00.000Z"
last_activity: 2027-01-02
last_activity_desc: "73.1-10 complete: on H=73137a44 51 local gates pass (clippy result=ok, fn stop731_ 48), Linux run.sh all exit 0 (4052 tests), coverage 95.63 over the 95.00 floor (3912 tests); no flake; next: verify phase 73.1"
state_head: 14162327b9bd74aaad09b40eb221ccb1fb895f01
progress:
  total_phases: 8
  completed_phases: 7
  total_plans: 63
  completed_plans: 63
  percent: 100
---

# Project State

## Project Reference

See: .planning/PROJECT.md (updated 2026-12-23)

**Core value:** High-ratio data deduplication that works transparently as a real, daily-driver POSIX filesystem
**Current focus:** Phase 73.1 — A stop bounds every slot wait

## Current Position

Phase 73.1 (A stop bounds every slot wait) — INSERTED 2027-01-01 after Phase 73 (owner decision "Use mount.unmount_limit", supersedes Phase 70 D-04; STALL-04 reopened). Branch gsd/phase-73.1-stop-bounds-slot-wait. Context gathered (D-01: HandBack carries the bound on the final commit thread, no new public name). Plans 01-08 verified. 73.1-01 done (0a67afd4, 2af2cb87, 218b7ce7, 8ff4790d): engine flush_turn stop rule and hand-back after a stop. 73.1-02 done (9954e4b3, 79be0086, 7042903e, 992548b5, 9be62a71): the final commit after a stop ends at mount.unmount_limit (stop_bound, final_limit; Route A: run_mount and joins only, mount::start gets no bound). 73.1-03 done (cc8c04f8, caeec4d7, bf5e6e87): request jobs and parked attempts end their slot wait at the stop with EIO (D-06; StopEnds in request_scope and run_attempt, RequestScope unchanged); the triage sweep changed no test. 73.1-04 done (7dda6124, e9e92fa2, e5e02030, b0089b34): the flusher, the commit timer and root commit end their slot wait at the stop (FlushStep::Stopped counts nowhere; a stopped commit gives the stop error, not Corrupted; wr01 counts hand-backs from its arm); owner finding W17: the replay of a joined mount after the first signal keeps the stall rule and the process exit waits for it (log safe). 73.1-05 done (1ba21088, bf4a5fc2, 0b241913, 1533c638, 66134d91, 9b6fdb08): the D-10 give-up matrix for flush-on-fsync, periodic (log kept, busy, replay works: no defect) and no-wal ((N + 2) bounds, exit 1); the store close at the unmount ends at the bound; D-08 tests (two mounts, two stores); the commit path with progress; W17 option (a): start_in runs the replay of a joined root in StopEnds; the collector round has no slot wait, so no change (owner item: a slow backend call of the collector can delay the exit). 73.1-06 done (2129275e, e3657915, 2cb23a3d): the user docs, design docs and whats-new state the stop rule through af:plain (two-wait stop, 6.4 MiB/s at the 5 s default, no-wal (N + 2) x bound, EIO at the stop, mount::start keeps the stall limit); 73.1-WAITS-DELTA.md (W17 is a changed row; collector unchanged, backend call in flight); no code comment needed a change. 73.1-07 done (8a5c1701, f792eec6, cc1e8ee6, 14162327): the mutation check, 27 mutants M72-M98 (21 planned plus M93-M98 from the notes of plans 01, 04, 05), all red; M88 (the early stop end of a commit) and M90 (the HandBack scope over final_gave_up) survived first, then a sharper test and the new test stop731_no_wal_a_give_up_commit_on_a_store_that_stays_full_ends_at_the_bound kill them; no production change; plan 08 must count 27 red, not 21. 73.1-08 done (b27f3e64, 176764c7, ed11c876, 8252111a, f1322250): mutants M99 (stop_own, D-08) and M100 (chunk-store Stopped not busy) red; M77 ruled equivalent for the equal-limit guard (higher-order M101 red by the killers of its halves, the guard stays green on it; M102 red by the guard); the exit 75 help through af:plain ("if that limit is shorter"), so H=176764c7; on H 49 local gates pass, Linux run.sh all exit 0 (4049 tests), coverage 95.63 over the 95.00 floor; STALL-04 complete, validation signed off; no flake. 73.1-09 done (d43e10f7, 53df9e2f, 7ba46bbb, 97e1a133, b5811e98, 8eb4c10f, 0a8f7c82, 73137a44, e7138cb1; no PLAN file, the orchestrator prompt is the plan): the texts of owner notes (g) and (h) fixed (no-wal give-up "no pack upload ended for <limit>", joined replay and its commit name the stop), mount --help and commands.md name the unmount bound, config/limits/request-handling/README match the code (no collector slot wait, D-15 each try, exit 75 at the unmount), M103-M114 (M114 survived on two sites, cured by 73137a44; every mutant of the final code red); code head 73137a44. 73.1-10 done (c9e9ca3a; no PLAN file): all gates again on H=73137a44: 51 local gates pass (clippy result=ok, slicefs lib 1025, slicefs-cli lib 101, fn stop731_ 48, cli.rs only help text, doc comment and one test), Linux run.sh all exit 0 (4052 = 4049 + 3 tests), coverage 95.63 over the 95.00 floor (nextest 3912 = 3909 + 3); no flake. Verification passed 7/7 (73.1-VERIFICATION.md, 4b626102); the 73.1-08 Task 2 proof override accepted by the orchestrator (reversible test-record choice). Open owner notes (design limits): Route A (mount::start gets no bound), no-wal (N + 2) x bound, 5 s default needs about 6.4 MiB/s per pack, collector exit delay by a backend call, upload-thread join and S3 120 s call limit not bounded, D-06. Next: owner review, then PR.

Phase: 73 (Close #170 and docs) — EXECUTED (all 6 plans done; verify and ship are next; the milestone is not complete)
Plan: 6 of 6 complete (73-06: the #170 comment posted, https://github.com/o2alexanderfedin/slicefs/issues/170#issuecomment-8283396556, #170 open) (73-01: dead S7 variable removed, RIG_HAND_BACK, run.sh harness throttle knobs; 73-02: waits list 73-WAITS.md and the section Waits under load in limits.md; 73-03: mutation proof of the busy-mark consumers, no code change; 73-04: gates on H)
Status: branch gsd/phase-73-close-170-docs; 73-01 done (68223e95, d8c0065d, 599a4db5, de40ca34); 73-02 done (3f8b128d, d4e172b7, cc833723, 64a7d4e9); 73-03 done (4bad2970, 11b3838c); 73-04 done (b1965c22, a6793fc5), H = 02543a3b; 73-05 done (e1a07ac2, d7f2da8f, 6277085e, 2b1e4e9c, 0ce3e9ed, and the final commit): FAST=PASS, SLOW=PASS, COND-01 not needed, COMMENT=allowed; no PR, #170 stays open
Last activity: 2027-01-01 — 73-06 complete (one af:plain comment on #170; records updated; branch pushed, no PR); 73-05 complete (fast and 40 MiB/s S7 runs both PASS after the probe method was fixed; COND-01 not needed; #170 comment allowed); 73-04 complete (28 local gates pass, run.sh all exit 0, coverage 95.61 floor ok on H, no flake); 73-03: 8 mutants red, M69 equivalent, M66 has no unit test; 73-02: no finding in the waits list; open owner questions: the by-hand names HARNESS_WRITE_BPS, HARNESS_THROTTLE_DEV, HARNESS_TMPDIR_VOL, and the SC4 wording for W12 SLOT_YIELD


## Performance Metrics

**Velocity:**
- Plans completed in v2.8: 0 (plans are made at the plan step of each phase)
- Plans completed in v2.7: 39 of 39 (55-07 has a SUMMARY and no PLAN file)
- Plans completed in v2.6: 93 of 93
- Plans completed in v2.5: 69 of 72 plans in GSD form (Phase 39 ran outside GSD plans)
- Plans completed in v2.4: 47 (per-plan rows below)
- Plans completed in v2.3: 34 (per-plan rows are in the v2.3 archive)
- Plans completed in v2.2: 69 (per-plan rows are in the v2.2 archive)

*Updated after each plan completion*
**Per-Plan Metrics:**

| Plan | Duration | Tasks | Files |
|------|----------|-------|-------|
| Phase 32 P01 | 45min | 2 tasks | 5 files |
| Phase 32 P02 | 60min | 2 tasks | 4 files |
| Phase 32 P03 | 75min | 2 tasks | 5 files |
| Phase 32 P04 | 70min | 3 tasks | 6 files |
| Phase 32 P05 | 75min | 2 tasks | 4 files |
| Phase 33 P01 | 150min | 3 tasks | 6 files |
| Phase 33 P02 | 180min | 2 tasks | 4 files |
| Phase 33 P03 | 90min | 2 tasks | 4 files |
| Phase 33 P04 | ~1h | 2 tasks | 4 files |
| Phase 33 P05 | ~1h | 2 tasks | 4 files |
| Phase 33 P06 | ~3h | 2 tasks | 5 files |
| Phase 33 P07 | ~40min | 2 tasks | 4 files |
| Phase 33 P08 | ~2h | 2 tasks | 6 files |
| Phase 33 P09 | 35min | 2 tasks | 5 files |
| Phase 33 P10 | ~2h | 2 tasks | 8 files |
| Phase 33 P11 | 35min | 2 tasks | 7 files |
| Phase 34 P01 | ~1h | 2 tasks | 11 files |
| Phase 34 P02 | ~2h | 3 tasks | 8 files |
| Phase 34 P03 | ~3h | 3 tasks | 6 files |
| Phase 34 P04 | 25min | 2 tasks | 5 files |
| Phase 34 P05 | ~2h | 3 tasks | 11 files |
| Phase 34 P06 | 42min | 2 tasks | 9 files |
| Phase 34 P07 | 40min | 2 tasks | 8 files |
| Phase 34 P08 | 40 min | 3 tasks | 8 files |
| Phase 35 P01 | 38min | 3 tasks | 11 files |
| Phase 35 P02 | 28min | 3 tasks | 8 files |
| Phase 35 P03 | 39min | 3 tasks | 15 files |
| Phase 35 P04 | 38min | 3 tasks | 8 files |
| Phase 35 P05 | 35min | 3 tasks | 11 files |
| Phase 35 P06 | 42min | 3 tasks | 9 files |
| Phase 35 P07 | 80min | 3 tasks | 10 files |
| Phase 35 P08 | 70min | 4 tasks | 11 files |
| Phase 37 P01 | 55 min | 2 tasks | 3 files |
| Phase 37 P02 | 40 min | 2 tasks | 2 files |
| Phase 37 P03 | 25min | 2 tasks | 6 files |
| Phase 37 P04 | not measured | 2 tasks | 1 files |
| Phase 37 P05 | 15 min | 2 tasks | 5 files |
| Phase 37 P07 | 30min | 2 tasks | 1 files |
| Phase 37 P06 | not measured | 3 tasks | 3 files |
| Phase 42 P02 | 45 min | 3 tasks | 7 files |
| Phase 52 P01 | 12m | 1 tasks | 20 files |
| Phase 53 P13 | 2h10min | 2 tasks | 6 files |
| Phase 55 P04 | 850s run | 2 tasks | 4 files |
| Phase 55 P05 | 206s run | 2 tasks | 2 files |
| Phase 55 P06 | 40 min | 2 tasks | 1 files |
| Phase 62 P01 | 16min | 3 tasks | 11 files |
| Phase 62 P02 | 30min | 2 tasks | 6 files |
| Phase 62 P03 | 20min | 2 tasks | 2 files |
| Phase 62 P04 | 11min | 3 tasks | 10 files |
| Phase 62 P05 | 92 min | 3 tasks | 4 files |
| Phase 62 P06 | 40 min | 2 tasks | 1 files |
| Phase 57 P02 | 50min | 3 tasks | 12 files |
| Phase 57 P03 | 20min | 2 tasks | 3 files |
| Phase 57 P04 | 60min | 3 tasks | 5 files |
| Phase 57 P05 | 54min | 3 tasks | 11 files |
| Phase 57 P06 | 55min | 3 tasks | 12 files |
| Phase 57 P07 | 90min | 3 tasks | 12 files |
| Phase 57 P08 | 150min | 3 tasks | 16 files |
| Phase 57 P09 | 3h | 4 tasks | 11 files |
| Phase 57 P10 | 30min | 3 tasks | 3 files |
| Phase 57 P11 | 145min | 4 tasks | 12 files |
| Phase 58 P01 | 10min | 3 tasks | 10 files |
| Phase 58 P02 | 5min | 2 tasks | 2 files |
| Phase 58 P03 | 35min | 2 tasks | 5 files |
| Phase 58 P04 | 95min | 3 tasks | 9 files |
| Phase 59 P01 | 15min | 2 tasks | 3 files |
| Phase 59 P02 | 25min | 3 tasks | 3 files |
| Phase 59 P03 | 35min | 3 tasks | 5 files |
| Phase 59 P04 | 20min | 2 tasks | 6 files |
| Phase 60 P01 | 35min | 2 tasks | 4 files |
| Phase 60 P02 | 95min | 2 tasks | 8 files |
| Phase 60 P03 | 120min | 3 tasks | 11 files |
| Phase 60 P04 | 45min | 2 tasks | 5 files |
| Phase 60 P05 | 75min | 3 tasks | 9 files |
| Phase 60 P06 | 70min | 2 tasks | 9 files |
| Phase 60 P07 | 45min | 2 tasks | 5 files |
| Phase 60 P08 | 70min | 4 tasks | 15 files |
| Phase 61 P01 | 24 min | 3 tasks | 11 files |
| Phase 61 P02 | 39 min | 3 tasks | 6 files |
| Phase 61 P03 | 12 min | 2 tasks | 5 files |
| Phase 61 P04 | 56 min | 3 tasks | 7 files |
| Phase 61 P05 | 35 min | 2 tasks | 10 files |
| Phase 61 P06 | 40 min | 3 tasks | 10 files |
| Phase 61 P07 | 75 min | 3 tasks | 12 files |
| Phase 61 P08 | 35 min | 2 tasks | 8 files |
| Phase 61 P09 | 40 min | 2 tasks | 9 files |
| Phase 61 P10 | 75 min | 3 tasks | 6 files |
| Phase 61 P11 | 70 min | 3 tasks | 16 files |
| Phase 61 P12 | 95 min | 2 tasks | 3 files |
| Phase 61 P13 | 210 min | 3 tasks | 7 files |
| Phase 64 P01 | 50 min (approx.) | 3 tasks | 5 files |
| Phase 64 P02 | about 2 h | 3 tasks | 7 files |
| Phase 64 P03 | 25 min | 3 tasks | 10 files |
| Phase 69 P01 | 48min | 4 tasks | 7 files |
| Phase 69 P02 | 34min | 4 tasks | 15 files |
| Phase 69 P03 | 45min | 3 tasks | 12 files |
| Phase 69 P04 | 38min | 3 tasks | 6 files |
| Phase 69 P05 | 51min | 3 tasks | 8 files |
| Phase 69 P06 | 105min | 3 tasks | 9 files |
| Phase 70 P01 | 40min | 4 tasks | 9 files |
| Phase 70 P02 | 61min | 4 tasks | 12 files |
| Phase 70 P03 | 97min | 4 tasks | 12 files |
| Phase 70 P04 | 300min | 3 tasks | 10 files |
| Phase 70 P05 | 80min | 3 tasks | 8 files |
| Phase 70 P06 | 75min | 3 tasks | 11 files |
| Phase 70 P07 | 85min | 4 tasks | 12 files |
| Phase 71 P16 | 3h20m | 8 tasks | 16 files |
| Phase 72 P01 | 50min | 3 tasks | 13 files |
| Phase 72 P02 | 43min | 2 tasks | 9 files |
| Phase 72 P03 | 85min | 3 tasks | 7 files |
| Phase 72 P04 | 35min | 3 tasks | 5 files |
| Phase 72 P05 | 3h | 3 tasks | 5 files |
| Phase 72 P06 | 1h15 | 3 tasks | 9 files |
| Phase 72 P07 | 4h | 3 tasks | 5 files |
| Phase 72 P09 | about 9 h | 10 tasks | 13 files |
| Phase 72 P10 | about 6 h | 6 tasks | 10 files |
| Phase 73 P02 | 90min | 3 tasks | 4 files |
| Phase 73 P03 | 75min | 3 tasks | 1 files |
| Phase 73 P04 | 75min | 2 tasks | 2 files |
| Phase 73 P05 | 20min | 3 tasks | 7 files |
| Phase 73 P06 | 20min | 2 tasks | 6 files |
| Phase 73.1 P01 | 45min | 3 tasks | 7 files |
| Phase 73.1 P02 | 55min | 3 tasks | 8 files |
| Phase 73.1 P04 | 55min | 3 tasks | 6 files |
| Phase 73.1 P05 | 70min | 5 tasks | 5 files |
| Phase 73.1 P06 | 10min | 3 tasks | 8 files |

## Accumulated Context

### Decisions

Full log: Key Decisions in .planning/PROJECT.md; per-phase detail in .planning/milestones/v2.2-phases/.
Owner-approved order of work for v2.3: prolly maps (#215), migration (#155), crash and soak tests (#157), scrub report (#159), limits page (#158). Serial track; each phase depends on the one before it.
Phase 25: layout a (one prolly tree per map), L=8192 / NODE_MAX=16384, integer boundary rule with a version byte, optional boundary salt (ro_compat), store format 8, 197-byte root record with one inode map.
v2.4 (owner decisions at definition, in .planning/REQUIREMENTS.md): one registry checkpoint in each `RootUpdate`; store format 9, no compat work; pins on commits only; per-root flock now; `ctl/` spool for live operations; `--auto-snapshot` removed. Serial track: 31 registry and commits, 32 GC hardening, 33 offline root and pin commands, 34 mount and temporary branches, 35 root commit and live spool, 36 rehash, crash tests, docs.
- [Phase 32]: Protocol C built: put_ref of a raw hash during a GC fails with GcRunning; gc_state takes only the store lock
- [Phase 32]: put_ref verifies the closure of a raw-hash target with no lock, rechecks gc_state under commit_lock, one retry (TargetUnresolved, GcRunning)
- [Phase 32]: [32-03] The first capture of an online GC run is a floor: each part roots the floor plus the current registry and head; the capture is a copy inside the gate hold after commit_cut
- [Phase 32]: [32-04] The strict mark keeps a capped exact visited set of prolly nodes (leaves at most a quarter of 16 MiB as 64-byte entries); scrub never skips; temp-space estimate is the largest root plus 4,096 keys per other root
- [Phase 32]: [32-05] Soft limit of 10,000 refs measured and kept: 10,000 refs = 768,900 B checkpoint, commit 95-104 ms, GC mark 11.24 s (3.95 s for 1 root); quadratic push_commit recorded, not fixed
- [Phase 33]: [33-01] mounted is decided only by the flock on roots/<id>.lock; root list takes no store lock and retries a vanished segment 3 times
- [Phase 33]: [33-02] Offline commit spike passed; an offline commit leaves a root segment and a Cut-only segment (2 files), and commits only when the write log is empty
- [Phase 33]: [33-03] default and expires are reserved properties; CHECKPOINT_VERSION 2 carries a high-water time that only rises, also at the commit store-back
- [Phase 33]: [33-05] root set refuses expires and unset removes it; unset of a missing key is an error; a clone copies no property; duplicate names are not refused (a selector reports them as ambiguous)
- [Phase 33]: [33-06] root delete order: root lock, owner NIL commit, default cleared, RefDel, then optional commit and GC; --gc and owner delete refused with a pending write log
- [Phase 33]: [33-06] A mount refuses a store that has refs and no default branch (check_default in both loaders); a store with no refs mounts as before
- [Phase 33]: pin rm resolves with the pin kind filter; a refused pin add target check is in put_ref and can leave one empty segment, argument refusals are in decide and leave none (33-08)
- [Phase 33]: 33-09: the clock-behind note prints on every changing command while the clock is behind; a refused second decide keeps the removals and closes with finish
- [Phase 33]: 33-10: offline gc skips the expiry pass while the store has a write log that no mount replayed (note on stderr); the mount start runs it after the replay
- [Phase 33]: 33-10: a read-only mount takes the ref lock (shared) only when roots/<id>.lock exists; root list shows it as mounted only then (known limit, tested)
- [Phase 33]: 33-11: roots.md kept from 33-05..10 and checked against the code; raw-hash verify measured at 7142.1 ms on 1,000,000 files (head ref 19.9 ms)
- [Phase 34]: [34-01] A5 holds: stop with no shutdown leaves the write log. A mount of another ref writes a switch RootUpdate before create_wal; a pending log of another ref is refused before any write (refuse_foreign_log). --root on a ro_compat store is refused (M21).
- [Phase 34]: [34-02] The WR-02 rescue keeps a head that no ref names as a temp ref (24 h) after the log guard and before the switch, never on a store with no refs; root set <temp> kind branch promotes (kind and expires change in one RefPut); mount --root <temp> is refused with the promote command.
- [Phase 34]: 34-03: recover_pending_log replays a pending write log onto its own owner and commits it before the target is resolved; a bad --root after a crash still writes that recovery
- [Phase 34]: 34-03: open_at_head takes head and registry; RecoverOpts carries hash and header besides the mount settings
- [Phase 34]: 34-04: EROFS guards are inline in the innermost handler forms, before the clock freeze and the log record; release/flush/fsync are not guarded
- [Phase 34]: 34-05: a ro_compat mount without --root opens the default branch, not the head; a tag or pin mount records --hash and keeps mount.lock and the exclusive store lock
- [Phase 34]: 34-06: mount --commit <hash> --temp makes a temp ref (parent = commit, no expires) with put_ref under the mount lock, after the WR-02 rescue and before the switch; the library also refuses --temp without --commit
- [Phase 34]: 34-06: the --temp help and roots.md 'At the unmount' describe the interim unmount (temp ref kept); 34-07 must add the removal clause to the --temp help and replace that subsection
- [Phase 34]: 34-07: the kept-ref note of a temp mount has a cause slot and no end-time clause; 34-08 adds the clause with its sweep
- [Phase 34]: 34-07: a clean temp unmount writes one switch RootUpdate to the default branch with the temp ref left out (not del_ref, not a detach)
- [Phase 34]: 34-08: the sweep at a writable mount start gives each unowned, unheld temp ref with no expires an end time of 24 h, after the replay and the expiry pass, with the same now; the owner check is a second guard behind is_held
- [Phase 35]: begin_commit_with refuses a message over MAX_MESSAGE with Corrupted(commit refused: ...) before commit_lock; run_commit refuses it before any open
- [Phase 35]: Offline root commit runs the expiry pass only when expiry::has_ended_ref is true, so a commit with nothing to do opens nothing
- [Phase 35]: Offline recovery uses mount defaults: PerOp WAL, NODE_CACHE_BYTES, DEFAULT_COMPRESSION level, DirtyConfig::default(), recorded hash
- [Phase 35]: root commit JSON is one line {ref, commit, new, tag} with no schema field
- [Phase 35]: 35-02: root commit --snapshot makes a tag (target and parent = the printed commit) through run_locked, so the expiry pass always runs with --snapshot; the name is checked before the replay
- [Phase 35]: 35-02: expiry::run_pass prints nothing; notes in PassReport.notes; a failed pass returns PassFailed { report, error } so the notes of durable removals are kept; callers print via expiry::notes
- [Phase 35]: ctl spool: liveness of a mount is an exclusive flock on ctl/server.lock held by the request thread; clients probe it shared once, never mount.lock
- [Phase 35]: ctl::prepare (dir 0700, cleanup, flock) runs right after the root lock before any thread; only the spawn of slicefs-ctl comes last; shutdown() joins it before the final commit
- [Phase 35]: with_offline_store removed: ctl::mode does the checks and the lock; each changing command calls run_locked; on a mounted store it stops with ctl::not_online_yet until 35-04..35-07
- [Phase 35]: 35-04: online root commit runs the expiry pass on the mount with --snapshot, else only when a ref has ended (the offline rule); not on a tag or pin mount
- [Phase 35]: 35-04: a ctl handler returns (Result<Reply, String>, notes) so an error reply keeps the notes of the pass; texts shared by offline and online live in roots.rs as functions
- [Phase 35]: 35-04: a file made and removed is not a change that cancels itself (unlink touches the folder times): it gives a new commit; the docs say so
- [Phase 35]: Online registry changes go through ctl::change (read-only refusal, decide, expiry pass with notes, decide again, act); notes by &mut Vec so a refusal keeps them
- [Phase 35]: update_ref (change of the registry entry at the write, under commit_lock) is the write path of root set and root unset in both modes (F12)
- [Phase 35]: remove_temp checks the kind before the shutdown check: a temp ref promoted while mounted stays at a clean unmount and after a crash (TempEnd::Promoted, F13)
- [Phase 35]: 35-06: root create on a mount works during a GC (Branch A): put_ref_fresh publishes only when gc_state equals the state read before the first put; one retry
- [Phase 35]: 35-06: the scratch commit of root create uses its own StoreIo with the tree salt of the store (F14)
- [Phase 35]: 35-07: online root delete refuses the mounted ref by its ID before every rule (also --force); act_delete keeps the offline crash order with a hook for the owner detach
- [Phase 35]: 35-07: online root delete --gc: the client asks the GC thread of the mount through gc.request after the reply and prints GC: <outcome>; the request thread never runs a GC
- [Phase 35]: 35-07: pin add on a mount stays on put_ref (protocol C): a raw hash that no ref names is refused with GcRunning during a GC
- [Phase 35]: 35-07: GcChangedDuringVerify text is now 'the GC state changed before the write of the ref to target <hash>' (true for put_ref and put_ref_fresh)
- [Phase 35]: 35-08: each flock holder unlocks before it closes the handle (header::Flock); a child process that another thread spawns keeps a copy of the handle until its exec ends, and a close alone left the lock to it (the ctl_spool_tests flake)
- [Phase 35]: 35-08: the GC matrix keeps the 10 s per-command bound; commands take 0.2 to 0.8 s on an idle host
- v2.5 (owner decisions at definition, in .planning/REQUIREMENTS.md): the write log stays a local journal on each host (D1/D2); the S3 backend is a reference implementation on `aws-sdk-s3` in an optional crate, tested against an S3 emulator (D4); draft score weights bench 35%, crash 20%, NVMe 2.0 fit 20%, backend fit 15%, code impact 10%, frozen in Phase 37 (D7); the lab is `labs/storage-lab/` and winning traits are rewritten in the product (D12); NVMe 2.0 backend code is postponed. Track: 37 baseline and rule, 38 lab and suite, 39 three prototypes, 40 score and ADR, 41 mount SliceFS on the new store (chunk store, log, head, FORMAT and lock; old 41+42, folded 2026-12-04), 42 S3 backend, 43 cleanup and docs.
- [Phase 37]: 37-01: tolerance limit is the literal D11 rule (base, or 2 x N when N is larger); the max(base, 2N) variant is an owner item at the freeze
- [Phase 37]: 37-01: census first_start uses all rows (warm-ups and failed attempts too); compare needs both cache classes complete
- [Phase 37]: 37-02: test regions are found by brace depth after #[cfg(test)] for any item, not only mod blocks (wal/mod.rs has cfg(test) struct and impl)
- [Phase 37]: 37-02: pack_io.rs hits are always class excluded-packio; hits that only look like storage keep the role not-storage and stay listed; MemIo name lists are closed (new or removed pub fn exits 1)
- [Phase 37]: 37-03: the cache label of an index-bench step is not part of a metric name; the CSV header grows when a run has a new name
- [Phase 37]: 37-03: sync metrics always print the same 13 names (0 when a call did not happen); only the bench command gets LD_PRELOAD
- [Phase 37]: The 31 not-storage prod hits stay in the listing with a reason per file; no later phase moves them
- [Phase 37]: PackIo-handle hits get their own table; the one direct call, lib.rs:1703, is D8 yes
- [Phase 37]: The dry-run temp directory of rehash (rehash.rs:481) is D8 yes, in the class of rehash-tmp
- [Phase 37]: The D8 map uses lines read in the code, not first-hit lines of the check records
- [Phase 37]: Pattern gaps of storage-inventory.sh (60 prod hits, scrub.rs) are recorded in INVENTORY.md; the script is not edited
- [Phase 37]: Baseline Boost workload is the full run (tar and tree, skip_tree=0): the full pilot took 242 s wall, under the 1200 s limit
- [Phase 37]: 37-07: PREREG.md is a draft with open items for the freeze review in its Status section; BASE-03 stays open until the freeze (37-09)
- [Phase 37]: 37-06: owner accepted the loaded host (answer: Accept loaded host); baseline runs use --accept-loaded, no re-runs, queue about 8.9 h; BASELINE.md records the loaded host
- [Phase 42]: S3-04 has new words (owner 2026-12-07): GC on S3 uses the engine collector protocol (condemn, wait for each writer lease, wait grace, delete); the run of storage-s3.yml on main is pending to the release merge, not a blocker
- v2.6 (owner decisions at definition, in .planning/REQUIREMENTS.md and PROJECT.md): serial order is fixed: correctness first (CORR-01, #325, is the first plan), then virtual time and test quality, then GC policy, index memory and the sharding note, then the remote object-store layout (#281), then release publishing; research only in the plan step of the phase that needs it; CORR-02 is option 1 of #356 (`ro_compat` allows lease writes, a one-way format step, not to be reopened); the milestone ends with a real tagged release from `main` through `release.yml`, and no tag is made before it. Track: 44 engine correctness, 45 virtual time, 46 in-process crash suite and stable timing tests, 47 GC policy, index memory and sharding note, 48 remote layout (packs, snapshot metadata), 49 remote use (seed, fixed-commit mount, names, tar view), 50 release pipeline and docs fix, 51 distribution and the real release.
- [Phase 51]: owner decision 2026-12-14: v2.6.0 (store format 11) is the base. Each later release reads store format 11 and later, or converts it. Tracked in #156; #156 is the first item of the next milestone.
- [Phase 51]: owner decision 2026-12-14: tag ruleset 29175082 is disabled with no bypass actors (GitHub refused the GitHub Actions app as a bypass actor on a personal-account repository, HTTP 422). It stays off until the owner enables it.
- [Phase 52]: Format-11 fixture made once on 2026-12-16 by the attested v2.6.0 musl binary; FIXTURE_COMMIT eb8afee3
- [Phase 53]: 53-13: flusher in-step throttle test waits for the commit with no time limit under the watchdog (#471 pattern); cause: 10 s real-time bound on the pre-gate content sync
- [Phase 55]: Owner waived the quiet-machine gate on 2026-12-16: cold-read rows compare SliceFS with a direct read of the same file, builds interleaved in one run
- [Phase 55]: macOS cold-read rows record peak memory footprint next to max RSS: max RSS counts freed MADV_FREE pages
- [Phase 55]: 8.2b main tables use the default 4/8/32 KiB profile; 16 MiB rows only as slot evidence; pools=false 16 MiB rows marked as measured before the 55-07 fix
- v2.7 close (owner, 2026-12-17): READ-01 accepted as partly met, the rest in #657; VT-03 leftovers fixed before the release (PR #693: `lock_wait_rows.rs` on virtual time, no `recv_timeout` fixed wait, the gate reads timed waits; PR #695: stress harness A/B, median pair ratio 0.976); release `v2.7.0` approved and published 2026-12-17.
- v2.8 (owner, 2026-12-18): order of work is #709 (branch open) first, then #160 and #164 (bug report command and user guide), then #92 (several mounts, one process for each store), then #110 (measurement only, last, can run in parallel). Constraints for each phase: store format 11 stays frozen (a layout change needs a read path); tests use virtual time; the daemon memory for one file stays bounded; optimizations are injectable through `App`; Linux FUSE tests run only through `scripts/docker-linux-test/run.sh`; speed numbers come from interleaved A/B runs; research is decided for each phase.
- [Phase 62]: Mapped layouts get their heap from the heap after the build plus table heap (cache empty); current from the live heap after its last pass
- [Phase 62]: 100M host feasibility run: 402 s, 62 GB written, 5.6 GB live files, 2.2 MB heap after build; IDX-01 stays open until plans 62-03/05/06
- [Phase 62]: IDX-02 not marked complete by 62-02: bench part only; runs (62-05) and doc (62-06) come later
- [Phase 62]: 62-04: IDX-03 not marked complete; bench part only, runs (62-05) and doc (62-06) come later
- [Phase 62]: Capped cases of 62-05 run with --shards none; the cap rule is unchanged
- [Phase 57]: 57-02: large_seals_in_flight default stays 2; the file writer lock WINDOW (chunk-store file.rs:163) keeps one big-chunk upload at a time, so no slot value changes the first commit; D14 input in 57-02-SUMMARY
- [Phase 57]: 57-03: --chunk-profile help and docs state the large-chunk rule (1 MiB (1024 KiB) or more = own object); no speed claim, BOPEN-05 open
- [Phase 57]: 57-05: owner answered 2026-12-18: manifest value = version byte 1, bits byte, 2^bits shards of 82 bytes (little endian); an unknown version is no manifest for a reader (full refresh) and the collector keeps it and every run; key number = build number (newest + 1); a later version change needs a read path or conversion for each older version
- [Phase 57]: 57-05: a lost index run marks its shard dead for its handle; a newer manifest gives a new handle; resolve, pin and relocate list the manifest keys once more before the full refresh; a lazy writer ends lazy mode at its first full refresh
- [Phase 57]: 57-06: role-3 runs and deltas carry a version byte (head byte 14 = 1); the filter (role 4) is its own form (4 KiB pages with BLAKE3 short hash, 68-byte tail with version 1, magic slfsfilt); owner to confirm these one-way bytes before 57-08 turns the build on
- [Phase 57]: 57-06: the filter part is part_of over the digest with the shard bits shifted out (measured 0.86% false maybe at 10 bits/id, 0.82% derived)
- [Phase 57]: 57-06: delta key value is empty; deltas are read newest first by origin number; an indexed open makes 2 value LISTs (manifest and delta keys)
- [Phase 57]: 57-07: Tuning::background_uploads on by default (A/B: 13308 vs 29608 ms at +40 ms, jobs 1, 2 slots); BOPEN-05 not met at default slots (1.88 / 4.30); 8 slots give 0.70 / 1.40 - slot default is an owner decision
- [Phase 57]: 57-08: GC rebuilds the store index by D7 (no base, a doomed pack, deltas at 1/8 of base run bytes or 64 keys); index_build on by default (D8)
- [Phase 57]: 57-08: GC lists index keys before the pack list; manifest last; then removes merged delta keys and older manifest keys, then objects that read as index objects and no live commit names
- [Phase 57]: 57-08: a round with no build still removes an older base left by an interrupted round
- [Phase 57]: 57-07 owner answer 2026-12-19: large upload slots = max(2, 32 MiB / max_object) (Tuning::large_seal_bytes_in_flight; large_seals_in_flight is an Option override that wins); 8 slots for 4 MiB chunks, 2 for 16 MiB, 32 for 1 MiB; A/B at +40 ms: 0.59 [0.52-0.72] jobs 1, 1.07 [1.06-1.38] jobs 4; BOPEN-05 met
- [Phase 57]: 57-09: every commit and tag of a writer that found a manifest writes one delta; tag writers too (D12 read as written)
- [Phase 57]: 57-09: index_keys_max 640; deltas of a handle share one scratch file (one open file); RAM of deltas at most about 50 MiB
- [Phase 57]: 57-09: a lookup reads the filter tail once and only its 4 KiB filter page; runs read by ranges; single flight for each page
- [Phase 57]: 57-09: adopt_older keeps the indexed path (R15); a GC round keeps at most 10,000 delta keys
- [Phase 57]: 2026-12-19: origin/develop merged into phase 57 (#718/#721 journal shared sync, #722/#726 docs, #719 bad copies #723/#725/#726); sindex/ and badcopy/ are both lazy spaces (made by the first key write)
- [Phase 57]: 2026-12-19: #719 rule applied to the store index: the index build skips a known bad copy when the id has another copy (with only bad copies it names the first); a lazy branch open reads the badcopy/ records (one LIST), so a put does not dedup to a recorded bad copy that the index names
- [Phase 57]: 57-10: BOPEN-02 and BOPEN-03 proved through App and the v2.6.0 fixture; BOPEN-01 not marked: branch open flat (6 requests at 103 to 40,007 packs), root create bounded but not equal (19 / 22-24 / 24 / 26); owner decision
- [Phase 57]: 57-10 findings: an old writer's packs stay out of the index after a gc ('up to date', full read at each lazy open, F1); a hit proof reads the whole pack table (F2); scrub does not report a damaged index object (F3)
- [Phase 57]: 57-11: GC also rebuilds the store index when a listed pack has an object that the base and the deltas do not name (owner 2026-12-20); coverage from the pack dictionaries of the runs and deltas, no layout change
- [Phase 57]: 57-11: an object counts as covered when any durable place is in a named pack; places of a live writer do not count; the delta keys are listed again when packs are left
- [Phase 58]: 58-01: the report is an allowlist (numbers, fixed words, token() system words); errors map to fixed words; RPT-01/RPT-02 stay open until 58-03 and 58-04
- [Phase 58]: 58-03: JSON key of mounts.scope is top-level mounts_scope; store.format none is JSON null
- [Phase 58]: 58-03: unreadable store header gives stats.status skipped; a store with data and no header prints refused/no-header with no settings lines
- [Phase 58]: 58-03: report takes report::Inputs {build, probe, env, branch_given}; ctl::mount_probe keeps Server::Unknown (mounts: unknown)
- [Phase 58]: 58-04: mount record ctl/mount-<32 hex>.json (schema 1, typed words) written by start, rewritten by Started::record_run_facts, removed by stop before the lock; report lists records only under a held mounted.lock
- [Phase 58]: 58-04: StartArgs.pools (record only; MountServices has no config); record enums give recorded: unreadable for an unknown word, unknown fields ignored
- [Phase 59]: commands.md = af:plain intro + block generated from --help of all 27 paths; CI docs step in macos job (59-01)
- [Phase 59]: quick-start.md is checked by scripts/docs-quick-start.py on Linux FUSE in run.sh quick-start, all and smoke; masks only Workers count, CAS bytes, Overall ratio (59-02)
- [Phase 59]: troubleshooting.md quotes only source messages; fact table in docs/user/troubleshooting.facts, checked by docs-check facts in the CI docs step (W2) (59-03)
- [Phase 59]: docs-check index keeps the guide index complete in CI; README links the guide and has a Report a bug section; bug form links reporting-bugs.md (59-04)
- [Phase 60]: 60-01: serve_once takes FnMut(Op, Responder); a Responder dropped with no answer writes an error reply; ctl::join has an on_mounted hook
- [Phase 60]: 60-01: prepare keeps a live ctl/mount-<id>.lock and its record (B1)
- [Phase 60]: 60-02: the run_mount host opens inside start_in at the ctl::prepare point; --read-only mounts do not join yet (60-03)
- [Phase 60]: 60-02: the request thread ends when no root is open and no join runs; one root behaves as before
- [Phase 60]: 60-02: commits are routed by the engine name of the root's ref; the joined client sends its branch only with no --root and no --commit
- [Phase 60]: 60-03: the start line sink is a parameter of start_in; a join collects its lines for the reply and .end
- [Phase 60]: 60-03: D3 'given' comes from the one Config of the run; store_options gives both sides of the compare
- [Phase 60]: 60-03: unmount --store waits for the per-mount lock and not for the store process while it serves other mounts
- [Phase 60]: 60-04: the MULTI-05 registry check runs in start_in after resolve and before the branch open; only writable entries match
- [Phase 60]: 60-04: root commit with no ref is refused while two or more roots of any kind are mounted
- [Phase 60]: 60-05: one count of roots on this machine (ctl::roots_here: live per-mount locks, records while mounted.lock is live) for the timer guard and slicefs gc; an unreadable ctl/ refuses
- [Phase 60]: 60-05: a --read-only mount alone holds its own ctl/mount-<id>.lock and record (no prepare), so the GC guards count it
- [Phase 60]: 60-05: a --read-only mount beside the private host of an embedding program runs alone (typed NoMoreMounts)
- [Phase 60]: 60-06: Siblings set holds weak handles to the writers of one store location; locate asks them after the map, bases and store index; only written packs answer; load_pack proves the hit (A21)
- [Phase 60]: 60-06: AppBuilder::share_dedup (default on) keys one sibling set per store home key
- [Phase 60]: 60-07: the watcher of a mount ends only the go-nfsv4 child of this pid whose command line names its canonical mount point (own_servers over unmount::fuse_t_servers_of)
- [Phase 60]: 60-07: a joined root on macOS answers its client when its watcher sees the volume (MountJoiner.appear_within = 30 s; None in test hosts)
- [Phase 60]: 60-08: F11 now documents a program that embeds SliceFS (start()) beside another mount; slicefs mount beside such a program gets F44 (does not add mounts)
- [Phase 60]: 60-08: tests compare messages on the path /s so each format! literal occurs once (facts check)
- [Phase 61]: 61-01: E1 applied, the engine round is the GC cut; the Phase 60 guard is removed everywhere; gc checks only readers each round
- [Phase 61]: 61-02: engine proof of E1 with the shared writer set: sibling_run (58 hits over 12 seeds), each-step and four ManualClock cases; no engine bug
- [Phase 61]: 61-03: one collector per store process (R3): a leaf-lock slot in StoreHost, CollectorUse RAII; the last writable root stops it before its renew thread
- [Phase 61]: 61-04 R4: the renew thread of a branch writer starts at the branch open, before a write log replay; it is the renew thread of the root
- [Phase 61]: 61-04: two-root crash rounds live in crash_inproc (host A two mount-lite roots on one App and fault; host B mounts each root with the real start)
- [Phase 61]: 61-05: with no --store, unmount does not wait for a store process only while it holds ctl/mounted.lock and has another held mount lock open
- [Phase 61]: 61-06: signals::install takes a stop function that returns the busy mount points; signals::stop_text is the one literal (row F52)
- [Phase 61]: 61-07: the first commit of a new branch runs in start_in after Arc::new(fs), through commit_timer::commit_now, with no message
- [Phase 61]: 61-07: the .ref ref_id comes from the note of the head; a note that does not read gives ref_id null (root list joins by engine name)
- [Phase 61]: 61-08: root list joins a .ref link to its ref by ref ID, else by engine name; mounts sorted by printable mount point
- [Phase 61]: 61-09: report lists a record when its own lock is held, or with no lock file while mounted.lock is held; mount.N.role first|joined|alone, unknown otherwise
- [Phase 61]: 61-10: the FUSE-T server of a mount point is chosen by its exact last argv element (KERN_PROCARGS2 on macOS, /proc cmdline on Linux); a pid whose argv cannot be read is not chosen
- [Phase 61]: 61-11: ctl/ of an s3:// store is <run_dir>/store-<digest of location and endpoint>/ctl; key run_dir (SLICEFS_RUN_DIR, no flag), default XDG_STATE_HOME/slicefs else HOME/.local/state/slicefs; with none the v2.7.0 place and a note; a live lock in the old place refuses
- [Phase 61]: 61-12: R7 state made as A writes+fsyncs+deletes+commits p.bin (a pack no commit names), B writes the same bytes uncommitted (a sibling hit); packs reach the store only at a commit in this build; a test never kills a gc that cannot prove a lease dead
- [Phase 61]: 61-13: origin/develop merged into the phase branch before the final gates
- [Phase 64]: 64-01: a mount whose unmount worker cannot start ends at the bound (limit + force), as planned
- [Phase 64]: 64-01: SignalStop.late is read only by tests; production prints each late line through StopOps::late
- [Phase 64]: 64-02: a late mount runs the step after the limit (lazy unmount on Linux) before its session stop, so the process cannot exit before it
- [Phase 64]: 64-02: mount.unmount_limit (file/env, no flag) is a value of the whole store; a later mount with another limit is refused
- [Phase 64]: 64-02: the stop thread of stop_all waits poll by poll, so a test clock cannot run past the last report (Linux flake fix)
- [Phase 64]: The FUSE-T unmount watcher takes a volume as gone only when sysctl vfs.generic.vfsidlist no longer has its fsid: getfsstat hides a mount while a failed unmount of a busy volume runs
- [Phase 66]: 66-01: SnapFile PageCache is LRU with its own slab list in snap_file.rs (not shared with index::PageCache); a second put of a kept offset replaces the page and counts its bytes once
- [Phase 69]: 69-01: the SlowBackend seam through AppBuilder::backend + mount::start works (SEAM OK); the end-to-end level of Phase 69 is three e2e tests in patient_wait_tests.rs
- [Phase 69]: 69-01: integration busy rounds are real upload ends; each round starts after a busy attempt and fills the open pack to the cap
- [Phase 69]: 69-02: Patience feeds a local epoch (+1 per key change of (part, store count), compared element by element) to Stall::observe; the first check adopts the part with no change
- [Phase 69]: 69-02: stall_limit reaches each fs through HostPlaces::stall_limit (DI), no StartArgs field; RecoverOpts carries it for the replay
- [Phase 69]: 69-02: stop tests stop a waiter only when its slice deadline is on the clock (blocked), never at its entry (found by mutation M5)
- [Phase 69]: 69-03: the no-progress limit of a request is now stall_limit (60 s default), was a fixed 120 s from the job start; REQUEST_MAX removed
- [Phase 69]: 69-03: SyncWait::wait_on_until is a tracked loop with a wake on a ManualClock, and ManualClock tracks of one thread nest (cure for 1-10 ms gate polls costing a 5 ms real slice per clock stop)
- [Phase 69]: 69-04: retry_busy pause ends early only at a stop (cancel = stop), not at store progress; progress is seen at the next check, at most PAUSE_MAX later
- [Phase 69]: 69-04: WAIT-03 PARTIAL by decision: retry_busy + Retried/GiveUp built; handle_flush (replay Flush, fsync), S7 harness write/commit and a commit test use it; production commit and replay Write/Release move in Phase 71
- [Phase 69]: 69-05: the retry thread checks a parked item's Patience before each attempt too; an item whose time is up makes no attempt, an item that waited behind another head sees the progress and keeps its deadline
- [Phase 69]: 69-05: the park space wait has a clock track and space_freed calls runs() before the notify (as has_work); cure of an i02 manual-clock flake; no change on the system clock
- [Phase 69]: 69-05: at unmount a parked request on a busy store gets one last attempt, then EIO (destroy sets the stop flag first); before, the park retried until done or 60 s
- [Phase 69]: 69-06: the mutation tally counts by plan log: 36 deterministic red rows (31 planned + 5 extra in 69-03) + 1 statistical (M32); the plan's sort -u count of 31 hides the duplicated IDs M17-M20
- [Phase 69]: 69-06: a test script now sets a done flag while still tracked; advance_until waits for it, not JoinHandle::is_finished (cure of a Linux flake in w02_a_step_waiter_in_a_request_waits_through_five_rounds)
- [Phase 69]: 69-06: WAIT-03 stays open (partial by decision, Phase 71); WAIT-01 and WAIT-02 are complete
- [Phase 70]: 70-01: case-2 rig uses large_object_min 8 KiB (large_object_min below the default small_object_max 4 KiB is BadInput)
- [Phase 70]: 70-01: the eight big-chunk file-writer test passes on the base, so it is an active guard (Plan 70-04, M24)
- [Phase 70]: 70-01: the big-chunk e2e test uses the default pack size, so no ordinary pack upload blocks a request or park thread off the clock
- [Phase 70]: 70-02: the hand-back is a thread scope (storage_engine::HandBack) that only retry_or_park and the park enter; a mount park has SLOT_YIELD = 10 s
- [Phase 70]: 70-02: in the bounded slot wait the hand-back end wins a tie with the fixed 10 s end; the stall tie rule is for 70-03
- [Phase 70]: 70-02: rig threads that fill the store enter a short hand-back inside the shared helper (fill_open_pack, fill_to_the_cap, helper threads, request_write)
- [Phase 70]: 70-03: the slot turn sets the start of the stall and the hand-back at the top of the first turn, before the claim step
- [Phase 70]: 70-03: a flush slot wait counts one turn in Writer::slot_waits (a test count), so a guard can see the flush at its wait
- [Phase 70]: 70-03: the long-seed rig sets slot_stall above the virtual time of its hooks; its clock jumps are not the time of its real uploads
- [Phase 70]: 70-04: Tuning::slot_wait removed (O1 variant A); M23 applied in ChunkStore::with_writer so it reaches every front write; the big-chunk e2e helpers have no hand-back
- [Phase 70]: 70-04: ENG-01 marked complete; ENG-03 left open for the owner: its case-2 e2e test has an open flake (deferred-items D70-04-1)
- [Phase 70]: 70-05: the lost-lease wake is a guard around every lock of held (HeldGuard); its drop wakes the slot waiters after held is let go
- [Phase 70]: 70-05: M34 is proven by a new engine test on a clock whose slice lasts until a wake; the front renewal test stays green with the break
- [Phase 70]: 70-05: ENG-02 is not marked complete: its WINDOW part is Plan 70-06
- [Phase 70]: 70-06: try_put decides NoSlot through a may_wait switch of store_in (store_at); the large-slot test before the compression is an early exit
- [Phase 70]: 70-06: the waits of the WINDOW loop reuse slot_turn (claim, lost lease, close, stall, hand-back in one place)
- [Phase 70]: 70-06: the front waits do nothing on a hash-only or read-only front
- [Phase 70]: 70-06: M38 needs a new test (WINDOW free in wait_slot_event after a try that found no slot); the 70-01 test sees the pre-wait only
- [Phase 70]: 70-07: the slow-link floor in limits.md uses the pack size of the code (32 MiB default, up to 64 MiB), not the 8-16 MiB of the plan context
- [Phase 70]: 70-07: config.md says apart that the stop signal does not end the slot wait (D-04)
- [Phase 71]: 71-16: the root commit retry keeps the next free upload slot for its cut (storage_engine::SlotReservation) in place of the growing hand-back of 71-15; the cut hands back at once at each try (D-15 again); the reservation ends at the made cut, at every end of the retry and at the close of the front
- [Phase 71]: 71-18: after a wait gives up at its stall limit, a later wait on the same store ends busy at once until a pack write returns (engine rule; the mark lives in the own part of StopFlag, Store keeps its fields)
- [Phase 71]: 71-18: the final commit at the unmount keeps its own stall limit (storage_engine::OwnStall): with no write log it is the last chance to keep the changes (owner question)
- [Phase 71]: 71-18: a pack write that returned is progress before its end is counted (the activity count; the gap of #851)
- [Phase 72]: 72-01: StepPolicy (Off, After(K), default 3) injected by set_step_policy; Tries per call; locked in-order stream step is final (Ok(false) = EIO with note, never a loop); D-02 part (b) passed
- [Phase 72]: 72-02: write.step_fallback (off | whole number >= 1, default 3, 0 refused) from Config through the App (AppBuilder::step_policy wins) to the mount and recovery file systems; D-02 part (a) passed: a locked step with no store progress ends at the stall limit; a read of a stream needs the tail stored, so the spike warms A first
- [Phase 72]: 72-05: the post-apply loop has no count of its own; only the off policy gives up. Tries::in_a_row removed.
- [Phase 72]: 72-06: live.steps_dropped and live.step_fallbacks are flat keys of live (busy_sources keeps seven keys); rows Steps dropped and Step fallbacks; the steps: line and the S7 line end with the counters
- [Phase 72]: 72-07: the push hook is the seam of the real-fsync tests (overlay_base and the empty manifest of a truncate to 0); the one-file stress case uses drop_every 1 with a 1 KiB dirty limit
- [Phase 72]: 72-09: a read error of the committed state is an errno at every write-path reader; only NotFound is no content (CR-01)
- [Phase 72]: 72-09: with_inode_locked waits for a cell with no stripe held (try under the stripe, wait, retake); reclaim_inode left for #900
- [Phase 72]: 72-10: a stop ends the slot wait of a locked fallback step (storage_engine::StopEnds scope, entered only by Tries::fell_back; no slot_wait, no give-up mark); StepFallback and StepDecision are #[non_exhaustive]; meta_read_err marks MetaError::Busy
- [Phase 73]: 73-01: run.sh harness knobs HARNESS_WRITE_BPS, HARNESS_THROTTLE_DEV, HARNESS_TMPDIR_VOL (by hand, reversible; owner OK wanted); argv self-check harness-knobs-selftest.sh
- [Phase 73]: 73-02: the page says a full disk gives EIO (no ENOSPC); busy rows link to README stats; SLOT_YIELD and THROTTLE_WAIT are named exceptions in 73-WAITS.md, open owner question on SC4 wording
- [Phase 73]: 73-03: no new test; every busy-mark consumer has an existing test red under its mutant; M67 named tests survived but wider tests are red; M69 equivalent; M66 has no unit test (level gap)
- [Phase 73]: 73-04: H = 02543a3b (head of 73-03); 28 local gates, run.sh all exit 0, coverage floor 95.00 ok (workspace 95.61); no flake, no fix commit
- [Phase 73]: 73-06: one comment on #170 after COMMENT=allowed, #170 left open for the owner; REQUIREMENTS DOC-01..03 complete, COND-01 not needed; owner options slot_yields stats key and WINDOW process global not done
- [Phase 73]: 73-05: FAST=PASS and SLOW=PASS on H (no EIO, flusher_errors=0, every busy counter 0); the first two probes failed by a method fault (control on the same file), fixed; COND-01 not needed (max_dirty 66 of ceiling 152); COMMENT=allowed for 73-06
- [Phase 73.1]: 73.1-01: flush_turn reads StopEnds+stop (Stopped) after the lost lease, and the thread hand-back only after a stop (Busy(y), slot_wait+1, slot_yields+1, no give-up); stall keeps priority
- [Phase 73.1]: 73.1-02: Route A - only run_mount and its joins set mount.unmount_limit on the file system; programs that call mount::start directly get no bound (owner note)
- [Phase 73.1]: 73.1-02: the final commit bound is stop_bound = unmount limit only when the stop flag is set and the limit is below the stall limit; final_limit feeds the retry and the destroy lines (D-04, D-05)
- [Phase 73.1]: 73.1-03: D-06 entered only in request_scope and run_attempt (StopEnds next to the deadline scope); the public RequestScope is unchanged, so direct RequestScope::enter callers outside slicefs keep the old behavior
- [Phase 73.1]: 73.1-04: the stop classification (FlushStep::Stopped, the stop error of commit_timer::commit) needs the stop flag AND StopEnds::current(), so the final commit and the first commit of a mount start keep their error types
- [Phase 73.1]: 73.1-04: StopEnds for the whole flusher and commit timer threads (they never run the final commit) and around commit_retrying only in ctl::commit; the fence cut of file_fence gets no stop mapping (file_fence drops the error to EIO)
- [Phase 73.1]: 73.1-05: W17 option (a): start_in runs recover_pending of a joined root (HostRole::Joined) in StopEnds; the first root keeps its rule (it replays before its signal handler)
- [Phase 73.1]: 73.1-05: no StopEnds for the collector: a round has no slot wait (one-thread writer, copies in ordinary packs uploaded by the round thread); its exit delay is a backend call in flight (owner item)
- [Phase 73.1]: 73.1-06: user docs say the slot waits end within one second at the stop (SLOT_WAKE slice), not at once; commands.md and README keep 'not the final commit deadline' (owner item)
- [Phase 73.1]: 73.1-07: M88 stays the pre-gate sync site; the cut and finish sites of the stop mapping are M96/M97; the mutation tally is 27 mutants (M72-M98), all red
- [Phase 73.1]: 73.1-08: M77 is equivalent for the equal-limit guard test (same control line); the guard sees M77 + the slot_turn tie (M102); tally 29 first-order mutants M72-M100, all red
- [Phase 73.1]: 73.1-08: the exit 75 help says "if that limit is shorter" (af:plain); the final code head is H=176764c7
- [Phase 73.1]: 73.1-09: the no-wal lost-end text is fixed in filesystem.rs (final_commit_error), not in slicefs-traits busy_text, which stays true for a park hand-back
- [Phase 73.1]: 73.1-09: from the code a collector round has no slot wait (store_new uploads on the round thread); the docs no longer list it

### Pending Todos

None.

### Blockers/Concerns

- Phase 34 (from Phase 33 review WR-02): closed by 34-02. A mount keeps a head that no ref names as a temp branch (24 h) before it switches; `root set <store> <id> kind branch` keeps it.
- Phase 26: this interim build writes format 8 headers with flat maps (review IN-02); the Phase 26 root record check must refuse such stores cleanly. Also take IN-01 (read `next_ino` after `take_all()`) and IN-05 (bench `--l` default 4096) there.
- Phase 26: the product writes no refcounts today, so only synthetic rows measured the refcounts map.
- Phase 26: the flat-map store code goes away. The "1/5 of the flat time" check (PMAP-07) needs a flat baseline; measure it with release `v2.3.0`.
- Phase 27 (migration, #155) deferred by the owner on 2026-11-28: no current users. Bring it back only when users have stores of a published release and a later release changes the store format. Open design point for then: snapshots are not carried over by the planned copy path.
- Phase 29: with prolly maps, a bad metadata node can damage many files or a whole snapshot. The scrub report must handle a bad node, not only a bad chunk.
- Idle index merge can rewrite GBs after a short pause and is not stopped by new writes (#141).
- Writes do not scale past 2 workers (the single pack appender is the likely cause); see the Phase 21 deferred list.
- Closeout of v2.2 was `override_closeout`: 22 deferred items acknowledged (table below); Phases 18-23 read as `stale` in the GSD tool because later phases changed covered source files (all reports say `passed`).
- v2.4 Phase 31: not verified yet whether the `wal/buffered.rs` strategies sync non-`Op` records; registry records must be synced under every `--wal` strategy (REG-02). Add the registry lock and the per-root lock to the debug rank checker before first use.
- v2.4 Phase 31: the write log has no root identity today (fixed in Phase 34); until then a crash on one root must not be followed by a mount of another.
- v2.4 Phase 32: the GC race protocol for a ref made from a raw hash (GC-02) is the only open design choice; a spike decides it. The registry checkpoint is O(refs) per commit; REG-06 and GC-03 measure the breakpoint (soft limit about 10,000 refs).
- v2.4 Phases 31-34: `snapshot` is removed in Phase 31 and tags cannot be mounted before Phase 34, so there is no way to mount a past state in between. No store is in use (no backward compatibility).
- NVMe backend milestone: the NVMe 2.0 spec facts (KV, Computational Programs, Subsystem Local Memory) came from a lossy text decode of the ratified PDFs; check them again against the ratified texts (DEC-02, moved from v2.5 by the owner on 2026-12-08).
- v2.5 close: `PREREG.md` line 9 and line 268 (frozen text) need an amendment with a date from the owner.
- v2.6 close: tag ruleset 29175082 is disabled (owner decision 2026-12-14). It stays off until the owner enables it.
- v2.7 close: READ-01 is partly met and accepted by the owner (73 syscalls per MiB against 24-32); the rest is in #657. The cold-read CPU target of about 1 ms per MiB is not met.
- v2.7 close: open flakes #683, #659, #665; no v2.7 phase has a VERIFICATION.md.
- Phase 57 (57-10): owner decisions open. (1) BOPEN-01: the branch open is flat, `root create` is bounded but not equal at about 100 and 5,000 packs (accept, or first make the hit proof read cheaper, F2). (2) F1: the index does not name packs of a writer with no delta (v2.6.0/v2.7.0 or `store_index` off) after a gc that says "up to date"; rebuild in that case, or keep D7.
- (resolved) 57-11 coverage gate: #712 fixed by #732; the slot wait of large uploads fixed by e7c9b7b0; the gate passed at 95.53

### Roadmap Evolution

- Phase 21.1 inserted after Phase 21: Store header with compat, ro-compat and incompat feature flags, and a written format policy (#154); owner agreed #154 joins v2.2 after Phase 21
- Phase 21.2 inserted after Phase 21.1: Thread-safety verification and CI gates (user asked for formal verification and static analysis on every build) (URGENT)
- v2.3 roadmap: #215 is split into two phases (25 format and layout; 26 maps in the paths, GC, crash replay and the benchmark) instead of three, so the milestone has 6 phases and the benchmark (PMAP-07) is not a single-requirement phase
- v2.4 roadmap: the research build order had seven steps; `root commit` (ROOT-06 only) is folded into the `ctl/` spool phase, so the milestone has six phases (31-36). MNT-02 (per-root flock) and PIN-02 (expiry) sit in Phase 33, where `root list`, `root delete` and `pin add --ttl` need them; REG-04 (selectors) sits there too; REG-06 (10,000-ref registry measurement) sits in Phase 32 with GC-03
- v2.5 roadmap: the research suggested 7 phases; the owner added a reference S3 backend, which is its own phase (43) after the traits exist in the product. 8 phases (37-44) is above the standard band of 4-6: the milestone has three decision gates (37 freeze, 39 equal-effort prototypes, 40 ADR) and two high-risk integration steps (41, 42) that fold badly into neighbors. If fewer phases are wanted, the folds are 37+38 and 41+42. INT-04 (log-side fault mock) is mapped to Phase 42, where the log moves. QUAL-01 and QUAL-03 hold at each merge and are mapped to Phase 44.
- Phase 41 edited: edited fields: title, goal, requirements, success_criteria (mount SliceFS on storage-engine, local and S3 emulators; takes in Phase 42)
- Phase 42.1 inserted after Phase 42: Owner request 2026-12-07: DI/IoC composition root in main (Config from clap+env+TOML --config, App owns shared services, one store-open factory, commands take &App, delete global select state); ADR 0002 first, sliced PRs with CI and crash gate
- v2.6 roadmap: 8 phases (44-51) is above the standard band of 4-6. The owner order is serial and fixed, and each step is a different kind of work: engine fixes, test clock, new test suite, GC and index, remote layout, release. The remote layout (8 requirements) is two phases, split at the OBJ-08 decision gate (the owner allowed one or two). If fewer phases are wanted, the folds are 45+46 (virtual time and the in-process suite), 48+49 (remote layout) and 50+51 (release); the fold of 50+51 puts the owner inputs of REL-06 on the whole release. DOCF-01 (#398) sits in Phase 50, before the release and next to the README and man page that the archives carry.
- v2.8 roadmap: 6 phases (57-62), the top of the standard band of 4-6. The owner order is fixed: #709, then #160 and #164, then #92, then #110. #160 and #164 are two phases because GUIDE-04 documents `slicefs report` (RPT-01) and the check of `commands.md` needs the command to exist; the possible fold is 58+59 (8 requirements). #92 is split in two as the owner allowed: Phase 60 (sessions, gate, log, lock) ends with a guard (no GC while more than one root is mounted) so that it is a safe stop, and Phase 61 holds the GC cut, crash replay, unmount and signals, and `root list`. #110 is a phase of 2 requirements because it touches only a benchmark and a design doc; it is independent and can run in parallel with any phase. Research is likely needed for Phases 57, 60 and 61.
- v2.10 roadmap: 7 phases (67-73), above the standard band of 4-6. The research build order is kept: evidence (67), `Stall` primitive (68), patient waiters (69), engine slot wait #734 (70), release, replay and commit #422 (71), step fallback #655 (72), close #170 and docs (73). Each requirement category (EVID, STALL, WAIT, ENG, REL, STEP, DOC) is one phase, so each phase has one kind of change and its own virtual-time tests. Possible fold: 68+69 (the primitive has no user-visible effect until the waiters use it; the fold gives 6 phases and 7 requirements in one phase). Phase 72 depends on 67 and 69 only and can run in parallel with 70 and 71. STEP-02 is in 72 because the fallback counter has nothing to count before the fallback exists. STALL-01 ("the only time rule") is built in 68 and checked as a whole in 73. The fix for a ZERO manifest digest, if EVID-04 proves it, has no requirement ID; it is a conditional item of 71. COND-01 (`CreditGate`) is a conditional item of 73 and is not counted in the 23. Research flags: Phase 67 (the S7 run and the split of `finish_inner`; the cause of the 45.6 s commit is unknown), Phase 70 (check `storage/shared.rs` and `storage-s3/shared.rs` for a hidden wait that the stall rule would hide; progress is a whole pack), Phase 71 (release retry shape, park or loop; whole-commit retry after a made cut needs proof in the crash suite), Phase 72 (spike first: a locked step against a single-publisher token; if the locked step blocks a reader of the same file or a queued commit beyond the stall limit, use the token plus a flush exclusion), Phase 73 (a design review of `CreditGate` only if it is built). Phases 68 and 69 need no research.
- Phase 73.1 inserted after Phase 73: A stop bounds every slot wait (owner decision 2027-01-01, supersedes Phase 70 D-04; STALL-04) (URGENT)

## Deferred Items

Items acknowledged and deferred at milestone close, most recent first:

| Category | Item | Status | Deferred At | Milestone |
|----------|------|--------|-------------|-----------|
| debug_sessions | 71-17-seed-busy-two-stalls | awaiting_human_verify | 2027-01-02 | v2.10 |
| debug_sessions | 764-put-counts | awaiting_human_verify | 2027-01-02 | v2.10 |
| debug_sessions | 836-pack-list-four-objects | diagnosed | 2027-01-02 | v2.10 |
| debug_sessions | 842-rig-disk-io | awaiting_human_verify | 2027-01-02 | v2.10 |
| debug_sessions | 843-upload-end-count-flake | awaiting_human_verify | 2027-01-02 | v2.10 |
| debug_sessions | 850-flush-test-script-stall | awaiting_human_verify | 2027-01-02 | v2.10 |
| debug_sessions | 853-slot-wait-snapshot | awaiting_human_verify | 2027-01-02 | v2.10 |
| debug_sessions | 907-snapshot-tags-hang | awaiting_human_verify | 2027-01-02 | v2.10 |
| debug_sessions | 909-gate-test-race | awaiting_human_verify | 2027-01-02 | v2.10 |
| debug_sessions | destroy-busy-finalize-REVIEW-FIX | all_fixed | 2027-01-02 | v2.10 |
| debug_sessions | destroy-busy-finalize-REVIEW | issues_found | 2027-01-02 | v2.10 |
| debug_sessions | gc-cut-hang-s3-boost | awaiting_human_verify | 2027-01-02 | v2.10 |
| debug_sessions | v292-backport-note | unknown | 2027-01-02 | v2.10 |
| deferred_items | 70/deferred-items.md: D70-04-1 ENG-03 e2e flake (cause in the test rig, fixed; open parts: #843, D70-04-2; marked by hand) | acknowledged | 2027-01-02 | v2.10 |
| deferred_items | 70/deferred-items.md: the 5 loop rows of the D70-04-1 table (Loop column: done; marked by hand) | done | 2027-01-02 | v2.10 |
| deferred_items | 70/deferred-items.md: D70-04-2 real-time event limits under heavy load (report only; #842) | acknowledged | 2027-01-02 | v2.10 |
| deferred_items | 70/deferred-items.md: D70-06-1 the pre-wait of the big-chunk cut is for the large kind first (report only) | acknowledged | 2027-01-02 | v2.10 |
| deferred_items | 70/deferred-items.md: D70-06-2 an error of a background upload goes to the next try of the cut (report only) | acknowledged | 2027-01-02 | v2.10 |
| debug_sessions | 686-rehash-crash-resume: fix merged (PR #692, #686 closed); a check by a person is open | acknowledged | 2026-12-17 | v2.7 |
| debug_sessions | commit-sync-26s-stall: no product change; the flusher tests wait under the watchdog with no time limit; a check by a person is open | acknowledged | 2026-12-17 | v2.7 |
| debug_sessions | stress-harness-ab: cause found and fixed (PR #695, median pair ratio 0.976); a check by a person is open | acknowledged | 2026-12-17 | v2.7 |
| deferred_items | 53/deferred-items.md: by-hand scripts with the old rehash form and layout (fixed by PR #687); rehash on a tag-only store (fixed in Phase 53, PR #667) | acknowledged | 2026-12-17 | v2.7 |
| deferred_items | 55/deferred-items.md: clippy let chain, macOS read memory, slot hit rate, pools off with 16 MiB chunks (all fixed in 55-07 or before) | acknowledged | 2026-12-17 | v2.7 |
| deferred_items | 56/deferred-items.md: 1. clippy let chain on the nightly host toolchain (the pinned gate is clean) | acknowledged | 2026-12-17 | v2.7 |
| deferred_items | 56/deferred-items.md: 2. the stress binary slower than the baseline (closed by PR #695) | acknowledged | 2026-12-17 | v2.7 |
| debug_sessions | crash-inflight-snapshot-late: test-model fix for a tag in flight at a crash; a check by a person is open | acknowledged | 2026-12-15 | v2.6 |
| verification_gaps | 45/45-VERIFICATION.md: VT-02 and VT-03 gaps_found; no override, deferred to the next milestone (#632, #451, #466) | deferred | 2026-12-15 | v2.6 |
| context_questions | 51/51-CONTEXT.md (5 research questions R-1 to R-5 for the Phase 51 plan step; Phase 51 is complete) | 5 questions | 2026-12-15 | v2.6 |
| deferred_items | 50/deferred-items.md: 50-01 clippy `type_complexity` at `collect.rs:863` seen in a dry run | acknowledged | 2026-12-15 | v2.6 |
| context_questions | 43/43-CONTEXT.md (1 question: the Phase 37 scripts `check-phase37.sh` and `run-all.sh`; deleted by PR #402) | 1 questions | 2026-12-09 | v2.5 |
| deferred_items | 41/deferred-items.md: Phase 37 scripts that name deleted code (found by plan 41-13) | acknowledged | 2026-12-09 | v2.5 |
| deferred_items | 41/deferred-items.md: Power-loss lab scripts read the FORMAT file (found by plan 41-16) | acknowledged | 2026-12-09 | v2.5 |
| deferred_items | 41/deferred-items.md: Found by plan 41-29 (head and write log on the engine branch) | acknowledged | 2026-12-09 | v2.5 |
| deferred_items | 43/deferred-items.md: Found in 43-05 (a truncated profile file can stop the coverage run) | acknowledged | 2026-12-09 | v2.5 |
| phase_37 | BASE-01 baseline: 8 of 11 cells complete (chunk, index1m and index10m on macOS and Linux, boost-linux, crash-linux; PR #381); not complete: tests-linux, coverage-linux, tests-macos. No BASELINE.md (37-10 not run). Dropped by the owner 2026-12-08 with QUAL-02: the baseline is not run again (v2.5 audit) | dropped | 2026-12-09 | v2.5 |
| phase_37 | BASE-03 / 37-09: PREREG.md frozen 2026-12-07 at d2eef508 (PREREG.freeze), after the quick prototype speed runs of 2026-12-03. The scored use is superseded by "design C now" (2026-12-03); the QUAL-02 use is gone with QUAL-02 (2026-12-08) | superseded in part | 2026-12-09 | v2.5 |
| phase_38 | LAB-06 create race: CI run 47226519602 (2026-12-03, 252b4ade) green on VersityGW and RustFS, accepted by the owner 2026-12-08 and recorded in labs/storage-lab/LONG-TESTS.md. Lab 1 GiB tests and full-size runs: not run, superseded by ADR 0001 (v2.5 audit) | LAB-06 done; long runs superseded | 2026-12-09 | v2.5 |
| phase_39_40 | Prototypes A, B, C built and measured outside GSD plans (39-*.md files); DEC-01 score not computed (replaced by "design C now"); the 1 GiB and full-size S3 runs not done. Closed by the v2.5 audit: DEC-02 moved to the NVMe backend milestone; DEC-03 accepted with deviations (A and B in labs/ with no tags) | superseded | 2026-12-09 | v2.5 |
| debug_sessions | 170-eio-under-load: fix merged (PR #278); the owner check on a slow Linux disk is open | acknowledged | 2026-12-02 | v2.4 |
| verification_gaps | 28/28-VERIFICATION.md: CRSH-02 nightly run needs crash.yml on main (next release) | acknowledged | 2026-11-29 | v2.3 |
| deferred_items | 19/deferred-items.md: From 19-09 | acknowledged | 2026-11-26 | v2.2 |
| deferred_items | 19/deferred-items.md: From 19-10 | acknowledged | 2026-11-26 | v2.2 |
| deferred_items | 19/deferred-items.md: From 19-16 | acknowledged | 2026-11-26 | v2.2 |
| deferred_items | 19/deferred-items.md: From the 19-REVIEW fixes | acknowledged | 2026-11-26 | v2.2 |
| deferred_items | 19/deferred-items.md: Closed by the 19-REVIEW fixes | acknowledged | 2026-11-26 | v2.2 |
| deferred_items | 19/deferred-items.md: Closed by 19-12..19-15 | acknowledged | 2026-11-26 | v2.2 |
| deferred_items | 19/deferred-items.md: From the Phase 19 verification (2026-11-23) | acknowledged | 2026-11-26 | v2.2 |
| deferred_items | 20/deferred-items.md: Open | acknowledged | 2026-11-26 | v2.2 |
| deferred_items | 20/deferred-items.md: Decided (closed for Phase 20) | acknowledged | 2026-11-26 | v2.2 |
| deferred_items | 21/deferred-items.md: Open | acknowledged | 2026-11-26 | v2.2 |
| deferred_items | 21/deferred-items.md: Closed in Phase 21 | acknowledged | 2026-11-26 | v2.2 |
| deferred_items | 21.1/deferred-items.md: Open | acknowledged | 2026-11-26 | v2.2 |
| deferred_items | 21.2/deferred-items.md: 1. Flaky pool_panic_tests child start on a loaded Mac (found in 21.2-01, Task 1 gate) | acknowledged | 2026-11-26 | v2.2 |
| deferred_items | 21.2/deferred-items.md: 2. Follow-ups of the unsafe review (found in 21.2-09) | acknowledged | 2026-11-26 | v2.2 |
| deferred_items | 21.2/deferred-items.md: 3. The kill(pid) guard of unmount.rs (D-33, from 21.2-09) | acknowledged | 2026-11-26 | v2.2 |
| deferred_items | 21.2/deferred-items.md: 4. Owner question: the loom preemption bound (from 21.2-01 and 21.2-06) | acknowledged | 2026-11-26 | v2.2 |
| deferred_items | 21.2/deferred-items.md: 5. Race (a) uses the research variant of D-27 (from 21.2-04) | acknowledged | 2026-11-26 | v2.2 |
| deferred_items | 21.2/deferred-items.md: 6. Pitfall 10 lock wait (from 21.2-04) | acknowledged | 2026-11-26 | v2.2 |
| deferred_items | 21.2/deferred-items.md: 7. D-29 outcome of each race | acknowledged | 2026-11-26 | v2.2 |
| deferred_items | 21.2/deferred-items.md: 8. Owner step: required checks and the release gate (D-06) | acknowledged | 2026-11-26 | v2.2 |
| deferred_items | 21.2/deferred-items.md: 9. Owner choices on the time limits (D-03) | acknowledged | 2026-11-26 | v2.2 |
| deferred_items | 21.2/deferred-items.md: 10. Items of the CONTEXT Deferred list that stay deferred | acknowledged | 2026-11-26 | v2.2 |

## Session Continuity

Last session: 2027-01-02T10:55:00.000Z
Stopped at: Completed 73.1-10 (all gates again on the code head 73137a44)
Resume file: None

## Operator Next Steps


- Plan Phase 67 with /gsd-plan-phase 67 (first phase of milestone v2.10; the S7 run on current code is its research)
