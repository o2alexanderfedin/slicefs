---
phase: 34-mount-write-log-owner-and-temporary-branches
plan: 03
subsystem: cli
tags: [mount, write-log, recovery, crash, refs, rust]

requires:
  - phase: 34-mount-write-log-owner-and-temporary-branches
    provides: "34-01: switch record, resolve_target, refuse_foreign_log, switch_head; 34-02: rescue_detached_head"
provides:
  - "recover_pending_log and RecoverOpts in mount_target.rs: a pending write log is replayed onto its own owner and committed before the target is resolved and before any switch (Phase 35 root commit reuses it)"
  - "start: recovery right after check_default when the scan shows a log, then a new scan; the old replay block after the switch is gone"
  - "The line `Replayed <n> request(s) from the write log of ref <id> (<m> skipped).` (`of the detached head` for owner NIL)"
affects: [34-05, 34-08, 35]

actuals:
  tokens: 11000
  tasks: 3
  commits: 5

plan_head_before: 072991e5933569ffaa8d1728c25dc8b45d68c793
plan_head_after: ebe357200e97b0372a23555da835fff8f184a28b

tech-stack:
  added: []
  patterns:
    - "Recover, then resolve, then switch: the commit of the recovery is the first write that cuts the log, so the switch guard never trips"
    - "Library crash of a head that no ref names: load_attached, PerOp log at the next segment, a request through the handlers, flush_wal, drop with no commit"

key-files:
  created: []
  modified:
    - crates/slicefs-cli/src/mount_target.rs
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/tests/mount_roots_tests.rs
    - docs/user/roots.md
    - docs/user/limits.md
    - docs/design/write-log.md

key-decisions:
  - "The recovery records --hash itself (RecoverOpts.hash) and start passes None to its own node-store step afterwards, so the hash is recorded once, before the replay (T-34-10)"
  - "open_at_head takes the head and the registry, not the whole StoreState (StoreState is not Clone, and the recovery needs the state again)"

requirements-completed: [MNT-03]

status: complete
---

# Phase 34 Plan 03: Replay a pending write log onto its owner first Summary

A crash on ref B followed by `mount --root A` now replays B's log onto B's tree and commits it before the mount resolves A or writes the switch record. B has every write, A is unchanged, and nothing is applied to the wrong ref.

## What was built

- **`recover_pending_log(store, _lock, state, opts)` (`mount_target.rs`):** returns zero counts for an empty log. Otherwise it opens a node store (`open_node_store` with `opts.hash`), builds the metadata store at the head of `state` (the owner of the last `RootUpdate`, or NIL), makes the file system with the zstd level and dirty config of the mount, streams the log with `oplog::replay_log`, then always calls `MetadataStore::commit`, then `flush_wal`, then `shutdown_wal` and `content().close()`. A replay or commit error closes with no commit and returns `write log replay failed: ...` or `commit after replay failed: ...`; the log stays. It prints `recovery_line` on stdout.
- **`start` (`mount.rs`):** after `check_default`, when `!state.log.is_empty()`: build `RecoverOpts` from the mount settings, recover, scan again. The replay block after `SliceFsFilesystem::new` is removed (the log of the mount is empty there). `expiry::run_pass` and the threads are unchanged.
- **`open_at_head`** is `pub(crate)` and takes `(head, registry)`; `open_node_store` is `pub(crate)`.
- **Guards kept:** `refuse_foreign_log` and the check in `switch_head` stay. `switch_head` has its own unit test.
- **Docs:** `docs/user/roots.md` (section "The write log of a mount": the three steps, the exact `Replayed` line, the two error texts, the note that a bad `--root` still replays; "After a crash"; two sentences that said a refused mount writes nothing), `docs/user/limits.md` ("What replay does at mount": step 1 names the owner, step 5 "It commits the replayed state to that ref, then opens the ref that was asked for."), `docs/design/write-log.md` (the owner section and a new "The order of a mount start" with the crash points and the test names). The two old refusal messages are gone from `roots.md` because no user can reach them now.

