---
phase: 35-root-commit-and-live-operations
plan: 05
subsystem: cli
tags: [live-operations, ctl-spool, root-set, root-unset, root-clone, temp-branch, update-ref]
status: complete

requires:
  - phase: 35-04
    provides: ctl::handle with (Result<Reply, String>, notes), ctl::read_only_refusal, ctl::send, ctl::mode
  - phase: 35-02
    provides: roots::run_locked, roots::View, expiry::notes
provides:
  - "DictMetadataStore::update_ref(id, f) -> Result<RefEntry, RefChangeError>: a change of the entry of the registry at the write, under commit_lock (F12); RefChangeError::NoRef and RefChangeError::Refused"
  - "ctl::change: the online change driver (read-only refusal, clock, decide, expiry pass with notes, decide again, act)"
  - "ctl::Op::Set, Op::Unset, Op::Clone; ctl::Reply::PropChanged, Reply::Created"
  - "roots::decide_set/act_set, decide_unset/act_unset, decide_clone/act_clone: one decide and one act per command for both modes; roots::PropChanged and roots::Created are the JSON and the reply"
  - "mount::TempEnd::Promoted { id, commit } and its stdout line; mount_target::remove_temp checks the kind first (F13)"
affects: [35-06, 35-07, 35-08]

estimate:
  tokens: 105000
actuals:
  tokens: 17500
  tasks: 3
  commits: 2
plan_head_before: 1d7aa712bf2edd856550894b4731c35cd90f5bdd
plan_head_after: de3ddfe5f1c5a2b0253d230237dbac33bfb487a7

tech-stack:
  added: []
  patterns:
    - "A registry change on the mount goes through ctl::change: decide (a refusal writes nothing), the expiry pass (notes in the reply), decide again when refs went, act"
    - "A property change applies its rules twice: decide on a copy (refusal before any write), act on the entry of the registry at the write (update_ref)"
    - "The client sends the raw arguments; the server runs the same decide, so every check runs on the server"

key-files:
  created: []
  modified:
    - crates/metadata/src/store.rs
    - crates/metadata/tests/ref_race_tests.rs
    - crates/slicefs-cli/src/ctl.rs
    - crates/slicefs-cli/src/roots.rs
    - crates/slicefs-cli/src/mount_target.rs
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/tests/ctl_spool_tests.rs
    - crates/slicefs-cli/tests/temp_branch_tests.rs
    - docs/user/roots.md
    - docs/design/write-log.md

key-decisions:
  - "The online driver takes notes: &mut Vec<String> (as ctl::commit), not a (T, notes) result, so a refusal after the pass keeps the notes"
  - "update_ref is the write path of root set and root unset offline too: one write path for both modes"
  - "Op::Clone carries CloneKind (serde), not RefKind, so a request cannot ask for a temp ref or a pin"
  - "TempEnd::Promoted carries the target of the ref in the scan (equal to the head commit at a clean unmount)"
  - "The kind check of remove_temp comes before the shutdown check: a promoted ref stays after a crash too"

requirements-completed: []

