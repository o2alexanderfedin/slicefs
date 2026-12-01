---
phase: 35-root-commit-and-live-operations
plan: 07
subsystem: cli
tags: [live-operations, ctl-spool, root-delete, pin-add, pin-rm, online-gc, protocol-c]
status: complete

requires:
  - phase: 35-06
    provides: ctl::change, roots::Ctx, the GC test helpers (Park, objects_of, gc_once)
  - phase: 32
    provides: put_ref protocol C (GcRunning), online_gc::request_gc
provides:
  - "ctl::Op::Delete { sel, force } -> Reply::Deleted(roots::DeletedRef); no gc field (F9)"
  - "ctl::Op::PinAdd { hash, from_ref, name, ttl } -> Reply::Pinned; ctl::Op::PinRm { sel } -> Reply::Removed"
  - "roots::View::mounted; roots::decide_delete (mounted ref refused first by ID) and roots::act_delete (lock, offline hook, update_ref of the default, del_ref)"
  - "pins::decide_add/act_add, pins::decide_rm/act_rm shared by both modes"
  - "root delete --gc on a mounted store: request_gc after the reply, GC: <outcome>"
  - "every root and pin command runs on a mounted store; not_online_yet is gone"
affects: [35-08]

estimate:
  tokens: 100000
actuals:
  tokens: 19000
  tasks: 3
  commits: 3
plan_head_before: 70298c30b89f919f68568229b1506d69ccda59eb
plan_head_after: 8467d3e8c0cfea3930f3e3c7d3b6fda4a7ebe296

tech-stack:
  added: []
  patterns:
    - "A shared act with an offline hook: act_delete takes the ref lock, then runs a hook (offline: the owner detach and its commit; online: nothing), so the crash order stays and the request thread cannot reach the offline-only steps"
    - "The client finishes the work that the request thread must not do: --gc goes to the GC thread of the mount through gc.request after the reply"

key-files:
  created: []
  modified:
    - crates/slicefs-cli/src/ctl.rs
    - crates/slicefs-cli/src/roots.rs
    - crates/slicefs-cli/src/pins.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/tests/ctl_spool_tests.rs
    - crates/metadata/src/store.rs
    - crates/metadata/tests/ref_race_tests.rs
    - docs/user/roots.md
    - docs/user/limits.md
    - README.md

key-decisions:
  - "Online root delete refuses the mounted ref by its ID before every other rule, so --force cannot pass it; the lock checks stay as a second check"
  - "act_delete keeps the offline crash order (ref lock, owner detach and commit, default cleared, del_ref) through a hook; the detach and the GC on the open store exist only in the offline path"
  - "The cleared default goes through update_ref (both modes), not put_ref of a copy"
  - "root delete --gc online prints GC: <outcome> with the outcome line of the mount's GC; an outcome that does not start with ok, or a request error, gives 'deleted <id>; last commit <hash>; but the GC failed: <reason>' and no delete line, as offline"
  - "pin add stays on put_ref (protocol C); a raw hash that no ref names is refused with GcRunning during a GC of the mount"
  - "GcChangedDuringVerify keeps its name; its text is now 'the GC state changed before the write of the ref to target <hash>', true for put_ref and put_ref_fresh"

requirements-completed: [LIVE-02]

coverage:
  - id: D1
    description: "SC3: root delete on a mounted store goes to the mount; text and JSON equal to offline (ID and hash masked; gc null); the registry of the mount and the lock files show the delete"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#delete_on_a_mounted_store_goes_to_the_mount"
        status: pass
    human_judgment: false
  - id: D2
    description: "T-35-29: the mounted ref is refused with 'ref <id> is mounted; unmount it first', also with --force; registry and segments unchanged"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#delete_of_the_mounted_ref_is_refused_also_with_force"
        status: pass
    human_judgment: false
  - id: D3
    description: "F9, T-35-30: root delete --gc on a mounted store deletes in the mount, then asks the GC thread of the mount; line 2 and the JSON gc field start with ok; the failure arm maps the outcome to the failure text"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#delete_with_gc_on_a_mounted_store_asks_the_mount"
        status: pass
      - kind: unit
        ref: "crates/slicefs-cli/src/roots.rs#online_gc_line_maps_the_answer_of_the_mount"
        status: pass
    human_judgment: false
  - id: D4
    description: "SC3: pin add (with --ttl, text and JSON) and pin rm on a mounted store go to the mount; output equal to offline; pin list online shows the end time"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#pin_add_and_rm_on_a_mounted_store_go_to_the_mount"
        status: pass
    human_judgment: false
  - id: D5
    description: "Protocol C on a mount: pin add of a hash that no ref names is verified in the mount and made; during a parked GC it is refused with GcRunning and changes no ref, and pin add --ref main works in the same GC (T-35-31)"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#pin_add_of_a_hash_that_no_ref_names_on_a_mounted_store, pin_add_of_a_hash_that_no_ref_names_during_a_gc_is_refused"
        status: pass
    human_judgment: false
  - id: D6
    description: "T-35-32: a tag mount refuses root delete (also --force), pin add and pin rm with the read-only text; nothing written"
    requirement: LIVE-02
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#delete_on_a_tag_mount_is_refused, pin_add_and_rm_on_a_tag_mount_are_refused"
        status: pass
    human_judgment: false
  - id: D7
    description: "F11: no help text, doc or message says that a root or pin command needs a store that is not mounted; the interim refusal and its test are gone"
    requirement: LIVE-01
    verification:
      - kind: grep
        ref: "not_online_yet: 0 in ctl.rs/roots.rs/pins.rs; 'must not be mounted' 0 in cli.rs and roots.md; 'does not run on a mounted store yet' 0 in crates, docs, scripts"
        status: pass
    human_judgment: false

