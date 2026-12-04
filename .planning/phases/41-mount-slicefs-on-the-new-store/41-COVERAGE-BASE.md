# Phase 41: coverage baseline before the deletions

Date: 2026-12-04
Tree: develop at a015c6a plus the harness changes of plan 41-03 (`make-bucket`, scripts).
Run: `scripts/safety/coverage.sh` (Linux Docker, instrumented `cargo test --workspace`).
The JSON is at `$CARGO_TARGET_DIR/coverage/cov-tests.json` in the target volume
(`/target/cov/coverage/cov-tests.json` in the container).

## Baseline

```
COVERAGE tests workspace=95.41 cas-local=98.42 chunk-store=95.68 metadata=96.97 prolly=97.65 slicefs-cli=94.16 slicefs-traits=100.00 storage=98.21 storage-cli=74.05 storage-engine=94.83 storage-s3=92.11 fuse_callbacks=84.77
```

The floor is 95.00. The workspace is 0.41 points above it.

## Predicted workspace coverage after each planned deletion

Made with `python3 -I scripts/coverage-delta.py <cov-tests.json> <prefix>...`.
The numbers count only the removal of the files. They do not count the new code
that the same plan adds.

Plan 41-05 removes `crates/metadata/src/rehash/` and `crates/slicefs-cli/src/rehash.rs`:

```
DELTA workspace_now=95.41 workspace_after=95.46 removed_lines=1345
```

Plan 41-07 also removes `online_gc.rs`, `gc_pacing.rs` (slicefs-cli) and `mark.rs`, `phv.rs` (chunk-store), plus the files of 41-05:

```
DELTA workspace_now=95.41 workspace_after=95.44 removed_lines=2278
```

Plan 41-13 also removes the chunk-store files `index.rs`, `run.rs`, `locality.rs`, `bloom.rs`, `pack_io.rs`, `retry.rs`, `mem.rs` (and the test files `locality_tests.rs`, `race_tests.rs`, `lock_tail_tests.rs`, which the report does not list as separate files), plus the files of 41-05 and 41-07:

```
DELTA workspace_now=95.41 workspace_after=95.32 removed_lines=5839
```

## Reading

No predicted line is below 95.00, so no plan must add tests only to stay above the floor
after its deletion. The margin after plan 41-13 is 0.32 points. Each plan still has to
keep 95.00 with its own new code: new lines that the tests do not run lower the number
at once, and the new engine front (plans 41-NN that mount the new store) adds the most
new lines. Run `scripts/safety/coverage.sh` on each PR; do not rely on this table.

Two crates are far below the others: `storage-cli` (74.05) and `storage-s3` (92.11).
Their lines are small in number, but a plan that adds code there should add the test in the same PR.

## Flaky tests seen on the way

Two tests failed in coverage runs while other Docker jobs ran on the same host, and passed on the next run:
`commit_timer::tests::timer_commits_changes_and_waits_for_the_gate` (slicefs-cli) and
`lock_tail_tests::put_and_read_pass_a_held_keep_cap_wait` (chunk-store). Both depend on timing.
Both files are in the list of plan 41-13 or are old code that this phase does not change.
A failed `cargo test --workspace` stops the coverage run before the report, so run it again when it happens.