coverage:
  - id: D1
    description: "update_ref applies the change to the entry of now: after a commit moved the owner ref, put_ref of an old copy gives OwnerRef and update_ref works; a missing ID, an error of f and a change of the target write no record"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/metadata/tests/ref_race_tests.rs#update_ref_applies_to_the_entry_of_now"
        status: pass
    human_judgment: false
  - id: D2
    description: "root set, root unset and root clone on a mounted store go to the mount and print the output of the offline commands (IDs and hashes masked), text and JSON, with the no-default line of unset default; a second root set after a commit gives no OwnerRef"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#set_on_a_mounted_store_goes_to_the_mount, unset_and_clone_on_a_mounted_store_go_to_the_mount"
        status: pass
    human_judgment: false
  - id: D3
    description: "A clone of the mounted ref takes its last commit, not the writes after it (D18)"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#clone_of_the_mounted_ref_takes_its_last_commit"
        status: pass
    human_judgment: false
  - id: D4
    description: "Under no-wal, an online clone and set survive a stop with no shutdown and no flush_wal (the in-process stop shows the write, not the sync: Pitfall 2)"
    requirement: LIVE-02
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#registry_changes_under_no_wal_survive_a_crash"
        status: pass
    human_judgment: false
  - id: D5
    description: "A tag mount refuses root set, root unset and root clone with the read-only text; no segment file and no registry entry changes"
    requirement: LIVE-02
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#set_on_a_tag_mount_is_refused, unset_and_clone_on_a_tag_mount_are_refused"
        status: pass
    human_judgment: false
  - id: D6
    description: "A temp ref promoted while mounted stays at the clean unmount (TempEnd::Promoted, head stays with it, lock file stays, main does not move) and after a crash (a branch with no end time after the next mount replays its log)"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/temp_branch_tests.rs#promoted_while_mounted_stays, promoted_then_crash_stays"
        status: pass
      - kind: unit
        ref: "crates/slicefs-cli/src/mount.rs#temp_end_line_text_and_json"
        status: pass
    human_judgment: false

duration: 35min
completed: 2026-12-01
---

# Phase 35 Plan 05: Online `root set`, `root unset` and `root clone` Summary

**On a mounted store, `root set`, `root unset` and `root clone` go to the mount through one change driver. Each change is one synced record before the reply. `root set` and `root unset` apply their rules to the registry entry at the time of the write (`update_ref`), so a commit cannot make them fail with `OwnerRef`. A temp ref that `root set <temp> kind branch` made a branch while mounted now stays at the unmount, as `TempEnd::Promoted`.**

## Performance

- Duration: about 35 min (16:52 to 17:28 UTC). Most of it was the Task 1 gate and the plan gate.
- Tasks: 3 of 3. The Task 3 docs are in the Task 1 and Task 2 commits (see the deviations).
- Files: 11 modified.

## Accomplishments

- `store.rs`: `pub fn update_ref(&self, id, f)`. Under `commit_lock` it copies the entry of `id` from the registry, applies `f`, refuses a change of the target, validates, does the size check of `put_ref`, logs one `RefPut` (`log_registry_change`), applies it and returns the new entry. Two new error variants: `NoRef` (`registry change refused: no ref {id}`) and `Refused` (the text of `f`, unchanged).
- `ctl.rs`:
  - `fn change(fs, store, notes, decide, act)`: the online driver, with the shape of `run_locked`. Its steps are the read-only refusal, `Now::read()`, `decide` on the registry of the mount (`log_is_empty` true), the expiry pass (notes into `notes` before any `?`), `decide` again when refs went, and `act(fs.meta(), d)`.
  - `Op::Set`, `Op::Unset`, `Op::Clone { source, name, kind: CloneKind }`.
  - `Reply::PropChanged(roots::PropChanged)` and `Reply::Created(roots::Created)`.
- `roots.rs`:
  - `apply_set` and `apply_unset`: the key rules, with the same texts, and the validate.
  - `decide_set` and `decide_unset`: the rules run on a copy, and the result is the ID.
  - `act_set` and `act_unset`: `update_ref` with the same rules.
  - `decide_clone` and `act_clone`: the name rules, the target of the source, and one `put_ref`, the same as offline.
  - `ask` (send and print the notes) and `print_created`.
  - `PropChanged` and `Created` are `pub(crate)` with `Deserialize`.
  - `run_set`, `run_unset` and `run_clone` send on a mounted store. Each command has one printer for both modes. The no-default line of `unset default` is printed by the client.
