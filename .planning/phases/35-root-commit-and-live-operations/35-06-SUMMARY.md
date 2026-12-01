---
phase: 35-root-commit-and-live-operations
plan: 06
subsystem: cli
tags: [live-operations, ctl-spool, root-create, gc, fresh-target, put-ref-fresh, store-io]
status: complete

requires:
  - phase: 35-05
    provides: ctl::change (the online change driver), roots::ask, roots::Created, print_created
  - phase: 32
    provides: put_ref protocol C, ChunkStore::gc_state, the verify hook seam
provides:
  - "DictMetadataStore::put_ref_fresh(entry, s0): the fresh-target form of protocol C; publish under commit_lock when the target is named or gc_state() == s0; else GcRunning (a GC runs) or GcChangedDuringVerify (none runs)"
  - "StoreIo::test_keep_put_error: a test seam that plants a kept put error"
  - "ctl::Op::Create { name } -> Reply::Created; start_server reads the node ID once"
  - "roots::Ctx { meta, store, node_id }, Offline::ctx, roots::decide_create, roots::act_create (own StoreIo with the tree salt, s0 read before the first put, one retry)"
affects: [35-07, 35-08]

estimate:
  tokens: 110000
actuals:
  tokens: 13600
  tasks: 3
  commits: 2
plan_head_before: 26a90a67e3d91131404141a7b18ccaa6b3aa8f45
plan_head_after: 5b9346ce689501d9537d8713275bb992a08c7655

tech-stack:
  added: []
  patterns:
    - "A ref to a commit that the command makes itself: read gc_state before the first put, make the commit on its own StoreIo, publish with put_ref_fresh(entry, s0), and make the commit again once when the state changed"
    - "A GC in a test parks at a safe point (the Park pacer) and goes on at the drop of the go sender, so a failed assert never leaves a parked GC"

key-files:
  created: []
  modified:
    - crates/metadata/src/store.rs
    - crates/metadata/src/store_io.rs
    - crates/metadata/tests/ref_race_tests.rs
    - crates/slicefs-cli/src/ctl.rs
    - crates/slicefs-cli/src/roots.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/tests/ctl_spool_tests.rs
    - docs/user/roots.md
    - docs/design/limits.md

key-decisions:
  - "Branch A holds: root create works during a GC with the fresh-target check (put_ref_fresh); the GcRunning fallback is not used"
  - "s0 is read before DictMetadataStore::new, because new already puts the nodes of the empty root"
  - "The scratch StoreIo copies the tree salt of the store from the StoreIo of ctx.meta (a bare StoreIo::new has no salt)"
  - "The ref ID of root create stays the same in the second try; only the commit is made again"
  - "put_ref and put_ref_fresh share put_checks (owner, ref count, checkpoint size) and publish_put"

requirements-completed: []

