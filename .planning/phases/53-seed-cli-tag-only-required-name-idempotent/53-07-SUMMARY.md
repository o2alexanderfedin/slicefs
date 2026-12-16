---
phase: 53-seed-cli-tag-only-required-name-idempotent
plan: 07
subsystem: CLI tests (store settings, gc, collector, rehash, scrub, S3)
status: complete
tags: [seed, store-create, tests, s3, "#622", "#623"]

requires:
  - "53-05: slicefs::test_flow::create_seed_clone* (feature test-support); seed and import refuse a path with no store"
  - "53-04: store_create::create, msg_settings_differ, store create --format-line"
provides:
  - "15 slicefs-cli test files on the new seed flow (group B)"
  - "S3 emulator test: seed and import into an S3 prefix with no store header are refused and write no object"
affects: [53-13 (the full slicefs-cli --no-run build)]

actuals:
  tokens: 17000
  tasks: 3
  commits: 5
plan_head_before: 373a4676aaa006377be8c7825e4ffca09ac0b02c
plan_head_after: f4f4eebf01e9841d850ee8a62a8b0cb3ef57cbc8

tech-stack:
  added: []
  patterns:
    - "a seed into a store with a test flag runs with an App built with known_flag(..); the action under test keeps the default App"
    - "a test whose subject is gc, rehash or scrub on the host branch deletes the seed tag after the clone, so the branch is the only ref (the ref set of the old seed)"

key-files:
  created: []
  modified:
    - crates/slicefs-cli/tests/boundary_salt_tests.rs
    - crates/slicefs-cli/tests/chunk_profile_tests.rs
    - crates/slicefs-cli/tests/store_header_tests.rs
    - crates/slicefs-cli/tests/rehash_tests.rs
    - crates/slicefs-cli/tests/scrub_report_tests.rs
    - crates/slicefs-cli/tests/s3_front_tests.rs
    - crates/slicefs-cli/tests/gc_cli_tests.rs
    - crates/slicefs-cli/tests/collector_tests.rs
    - crates/slicefs-cli/tests/gc_clock_tests.rs
    - crates/slicefs-cli/tests/collector_wiring_tests.rs
    - crates/slicefs-cli/tests/collector_service_tests.rs
    - crates/slicefs-cli/tests/count_free_tests.rs
    - crates/slicefs-cli/tests/pin_expiry_tests.rs
    - crates/slicefs-cli/tests/follow_tests.rs
    - crates/slicefs-cli/tests/ctl_spool_tests.rs

key-decisions:
  - "Tests about gc, rehash and scrub on the host branch delete the seed tag after the clone, so the seed commit is live only through the branch. Adding 1 to each count would hide what these tests check: that the parent is not live, that a round frees the old head, and that 1 of 1 roots is copied"
  - "Binary --format-line tests: store create takes the line; the seed of this build is then refused by the unknown flag; a knowing App then seeds the store, so the flag tests run on a store with data, as before"
  - "The parallel salt test races store_create::create directly (one Created, one Exists), not the whole helper"

duration: 75min
completed: 2026-12-15
---

# Phase 53 Plan 07: group B CLI tests on the new seed Summary

The store-setting, rehash, scrub, gc, collector and S3 tests now make their stores with `store create` (through `slicefs::test_flow::create_seed_clone*` or the binary). They assert the `store create` refusal text where the seed texts were. A new emulator test proves that `seed` and `import` into an S3 prefix with no header are refused and write no object.

## What was built

