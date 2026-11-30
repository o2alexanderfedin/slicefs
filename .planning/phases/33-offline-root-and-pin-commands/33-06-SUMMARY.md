---
phase: 33-offline-root-and-pin-commands
plan: 06
subsystem: cli
tags: [roots, registry, delete, default-branch, root-lock, gc, crash-safety, rust]

requires:
  - phase: 33-offline-root-and-pin-commands
    provides: "33-02: with_offline_store driver and RootLock; 33-03: default as a reserved property; 33-04: Registry::resolve; 33-05: root set, unset, clone"
provides:
  - "slicefs root delete <store> <ref> [--force] [--gc]: prints the last commit, frees no object, crash-safe order for the default and the owner ref"
  - "Offline::detach_owner: owner NIL, same head, same registry (no I/O)"
  - "mount::check_default in both mount loaders: refs but no default branch names `root set <store> <ref> default`"
  - "docs/user/roots.md: root delete, the mount refusal, the updated list of later commands"
affects: [33-08, 33-09, 33-10, 33-11]

actuals:
  tokens: 11500
  tasks: 2
  commits: 3

plan_head_before: 75afcc718c14ce07aa31e789696d4ff3b29c1dcc
plan_head_after: 69884f0ecb1a79a49582cd4b3b660eae7c068d6f

tech-stack:
  added: []
  patterns:
    - "A destructive command checks every refusal in decide (no write), takes the root lock in act, and writes in an order where each durable step leaves a store that scans, lists and can be repaired"
    - "--gc runs gc_on_open_store on the chunk store the command already holds the store lock for"

key-files:
  created: []
  modified:
    - crates/slicefs-cli/src/roots.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/tests/root_commands_tests.rs
    - docs/user/roots.md

key-decisions:
  - "The delete order is: root lock, owner NIL commit (owner ref only), default cleared (default only), RefDel, lock file removed, then optional commit and GC"
  - "A GC error after the delete says that the ref is deleted and gives its last commit"
  - "The 'mounted' refusal is also checked in decide (RootLock::is_held), so a held ref writes nothing; try_acquire in act stays as the guard against a mount that starts in between"

requirements-completed: []

status: complete
---

# Phase 33 Plan 06: root delete and the no-default mount refusal Summary

`root delete` removes a ref in an order where every durable step leaves a readable, repairable store. A store with refs and no default branch now refuses to mount and names the repair.

## What was built

- **`cli.rs`:** `RootCmd::Delete { store, target, force, gc }` (`target` takes hyphen values). Parse test `test_root_delete_parse`.
- **`roots.rs`:** `Offline::detach_owner` and `run_delete` on `with_offline_store`.
  - `decide` (no write): resolves the ref over all kinds; refuses the default or the last branch without `--force` (three texts: default, last, both); refuses the owner ref with a non-empty write log ("mount the store once so the log is replayed, then retry"); refuses `--gc` with a non-empty log; refuses a held root lock ("ref {id} is mounted; unmount it first").
  - `act`, in this order: (a) `RootLock::try_acquire`; (b) owner ref only: `detach_owner()` then `commit` (owner NIL is durable); (c) default only: `put_ref` of the entry without `default`; (d) `del_ref`; (e) the lock file is removed; (f) `--gc`: `commit`, `gc_roots()`, `gc::gc_on_open_store(.., false)`.
  - Output: `deleted <id> (<name>); last commit <66 hex>` (no parentheses without a name), then `GC: <stats_line>` with `--gc`. `--json`: `{"deleted","last_commit","gc"}` with `gc` a string or null. A GC failure reports `deleted <id>; last commit <hash>; but the GC failed: <reason>`.
- **`mount.rs`:** `check_default(store, registry)` after `check_head` in `load_store_with` and `load_store_read_only_with` only (not in `roots::open_offline`). It refuses a non-empty registry with no default; an empty registry mounts as before.
- The field `Offline.owner` was never read after this plan and is removed; the stale `#[allow(dead_code)]` lines on `View` and `Offline` are removed (the compiler now needs none).

