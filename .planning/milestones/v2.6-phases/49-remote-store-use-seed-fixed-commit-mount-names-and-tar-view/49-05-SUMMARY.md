---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: 05
subsystem: metadata
tags: [names, dirent, raw-bytes, D-4, format-11]
status: complete
requires: []
provides:
  - "byte-name API of DictMetadataStore: create_directory_name, link_name, lookup_name, unlink_name, for_each_dir_entry_after_name"
  - "dirent::name_bytes_of, dirent::entry_key_bytes, dirent::utf8_name"
  - "check_name_bytes: the byte name rule (1..=255 bytes, no 0, no '/', not '.' or '..')"
affects: [49-08, 49-11, 49-15, 49-18]
tech-stack:
  added: []
  patterns: ["byte API is the core; &str API calls it with name.as_bytes()"]
key-files:
  created:
    - crates/metadata/tests/raw_names_tests.rs
  modified:
    - crates/metadata/src/store.rs
    - crates/metadata/src/dirent.rs
decisions:
  - "The name rule applies where a name is made (create_directory*, link*), in both APIs; lookup and unlink keep their results of before (lookup of '..' must work)"
  - "The link count stays the caller's: link_name does not change nlinks (same as link)"
  - "The rehash copy needs no change: it rebuilds dir_data from key bytes"
metrics:
  duration: "about 37 min (scratch folder 14:12 to 14:49 local)"
  completed: 2026-12-12
actuals:
  tokens: 7244    # chars/4 of git diff f86baf2a..HEAD
  tasks: 3
  commits: 5
plan_head_before: f86baf2ad6758dd3036fad97f03dd8518130f9bf
plan_head_after: d19c4c8df24a039161d8840ef2c999e69d10e41b
pr: 537
crash_run: https://github.com/o2alexanderfedin/slicefs/actions/runs/49036369785
---

# Phase 49 Plan 05: Raw byte names in the metadata store Summary

The metadata store keeps a directory entry name as raw bytes (D-4): a byte API on `DictMetadataStore` is the core, the `&str` API calls it, the name rule is a byte rule (1 to 255 bytes, no 0 byte, no `/`, not `.` or `..`), and a `&str` listing of a raw name gives `InvalidName`, not `Corrupted`.

PR: https://github.com/o2alexanderfedin/slicefs/pull/537 (head `d19c4c8d`, contains current develop `f86baf2a`).
Crash run (optional, not waited for): https://github.com/o2alexanderfedin/slicefs/actions/runs/49036369785 (rounds=50).

## Commits

| Commit | Message |
|---|---|
| be2acd3c | test(49-05): non-UTF-8 names round trip (RED) |
| 906f45db | feat(49-05): byte names in the metadata store (D-4) |
| e2b7fc4a | test(49-05): the byte name rule and the byte API edge cases (RED) |
| d3101f92 | feat(49-05): the byte name rule |
| d19c4c8d | test(49-05): rehash copies raw names |

## What was built

- `dirent.rs`: `entry_key_bytes(dir, &[u8])`, `name_bytes_of(k) -> &[u8]` (length check only), `utf8_name(&[u8]) -> Result<&str>` that maps a non-UTF-8 name to `MetaError::InvalidName("…: the name is not UTF-8: use the byte API")`. The string "name not UTF-8" / `Corrupted` for a dirent name is gone.
- `store.rs`: `check_name_bytes`; byte API `create_directory_name`, `link_name`, `lookup_name`, `unlink_name`, `for_each_dir_entry_after_name(ino, after: Option<&[u8]>, f: &mut NameVisit<'_>)`; `pub type NameVisit<'a> = dyn FnMut(&[u8], InodeId, u8) -> ControlFlow<()> + 'a` (clippy `type_complexity`). The trait methods `create_directory`, `create_directory_at`, `lookup`, `link`, `unlink` and the inherent `for_each_dir_entry_after` call the byte forms. `dir_is_empty` uses the byte listing (else a raw name would make it fail).
- The listing streams: a key range scan, one name held at a time; no list of the directory.

## Tests

- `cargo test -p metadata --test raw_names_tests`: 7 passed (`a_non_utf8_name_round_trips`, `a_str_listing_of_a_raw_name_is_invalid_name`, `the_byte_name_rule`, `a_listing_resumes_after_a_raw_name`, `unlink_and_hard_link_of_raw_names`, `a_large_raw_directory_streams`, `rehash_keeps_raw_names`).
- `cargo test -p metadata --test raw_names_tests --test dir_prolly_tests` (final code):
  - `test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.76s` (dir_prolly_tests)
  - `test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.80s` (raw_names_tests)