coverage:
  - id: D1
    description: "root create on a mounted store goes to the mount; text and JSON equal to offline (ID and target masked); the branch is in the list of the mount and mounts with an empty root folder"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#create_on_a_mounted_store_goes_to_the_mount"
        status: pass
    human_judgment: false
  - id: D2
    description: "F14: a put error kept in the StoreIo of the mount does not reach root create, and the next root commit of the mount fails with it"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#create_does_not_take_the_put_error_of_the_mount"
        status: pass
    human_judgment: false
  - id: D3
    description: "A tag mount refuses root create with the read-only text; no segment and no registry change"
    requirement: LIVE-02
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#create_on_a_tag_mount_is_refused"
        status: pass
    human_judgment: false
  - id: D4
    description: "35-05 handoff: ctl::change prints the notes of the pass on stderr and refuses a ref that the pass removed (second decide); root create prints its note"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#a_change_on_a_mounted_store_prints_the_notes_of_the_pass"
        status: pass
    human_judgment: false
  - id: D5
    description: "F1: root create returns within 10 s during a GC parked in the mark and at the start of the sweep, makes the branch, and every object of it reads after that GC and after the next one"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#create_during_a_gc_parked_in_the_mark, create_during_a_gc_parked_in_the_sweep"
        status: pass
    human_judgment: false
  - id: D6
    description: "F1, A1: root create between two parts of a partitioned GC; the later part roots it; the objects read after the run and after the next GC"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#create_between_two_parts_of_a_partitioned_gc"
        status: pass
    human_judgment: false
  - id: D7
    description: "F1: a GC between the puts and the publish refuses the publish (GcChangedDuringVerify for a whole GC, GcRunning for a GC that still runs), writes nothing, and the second try is made and survives a GC"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/metadata/tests/ref_race_tests.rs#a_gc_between_the_fresh_puts_and_the_publish_refuses_the_ref, a_gc_that_begins_between_the_fresh_puts_and_the_publish_gives_gc_running"
        status: pass
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#create_retries_when_a_gc_runs_between_its_puts_and_its_publish"
        status: pass
    human_judgment: false
  - id: D8
    description: "F1: during a GC, put_ref refuses a fresh target (GcRunning, nothing written) and put_ref_fresh makes it; the GC with roots taken before keeps new objects and dedup hits on objects in its swept packs; a garbage commit that is not put again is swept"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/metadata/tests/ref_race_tests.rs#a_fresh_target_during_a_gc"
        status: pass
    human_judgment: false

duration: 42min
completed: 2026-12-01
---

# Phase 35 Plan 06: Online `root create`, also during a GC Summary

**On a mounted store, `root create` goes to the mount and prints the same output as offline. Its commit of the empty tree uses a `StoreIo` of its own (F14). During a GC it works (Branch A): it reads the GC state before the first put and publishes the ref with `put_ref_fresh` only when the state did not change. If the state changed, it makes the commit again once.**

## Branch: A (the fresh-target check)

Branch A holds. No test found an object of a new branch gone after a GC. The fallback (Branch B, the `GcRunning` refusal) is not used.

The safety argument (also in the doc of `put_ref_fresh` in `store.rs`):

- `act_create` reads `s0 = cs.gc_state()` before `DictMetadataStore::new` (that call already puts the nodes of the empty root). So each object of the new commit is put after `s0`: a new write or a dedup hit.
- `put_ref_fresh` publishes under `commit_lock` only when `gc_state() == s0` (or the target is named).
  - A GC ran at `s0`, and it is the same run (same `begun`). Each object was put after its `gc_begin*`. A put, also a dedup hit (`inner.touch(id)` in `ChunkStore::put`), goes to the touched set, so the sweep keeps it.
  - No GC ran at `s0`, and none began. A later `gc_begin*` comes after the check. Its `commit_cut` waits for `commit_lock`, and its capture of the registry has the ref.
- Partitioned GC (`gc_partitioned`, `gc_start_with`): each part starts with `gc_begin`, so `begun` grows once per part. A part that begins between `s0` and the publish changes `begun`, and the publish is refused (the retry follows). A publish inside a part is the case of the exact GC (the touched set of that part). A part that begins after the publish takes its roots after its `commit_cut`, so it roots the ref.

What the tests prove, and what rests on the code:

- In the parked tests (`create_during_a_gc_parked_in_the_mark`, `..._sweep`), the objects of the new commit are new writes (the root inode has a time in nanoseconds, so no two scratch trees are equal). `gc_begin*` sealed the active pack before them, so they are above the boundary of that GC. This is a code reading; the tests do not measure pack numbers. They survive because of the boundary, and the touched set is not needed there. These tests show: the create returns within 10 s while the GC still runs, the branch is made, and the next GC roots it.
- The touched-set path is proved in `a_fresh_target_during_a_gc`. The garbage commit `g` (made before the GC, no ref) is put again during the GC: each put is a dedup hit on an object in the swept packs. `g` is whole after the GC. A second garbage commit `h` that is not put again is swept, so the sweep reaches those packs.
- `create_between_two_parts_of_a_partitioned_gc`: the objects of `gp` were put before the start of part 2. `gc_begin` of part 2 seals the active pack, so they are in the packs that part 2 can change (code reading of `ChunkStore::gc_begin`: it seals the active pack and returns `next_pack - 1`; the test does not check pack numbers). So part 2 and part 3 keep them only because they root the ref. The test shows the rooting.
- No seam parks a part of a partitioned GC in its mark or sweep (`test_gc_partitioned` runs with `NoPacer`).