duration: 80min
completed: 2026-12-01
---

# Phase 35 Plan 07: Online `root delete`, `pin add` and `pin rm` Summary

**On a mounted store, `root delete`, `pin add` and `pin rm` now go to the mount and print the same output as offline. The mount refuses its own ref by its ID, also with `--force`. `root delete --gc` deletes in the mount, then asks the GC thread of the mount through `gc.request` and prints `GC: <outcome>`. The interim refusal is gone: every root and pin command runs on a mounted store.**

## Merge of develop

Before the plan: `git merge origin/develop` (merge commit `70298c3`, no conflict). It brings #264, #266 (with the `setxattr` flag fix), #267 and #268 (coverage floor 95.00). On the merged tree: `cargo test --workspace` EXIT=0 (109 `test result: ok`, 0 FAILED) and clippy EXIT=0 (`target/35-07-merge-{workspace,clippy}.log`). The plan ledger starts after the merge commit, so `commits:` counts only the plan's commits.

## Accomplishments

- `roots.rs`:
  - `View::mounted` (true only in `ctl::change`).
  - `decide_delete(view, store, sel, force, gc)`: on a mount the mounted ref is refused first (`ref <id> is mounted; unmount it first`), before `--force` is read. The offline rules stay as they were.
  - `act_delete(ctx, plan, before)`: the ref lock, the `before` hook, the default cleared through `update_ref`, `del_ref`, `lock.remove()`. Offline, the hook does the owner detach and its commit; so the crash order of the offline delete (lock, detach, default, removal) does not change. The `--gc` commit and `gc_on_open_store` stay in the offline closure of `run_delete`.
  - `DeletedRef { id, name, last_commit }` is the reply; the client builds the JSON `Deleted { deleted, last_commit, gc }` from it, so the name does not reach the JSON.
  - `online_gc_line`: the outcome of `request_gc` to the `GC:` text or the failure text (`gc_after_delete_failed`, shared with offline).
  - `ask` is `pub(crate)` (used by `pins.rs`).
- `pins.rs`: `decide_add`/`act_add` (`put_ref`, protocol C) and `decide_rm`/`act_rm` (over `Ctx`, for the lock of the pin). `Pinned` and `Removed` also `Deserialize`. The module doc says how the commands choose and that the mount runs them.
- `ctl.rs`: `Op::Delete`, `Op::PinAdd`, `Op::PinRm`; `Reply::Deleted`, `Reply::Pinned`, `Reply::Removed`; the view of `change` has `mounted: true`; `not_online_yet` is removed.
- `cli.rs`: the `Root` and `Pin` group helps, the `Delete` help and its `--gc` flag, the `pin Add` and `pin Rm` helps (the texts of the plan).
- Text fix of the 35-06 handoff: `GcChangedDuringVerify` now says `the GC state changed before the write of the ref to target <hash> (a GC began or ran); retry later`. Both doc comments (`GcRunning`, `GcChangedDuringVerify`) name `put_ref` and `put_ref_fresh`. `roots.md` quotes the new text twice; the assert in `ref_race_tests.rs` checks it.

## Task Commits

1. Task 1 (tracer) with its docs: `dfcf8c9`, feat(35-07): root delete on a mounted store goes to the mount; the mounted ref is refused by its ID; --gc asks the GC of the mount
2. Task 2 with the Task 3 docs: `9d52864`, feat(35-07): pin add and pin rm on a mounted store go to the mount; the interim refusal is gone
3. The text fix: `8467d3e`, fix(35-07): the GC-changed refusal names the write of the ref, not a verify

