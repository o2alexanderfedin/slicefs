---
phase: 32-gc-hardening-and-registry-scale
plan: 02
subsystem: metadata
tags: [gc, registry, put_ref, closure-verify, forced-interleaving, rust]

requires:
  - phase: 32-gc-hardening-and-registry-scale
    provides: "ChunkStore::gc_state(), RefChangeError::GcRunning, ref_race_tests.rs (plan 32-01)"
provides:
  - "gc::verify_closure(cs, commit, tree): streaming closure check of a raw-hash ref target"
  - "RefChangeError::TargetUnresolved { id, name, target, reason }; the name property in NotACommit"
  - "put_ref raw path: verify with no lock, recheck gc_state under commit_lock, one retry, then GcRunning"
  - "DictMetadataStore::test_set_ref_verify_hook (doc hidden)"
affects: [32-03 capture at GC start, 33 ref commands]

actuals:
  tokens: 6400
  tasks: 2
  commits: 2

plan_head_before: b4285f7
plan_head_after: 074beea2ccc7e4c4db1b8be749a294554e9e9044

tech-stack:
  added: []
  patterns:
    - "Protocol C steps 3 and 4: verify the closure with no lock held, publish only if gc_state equals the state read before the verify"
    - "Verify hook as a leaf lock, cloned out and called with no lock held"

key-files:
  created: []
  modified:
    - crates/metadata/src/gc/mod.rs
    - crates/metadata/src/store.rs
    - crates/metadata/tests/ref_race_tests.rs
    - crates/metadata/tests/segment_registry_tests.rs

key-decisions:
  - "Hook name test_set_ref_verify_hook; error text 'is not whole in the store' (Claude's discretion)"
  - "The recheck loop is written once in Task 1 (without the hook call); Task 2 added the hook and its tests"

requirements-completed: []

status: complete
---

# Phase 32 Plan 02: Closure verify and recheck for a raw-hash ref Summary

A raw-hash `put_ref` now verifies the whole closure of its target (commit object, every node of the five map trees, every manifest, spilled value and content object, and each listed chunk) with no lock held. It publishes only if `gc_state()` is the same under `commit_lock`. A target that a GC already partly swept gives `TargetUnresolved`. A GC that started or finished between verify and publish gives one more verify, then `GcRunning` or `TargetUnresolved`. All errors name the ref.

## What was built

- **`gc::verify_closure` / `check_tree` / `check_value`:** `check_value` runs `for_each_file_object` and checks every listed id with `ChunkStore::contains` (a read of leaf chunks would not show a missing one). `check_tree` uses the strict `for_each_referenced` walk of the mark; `Ref::Tree` nodes are known to exist (the walk loaded them), `Node`/`Content` values go to `check_value`. The last checked key is skipped when it repeats. No list, sorter or O(nodes) helper: RAM is one path of nodes.
- **`put_ref`:** a loop. Each round takes `commit_lock`, runs the owner and cap checks, and publishes if the target is named (head or a ref) or `verified == gc_state()`. Otherwise: after two verifies `GcRunning`; if a GC is active `GcRunning`; else `verify_closure` (failure is `TargetUnresolved`), the hook, then the next round. The free path (named target) never walks and never calls the hook.
- **Errors:** `TargetUnresolved`; `NotACommit` now carries `name`.
- **Hook:** `ref_verify_hook` field (both struct literals), `test_set_ref_verify_hook`, added to the lock-leaf paragraph of the module docs.
- **Tests (8 new in `ref_race_tests.rs`, now 11):** whole state is verified and kept through a GC; partly swept state (tree nodes) is refused; content chunks alone gone is refused; `not_a_commit_names_the_ref`; whole GC between verify and publish; GC that begins; GC that began and ended (second verify, `Ok`, hook ran twice); free path never walks (hook count 0).
- **`segment_registry_tests.rs`:** the `commit_for` helper builds a real deterministic tree with `bulk_store` (asserted: two calls give the same root). No test expectation had to change.

## Commits

- 1e40a47 feat(32-02): verify the closure of a raw-hash ref target before publishing (TargetUnresolved)
- 074beea test(32-02): hook between the verify and the publish of a raw-hash ref

## Verification

- `cargo test -p metadata --test ref_race_tests`: 11 passed (7 after Task 1). `--test segment_registry_tests`: 28 passed. `gc_tests`, `gc_prolly_tests`: passed.
- `cargo test --workspace` (host): 1955 passed, 0 failed, 15 ignored (before Task 2: 1951).
- `cargo clippy --workspace --all-targets`: no warning in `crates/`.
- `scripts/docker-linux-test/run.sh test`: exit 0, 2064 passed, 0 failed.
- Mutation checks: `contains` disabled in `check_value` makes `a_state_whose_content_chunks_alone_are_gone_is_refused` fail; publish with no `gc_state` recheck makes the three hook tests fail.
- Acceptance greps (comments excluded): `fn verify_closure` 1, `TargetUnresolved` 2 in `store.rs`, `verify_closure(` 1, `pub fn test_set_ref_verify_hook` 1, `ref_verify_hook` 6, `tree: ObjectKey::example` 0 in `segment_registry_tests.rs`.

## Deviations from Plan

**1. [Rule 3 - gate pattern] Walk moved to `check_tree`.** The streaming grep gate `referenced\(` also matches `for_each_referenced(` (the streaming walk the plan prescribes). The walk now lives in `check_tree`, called by `verify_closure`, so the gate reads 0. The function uses no list helper. Commit 074beea.

**2. Task 1 holds the final loop.** The plan's interim Task 1 structure was skipped; Task 1 wrote the recheck loop and Task 2 added the hook call and tests. Same end state.

**3. Test precondition fix (own test, not product code).** In the content-only test the root record and manifest values need their leaf chunks touched too (the walk reads them); only the content chunks stay unread.

**4. Hook count.** In `a_whole_gc_between_verify_and_publish_refuses_the_ref` the hook count is 1, not 2: the second verify fails before its hook call.

**5. Ledger.** The `gsd-plan-head-before` ledger file was not written before the first commit; `plan_head_before` is the HEAD at plan start (b4285f7), and `git rev-list --count b4285f7..HEAD` gives 2.

## Known Stubs

None.

## Threat Flags

None. T-32-04, T-32-05 and T-32-06 are mitigated as planned.

## Deferred

GC-02 stays open: the capture at GC start (plan 32-03) closes it. `verify_closure` walks a manifest again for each non-adjacent repeat; a seen-set would be O(state) in RAM, so it is not added.

## Self-Check: PASSED

Files found: the four modified files and this summary. Commits 1e40a47 and 074beea are ancestors of HEAD.