- `cli.rs`: `CloneKind` derives `Serialize` and `Deserialize` (snake_case). The helps of `Set`, `Unset` and `Clone` now say "On a mounted store, the mount runs the command." `Clone` also says "A clone of the mounted ref takes its last commit."
- `mount_target.rs`: `remove_temp` scans first. When the scanned registry has `temp` with a kind that is not `Temp`, it returns `TempEnd::Promoted { id, commit: entry.target }`. It writes nothing and prints no note. The shutdown, final-commit, log and head checks come after. A scan error still gives the old causes, in the old order.
- `mount.rs`: `TempEnd::Promoted { id, commit }`. `temp_end_line` gives `temp branch {id} was made a branch while mounted; it stays; final commit {hash}`, or the JSON `{"final_commit":..,"promoted":true,"removed":false,"temp_branch":..}`. `Started::stop` already removes the lock file only for `Removed`.
- `not_online_yet(` call sites: 7 -> 6 -> 4 (create, delete, pin add, pin rm). `must not be mounted` in `cli.rs`: 7 -> 6 -> 4.

## Task Commits

1. Task 1 (tracer), with its docs: `866b9c1`, feat(35-05): root set on a mounted store goes to the mount through one change driver, with update_ref
2. Task 2, with the Task 3 docs: `de3ddfe`, feat(35-05): root unset and root clone on a mounted store; a temp ref promoted while mounted stays at the unmount

## TDD

- Task 1 RED (`target/35-05-t1-red.log`):
  - `ref_race_tests` did not compile: E0599 `no method named update_ref`.
  - `set_on_a_mounted_store_goes_to_the_mount` and `set_on_a_tag_mount_is_refused` failed with `<store> is mounted, and root set does not run on a mounted store yet; unmount the store first`.
  - GREEN: `ref_race_tests` 14 passed, `ctl_spool_tests` 12 passed, `root_commands_tests` 35 passed, `temp_branch_tests` 21 passed.
- Task 2 RED (`target/35-05-t2-red.log`):
  - The 4 new `ctl_spool_tests` failed with the interim text of `root unset` or `root clone`.
  - `temp_branch_tests` did not compile: E0599 `no variant named Promoted found for enum TempEnd`.
  - Mutation 1 below shows the old behavior: the promoted ref is `Removed` at the clean unmount.
  - GREEN: `ctl_spool_tests` 16 passed, `temp_branch_tests` 23 passed, `mount::tests::temp_end_line` 1 passed.
- Tracer gate: the Task 1 `<verify>` ran again after the `866b9c1` commit (`ctl_spool_tests` 12, `ref_race_tests` 14, `root_commands_tests` 35, all passed), before Task 2 started.

## Mutation checks (each restored, `cmp` OK)

| # | Mutation | Named test | Result |
|---|---|---|---|
| 1a | `update_ref` with no target check | update_ref_applies_to_the_entry_of_now | FAILED: `unwrap_err()` on `Ok` (the target change went through) |
| 1b | `update_ref` with no `apply_put` in RAM | update_ref_applies_to_the_entry_of_now | FAILED: "the registry has the new entry" |
| 2 | The driver with no read-only check | set_on_a_tag_mount_is_refused | FAILED: another text, `registry change refused: this store has no write log` |
| 3 | No kind check in `remove_temp` | promoted_while_mounted_stays, promoted_then_crash_stays | Both FAILED: the clean unmount gave `Removed` (the promoted ref is gone), and the crash gave `Kept` |
| 4 | The kind check after the shutdown check | promoted_then_crash_stays | FAILED: `Kept`, and stderr has the kept note `note: temporary branch <id> was kept: the mount did not end cleanly; ...` (promoted_while_mounted_stays passed) |
| 5 | The clone handler runs `commit_now` first | clone_of_the_mounted_ref_takes_its_last_commit | FAILED: "the clone is at the last commit of main" |

The plan's mutation 1 ("`update_ref` applies `f` to an entry that the caller passes") cannot be made: `update_ref` takes no entry. Mutations 1a and 1b test the same function. The F12 race itself is shown by the test with `put_ref` (OwnerRef) next to `update_ref` (Ok). No test makes a timer commit come between `decide` and `act` of one request.

## Gate results