Merge before the plan (not counted): `70298c3`.

## TDD

- Task 1 RED (`target/35-07-t1-red.log`): the 4 `delete_` tests failed with `<store> is mounted, and root delete does not run on a mounted store yet; unmount the store first`.
- Task 1 GREEN (`target/35-07-t1-green.log`): 4 passed; `root_commands_tests` 35 passed; the unit test `online_gc_line_maps_the_answer_of_the_mount` passed.
- Tracer gate: clippy EXIT=0 and `cargo test --workspace` EXIT=0 (109 ok, 0 FAILED) on the tree of `dfcf8c9` (`target/35-07-t1-{clippy,workspace}.log`), before Task 2 started.
- Task 2 RED (`target/35-07-t2-red.log`): the 4 `pin_` tests failed with `... pin add does not run on a mounted store yet ...`.
- Task 2 GREEN: `ctl_spool_tests` 31 passed (`target/35-07-t2-ctl.log`), `pin_expiry_tests` 28 passed, `--lib cli` 38 passed.
- Test fix in GREEN: the GC test first compared the whole `Registry`. The expiry pass of the command moves the in-RAM high-water time, so the test compares the refs only.

## Mutation checks (each restored, `cmp` OK)

| # | Mutation | Named test | Result |
|---|---|---|---|
| 1 | No ID compare, no held-lock look in `decide_delete`, and no lock check in `act_delete` (a dummy lock) | delete_of_the_mounted_ref_is_refused_also_with_force | FAILED with the `OwnerRef` text of `del_ref` (`... is the owner ref of this store; only a commit moves it`) |
| 2 | The pin acts outside the driver (no read-only check) | pin_add_and_rm_on_a_tag_mount_are_refused | FAILED: `registry change refused: this store has no write log` (a tag mount has no write log), not the read-only text |
| 3 | `act_add` on `put_ref_fresh` with `s0` read in the act (not protocol C) | pin_add_of_a_hash_that_no_ref_names_during_a_gc_is_refused | FAILED: the raw-hash pin was made during the GC |

Redundancy note (orchestrator amendment): with only the two lock checks removed and the ID compare kept, `delete_of_the_mounted_ref_is_refused_also_with_force` still passes (`target/35-07-t1-mut2.log`): the ID compare alone refuses the mounted ref. The lock checks guard the offline path and a ref that a second process holds.

## Gate results

- Before the Task 1 commit: clippy EXIT=0 (CLIPPY result=ok, UNSAFE result=ok); workspace EXIT=0, 109 `test result: ok`, 0 FAILED.
- Before the Task 2 commit: clippy EXIT=0. The first workspace run (`target/35-07-t2-workspace-flake.log`) had 8 failures in `ctl_spool_tests`, all a store lock that was busy right after `seeded()` (mount start: `is in use`; a client: `is in use`). The load average of the host was 20 to 26 then. Three runs of `ctl_spool_tests` alone passed (31 each), and the second workspace run passed: EXIT=0, 109 ok, 0 FAILED. See Observations.
- Plan gate on the final tree (logs `target/35-07-gate-{clippy,workspace,docker,smoke}.log`):
  - Clippy: EXIT=0 (CLIPPY result=ok, UNSAFE result=ok).
  - Workspace: EXIT=0, 109 `test result: ok`, 0 FAILED.
  - Docker `run.sh test`: EXIT=0, 110 `test result: ok`, 0 FAILED.
  - Docker `run.sh roots-smoke`: EXIT=0, 16 checks `ok`, no failure.

## Deviations from Plan

1. **[Rule 1 - crash order] The split of the delete act.** The plan puts the owner detach "before" the shared part. The shared part starts with the ref lock, so the detach would come before the lock. `act_delete` takes a hook that runs after the lock; offline it does the detach, online it does nothing. The offline order of every step is as before.
2. **The cleared default goes through `update_ref`** in both modes (the plan says so for the shared act). Before, offline used `put_ref` of a copy.
3. **Tests beyond the plan's list:** `pin_add_of_a_hash_that_no_ref_names_during_a_gc_is_refused` (truth 4 and T-35-31 had no test; it is also the guard that `pin add` stays on `put_ref`), and the unit test of `online_gc_line` (the failure arm of online `--gc` has no cheap mount test).
4. **The `Root` group help changed in Task 1**, not Task 2: after Task 1 every root command runs on a mounted store.
5. **[Owner rule: docs in the same commits] Task 3 has no commit of its own.** Commit 1 has the delete docs (and the interim list down to `pin add` and `pin rm`); commit 2 has the pin docs, the final section on a mounted store, `limits.md` and `README.md`.
6. **Docs beyond the plan's list:** `roots.md` "How the target is checked" (it said that no GC runs during the check; on a mount one can), "When the pass runs" (the mount runs the pass of delete and the pins), the `<ref>` argument section, "Space and GC" (`--gc` is not always offline), and a cross-reference that said "the next section" for the section on a store with no default branch. `root delete` got two `###` subsections ("root delete on a mounted store", "The owner branch and the default branch").
7. **The text fix of the 35-06 handoff** is its own commit (`store.rs`, `ref_race_tests.rs`, `roots.md`). The variant name `GcChangedDuringVerify` stays.
8. **`pins.rs` module doc**: it said that the removal of an ended pin is a later plan; the expiry pass does it (PIN-02), so the doc says so.
9. **[Owner rule] The host gate ran before each code commit**, not only at the end. The Docker gate ran once, before the last code commit.
10. **Requirements: only LIVE-02 is marked complete.** 35-07 is the last plan that has LIVE-02. LIVE-01 is also in 35-08, so it stays pending. 35-06 marked nothing; this is a third way, and the owner can undo it (`REQUIREMENTS.md`).