## Tests

`mount_roots_tests`: 22 (was 15). New: `crash_on_b_then_mount_a_replays_onto_b` (replaces `a_pending_log_of_another_ref_refuses_the_switch`), `crash_matrix` (dev->main, dev->dev, dev->default, main->dev), `a_detached_head_with_a_log_is_replayed_then_kept`, `crash_after_the_recovery_commit`, `a_torn_switch_leaves_the_old_head`, `crash_right_after_the_switch`, `an_offline_ref_beside_a_log_then_mount_another_ref`, `the_switch_runs_under_no_wal`. Unit: `mount_target::tests::switch_refuses_a_pending_log`.

SC2 test (`crash_on_b_then_mount_a_replays_onto_b`): crash on `dev` with a 300 KiB pseudo random file; `start(root main)` is Ok; the mount does not show `b.bin`; the scan shows owner main, head commit M, empty log, main's target M; dev's target moved; after unmount, `file_in(dev target)` equals the bytes, `file_in(M)` and main's later target have no `b.bin`; a later mount of dev reads the same 300 KiB through the read handler.

### RED (recorded)

At the unchanged code, the SC2 test failed at `start --root main`: `the store has a write log of ref <dev> that no mount has replayed; mount that ref once with: ...` (the old guard). The unit test `switch_refuses_a_pending_log` passed at once (the guard already existed); a mutation checks it.

### Mutations (each restored; `shasum` of the file equal to a copy after each)

| Mutation | Result |
|---|---|
| Recovery opens the head with owner NIL (not attached to the log owner; this is NOT "attached to the target") | SC2 test fails (`the replay commit moved the target of dev`); `crash_matrix` fails |
| No second scan after the recovery | SC2 test fails (the switch guard refuses) |
| `switch_head` log check disabled (`if false && ...`) | `switch_refuses_a_pending_log` fails |
| Rescue call replaced by `if false &&` | `a_detached_head_with_a_log_is_replayed_then_kept` fails |
| No `remove_switch_tmps` in `write_switch_segment` | `a_torn_switch_leaves_the_old_head` fails (after I added a second temp file with another name; with only the name that the switch reuses, the file is replaced and the test would pass) |
| Switch skipped under `NoWal` | `the_switch_runs_under_no_wal` fails; `crash_right_after_the_switch` stays green (it runs with the default mode) |
| Switch skipped (`if false &&`) | `crash_right_after_the_switch` and `an_offline_ref_beside_a_log_then_mount_another_ref` fail |
| Recovery has no commit | `crash_after_the_recovery_commit` fails |
| Recovery commits only when `applied + skipped > 0` (the plan's own mutation) | **All 22 tests pass.** No test tells the two rules apart. The scan counts only request records in the log (`WriteLog::is_empty` is `ops == 0`; `RefPut` and `RefDel` are folded into the registry), so a non-empty log always has a record that is applied or skipped. I tried a test for it (a log with a registry record only, made by the expiry pass) and removed it: that log is empty for the scan. The plan says no test change is expected. |

## Gates

- `scripts/safety/clippy.sh`: `target/34-03-gate-clippy.log` EXIT=0.
- Host `cargo test --workspace`: `target/34-03-gate-workspace.log` EXIT=0, 104 `test result: ok`, 0 `FAILED`.
- `scripts/docker-linux-test/run.sh test`: `target/34-03-gate-docker.log` EXIT=0, 0 `FAILED`.
- Those three ran on the tree before the last commit (`ebe3572`). That commit changes only `mount_roots_tests.rs` (reads of the written bytes through the handlers) and doc comments. After it: `cargo test -p slicefs-cli --test mount_roots_tests` 22 passed, and clippy (`target/34-03-gate2-clippy.log`) and `run.sh test` (`target/34-03-gate2-docker.log`, 105 `test result: ok`) ran again: both EXIT=0, 0 `FAILED`. The host workspace run was not repeated for that last commit.
- Also green on the way: `pin_expiry_tests` (28), `write_log_replay_tests` (36), `root_commands_tests` (35), `mount_target` lib (2).

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3] `RecoverOpts` has two fields more than the plan lists:** `hash` (the recovery must record `--hash` before it opens the store, and `start` must not record it twice) and `header` (`open_at_head` needs the store header for the node ID of every commit).

