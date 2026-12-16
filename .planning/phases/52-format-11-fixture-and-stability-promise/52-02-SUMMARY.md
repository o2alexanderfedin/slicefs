---
phase: 52-format-11-fixture-and-stability-promise
plan: 02
subsystem: testing
status: complete
tags: [store-format, fixture, v2.6.0, compat, test-hook]
requires:
  - 52-01 (fixture, MANIFEST, SHA256SUMS, listing helper)
provides:
  - check_fixture in crates/slicefs/tests/store_v11_fixture.rs (header, refs, every ref, unchanged copy)
  - ReadBytesHook and SliceFsFilesystem::test_set_read_bytes_hook (doc-hidden test hook on the read reply bytes)
  - tests the_fixture_reads_back_on_every_ref, a_broken_read_path_fails_the_check, a_changed_manifest_fails_the_check
affects: [52-03, 52-04]
tech-stack:
  added: []
  patterns: [one check function run with and without a broken read hook, hook set on the view file system of a read-only branch mount]
key-files:
  created: []
  modified:
    - crates/slicefs/tests/store_v11_fixture.rs
    - crates/slicefs/src/filesystem.rs
decisions:
  - "The fixture check asserts a successful read open only (Want::Read), not read-write access: the promise covers read"
  - "test_set_read_bytes_hook also sets the hook on the file system of the current view, because the reads of a read-only branch mount run there"
metrics:
  duration: 7m
  completed: 2026-12-16
actuals:
  tokens: 4900
  tasks: 2
  commits: 3
plan_head_before: 6692df53bb20dfe69b093e156e1a6e8f94426822
plan_head_after: 9be0bdd2e2e4c79b58afc999c79a48175ccf7b1a
---

# Phase 52 Plan 02: Full format-11 fixture check and a broken read path Summary

One function, `check_fixture`, reads the whole v2.6.0 fixture on a temp copy (header, refs, the tree of every ref, then the unchanged store files), and a test-only hook on the read reply bytes proves that a broken read path makes the same function fail with ref, path and `sha256`.

## What was built

- **`check_fixture(manifest, store, local, on_start)`** in `crates/slicefs/tests/store_v11_fixture.rs`. It returns the first difference as `Err`:
  1. Header: `header::read_parsed` gives format 11 and hash `blake3-256` (default when there is no hash line); `header::check(.., Want::Read)` is `Ok`. Access is not asserted.
  2. Refs: `slicefs::open::ref_map(..).list_all()` as `name -> (kind, commit_key().to_hex())` equals the MANIFEST ref lines. A damaged ref, a pin or temp ref, or a duplicate name is an error.
  3. Every ref in MANIFEST order: a tag through `mount::start` with `root`; the branch with `read_only: true, branch, follow_interval_secs: Some(0)`. `on_start` runs right after the start. The mount stops (tag: `shutdown` + `stop`; branch: `stop`) before the listing result is used. The listing is compared with the block by raw path bytes.
  4. The copy: the files under `pack snap name branch gc moved` equal the SHA256SUMS lines outside `lease/`. No file was changed, made or removed by the reads.
- **`ReadBytesHook`**, field `read_bytes_hook`, and `#[doc(hidden)] pub fn test_set_read_bytes_hook` in `crates/slicefs/src/filesystem.rs`. `read_root` now calls `read_root_cached` (the old body) and then runs the hook on the `Ok` bytes, with the hook lock released. So the hook runs on all three reader paths. `read_hook` and its call site did not change.

## TDD record

- **RED** (`53e0a643`): `cargo test -p slicefs --test store_v11_fixture` failed to build, as the plan says:
  ```
  error[E0432]: unresolved import `slicefs::filesystem::ReadBytesHook`
  error[E0599]: no method named `test_set_read_bytes_hook` found for reference `&SliceFsFilesystem` in the current scope   (x2)
  error: could not compile `slicefs` (test "store_v11_fixture") due to 3 previous errors
  ```
  Semantic assessment: the two new tests use only the API that the plan adds. The build failure is the expected RED, because the API does not exist yet. `gsd tdd-red-evidence` was not run: it has no cargo adapter, and it treats a build failure as INVALID_RED (see Deviations).
- **GREEN** (`9be0bdd2`): 4 passed.
- **REFACTOR:** none needed.

## Test results (macOS host)

