---
phase: 43-cleanup-docs-and-close-out
plan: 05
subsystem: store-wiring
status: complete
tags: [qual-04, directory-backend, inventory, ci, gate]
requires: [43-03, 43-04]
provides:
  - "The directory-only steps of header, require_store, seed and rehash are free functions of slicefs::backend::dir, or are deleted"
  - "header::has_data and seed::has_branch use the engine for every backend; a directory with no name/ and no branch/ is not opened"
  - "scripts/storage-inventory.sh --gate exits 0 (store-path=0, unclassified=0), and the CI Linux job runs it"
affects: [43-06, 43-07, 43-08, 43-09]
tech-stack:
  added: []
  patterns: ["a directory-only step of a store is a free function of slicefs::backend::dir (no trait method, no open variant)"]
key-files:
  created:
    - .planning/phases/43-cleanup-docs-and-close-out/43-05-SUMMARY.md
    - .planning/phases/43-cleanup-docs-and-close-out/deferred-items.md
  modified:
    - crates/slicefs/src/backend/dir.rs
    - crates/slicefs/src/header.rs
    - crates/slicefs/src/content.rs
    - crates/slicefs/src/seed.rs
    - crates/slicefs/src/rehash.rs
    - crates/slicefs-cli/tests/store_header_tests.rs
    - crates/slicefs-cli/tests/engine_layout_tests.rs
    - crates/slicefs-cli/tests/rehash_tests.rs
    - scripts/storage-inventory.sh
    - .github/workflows/ci.yml
decisions:
  - "The open of a store with a branch and no name/ (for the data check) makes the empty name/ again; only a directory with neither name/ nor branch/ is not opened"
  - "The deleted create and sync of the rehash target are not moved: make_dir of the engine open makes and syncs the directory"
requirements: [QUAL-04, QUAL-01, QUAL-03]
metrics:
  duration: "about 3 h (most of it the gates)"
  completed: 2026-12-08
actuals:
  tokens: 10400
  tasks: 3
  commits: 7
plan_head_before: 5f3670a50b485e656790293cd6a6196e32400486
plan_head_after: 03791bf0dd524e08787c4dc27b556cb01cf159ca
---

# Phase 43 Plan 05: The store-directory steps of header, seed and rehash in the directory backend; the QUAL-04 gate in CI Summary

The last store-path `std::fs` calls are gone from the command code. Each directory-only step of `header.rs`, `content.rs`, `seed.rs` and `rehash.rs` is now a free function of `slicefs::backend::dir`, or it is deleted because the engine open does it. `header::has_data` and the branch check of seed use the engine for every backend. `scripts/storage-inventory.sh --gate` exits 0, and the CI Linux job runs it on each PR.

The `commits` count and `plan_head_after` are measured at the last code commit (`03791bf0`). The count has the first SUMMARY commit (`693bc045`), but not the update of this SUMMARY.

## Moved and deleted steps

| Step (before) | Now |
|---|---|
| `header::refuse_format_file`: open and read `<store>/FORMAT` | `backend::dir::old_format_line` (bytes of the first line, at most 256 bytes read). The refusal messages stay in `header.rs`. |
| `header::has_engine_dirs`: `<store>/name` is a directory | `backend::dir::has_names` |
| `header::has_data`: one entry of `segments/`, `name/` and `branch/` | The engine (`list_tags`, `list_branches`, one entry each) for every backend. A directory with no `name/` and no `branch/` (`backend::dir::has_name_or_branch`) returns `false` and is not opened. The probe of `segments/` is deleted. |
| `header::only_engine_leftovers`: the entry check of the store directory | `backend::dir::only_store_dirs` with `backend::dir::STORE_DIRS` (the eight names) |
| `header::install_new`: `create_dir_all(store)` | Deleted (proof below) |
| `content::require_store`: `pack/`, `name/`, `branch/` or the old `FORMAT` file | `backend::dir::looks_like_store` |
| `seed::run_seed_full`: `create_dir_all(store_path)` | Deleted (proof below). A seed with a bad source now makes no store directory. |
| `seed::has_branch`: one entry of `<store>/branch` | The engine (`list_branches`, one entry) for every backend. It runs only after `header::read` found a header, so the store is there. |
| `rehash::classify_dst`: `read_dir(dst)` | `backend::dir::missing_or_empty` |
| `rehash::rehash_report_with`: `canonicalize` of `dst` and `src` | `backend::dir::same_place` when both paths are directories. `d == src` (the text compare) stays for every path, so a URL is compared by its text. |
| `rehash::rehash_report_with`: `create_dir_all(dst)` before `header::create_copy` | Deleted (proof below) |
| `rehash::rehash_report_with`: `File::open(dst)?.sync_all()` after it | Deleted (proof below) |