## Tests

- `cargo test -p slicefs-cli --test root_commands_tests`: 28 passed (10 new).
  - Task 1: `delete_prints_the_last_commit_and_frees_nothing`, `delete_refuses_the_default_and_the_last_branch_without_force`, `delete_refuses_a_mounted_ref`, `forced_delete_of_the_owner_detaches_the_head`.
  - Task 2: `owner_delete_and_gc_are_refused_with_a_pending_log`, `a_clone_keeps_its_data_after_the_source_is_deleted_and_gc_runs`, `a_crash_inside_a_forced_owner_delete_leaves_a_repairable_store`.
  - Extra: `delete_of_a_non_default_owner_detaches_the_head_and_keeps_the_default`, `delete_of_the_only_ref_leaves_a_store_that_still_mounts`, `both_mount_loaders_refuse_a_store_with_refs_and_no_default`.
- `cargo test -p slicefs-cli --lib cli`: 33 passed (new: `test_root_delete_parse`).
- Regression files `mount_lifecycle_tests`, `registry_gc_tests`, `rehash_tests`, `crash_recovery_tests`: pass; no existing test needed a change for the mount refusal.
- `scripts/safety/clippy.sh`: clean, unsafe gate ok (before each commit).
- `cargo test --workspace` (host, before the Task 1 commit): 2031 passed, 0 failed, 16 ignored (33-05: 2025).
- `scripts/docker-linux-test/run.sh test`: exit 0, 2140 passed before the Task 1 commit, 2145 passed before the Task 2 commit, 0 failed, 16 ignored.

### Crash states (library-built, in the order of `run_delete`)

Each state is built on a fresh store (`dev` plus the seeded `main`, with an unheld `roots/<main>.lock` left as step (a) leaves it).

| State | Scan | `root list` | Mount | Repair |
|-------|------|-------------|-------|--------|
| A: owner NIL committed | head owner NIL, same commit and root, `main` present and default | exit 0, main default true, mounted false | mounts | mounts as is; the same `root delete main --force` then runs to its end |
| B: A, then default cleared (no commit) | owner NIL, `main` present, no default | exit 0, main default false | refused, text holds "root set" and "default" | `root set dev default`, then mounts |
| C: B, then RefDel (no commit) | owner NIL, `main` gone, `dev` present, no default | exit 0, one ref | refused as in B | `root set dev default`, then mounts |

State C is not in the plan (the plan lists A and B); the code has three durable steps, so all three are tested.

### Mutation checks (each restored; the tree is clean of mutations)

| Mutation | Result |
|----------|--------|
| drop the `--gc` log refusal | `owner_delete_and_gc_are_refused_with_a_pending_log` fails |
| drop the owner log refusal | the same test fails |
| skip the owner-NIL commit | 3 tests fail (forced owner delete, non-default owner delete, the only-ref delete) |
| skip the default clear | 4 tests fail (including the crash-state test) |
| GC with the file roots removed | `a_clone_keeps_its_data_after_the_source_is_deleted_and_gc_runs` fails |
| drop the `is_held` check in `decide` | `delete_refuses_a_mounted_ref` fails (the segment listing changes) |
| drop `check_default` at each of the two loader sites | `both_mount_loaders_refuse_a_store_with_refs_and_no_default` fails for each site |
| replace `try_acquire` in `act` by `unwrap()` | NOT caught (see Deviations) |

## Deviations from Plan

### Auto-fixed Issues

None for product code. The three small fixes below came out of the review of Task 1 before its commit.

### Plan interpretation and stronger checks