| Test | Result |
|------|--------|
| `sha256sums_match_the_fixture` | ok |
| `the_fixture_reads_back_on_every_ref` | ok |
| `a_broken_read_path_fails_the_check` | ok |
| `a_changed_manifest_fails_the_check` | ok |

- With the broken hook (flip the first byte of each non-empty reply), `Err` was:
  `ref fixture: data/random-copy.bin: sha256 is 7356b2221907562b7748208a354c662c103f66c571f83effa1d25da019718395, MANIFEST has 22e72039d3dc9d6a5d8412071e646110be1a5c8dad18cd1f70d0701cc2eabb72`
- Identity hook call counts per mount, in MANIFEST order (`fixture`, `v1`, `fixture-clone`): `[14, 16, 14]`. All are above 0, so the hook is on the checked path for the read-only branch (through the view file system) and for both tags.
- Changed MANIFEST cases:
  - `ref fixture: data/random-copy.bin: sha256 is 22e7…bb72, MANIFEST has 0000…0000`
  - `ref fixture: data/random-copy.bin: in the tree, not in MANIFEST`
  - `ref v1: is tag 1e35…0f98, MANIFEST has tag 1e35…0f90`
- `cargo test -p slicefs-cli --test multi_handle_posix`: 13 passed, including `two_readers_of_one_file_do_not_share_a_reader_wait`.
- `cargo clippy -p slicefs --all-targets -- -D warnings -D clippy::allow_attributes_without_reason`: exit 0, no error lines. The only warnings are the 5 existing ones of vendored `fuser`.
- `bash scripts/time-inventory.sh --gate`: exit 0. The tests make no timed wait; the `App` runs on `ManualClock`.
- Fixture unchanged: `git status --porcelain crates/slicefs/tests/fixtures` and `git diff --stat 6692df53..HEAD -- crates/slicefs/tests/fixtures` print nothing.
- Linux was not run locally. CI runs the tests in `cargo test --workspace` on Linux through `scripts/docker-linux-test/run.sh all` (`.github/workflows/ci.yml:91`, `run.sh:46`) and on macOS (`ci.yml:159-160`).

## Commits

| Hash | Message |
|------|---------|
| `b881dd02` | test(52-02): the full format-11 fixture check on every ref |
| `53e0a643` | test(52-02): add failing test for a broken read path |
| `9be0bdd2` | feat(52-02): test hook on the read reply bytes; a broken read fails the fixture check |

## Deviations from Plan

**1. RED is a build failure, by the plan, over `tdd.md`**
- The plan says the RED run "must fail to build". The GSD `tdd.md` reference calls a build failure INVALID_RED, and its classifier has no cargo report adapter. The plan was followed. RED evidence is the compiler output above, not `RED_EVIDENCE_OK`.

**2. ROADMAP.md not updated by this plan**
- Plans 52-03 and 52-04 run at the same time in other worktrees and change the next lines of the same plan list. A tick here would make a merge conflict on adjacent lines. The orchestrator ticks `52-02-PLAN.md` in `.planning/ROADMAP.md` with STATE.md and REQUIREMENTS.md.

### Notes

- `the_fixture_reads_back_on_every_ref` keeps the `made-by v2.6.0` assertion of the old tracer test. It is the only reader of `Manifest.made_by`, and without it clippy flags dead code.
- The check has messages that the plan did not list: `header: format is .., MANIFEST has ..`, `header: hash is ..`, `header: the read open fails: ..`, `ref <name>: is <kind> <commit>, MANIFEST has <kind> <commit>`, `ref <name>: in MANIFEST, not in the store` / `in the store, not in MANIFEST`, `ref <name>: damaged: ..`, `ref <name>: the shutdown of the mount failed`.
- Each `check_fixture` run in the tests uses a new temp copy and a new local dir (`run_check`).
- The reads of this build left no new or changed file in `pack snap name branch gc moved` of the copy.

## Known Stubs

None.

## Threat Flags

None. `test_set_read_bytes_hook` is T-52-04 (accepted in the plan); T-52-05 is mitigated by the identity-count, broken-hook and changed-MANIFEST assertions.

## Self-Check: PASSED

The 3 commits are ancestors of HEAD; both changed files exist; the acceptance greps give check_fixture 1, the_tag_v1_reads_back 0, is_read_write 0, the 2 new tests 1 each, test_set_read_bytes_hook 1, test_set_read_hook 1.