- **Task 1 (71c0e200): salt, profile, header line, rehash, scrub.**
  - `boundary_salt_tests.rs`: another salt on an existing store is refused with the exact `msg_settings_differ` text, and the header and the tag list do not change. `random` on a salted store is the same setting (`Exists`). A helper call with no setting on an existing store keeps the salt. The parallel test now races `store_create::create` with `random`: one `Created`, one `Exists`, one salt line and one flag line.
  - `chunk_profile_tests.rs`: `store_create_refuses_another_profile_and_changes_nothing` asserts the exact `msg_settings_differ` text. After the same-profile seed, the tags are `base` and `other` (before: 1 tag). `a_failed_seed_does_not_fix_the_profile` is rewritten as `a_failed_seed_keeps_the_store_as_it_was_made`. Its old premise is gone, because `store create` now fixes the profile before the seed runs. The new test checks that a failed seed (missing source, or a file) changes no file of the store and makes no tag. It then checks that a good seed uses the profile of the store.
  - `store_header_tests.rs`: `seeded_with(lines)` seeds with an `App` that knows `test-new-feature` and `test-ro-feature`. The `--format-line` tests use `store create --format-line` (binary) and `store_create::create` with `lines` (library). A bad line still makes nothing. The binary seed into a store with an unknown flag is refused by the flag name, and the store does not change. Then an `App` that knows the flag seeds the store, so `stats`, `scrub` and `gc` run on a store with data, as before (`cli_created`, fixed in f4f4eebf). The other-hash refusal uses the `store create` text. The crash-state test now expects `no store at P; run slicefs store create P` on the orphan-pack directory, then the helper makes the store. In `data_and_no_header_is_refused_at_every_open_point`, the seed now has the exact probe text (`... is not a store: it has a tag or a branch but no store header (the tag sys/format) ...`). The other commands keep `sys/format is missing`.
  - `rehash_tests.rs`: one local helper, `seed_branch`, runs `create_seed_clone_with` and then deletes the tag `base`.
  - `scrub_report_tests.rs`: `seeded_with_big` and `seeded_ro_with_big` delete the tag `base`. The ro variant seeds and deletes with a knowing `App`.
- **Task 2 (9a18761e): S3, gc, collector.**
  - `s3_front_tests.rs`: uses the helpers. The every-command CLI test runs `store create`, `seed --name base`, then `root clone ... --name <host branch>`, because `root commit` uses the host branch.
  - New test `seed_and_import_refuse_an_s3_prefix_with_no_store` (ignored, emulator lane). It checks exit 1, the exact stderr `slicefs {seed|import} error: no store at s3://B/P; run slicefs store create s3://B/P`, and an empty stdout. It also checks that the five value spaces and the pack list of the prefix are empty before and after the commands. A positive control follows: after `store create`, the list has an entry under `name/` (added in f4f4eebf).
  - `collector_wiring_tests.rs`: `seeded_on` deletes the seed tag.
  - `gc_cli_tests.rs`, `collector_tests.rs` and `gc_clock_tests.rs`: only the helper and the name change.
- **Task 3 (abc85c43): collector service, count free, pin expiry, follow, ctl spool.**
  - All five files use the helper with a name. None of them calls the binary `seed` or `import`.
  - `collector_service_tests.rs`: `seeded_on` deletes the seed tag.
  - `pin_expiry_tests.rs`: after a refused `pin rm`, the ref count is 2 (the seed tag and the host branch). It was 1.

- **Follow-up (f4f4eebf):** the seeded data for the two binary flag tests, and the positive control of the S3 object list (both from a review before the end of the plan).

## Verification

- `cargo test -p slicefs-cli --test boundary_salt_tests --test chunk_profile_tests --test store_header_tests --test scrub_report_tests`: 12, 10, 15 and 23 passed (combined run); `store_header_tests` again after f4f4eebf: 23 passed.
- `cargo test -p slicefs-cli --test rehash_tests`: 48 passed.
- `cargo test -p slicefs-cli --test gc_cli_tests --test collector_tests --test gc_clock_tests --test collector_wiring_tests`: 9 (1 ignored, the existing `gc_hold_child` helper), 11, 1 and 5 passed.
- `cargo test -p slicefs-cli --test collector_service_tests --test count_free_tests --test pin_expiry_tests --test follow_tests --test ctl_spool_tests`: 3, 1, 14, 17 and 11 passed.
- `cargo test -p slicefs-cli --features s3 --test s3_front_tests --no-run`: builds.
- `timeout 1800 scripts/storage-s3/emulator.sh test versitygw`: exit 0, run twice (the second time after f4f4eebf, with the positive control). The storage-s3 emulator tests passed (6), the storage-cli process test passed, and `s3_front_tests` passed 5 (the 1 GiB test is skipped by the script), with `seed_and_import_refuse_an_s3_prefix_with_no_store ... ok`. The container of the script has a name with its PID and is removed by it; no `slicefs-storage-s3-*` container is left. `slicefs-lab-versitygw` was not touched.
- `cargo clippy -p slicefs-cli --features s3` on the 15 test targets, with `-D warnings -D clippy::allow_attributes_without_reason`: exit 0 (warnings only in the vendored fuser).
- Acceptance greps: `--format-line` with `seed` in `store_header_tests.rs` = 0; `the store exists with other settings` in the salt and profile files = 3; `no store at` in `s3_front_tests.rs` = 1. There is no `run_seed`, `run_seed_with` or `run_seed_full` left in the 15 files.
- None of the 15 files has code that compiles only on Linux, so no `run.sh cli-test` run was needed.
- `cargo test -p slicefs-cli --no-run` was not run. As the plan says, 53-06 and 53-08 run at the same time, and plan 53-13 runs it.