The functions are in `crates/slicefs/src/backend/dir.rs` (lines 21-84). Each one has a doc line that names the command step that uses it. No trait method was added to a backend trait, `OpenMode` has the same fields, and no command names `DirBackend` (`cat header.rs content.rs seed.rs rehash.rs | grep -c DirBackend` prints 0).

### Proof of the deletes

- A bare open of a directory store goes `header::open_bare` -> `store_spec::open_store` -> `App::open_store` (`crates/slicefs/src/opener.rs:50`) -> `DirBackend::connect` (`crates/slicefs/src/backend.rs:65`) -> `chunk_store::engine::dir_store` (`crates/chunk-store/src/engine.rs:209`) -> `SharedDir::shared` and `SharedDir::with_sync` (`crates/storage/src/shared_dir.rs:99-102`). `with_sync` calls `make_dir` for `pack`, `name`, `lease`, `gc`, `branch`, `moved` and `temp`.
- `make_dir` (`crates/storage/src/local.rs:45-58`) makes each missing directory above the path first, and after each `create_dir` it syncs the parent (`File::open(above)?.sync_all()`, line 58). Thus the open makes the store directory, the directories above it and the seven engine directories, and each new name is durable.
- The home key of the store is computed before `connect` (`App::journal_dir`). `location::place_of` (`crates/slicefs/src/location.rs:124`) resolves the longest part of the path that exists and adds the rest. So the key of a missing directory is the same as the key after the open makes it.
- The header is a tag. The publish of a tag renames the value file into `name/` and then syncs `name/` (`crates/storage/src/shared_dir.rs:270-271`). The pack of the header is synced before the publish.
- The old `File::open(dst)?.sync_all()` synced the entries of `dst` (its engine directories). `make_dir` already syncs `dst` after each of the seven `create_dir` calls in it. The old `create_dir_all(dst)` did not sync the entry of `dst` in its parent; `make_dir` does. For a `Dst::Unfinished` target, the directory and the header are there from the earlier run.
- Tests: `header::tests::a_create_makes_the_store_directory_and_its_parents`, `seed::tests::test_seed_makes_a_store_whose_parent_is_missing`, `rehash_tests::a_copy_into_a_path_with_a_missing_parent_is_made` (a path `a/b/copy`, then `is_done` and an open of the copy). The crash run (both modes, 50 rounds) on the head SHA is the owner's step.

### Behavior changes

- **A file in `name/` or `branch/` that is no engine record is no data now.** The engine does not list it, so it is no tag and no branch. Before this plan, the `read_dir` of `name/` and `branch/` counted any file, so such a directory was refused for every `Want`. Now a read or a mount check gives no header, and a write (seed, a writable mount) makes the header. An S3 prefix with a foreign object had this behavior already. This is a change of what a command accepts. The plan wants the engine path for every backend, so the change is kept and pinned in `header::tests::data_and_no_header_is_refused`. For the owner: if such a directory must stay refused, `has_data` needs a directory check of its own in `backend::dir` again.
- A directory whose only data is an old `segments/` directory is no longer "data" (the plan allows this; no store backward compatibility).
- For a directory store, `has_data` now asks the engine. The engine list skips a deleted name (a tombstone); the old `read_dir` counted any file. A deleted tag or branch alone is now no data.
- A check of a store that has `branch/` but no `name/` opens the store, and the open makes the empty `name/` again. `store_header_tests::data_and_no_header_is_refused_at_every_open_point` now allows only this new empty directory. A directory with neither `name/` nor `branch/` is not opened (`header::tests::has_data_makes_nothing_in_a_directory_that_is_not_a_store` compares the entries before and after).
- A seed with a bad source makes no store directory (before, it made an empty one).

## Changed tests

- `header::tests::data_and_no_header_is_refused`: the data is a real engine tag or branch (`put_data`), not a file in `segments/`, `name/` or `branch/`. A file in `name/` or `branch/` that is no engine record is pinned as no data (see "Behavior changes").
- `content::tests::a_new_store_gets_the_header_and_data_with_no_header_is_refused`: the data is an engine branch, not a `segments/` file.
- `store_header_tests::a_hash_line_that_does_not_match_the_id_is_refused_at_every_open` and `engine_layout_tests::old_store`: the `segments/` filler is dropped.
- `store_header_tests::data_and_no_header_is_refused_at_every_open_point`: see "Behavior changes".
- New: 5 tests in `backend::dir`, 3 in `header`, 3 in `seed`, 1 in `rehash_tests`; `rehash_tests::refuse_a_new_store_that_is_the_source` also tries a symlink and a `..` path.