- **`is_held` in `decide` (not in the plan).** The plan puts the "mounted" refusal only in `act`. A refusal there leaves a new, empty segment behind (the open already made it), so "the segment listing is unchanged" would not hold. `decide` now looks at the lock (`RootLock::is_held`, no hold) and refuses before the open; `act` still takes the lock with `try_acquire` and is the real guard against a mount that starts between the two. The `try_acquire` guard in `act` cannot be tested without a hook (a test cannot start a holder in that gap), so removing it is not caught. This is stated here and not hidden.
- **Crash-state test does not run `run_delete`.** As the plan says, the library builds the states in the order of `run_delete`. The test therefore proves that each state is valid and repairable, not that the command writes in that order. The order is held by other tests: skipping step (b) or (c) fails 3 and 4 binary tests (`del_ref` refuses the owner and the default).
- **State C and the "unheld lock file" check added** (advice of the review of the plan against the code). Also the extra tests in the list above, for the non-default owner, the store with no refs, and the read-only loader (the plan's grep gate counted `check_default` in `mount.rs`, but no test used the read-only loader until this one).
- **A GC error after the delete names the ref.** The plan does not say it. The ref is deleted and committed when the GC runs, so the message would hide this.
- **Removed `Offline.owner` and the stale `dead_code` allows** (`View`, `Offline`): they were written for the plans that follow and the compiler now needs none. The removed field was never read.
- **The `a_clone_keeps_its_data...` test is stronger than listed:** the source `src` is cloned a second time (`keep`) after the owner branch moved on; it checks a.bin of `keep`, b.bin of `main`, and that every a.bin object is in the store after the first GC and none is after the delete of the last holder.
- **Gate order.** The host workspace test and the Docker test ran before the Task 1 commit (clippy first). Task 2 changed only the test file: clippy, the whole `root_commands_tests` file and the Docker suite ran before its commit; the host `cargo test --workspace` was not run a second time (no source change since its green run).
- **Waits.** The gates ran in the background; the wait loops used `sleep` inside a shell loop, as in 33-05 (no test code sleeps).
- **TDD order.** Task 1: the four binary tests were written first and failed with "unrecognized subcommand 'delete'" (exit 2); then the code. Task 2: the code existed, so the tests passed at once; the mutation table above is the RED check.
- **No requirement marked complete.** The plan does not say to (ROOT-05, ROOT-04 and MNT-02 finish with later plans of the phase).
- **Commit trailer:** `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`, as the task says, not the harness reminder's model.

## Docs

`docs/user/roots.md`: the line on the commands to come no longer lists `delete`; the `<ref>` section names `root delete` and says "These four commands"; new section `slicefs root delete <store> <ref> [--force] [--gc]` (output line, JSON, a table of the six refusals with their exact texts, the owner-branch and default steps, the clone data rule, the GC failure text, the note that a mount does not take the lock yet); new section "A store with no default branch" (the mount message, which commands repair it, a store with no refs still mounts). The texts were read from the code and the output of the binary. Plan 33-11 finishes the page.

## Known Stubs

None.

## Threat Flags

None. T-33-19 to T-33-22 are mitigated and tested as planned: a held ref writes nothing and is refused; the owner NIL commit comes before the default clear and the removal, and each state is repairable; `--gc` and the owner delete are refused with a pending log; a clone keeps its data after its source is deleted and a GC runs.

## Commits

- be5a257 feat(33-06): root delete with the crash-safe order, and the mount refusal of a store with no default (Task 1)
- eb41efe test(33-06): delete under stress: pending log, clone survives source delete and GC, crash states (Task 2)
- 69884f0 docs(33-06): roots.md describes root delete and the mount refusal of a store with no default

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/src/roots.rs (`fn run_delete`, `fn detach_owner`)
- FOUND: crates/slicefs-cli/src/mount.rs (`fn check_default`, 2 call sites)
- FOUND: crates/slicefs-cli/tests/root_commands_tests.rs (the seven tests that the plan names and 3 extra)
- FOUND commits: be5a257, eb41efe, 69884f0
