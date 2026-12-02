---
phase: 31-registry-commits-and-format-9
plan: 09
subsystem: rehash-scrub
tags: [rehash, scrub, registry, commits, tags, gc-roots]

requires:
  - phase: 31-08
    provides: Registry::gc_roots, the one root function; scrub and rehash GC take their roots from it
provides:
  - RootSet { roots: Vec<ObjectKey> }, the tree roots of the head and of every ref target
  - Rehash that rewrites every ref-target tree and commit, remaps refs and head, and GCs with the new roots
  - Tag-based rehash tests in place of the snapshot ones
  - Scrub tests: a pruned parent is no finding; a tag-only damaged chunk is found
affects: [31-10]

actuals:
  tokens: 36000
  tasks: 2
  commits: 2

plan_head_before: f4496e636654cf2e86a15a95ad8650a83558bc20
plan_head_after: 0ddc01b8ad74094a9fa4c00d91f18bd919658dfe

tech-stack:
  added: []
  patterns:
    - "Rehash reads and decodes every ref-target commit before any write; a bad one refuses the run"
    - "One new commit object per old commit: new tree, time, node, message and parents copied as they are (parents read as pruned)"

key-files:
  created: []
  modified:
    - crates/metadata/src/rehash/mod.rs
    - crates/slicefs-cli/src/rehash.rs
    - crates/slicefs-cli/tests/rehash_tests.rs
    - crates/slicefs-cli/tests/registry_gc_tests.rs
    - crates/slicefs-cli/tests/scrub_report_tests.rs

key-decisions:
  - "The commit rewrite also covers a commit whose own key does not have the target tag, not only one whose tree changed, so a mixed store ends on one hash; a second run still reports no root changed"
  - "Rehash refuses when the head commit's tree is not the head root (the same check a mount makes), before any write"
  - "The switch segment is written with no snapshot records: a format 9 store has none, and the segment layer's snapshot list goes in plan 31-10"
  - "scrub.rs is unchanged: it already took its roots from StoreState::gc_roots (plan 31-08); this plan adds the tests only"

requirements-completed: [GC-01, CMT-03]

coverage:
  - id: D1
    description: "Rehash rewrites the tree and commit of every ref and the head; every live object has the target hash; each ref reads the same files; commits keep time, node, message and parents"
    requirement: GC-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/rehash_tests.rs#a_store_with_a_tag_rehashes_every_ref_to_sha256"
        status: pass
      - kind: integration
        ref: "crates/slicefs-cli/tests/registry_gc_tests.rs#rehash_keeps_every_ref"
        status: pass
    human_judgment: false
  - id: D2
    description: "A second rehash run reports that no root changed; the dry run counts the trees of every ref"
    requirement: GC-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/rehash_tests.rs#a_store_with_a_tag_rehashes_every_ref_to_sha256"
        status: pass
    human_judgment: false
  - id: D3
    description: "A ref whose target commit is missing refuses rehash (real run and dry run) with no change to the store"
    requirement: GC-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/rehash_tests.rs#rehash_refuses_a_ref_whose_commit_is_missing"
        status: pass
    human_judgment: false
  - id: D4
    description: "RootSet is a list of roots; the engine maps each in order; shared values are rewritten once over two roots"
    requirement: GC-01
    verification:
      - kind: unit
        ref: "crates/metadata/src/rehash/mod.rs#shared_values_are_rewritten_once"
        status: pass
    human_judgment: false
  - id: D5
    description: "A parent commit that GC removed gives no scrub finding and exit 0"
    requirement: CMT-03
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/scrub_report_tests.rs#a_pruned_parent_gives_no_scrub_finding"
        status: pass
    human_judgment: false
  - id: D6
    description: "Scrub verifies a tree that only a tag reaches (roots from gc_roots only)"
    requirement: GC-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/scrub_report_tests.rs#a_tag_only_chunk_is_scrubbed"
        status: pass
    human_judgment: false

duration: ~1h
completed: 2026-11-30
status: complete
---

# Phase 31 Plan 09: Rehash over every ref, scrub and pruned parents Summary

**Rehash now rewrites the tree and the commit of the head and of every ref target, remaps the refs and the head to the new commits, and runs its full GC with the roots of the new state; scrub is shown to verify tag-only trees and to read a gone parent as pruned.**