## Deviations from Plan

1. **[Plan detail] The seed tag is deleted in the setups of gc, rehash, scrub and collector tests.** The plan asked for fixed counts. In `rehash_tests` (13 failures), `scrub_report_tests` (5), `collector_wiring_tests` (1) and `collector_service_tests` (2), the extra live tag `base` changes what these tests check. The seed commit becomes live, so its parent is not "not live", `root 1 of 1` becomes 2 roots, and a round no longer frees the old head (it frees one pack and writes one copy). The setup now deletes the tag after the clone, which gives the ref set of the old seed (only the host branch). No assertion was changed. Where only a count was involved (`pin_rm_takes_pins_only`), the count was fixed to 2.
2. **[Plan detail] The seed of a store with a test flag uses a knowing `App`.** `store create` writes the header first, and the seed then checks write access, so the seed of this build is refused by an unknown `ro_compat` or `incompat` flag. Library setups use `common::builder(..).known_flag(..)`, as in the note from 53-12. The binary tests cannot know the flag. They now assert the real new behavior: `store create --format-line` exits 0, the header has the line, and `seed --name` is refused by the flag with no change.
3. **[Rewrite] `a_failed_seed_does_not_fix_the_profile` became `a_failed_seed_keeps_the_store_as_it_was_made`** (see Task 1). Its old premise does not exist any more.
4. **[Rewrite] `two_parallel_salted_seeds_make_one_salt` became `two_parallel_salted_creates_make_one_salt`.** `store create` makes the store now, and two `random` creates give `Created` plus `Exists`, with no error. The unit test `store_create::tests::parallel_creates_make_one_header` covers the general race. This test keeps the salt-specific check: one salt line and one flag line.
5. **[Plan detail] The helper path.** The plan text says `slicefs_cli::test_flow`, which is the re-export of `slicefs::test_flow` through `pub use slicefs::*`. The tests use that path.
6. **[Process] Branch.** The commits are on `feature/53-07`, which the orchestrator gave. The protected-branch check passed. The executor's agent-branch allow-list does not match this name (the same as in 53-02 and 53-05). No ROADMAP, STATE or REQUIREMENTS update, as the launch message says.

For plans 53-09 and 53-10: `scripts/docker-linux-test/verify-phases.sh` lines 51 and 72 run `seed ... --format-line`. The binary can no longer give a seeded store with an unknown flag: `store create --format-line` makes the store, and the seed of this build is then refused by the flag.

No production code was changed. The tests found no bug in the code of plans 53-01..53-05.

## Known Stubs

None.

## Threat Flags

None. T-53-15: the S3 test lists every value space and the packs of the prefix after each refusal. T-53-16: each rewritten test is named above with its cover. No assertion was weakened: the refusal texts are compared in full, and the failed-seed check compares the whole store tree.

## Self-Check: PASSED

- FOUND: the 15 test files in `crates/slicefs-cli/tests/` (modified).
- FOUND: commits 71c0e200, 9a18761e, abc85c43, 847690b2 and f4f4eebf are ancestors of HEAD.