## Accomplishments

- `store.rs`:
  - `pub fn put_ref_fresh(&self, entry, s0) -> Result<(), RefChangeError>`: validate, `NotACommit` as `put_ref`, the verify hook (no lock held), then under `commit_lock` the checks of `put_ref` and the compare with `s0`. No verify walk.
  - `put_checks` (owner ref, ref count, checkpoint size; returns `named`) and `publish_put` (log, apply, epoch). `put_ref` uses both, with no change of behavior.
- `store_io.rs`: `#[doc(hidden)] pub fn test_keep_put_error(&mut self, e)`.
- `roots.rs`:
  - `pub(crate) struct Ctx { meta, store, node_id }` and `Offline::ctx(store)`.
  - `decide_create` (the name rules, the clock) and `act_create` (both modes). `act_create` makes the scratch store on `StoreIo::new(ctx.store, cs).with_tree_salt(salt)`, with `cs` and the salt from `ctx.meta.io()`. It makes up to two tries: the second try runs on `GcRunning` or `GcChangedDuringVerify` of the first.
  - `run_create`: `Mode::Online` sends `Op::Create`; one printer (`print_created`) for both modes.
- `ctl.rs`: `Op::Create { name }`. `start_server` reads the node ID once (`mount::node_of(header::check(store, Want::Read)?...)`), and `handle` builds the `Ctx` in the `act` closure of `change`. The signature of `change` did not change.
- `cli.rs`: the help of `Create` ends with "On a mounted store, the mount runs the command."
- `not_online_yet(` call sites: 4 -> 3 (delete, pin add, pin rm). `must not be mounted` in `cli.rs`: 4 -> 3. The interim test has 3 cases.

## Task Commits

1. Task 1 (tracer), with its docs: `0cb0283`, feat(35-06): root create on a mounted store goes to the mount, with its own StoreIo
2. Task 2, with the Task 3 docs: `5b9346c`, feat(35-06): root create works during a GC with the fresh-target check, and makes its commit again once after a GC began

## TDD

- Task 1 RED (`target/35-06-t1-red.log`; the seam was in, `ctl.rs` and `roots.rs` were the old code): the 4 new tests failed. The three create tests and the create part of the notes test got `<store> is mounted, and root create does not run on a mounted store yet; unmount the store first`. The clone part of the notes test passed already (the driver of 35-05 had the code; it had no test).
- Task 1 GREEN (`target/35-06-t1-green.log`): 4 passed.
- Tracer gate: the Task 1 gate (clippy, `cargo test --workspace`: 106 `test result: ok`, 0 FAILED) ran on the exact tree of `0cb0283`, before Task 2 started.
- Task 2 RED:
  - `target/35-06-t2-red-ctl.log`: the two parked creates got `registry change refused: ref <id> (g1): a GC is running and target <hash> is not the head and no ref names it; retry after the GC`. The retry test got `TargetUnresolved` (the GC of the hook swept the commit after the verify walk of `put_ref`). The partitioned test passed already: between two parts no GC runs, so protocol C verified and published.
  - `target/35-06-t2-red-meta.log`: E0599 `no method named put_ref_fresh`.
- Task 2 GREEN: `ref_race_tests` 17 passed (`target/35-06-t2-meta.log`); `ctl_spool_tests` 24 passed (`target/35-06-t2-ctl.log`).
- Test fix during GREEN: the first `a_fresh_target_during_a_gc` read tree nodes with `get_value`. A tree node is one object, not a file value (doc of `tree_nodes`). The helpers now keep nodes (`cs.read`/`cs.put`) and values (`get_value`/`put_value`) apart, also in `ctl_spool_tests.rs`.