`scripts/fault-ledger.tsv` names none of the changed tests.

## Storage inventory

```
total	prod=282	test=1229	bench=31	local-backend=116	host-local=103	not-storage=63	store-path=0	unclassified=0	switches=17	sites=163
```

The rule of the directory backend (`crates/slicefs/src/backend[.]rs|crates/slicefs/src/backend/dir[.]rs`) has 12 hits now. The nine store-path rules have 0 hits each and stay as guards. No rule was changed or widened.

| Mode | Exit code |
|---|---|
| `--gate` (macOS, BSD awk) | 0 |
| `--self-test` (macOS) | 0 |
| `--gate` and `--self-test` (image `slicefs-fusetest`, mawk 1.3.4) | 0, 0 |

## Script and CI

- `.github/workflows/ci.yml`: the step "Storage inventory (QUAL-04)" runs `--self-test` and then `--gate`. The comment about a later change is gone. `grep -c 'storage-inventory.sh --gate' .github/workflows/ci.yml` prints 1.
- `scripts/storage-inventory.sh`: the header names gawk next to BSD awk and mawk (the GitHub runner has gawk, where `RT` is a built-in name). A failed case of `--self-test` prints the stderr of its default run and of its `--gate` run. The text of the class store-path says that no hit is left and that its rules stay as guards.
- Red run of the self-test on a mutated copy (the exit 1 for an unclassified hit changed to 0): two cases fail, each prints `stderr: storage-inventory: 1 prod hit(s) unclassified` and the same line for `--gate`, and the self-test exits 1.

## Acceptance checks

| Check | Result |
|---|---|
| `awk '/^#\[cfg\(test\)\]/{exit} {print}' header.rs \| grep -c '"segments"'` | 0 |
| `grep -c 'create_dir_all(store)' header.rs` | 0 |
| `grep -c 'store.join(d).is_dir()' content.rs` | 0 |
| `cat header.rs content.rs \| grep -cE 'dir::[a-z_]+\('` | 5 |
| `cat header.rs content.rs \| grep -c DirBackend` | 0 |
| `grep -c 'create_dir_all(store_path)' seed.rs` | 0 |
| `grep -c 'read_dir(store.join("branch"))' seed.rs` | 0 |
| `grep -c 'create_dir_all(dst)' rehash.rs` | 0 |
| `grep -c 'std::fs::read_dir(dst)' rehash.rs` | 0 |
| `awk '/^#\[cfg\(test\)\]/{exit} {print}' rehash.rs \| grep -c canonicalize` | 0 |
| `bash scripts/storage-inventory.sh --gate` | exit 0 |
| prod hits with class store-path or unclassified | 0 |
| `grep -c 'storage-inventory.sh --gate' .github/workflows/ci.yml` | 1 |

## Gates

| Gate | Command | Result |
|---|---|---|
| Host tests | `cargo test --workspace --no-fail-fast` | exit 0; 145 `test result: ok` lines, 0 failed |
| Clippy | `cargo +1.100.0 clippy --workspace --all-targets -- -D warnings` | exit 0 |
| Clippy, s3 | `cargo +1.100.0 clippy -p slicefs --all-targets --features s3 -- -D warnings`, same for `-p slicefs-cli` | exit 0, exit 0 |
| Safety clippy | `scripts/safety/clippy.sh` | exit 0; `CLIPPY ... result=ok`, `UNSAFE files=34 tokens=135 result=ok` |
| s3 tests | `cargo test -p slicefs-cli --features s3 --test store_spec_tests --test s3_front_tests` | exit 0 (5 passed; the 5 server tests are ignored without a server) |
| s3 lib tests | `cargo test -p slicefs --lib --features s3 -- store_spec header:: content:: backend::` | exit 0; 89 passed |
| S3 server tests | `scripts/storage-s3/emulator.sh test versitygw` (own container, removed at the end) | exit 0; `S3 versitygw: PASS`; `s3_front_tests` 5 passed |
| Daemon has no S3 crate | `scripts/storage-s3/check-daemon.sh` | exit 0 |
| Coverage | `scripts/safety/coverage.sh` | second run: exit 0; `COVERAGE floor=95.00 result=ok` (the first run stopped at the profile merge, see Deviations) |
| Docker Linux tests and FUSE smoke | `scripts/docker-linux-test/run.sh all` | exit 0; 146 `test result: ok` lines, 0 failed; smoke steps ok |
| Crash run | `crash.yml`, both, 50 rounds, on the head SHA | owner, pending |
| PR CI | `gh pr checks <N>` | see the PR |