## Doc changes

- `docs/user/roots.md`: `root delete` (the mounted-ref row, the offline-only write-log rules, "root delete on a mounted store" with `GC: <outcome>` and the failure text, "The owner branch and the default branch"); "Pins"; "How the target is checked"; the GC messages of `pin add`; `pin rm` on a mounted store and the in-use pointer; "The commands that run on a mounted store" (all commands; the interim text and its list are gone; the read-only list has `root delete`, `pin add` and `pin rm`); "When the pass runs"; "Space and GC"; the two quotes of the new `GcChangedDuringVerify` text.
- `docs/user/limits.md`: refs are made and removed also while the store is mounted.
- `README.md`: `slicefs root` and `slicefs pin` work also on a mounted store.
- No "-ing" verb forms in the new text, except the quoted code text `a GC is running`.

## Known Stubs

None.

## Threat Flags

None beyond the plan's register. T-35-29: the ID compare, the lock checks, `del_ref`'s `OwnerRef`, mutation 1. T-35-30: `Op::Delete` has no `gc` field; the client calls `request_gc`. T-35-31: the parked-GC pin test and mutation 3. T-35-32: the two tag-mount tests and mutation 2.

## Observations (not fixed)

- **Open decision: a busy store lock right after `seeded()` under load.** Since the pin tests were added, 1 of 3 workspace runs failed (the first Task 2 run; the rerun and the plan gate passed). All 8 failures were the first take of the store lock after `seeded()`: the mount start in the helper `mount` (line 55), one client, and `header::lock_offline`. No code of this plan ran before them. The likely cause (not proved): a child process that another test thread spawns holds a copy of the store-lock handle of a concurrent `run_seed` for more than the 250 ms retry while the host is busy (load 20 to 26). The plan adds 8 tests and removes 1, and most of them spawn clients, so the chance is higher. Not reproduced in 3 runs of `ctl_spool_tests` alone. One option for the owner or 35-08: `seeded()` waits until the store lock is free before it returns. Not done here, because it needs the full gate again.
- **Coverage was not measured** in this plan (the floor is 95.00). New arms with no test: the three "the mount gave a reply that is not ..." arms in `run_delete`, `run_add` and `run_rm`. The offline `--gc` failure closures of `run_delete` have no test either; their behavior did not change.
- `expiry::run_pass` doc (the `meta` parameter does not name the request server as a caller): `expiry.rs` was not edited in this plan, so the fix goes to 35-08.

## Handoff to 35-08

- Every root and pin command runs on a mounted store; `ctl::Op` has `List`, `Commit`, `Set`, `Unset`, `Clone`, `Create`, `Delete`, `PinAdd`, `PinRm`.
- `roots::View::mounted` is true only in `ctl::change`. A new rule that must differ on a mount can read it.
- `act_delete(ctx, plan, before)`: the hook is the only place for an offline-only step between the lock and the removal.
- The test helpers of this plan: `clone_of_main`, `delete_outputs`, `pin_outputs`, `move_main` (h0 that no ref names), in `ctl_spool_tests.rs`, next to `Park`, `objects_of`, `assert_whole`, `gc_once`.
- Fix the `expiry::run_pass` parameter doc if 35-08 edits `expiry.rs`.
- Watch the flake above in CI and on a loaded host.

## Self-Check: PASSED

- Files: all modified files exist; the SUMMARY exists.
- Commits: `dfcf8c9`, `9d52864`, `8467d3e` (and the merge `70298c3`) are ancestors of HEAD; `git rev-list --count 70298c3..HEAD` = 3.
- No commit deletes a file.