## Mutation checks (each restored, `cmp` OK)

| # | Mutation | Named test | Result |
|---|---|---|---|
| 1 | The scratch store on `ctx.meta.io()` | create_does_not_take_the_put_error_of_the_mount | FAILED: the create took the error, `commit: object sync failed: a planted put error` |
| 2 | `ctl::change` with no second `decide` | a_change_on_a_mounted_store_prints_the_notes_of_the_pass | FAILED: the clone of the removed pin worked (stdout has an ID, stderr has the removal note) |
| 3 | `put_ref_fresh` publishes with no `== s0` compare | a_gc_between_the_fresh_puts_and_the_publish_refuses_the_ref, a_gc_that_begins_..._gives_gc_running, create_retries_when_a_gc_runs_between_its_puts_and_its_publish | All FAILED. The ctl test: the next GC could not start, `GC roots: ref <g3>: its target commit <hash> cannot be read: ... object not in the store` (the published branch lost its commit). `a_fresh_target_during_a_gc` passed, as expected (the state did not change there) |
| 4 | `s0` read after the scratch commit | all `create_` tests of `ctl_spool_tests` | Not caught: 7 passed. The hook runs after all the puts, so both read positions see the same GC change. Only a GC that begins inside the scratch commit tells them apart, and no seam puts a GC there. This rests on the code and the comment in `act_create` |

## Gate results

- Before the Task 1 commit (logs `target/35-06-t1-{clippy,workspace}.log`): clippy EXIT=0 (CLIPPY result=ok, UNSAFE result=ok); `cargo test --workspace` EXIT=0, 106 `test result: ok`, 0 FAILED.
- Plan gate on the final tree, before the Task 2 commit (logs `target/35-06-gate-{clippy,workspace,docker,smoke}.log`):
  - Clippy: EXIT=0 (CLIPPY result=ok, UNSAFE result=ok).
  - Workspace: EXIT=0, 106 `test result: ok`, 0 FAILED.
  - Docker `run.sh test`: EXIT=0, 107 `test result: ok`, 0 FAILED.
  - Docker `run.sh roots-smoke`: EXIT=0, 16 checks `ok`, no failure.

## Deviations from Plan

1. **[Rule 2 - correctness] The tree salt of the scratch store.** The plan says `StoreIo::new(ctx.store, cs)`. A bare `StoreIo::new` has no salt, and the old offline code used the `StoreIo` of the store, which has it. `act_create` copies the salt (`with_tree_salt(io.tree_config().salt().copied())`), so the trees of a new branch have the cuts of the store.
2. **[Rule 1 - correctness] Where `s0` is read.** The plan says "before the scratch commit". `DictMetadataStore::new` already puts the nodes of the empty root, so `s0` is read before `new`, and each try makes a new `StoreIo` and a new store.
3. **The handoff test of 35-05 uses `root clone`.** The `decide` of `root create` names no ref, so it cannot show the refusal of a removed ref. `a_change_on_a_mounted_store_prints_the_notes_of_the_pass` plants an ended pin and runs `root clone <store> old`, then plants a second one and runs `root create`.
4. **Tests added beyond the plan:** `a_gc_that_begins_between_the_fresh_puts_and_the_publish_gives_gc_running` (metadata), and a second case in `create_retries_...` (a GC that begins in the hook and still runs at the publish). Without them, the `GcRunning` arm of the retry had no test. `a_fresh_target_during_a_gc` also has the dedup-hit commit `g` and the swept control `h`.
5. **`put_checks` and `publish_put`** are shared by `put_ref` and `put_ref_fresh`, so the checks are not written twice. `put_ref` keeps its behavior (all `ref_race_tests` of phase 32 pass).
6. **`create_retries_...`: the order of its asserts.** The data check comes before the check of the hook count, so mutation 3 shows the lost commit, not only a count.
7. **The handoff of 35-05 named `Op::Delete` for this plan.** This plan converts `root create` only (its acceptance wants 3 `not_online_yet(` sites). `root delete`, `pin add` and `pin rm` are in 35-07.
8. **[Owner rule: docs in the same commits] Task 3 has no commit of its own.** The Task 1 commit has the mounted-store text and the help. The Task 2 commit has `### root create during a GC`.
9. **Docs beyond the plan's files:**
   - `docs/user/roots.md`: two references said "stop as `root create` does" or "the message in the section on `root create`" for a mounted store. That section has no mounted-store refusal now, so they point to the section on a mounted store.
   - `docs/design/limits.md`: one sentence on `root create` and `put_ref_fresh` next to the raw-hash rules.