Coverage lines (second run, at `fa4e1d05`):

```
COVERAGE tests workspace=95.35 chunk-store=96.16 metadata=96.08 object-core=95.97 prolly=97.69 slicefs=94.28 slicefs-cli=92.66 slicefs-traits=100.00 storage=98.19 storage-cli=89.73 storage-engine=96.01 storage-s3=94.33 fuse_callbacks=84.79
COVERAGE floor=95.00 result=ok
COVERAGE merged workspace=95.36 fuse_callbacks=84.90
```

The base had 95.31 (43-04). `slicefs` went from 94.18 to 94.28.

`actuals.tokens` is the byte count of the diff of `crates` and `scripts` against `origin/develop` (41450) divided by 4.

## Deviations from Plan

1. **Branch name.** The branch is `refactor/43-05-dir-backend`, the name of the user. The plan said `refactor/43-05-store-dir-steps`. It is not in the `agent-*` namespace of the executor defaults.
2. **All seven functions of `backend::dir` came in Task 1.** The plan put `missing_or_empty` and `same_place` in Task 2. Their tests were in the RED commit of Task 1, and their code in its GREEN commit; Task 2 only calls them.
3. **[Rule 1 - Bug] A test outside the plan list changed its tree compare.** `store_header_tests::data_and_no_header_is_refused_at_every_open_point` removes `name/` from a seeded store. The data check now opens the store (it has `branch/`), and the open makes the empty `name/` again. The plan allows the open of a directory that has `name/` or `branch/`. The test now allows only the empty `name/` and still checks that no header is written.
4. **Extra gate.** The S3 server tests ran on VersityGW (`emulator.sh test versitygw`), because `has_data` of an S3 store now goes through the shared code path. The plan asked only for the s3 tests without a server.
5. **No crash dispatch and no merge (user rules).** The user dispatches `crash.yml` (both, 50 rounds) on the head SHA and merges. The crash run and the merge are "owner, pending".
6. **Clippy toolchain.** The user asked for `cargo +1.100.0 clippy`. The plan asked for `scripts/safety/clippy.sh`. Both ran.
7. **Small 43-03 follow-ups (user request).** The gawk name in the script header and the stderr of a failed self-test case.
8. **The first coverage run stopped at the profile merge.** `llvm-profdata merge` found one short profile file (75064 bytes; the 904 other files of that binary have 94504 bytes): "file header is corrupt". All tests of that run passed. The probable cause is the test `a_directory` of `crates/storage-cli/tests/processes.rs`: it kills its child processes after a random time, and a kill during the profile write at exit leaves a short file. No 43-05 code is in that path. The second run passed. The item is in `deferred-items.md` of this phase, with two possible cures.

## Known Stubs

None.

## Commits

- `9fdcfc6c` test(43-05): add failing tests for the store-directory steps of the directory backend (RED: the lib tests did not compile)
- `16a24b80` refactor(43-05): the store-directory probes of header and require_store in the directory backend (GREEN)
- `9b471c00` test(43-05): add tests for seed and rehash into new store paths (RED: `test_seed_with_a_bad_source_makes_no_store_directory` failed)
- `1d647c07` refactor(43-05): seed and rehash do no store-directory std::fs call of their own (GREEN)
- `fa4e1d05` ci(43-05): run the storage inventory gate in CI; the self-test prints the stderr of a failed case
- `693bc045` docs(43-05): add the SUMMARY of plan 43-05 and a deferred coverage item
- `03791bf0` test(43-05): pin has_data for a file in name/ or branch/ that is no engine record

The last test commit changed only a test of `header.rs`. After it, `cargo test -p slicefs --lib -- header::` (44 passed), the workspace clippy and the s3 clippy of `slicefs` ran again (exit 0). The other gates ran at `fa4e1d05`.

## Self-Check: PASSED

- `crates/slicefs/src/backend/dir.rs`, `scripts/storage-inventory.sh`, `.github/workflows/ci.yml` and `deferred-items.md`: found (`test -f`).
- The seven commits above: found (`git merge-base --is-ancestor <hash> HEAD`).