- Before the Task 1 commit (logs `target/35-05-t1-{clippy,workspace}.log`):
  - `scripts/safety/clippy.sh`: EXIT=0 (CLIPPY result=ok, UNSAFE result=ok).
  - `cargo test --workspace`: EXIT=0, 106 `test result: ok`, 0 FAILED.
- Plan gate on the final tree, before the `de3ddfe` commit (logs `target/35-05-gate-{clippy,workspace,docker,smoke}.log`):
  - Clippy: EXIT=0 (CLIPPY result=ok, UNSAFE result=ok).
  - Workspace: EXIT=0, 106 `test result: ok`, 0 FAILED.
  - Docker `run.sh test`: EXIT=0, 107 `test result: ok`, 0 FAILED.
  - Docker `run.sh roots-smoke`: EXIT=0, 16 checks `ok`, no failure.

- A docs follow-up commit after the plan gate changes Markdown only (`roots.md` and this summary), so it cannot change the gate results.

## Deviations from Plan

1. **[Rule 2 - correctness] The driver signature.** The plan has `change(..) -> Result<(T, Vec<String>), String>`. That shape drops the notes when `decide` refuses after the pass. The driver takes `notes: &mut Vec<String>`, as `ctl::commit` does (35-04 handoff), and fills it before any `?`.
2. **`decide_set` and `decide_unset` return the ID, not an entry copy.** `act` applies the rules again to the entry at the write. So a change that became illegal between the two (for example the kind of the ref changed) is refused with the same text and writes nothing.
3. **`Op::Clone` carries `CloneKind`.** `CloneKind` (in `cli.rs`, not in the plan's file list) gets the serde derives. A request file can then ask only for a branch or a tag.
4. **`TempEnd::Promoted` carries the target of the ref in the scan**, not the head commit of the scan. At a clean unmount the two are equal. After a crash it is the last commit of the ref, and the next mount replays the write log onto it. `roots.md` says this.
5. **Acceptance grep `was made a branch while mounted` in `mount.rs` is 2, not 1.** The code has the text once, and the unit test that the plan asks for in `mount.rs` has it once. The doc comment does not repeat it.
6. **[Owner rule: docs in the same commits] Task 3 has no commit of its own** (35-03 and 35-04 precedent). The Task 1 commit has the `Set` help and the `roots.md` text for `root set`. The Task 2 commit has the rest.
7. **`ctl_spool_tests.rs`: test fix during GREEN.** `unset_and_clone_on_a_mounted_store_go_to_the_mount` first asserted that `main` has no properties. `main` keeps its `name`, so the assert now checks that only `name` stays.
8. **`roots.md` "The store must not be mounted, as for the other commands that change a store"** (section `root delete`) became "The store must not be mounted." The second part became false in Task 1.
9. **A window between the two commits.** In `866b9c1` alone, an online `root set <mounted temp> kind branch` works, but the clean unmount still removes the ref (F13). `de3ddfe` closes it. Both commits are in this plan, so the branch has no such window at a merge.
10. **[Owner rule] The gate ran before each code commit**, not only once at the end.

## Doc changes

- `docs/user/roots.md`:
  - "At the unmount": the promoted case, with the text and the JSON line. No root record moves the head. The ref keeps `roots/<id>.lock`. After a crash, `<hash>` is the last commit, the next mount replays the log onto the ref, and the ref gets no end time.
  - "Keep a temporary branch": the sentence that a temp ref of a running mount cannot be promoted until a later release is gone. On a mounted store the mount runs the command, and a promoted temp ref of a temp mount stays at the unmount.
  - `root set` and `root unset`: on a mounted store the mount runs the command. The output and the errors are the same. A commit of the mounted ref after the check and before the write does not make the command fail.
  - `root clone`: on a mounted store the mount runs the command. A clone of the mounted ref takes its last commit. For the current state, run `slicefs root commit <store>` first.
  - The paragraph after "The `<ref>` argument" errors: the mount runs `root set`, `root unset` and `root clone`.
  - "The commands that run on a mounted store": `root set`, `root unset` and `root clone` join the list. The interim list is `root create`, `root delete`, `pin add` and `pin rm`. A change of the refs is one synced record before the command returns, also under `--wal-strategy no-wal`. The read-only sentence names the three commands.
  - "When the pass runs": the mount runs the pass of `root set`, `root unset` and `root clone`, and the command prints the notes.
- `docs/design/write-log.md`: `finish_temp` reads the kind first. A promoted ref stays, at a clean unmount and after a crash (`TempEnd::Promoted`, with the names of the two tests).
- `cli.rs`: the helps of `Set`, `Unset` and `Clone`.
- No "-ing" verb forms in the new text. The only word that ends in "ing" is the noun "nothing". Every quoted text equals the code.

## Known Stubs

None.

## Threat Flags

None beyond the plan's register. T-35-20..T-35-23 each have a mitigation and a test. T-35-24 has its mitigation but no test: `ctl::change` has its own fill of `notes` and its own second `decide`, and no test runs either one (35-04 tested the fill of the commit handler only). These claims rest on the code only:
- the sync of a registry change under `no-wal`. The in-process stop keeps every record that reached the kernel, so `registry_changes_under_no_wal_survive_a_crash` shows the write, not the sync (Pitfall 2). `log_registry_change` calls `log_durable`, which syncs under every strategy;
- the F12 race inside one request: a timer commit between `decide` and `act`. `update_ref` reads under `commit_lock`, and the metadata test shows `put_ref` of a copy that is out of date next to `update_ref`;
- the notes of the pass on an online `set`, `unset` or `clone`, and the second `decide` of `ctl::change` after the pass removed refs;
- an online clone during a GC when a commit moved the source after `decide`. `put_ref` then sees a target that no ref names. It verifies the closure, or it gives `GcRunning` while a GC runs. This is the same as an offline clone of a raw hash.

## Observations (not fixed)

- **Open item for the owner:** a temp ref that was promoted while mounted, on a mount whose final commit failed, gets the promoted line (`it stays; final commit <hash>`), not the kept note with the cause `the final commit failed`. The ref stays a branch at its last commit that worked. Under `no-wal`, or with a log buffer that was not written out, the writes after that commit are lost. No other text reports the failure: `test_destroy` returns false and prints nothing, and the process exits with status 0. `roots.md` "At the unmount" now says this. A fix (for example a note in this case) is not in this plan.
- `run_commit` still has its own send-and-print code. `roots::ask` does the same thing. Not changed (scope).

## Handoff to 35-06

- Add `Op::Delete` (and the `--gc` and owner rules) through `ctl::change(fs, store, &mut notes, decide, act)`. The driver does the read-only refusal, the expiry pass with its notes, and `decide` again. `act` gets `&DictMetadataStore` (the mount's `fs.meta()`, or `&off.meta` offline).
- No test runs the note fill and the second `decide` of `ctl::change` yet. Make the first 35-06 test through `ctl::change` plant an ended ref on a mounted store, then check the note on stderr, and the refusal of a command that names a ref that the pass removed.
- Put the texts of each command in `roots.rs` as `decide_*`/`act_*` functions that both modes call, and use one printer for the output (see `decide_clone`/`act_clone`/`print_created`). `roots::ask(store, op)` sends and prints the notes.
- `not_online_yet(` has 4 call sites: `roots.rs` create and delete, `pins.rs` add and rm. The interim test in `ctl_spool_tests.rs` has 4 cases. `must not be mounted` in `cli.rs` is 4.
- `roots.md` "The commands that run on a mounted store" lists the commands that run and the interim list. The read-only sentence names each changing command that runs on a mount. Each plan adds its own commands.
- Online `root create` must use a scratch `StoreIo` of its own (F14).
- The doc of `expiry::run_pass` (the `meta` parameter) still does not list the request server as a caller. Fix it in the next plan that edits `expiry.rs`.
- 35-07 must read `with_offline_store` as `run_locked`.

## Self-Check: PASSED