10. **[Owner rule] The gate ran before each code commit**, not only once at the end.
11. **A window between the two commits.** In `0cb0283` alone, online `root create` during a GC is refused with the `GcRunning` text, and no doc says so. `5b9346c` closes it. Both commits are in this plan, so the branch has no such window at a merge.

## Doc changes

- `docs/user/roots.md`:
  - `root create`: the mount runs the command, with the same output. The new branch is one synced record before the return. The commit does not use the node store of the mount, so a write error of the mount stays for the next commit of the mount. A tag or a pin mount refuses it.
  - New `### root create during a GC` (Branch A text). If a GC begins again in the second try, the command stops with the `GcRunning` text or the `GcChangedDuringVerify` text (both quoted from `store.rs`) and writes no record.
  - "The commands that run on a mounted store": `root create` joins the list and the read-only sentence. The interim list is `root delete`, `pin add` and `pin rm`. The example `<command>` is now `root delete`.
  - "When the pass runs": the mount runs the pass of `root create` too.
- `docs/design/limits.md`: the `put_ref_fresh` sentence.
- `cli.rs`: the help of `Create`.
- No "-ing" verb forms in the new text, except inside the quoted message `a GC is running`, which is the exact text of the code.

## Known Stubs

None.

## Threat Flags

None beyond the plan's register. Each of T-35-25 to T-35-28 has its mitigation and a test (T-35-25: the parked tests, the partitioned test, the hook tests and mutation 3; T-35-26: mutation 1; T-35-27: the 10 s bound while the GC still runs; T-35-28: `create_on_a_tag_mount_is_refused`).

## Observations (not fixed)

- **Open decision (text):** `GcChangedDuringVerify` says `the GC state changed during the verify of target ...`. `put_ref_fresh` has no verify walk, so for `root create` the word "verify" is not exact. The text is the text of the code, and `roots.md` quotes it. The doc comments of `GcRunning` and `GcChangedDuringVerify` in `store.rs` still name only `put_ref`. A new variant or text, and the doc comments, are a small change; not done here (scope).
- The ref ID of `root create` is made once, before the first try. A second try keeps it, so the `<id>` of a refusal is the ID that the branch would have.
- `run_commit` still has its own send-and-print code (35-05 note); not changed.

## Handoff to 35-07

- `not_online_yet(` has 3 call sites: `roots.rs` delete, `pins.rs` add and rm. The interim test in `ctl_spool_tests.rs` has 3 cases. `must not be mounted` in `cli.rs` is 3.
- Use `ctl::change(fs, store, &mut notes, decide, act)`; build a `roots::Ctx { meta, store, node_id }` in the `act` closure when the act needs the store folder or the node ID (`handle` has `node_id`).
- `pin add <raw hash>` during a GC must stay protocol C (`put_ref`: `GcRunning`), not `put_ref_fresh`: its target was not put after any `s0`.
- The `Park` pacer, `objects_of`, `assert_whole`, `gc_once` and `create_args` are in `ctl_spool_tests.rs` for the GC tests of 35-07 and 35-08.
- The doc of `expiry::run_pass` (the `meta` parameter) still does not list the request server as a caller: fix it in the plan that edits `expiry.rs`.
- Read `with_offline_store` as `run_locked`.
- `roots.md` "The commands that run on a mounted store" and the read-only sentence: each plan adds its own commands.

## Self-Check: PASSED