- `cargo test -p metadata --lib`: 176 passed (run after Task 1; the workspace run below covers the final code).
- `cargo test --workspace` (final code): exit 0; 169 test binaries, 2523 passed, 0 failed, 30 ignored.
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0.
- `RUST_STABLE=stable scripts/safety/clippy.sh`: exit 0 (`CLIPPY … result=ok`, `UNSAFE … result=ok`).

## TDD Gate Compliance

- Task 1: RED `be2acd3c` = test file + byte API stubs that delegate to the `&str` API (today's behavior: a non-UTF-8 name is refused). Both target tests failed on `InvalidName("not UTF-8")` from the byte API (the planned behavior gap), not on a build error. GREEN `906f45db`.
- Task 2: RED `e2b7fc4a`; only `the_byte_name_rule` failed (`dir bytes "a\0b": Ok(5)`: a 0 byte was accepted). The other three new tests passed at once (the Task 1 code already covered them). GREEN `d3101f92`.
- Task 3: no RED possible: `rehash_keeps_raw_names` passed at once, because the production rehash copy already copies dirent keys as bytes. Committed as `test(...)`, no `feat`.

## Deviations from Plan

1. **Task 3 needed no production change.** `rehash/mod.rs` copies the `dir_data` tree from its key bytes (`dir_ok` checks lengths only); its 4 name API calls are in its unit tests. `rehash/mod.rs` is unchanged; the commit is `test(49-05): rehash copies raw names`, not `feat`.
2. **Name rule scope.** T-49-09 says "every byte entry point". The rule is applied and tested where a name is made (`create_directory_name`, `link_name`, and the `&str` `create_directory`, `create_directory_at`, `link`). `lookup_name` and `unlink_name` keep the results of before (lookup: >255 → `NameTooLong`, empty → not found, `.`/`..` found; unlink: `.`/`..` → `InvalidName`, empty/too long → not found); a name with 0 or `/` cannot exist, so it is not found. Reason: `lookup(d, "..")` must work (`dir_prolly_tests` and FUSE need it).
3. **"nlinks 2".** `link_name`, like `link`, does not change the link count. The test raises `nlinks` itself (as the file system does). Plan 49-11 (seed) must raise `nlinks` for a hard link.
4. **Removed, not routed.** `dirent::name_of` is replaced by `utf8_name` (over name bytes; no dead code), and `check_name(&str)` is removed: both callers call `check_name_bytes`. The listing callback type is the alias `NameVisit` (same type as in the plan).
5. **100,000-entry test** is a structural check (count + only the previous name held, byte order), not a heap measure: a counting allocator needs a one-test binary with `static` state, which plan rule 3 forbids.
6. **Process.** The executor's `agent-*` branch allow-list was not applied: the plan and the owner rules mandate `feature/49-05-raw-names`. STATE.md, ROADMAP.md and REQUIREMENTS.md were not updated (owner rules). The crash run uses rounds=50 (owner exec rules), not 10 (plan).

## `&str` callers left for plans 49-11 and 49-15

Counts of `&str` name API calls (`for_each_dir_entry*`, `list_directory`, `lookup`, `link`, `unlink`, `create_directory*`):

| File | Calls | Plan |
|---|---|---|
| crates/slicefs/src/filesystem.rs | 16 | 49-15 |
| crates/slicefs/src/scrub.rs | 11 | 49-15 |
| crates/slicefs/src/stats.rs | 5 | 49-15 |
| crates/slicefs/src/seed.rs | 9 | 49-11 |
| crates/slicefs/src/mount.rs | 3 | not named in the plan (49-15 likely) |
| crates/slicefs/src/commit_timer.rs | 1 | not named in the plan (49-15 likely) |
| crates/metadata/src/closure.rs | 3 | test code only; no move needed |

## Known Stubs

None.

## Issues filed

None (no flake seen).

## Self-Check: PASSED

- FOUND: crates/metadata/tests/raw_names_tests.rs, crates/metadata/src/store.rs (`pub fn for_each_dir_entry_after_name`: 1, `fn check_name_bytes`: 1), crates/metadata/src/dirent.rs (`fn name_bytes_of`; `name not UTF-8`: 0).
- FOUND commits: be2acd3c, 906f45db, e2b7fc4a, d3101f92, d19c4c8d (on PR head d19c4c8d).
