---
phase: 31-registry-commits-and-format-9
plan: 05
subsystem: cli
tags: [store-format, header, node-id, refs, seed, default-branch, rust]

requires:
  - phase: 31-04
    provides: put_ref / del_ref, owner ref moves with the head, RefsInit
provides:
  - Store format 9 header (FORMAT_NUMBER 9) with a `node <32 hex>` line and the `incompat refs v2.5` flag
  - Header::node, node_hex, parse_node_hex, Line::Node, the node/refs pairing rule, the format 8 refusal
  - content::random_bytes, content::check_seed_options
  - RefsInit.node_id; mount passes the node of the checked header
  - seed makes the node-bearing first commit and one default branch (name=main); seed refuses an existing store (M20)
affects: [31-06, 31-07, 31-08, 31-09, 31-10, Phase 33 ref CLI]

actuals:
  tokens: 11700
  tasks: 2
  commits: 2

plan_head_before: 0220820d46b21734f47cc1264a2b5accfd03bf89
plan_head_after: 30d3c32c13b7639f8697b6ce83e9cbe338c26721

tech-stack:
  added: []
  patterns:
    - "A new setting line comes with a flag: node line + incompat refs flag, checked as a pair by parse"
    - "Test headers share one node: unit tests shadow FORMAT with the first line, node line and refs flag; integration tests read the node of the store with header::parse"

key-files:
  created: []
  modified:
    - crates/slicefs-cli/src/header.rs
    - crates/slicefs-cli/src/content.rs
    - crates/slicefs-cli/src/seed.rs
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/src/stats.rs
    - crates/metadata/src/store.rs
    - crates/slicefs-cli/tests/store_header_tests.rs
    - crates/slicefs-cli/tests/boundary_salt_tests.rs
    - crates/slicefs-cli/tests/chunk_profile_tests.rs
    - crates/slicefs-cli/tests/hash_change_tests.rs
    - crates/slicefs-cli/tests/rehash_tests.rs
    - crates/slicefs-cli/tests/common/mod.rs
    - crates/slicefs-cli/tests/commit_object_tests.rs
    - crates/metadata/tests/commit_tests.rs
    - crates/metadata/tests/segment_registry_tests.rs
    - docs/design/store-format.md
    - scripts/docker-linux-test/crash.sh
    - README.md
    - docs/user/upgrade.md
    - docs/user/limits.md
    - docs/design/limits.md
    - docs/design/metadata-maps.md
    - docs/research/prolly-trees.md

key-decisions:
  - "The existing-store check of seed runs the salt and profile checks (M18, M16), then the header check (M1, M5, M6w), then refuses with M20; so an unknown flag still shows its own message, not M20"
  - "The `name` property of the default branch is `main` (reversible, plan discretion); seed adds it to the owner Branch that the commit made and sets the registry default in the first RootUpdate checkpoint"
  - "docs/research/prolly-trees.md links to the renamed section were fixed too"

requirements-completed: [REG-03]

coverage:
  - id: D1
    description: "seed makes a format 9 store: node line of 16 random bytes, incompat refs v2.5, one default Branch name=main at the first commit (no parent, node of the header)"
    requirement: REG-03
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/commit_object_tests.rs#seed_makes_a_node_and_one_default_branch"
        status: pass
      - kind: integration
        ref: "crates/slicefs-cli/tests/commit_object_tests.rs#two_new_stores_have_two_node_ids"
        status: pass
    human_judgment: false
  - id: D2
    description: "Commits after a mount load carry the node of FORMAT and move the default branch to the new head; a store opened detached-then-attached keeps its default branch"
    requirement: REG-03
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/commit_object_tests.rs#a_commit_after_a_mount_load_carries_the_node_and_moves_the_default_branch"
        status: pass
      - kind: integration
        ref: "crates/slicefs-cli/tests/commit_object_tests.rs#a_store_opened_with_load_attached_keeps_its_default_branch"
        status: pass
      - kind: unit
        ref: "crates/metadata/tests/commit_tests.rs#a_commit_carries_the_node_id_of_attach_refs"
        status: pass
    human_judgment: false
  - id: D3
    description: "Format 8 and older refused with a message that names the format; format 9 header without node line or refs flag, non-incompat refs flag, two node lines and bad node lines refused; unknown incompat flags still refused"
    requirement: REG-03
    verification:
      - kind: unit
        ref: "crates/slicefs-cli/src/header.rs#the_node_line_and_the_refs_flag_come_together"
        status: pass
      - kind: unit
        ref: "crates/slicefs-cli/src/header.rs#a_bad_node_line_is_refused"
        status: pass
      - kind: unit
        ref: "crates/slicefs-cli/src/header.rs#older_and_newer_formats_are_refused"
        status: pass
      - kind: integration
        ref: "crates/slicefs-cli/tests/store_header_tests.rs#a_format_8_store_is_refused"
        status: pass
    human_judgment: false
  - id: D4
    description: "seed into a directory whose segments/ has a segment is refused after the salt and profile checks and changes nothing"
    requirement: REG-03
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/commit_object_tests.rs#a_second_seed_is_refused_and_changes_nothing"
        status: pass
      - kind: integration
        ref: "crates/slicefs-cli/tests/boundary_salt_tests.rs#an_existing_store_refuses_another_salt"
        status: pass
      - kind: integration
        ref: "crates/slicefs-cli/tests/chunk_profile_tests.rs#seed_refuses_another_profile_and_changes_nothing"
        status: pass
    human_judgment: false

duration: ~1h30m
completed: 2026-11-30
status: complete
---