## Accomplishments

- `metadata/src/rehash/mod.rs`: `RootSet { roots: Vec<ObjectKey> }` replaces the current-root-plus-snapshots pair. `rehash_roots` maps each root in order and returns the new list; `roots_total = roots.len()`. The snapshot import and every snapshot word are gone. Unit tests use one and two roots.
- `slicefs-cli/src/rehash.rs`: `collect_old` reads and decodes the head commit and every ref-target commit before any write (the dry run does too) and builds the root list from their distinct trees, head tree first. After the rewrite, one new commit is written per old commit (new tree; parents, time, node and message copied), the old-to-new commit map goes to `registry.remap_targets` and to the head, and the switch segment carries the new head and registry. The plan 31-01 head-only commit code is deleted. Step 6 keeps the `gc_roots` of the new state. Reports say "{n} roots ({m} refs)" in the real and the dry run.
- Tests: `seeded_with_tag` (a Tag on the seed commit, then a mount that drops `big.bin` and adds `new.bin`, so the tag holds files the branch does not) with the behavior cases in one test; a missing-commit refusal test; `rehash_keeps_every_ref` on the four-kind fixture of `registry_gc_tests`; `loader_roots` and `live_ids` in `rehash_tests.rs` now take every ref's tree and commit through `gc_roots`.
- `scrub_report_tests.rs`: `a_pruned_parent_gives_no_scrub_finding` (two commits, an online GC frees the parent, scrub exits 0 with `bad_objects == 0`) and `a_tag_only_chunk_is_scrubbed` (a damaged chunk of a file only the tag names gives exit 1 and `bad_objects == 1`).

## Task Commits

1. **Task 1: Rehash over every ref-target commit with tag tests** - `5fe3c7a`
2. **Task 2: Scrub keeps the one root function; a pruned parent is not damage** - `0ddc01b`

## Deviations from Plan

### Auto-fixed Issues

None for rules 1 to 3. Small departures, all inside the plan's files:

- The existing test `a_rehash_keeps_the_new_head_commit_and_a_mount_accepts_it` asserted that the new head commit's parent is the old head commit (plan 31-01 and 31-08 behavior). Under this plan the parents are copied from the old commit, so it now asserts the parents equal the old head commit's parents and that they read as pruned.
- The plan's behavior list gave several tag cases; they are in one test (`a_store_with_a_tag_rehashes_every_ref_to_sha256`) because each case needs the same slow rehash fixture. The refusal case is its own test.
- `scrub.rs` has no change (Task 2 is tests only, as the plan says it may be).

**Total deviations:** 0 rule-based. No scope change.

## Issues Encountered

- None. Gate: `scripts/docker-linux-test/run.sh test` exit 0 (99 test result lines, all ok, 0 failed). On the host: `cargo test -p metadata --lib rehash` (19 passed), `rehash_tests` (29), `registry_gc_tests` (10), `scrub_report_tests` (8), and `cargo check --workspace --all-targets` clean.

## Known Stubs

None.

## Threat Flags

None. T-31-27 and T-31-28 are mitigated as planned (every ref-target tree is in the RootSet, targets are remapped before the switch, a missing commit refuses before the flag write). T-31-29 and T-31-33 are covered by the two scrub tests; scrub.rs has one `gc_roots` call and no `read_commit(`. T-31-SC accepted: no package added.

## Next Phase Readiness

- Docs not in this plan's file list still describe the older behavior: `docs/user/scrub.md` (the `snapshot 1:` example and "each snapshot" walk), the rehash and GC text of `docs/design/chunk-store.md` and the lines of `docs/design/metadata-maps.md` about the mark over snapshot roots. They change with plan 31-10 or Phase 36.
- The segment layer still holds a snapshot list (`write_switch_segment`'s `snapshots` argument, `load_store_from_segments`); rehash passes an empty list. Plan 31-10 can delete the argument.
- Phase 36 finishes parent mapping, per-ref scrub labels, the JSON key rename and the stats refs line.

## Self-Check: PASSED

- Files: all five modified files exist
- Commits: `5fe3c7a` and `0ddc01b` are ancestors of HEAD