**2. [Rule 3] `open_at_head` signature:** it takes `head` and `registry` instead of the whole `StoreState`. `StoreState` is not `Clone`, and `recover_pending_log` borrows it. `open_node_store` is now `pub(crate)`.

**3. [Rule 1 - Data safety] A bad `--root` after a crash still writes.** The recovery runs before the target is resolved (the log owner is the head owner, not the target), so a start that is refused later (unknown or ambiguous selector) has already replayed and committed the log, and recorded `--hash`. This narrows the 34-01 rule "a refused mount writes nothing" to "writes nothing except the recovery of a log". The two sentences in `roots.md` say so. A refusal before the recovery (`check_default`, header, lock) still writes nothing.

**4. [Test expectation made stronger]** The SC2 test also checks main's later target after the unmount, and reads the bytes through the handlers. `crash_matrix` reads the bytes back through the mount when it mounts the crashed ref, and checks that the other ref has no file after its own unmount. `a_torn_switch_leaves_the_old_head` uses two temp files (see the mutation table).

**5. [Docs beyond the file list]** None. The plan listed `roots.md`, `write-log.md` and `limits.md`. I also fixed the comments in `mount.rs` and `mount_target.rs` that this plan made false (`start`, `refuse_foreign_log`, `rescue_detached_head`).

**6. Commits before the gate.** The plan says each task is committed and the plan gate runs once at the end. The code and test commits came before clippy, the workspace tests and Docker. All three then passed with no change to the code.

**7. Trailer.** The task names `Co-Authored-By: Claude Opus 5.5` as the owner's rule. The harness attribution rule of this session names `Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>`, and says only the user's own instruction (CLAUDE.md or a memory rule) overrides it. I searched `CLAUDE.md`, the memory folder and `.planning/PROJECT.md` and found no such rule, so the commits carry the Sonnet line (the true author). 34-02 did the same. To change them to Opus (trees stay equal), the owner can run, from this branch: `git rebase 072991e --exec 'git log -1 --format=%B | sed "s/Claude Sonnet 5.5/Claude Opus 5.5/" | git commit --amend -q -F -'`.

## Notes

- **Memory:** the replay streams (`oplog::replay_log` reads one record at a time); nothing holds a whole file or a whole map.
- **Store format:** no change, no migration.
- **Known limit, unchanged:** a tag or pin mount does not exist yet (34-05). The recovery in `start` is for a writable mount only; 34-05 adds the read-only case.
- **Known limit:** `refuse_foreign_log` and its two messages are now unreachable from `start` (the log is empty when it runs). They stay as a guard; no test reaches their text.

## Auth gates

None.

## Known Stubs

None.

## Threat Flags

None. The recovery opens the same chunk store and the same segments as the mount, under the same exclusive store lock (T-34-08, T-34-09, T-34-10 mitigated and tested).

## Requirements

MNT-03 is complete: a crash on B then a mount of A loses nothing and applies nothing to the wrong ref (SC2), for each pair in the matrix and for a head that no ref names. No later plan of the phase lists MNT-03.

## Self-Check: PASSED

The created and modified files exist, the five commits (`952c84a`, `623a086`, `a2d24a1`, `a788407`, `ebe3572`) are ancestors of HEAD, each carries one `Co-Authored-By: Claude Sonnet 5.5` trailer (see deviation 7), and the tree was clean before this file.