# Phase 31 Plan 05: Store format 9 with a node ID and a default branch Summary

**Format 9 headers carry a random 16-byte node ID and the incompat `refs` flag, `seed` makes one default branch (`name=main`) at its first commit, every commit object carries the node of FORMAT, older stores are refused, and `seed` into an existing store is refused (M20).**

## Accomplishments

- `header.rs`: `FORMAT_NUMBER = 9`, `REFS_FLAG`, `REFS_RELEASE = "v2.5"` (in `KNOWN_FLAGS`), `Line::Node`, `Header::node`, `node_hex`, `parse_node_hex`. The marker functions take the node as the last parameter and write `node <hex>` and `incompat refs v2.5` right after the first line. `create_with` makes the node from `/dev/urandom`.
- Pairing rule in `parse`: node line and `refs` flag come together, the flag is incompat, and a format 9 header needs both. Two node lines and node lines that are not exactly 32 lowercase hex digits give M9. A first line of format 8 gives M2 with "store format 8, no commits or refs".
- `content::random_bytes::<N>()` (`random_salt` calls it) and `content::check_seed_options`.
- `RefsInit.node_id`: `load_store_with` keeps the `Opened` of `header::check` and passes its node; `load_store_read_only_with` reads it with `header::check(Want::Read)`.
- `seed`: reads the node from the header, makes a UUIDv7 owner (time in ms plus 10 random bytes), attaches before the walk, then adds `name=main` to the owner Branch, sets it as registry default and writes it in the first `RootUpdate`. The first commit has no parent.
- M20 `seed::msg_store_has_data`: a directory whose `segments/` holds a segment is refused after the salt and profile checks and the header check, before any write.
- `tests/common::load_attached` (scan, load the head root, attach the owner, node, head and registry); used by `reload_and_replay_with` and rehash's `open_fs`.
- `docs/design/store-format.md`: node line grammar row, parse order, `refs` flag row, M2/M3/M17/M19 texts, M20, stats example, format policy. Other docs, `README.md` and `crash.sh` say format 9.

## Task Commits

1. **Task 1: Header format 9 with the node line and the refs incompat flag** - `1918b94`
2. **Task 2: seed makes the node-bearing first commit and one default branch; mount passes the node; seed refuses an existing store** - `30d3c32`

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] Existing-store check hid the header refusals**
- **Found during:** Task 2 (store_header_tests: seed on a store with an unknown incompat or ro_compat flag, or with no header, got M20 instead of M5, M6w or M1)
- **Issue:** the plan order (salt and profile checks, then M20) put M20 before the header decision.
- **Fix:** in the existing-store branch, `seed` also runs `header::check(Want::Write)` after `check_seed_options` and before M20. It writes nothing there: the header exists, or the check refuses.
- **Files modified:** crates/slicefs-cli/src/seed.rs
- **Commit:** 30d3c32

**2. [Rule 3 - Blocking] `commit_object_tests.rs` already existed**
- **Found during:** Task 2 (a Write overwrote the file; the plan lists it as modified, and it held two CMT-01 tests)
- **Fix:** restored both original tests (`a_commit_after_seed_and_load_names_the_seed_commit_as_parent`, `a_bad_checkpoint_refuses_the_load`) below the new tests in the same file.
- **Commit:** 30d3c32

### Notes

- `a_hash_change_keeps_the_chunk_profile` used a second `seed --hash` to change the hash; that is now M20, so it calls `content::select_hash` (the same header rewrite).
- Stats tests changed for the new flag: format 9 and one incompat flag (`refs`, known) in every format 9 store.
- Header unit tests shadow `FORMAT` with the first line plus node and refs lines, so the line numbers in M9 asserts moved by 2.
- Not in the plan list: `stats.rs` (test expectations), `docs/research/prolly-trees.md` (links to the renamed section).
- `tdd="true"`: code and tests were written together and committed when green; RED was not observed separately (the plan is `type: execute`).

**Total deviations:** 1 code fix, 1 blocking, 5 notes. No scope change.

## Issues Encountered

- None open. Gate: `scripts/docker-linux-test/run.sh test` exit 0, 99 test binaries, 2078 passed, 0 failed. Host runs of `cargo test -p slicefs-cli --lib`, the header, salt, profile, hash, rehash, commit-object and write-log tests, and the metadata `commit_tests` and `segment_registry_tests`, passed. `cargo check --workspace --all-targets` is clean. The by-hand `run.sh crash` and `run.sh upgrade` were not run (`crash.sh` changed to expect format 9; `bash -n` passes).

## Known Stubs

None.

## Threat Flags

None. T-31-16 (format number 9 and the incompat flag `refs`, both mandatory by the pairing rule), T-31-17 (exact two-word node line, 32 lowercase hex digits, at most one) and T-31-18 (seed refuses a directory whose `segments/` has a segment, before any write) are mitigated as planned. T-31-19 and T-31-SC are accepted: the node ID and ref IDs are plain text in FORMAT and segments; no package was added.

## Next Phase Readiness

- Every new store is format 9 with a node ID and one default branch, so plans 31-06 and later can rely on the registry having an owner and a default ref after `seed`.
- `upgrade-copy.sh` (by hand) still builds a format 7 store with the v2.3.0 tag and copies it into a new store of this release; it was not run here.

## Self-Check: PASSED

- Files found: all modified files present; `.planning/phases/31-registry-commits-and-format-9/31-05-SUMMARY.md` written
- Commits found: `1918b94`, `30d3c32` (ancestors of HEAD)
