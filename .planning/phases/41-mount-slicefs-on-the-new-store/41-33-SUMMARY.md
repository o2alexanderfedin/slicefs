---
phase: 41-mount-slicefs-on-the-new-store
plan: 33
subsystem: slicefs-cli, metadata
tags: [rehash, hash, chunk-profile, copy, crash-safety]
requires: ["41-07"]
provides:
  - "metadata::rehash::rehash_roots(src, dst, roots, opts): reads SRC, writes every value to DST under DST's hasher and profile"
  - "slicefs rehash --to HASH [--chunk-profile MIN/AVG/MAX] [--dry-run] SRC [DST]: a copy of the store; SRC is never written"
  - "FORMAT line `rehash-of <node>` and the marker file REHASH-DONE; every open of a copy that is not done is refused"
affects: [41-16, 41-28, 41-32]
tech-stack:
  added: []
  patterns: ["copy, not in-place: a store has one hash and one profile", "marker file written last makes a multi-step copy atomic for readers"]
key-files:
  created: []
  modified:
    - crates/metadata/src/rehash/mod.rs
    - crates/slicefs-cli/src/rehash.rs
    - crates/slicefs-cli/src/header.rs
    - crates/slicefs-cli/src/content.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/main.rs
    - crates/slicefs-cli/tests/rehash_tests.rs
    - crates/slicefs-cli/tests/hash_change_tests.rs
    - crates/slicefs-cli/tests/boundary_salt_tests.rs
    - crates/slicefs-cli/tests/cli_error_tests.rs
    - crates/slicefs-cli/tests/store_header_tests.rs
    - docs/design/chunk-store.md
    - docs/design/store-format.md
    - README.md
    - .planning/phases/41-mount-slicefs-on-the-new-store/41-DELETED-TESTS.md
decisions:
  - "DST keeps the node ID and the boundary salt of SRC: the commit objects carry the node ID (the mount head check compares it), and the salt is the key of the trees; the `rehash-of` line therefore holds the same ID as the `node` line"
  - "Every live commit gets a new commit object in DST, and the switch segment is always written (the in-place shortcut 'only when a root changed' would leave DST without a head)"
  - "A rerun on a copy that is done does nothing and says so: the copy may have been mounted and written since, and a new switch would drop those writes"
  - "SRC is opened read-only with the shared store lock (a read-only mount does not stop a copy); a mount that writes SRC, a mount.lock file and write-log records all give one refusal text"
  - "SRC with an unknown ro_compat or incompat flag is refused as before: the copy would lose the flag"
  - "The segments/ directory of DST is made in step 2, so scrub, mount and every other command find a store and meet the not-done refusal, not a 'store not found' text"
  - "Stats.values_kept and the 'Kept as is' report line are gone: a copy keeps nothing in place"
metrics:
  duration: one session
  completed: 2026-12-04
  tasks: 3
status: complete
plan_head_before: 0890674
plan_head_after: 83d62b4
actuals:
  tokens: 32000
  tasks: 3
  commits: 2
---

# Phase 41 Plan 33: slicefs rehash writes a copy Summary

`slicefs rehash` now writes a new store with another hash and/or chunk profile, and it never writes the source; a crash is finished by running the same command again, and a copy that is not done is refused at every open.

## What was built

- **Engine** (`crates/metadata/src/rehash/mod.rs`): `rehash_roots(src, dst, ...)`. Reads (`FileReader`, `prolly::Ctx`, the dry-run counts) go to SRC; writes (`FileWriter`, `prolly::Builder`) go to DST. The in-place rule "a value with the target tag is kept" is gone, so a profile-only copy writes every value. The key map is still on disk, one read window per value.
- **Command** (`crates/slicefs-cli/src/rehash.rs`): checks, DST header (`rehash-of`), copy, commit objects (parents first, all commits), sync, switch segment, `REHASH-DONE`. Stop hooks: `Checked`, `Created`, `Copied`, `Synced`, `Switched`, `Done`.
- **Header** (`header.rs`): `Line::RehashOf`, `REHASH_DONE_FILE`, `marker_copy`, `create_copy`, `write_done`, `check_copy_target`; `decide` refuses a store with `rehash-of` and no `REHASH-DONE` for every `Want`.
- **CLI** (`cli.rs`, `main.rs`): `--to` and `--chunk-profile` are optional (they default to SRC's values; none that differs gives "nothing to do"), SRC and an optional DST. `--chunk-profile` uses the existing `parse_chunk_profile` (whole KiB, for example `64/256/1024`).
- **Docs**: the Rehash section of `chunk-store.md`, the lock and header text of `store-format.md`, the README line.

## Tests

- `metadata` unit tests on two `MemIo` stores: `a_crash_during_the_copy_is_finished_by_a_rerun` (stop after N values, with and without a sync, then a power loss on DST, then a rerun gives the roots of a clean copy), `a_read_error_in_the_source_stops_the_copy`, `a_write_error_in_the_copy_fails_and_a_rerun_finishes` (ENOSPC), `a_copy_with_another_profile_rechunks`, and the ported value, tree and refcount tests. 23 pass.
- `rehash_tests.rs` (37 tests): the tracer `a_blake3_store_copies_to_sha256` (files, head, refs, SHA-256 tags, SRC byte hash unchanged), crash after each step with the not-done refusal at every kind of open, `a_read_error_in_the_source_fails_and_leaves_dst_not_done`, `a_copy_with_another_profile_rechunks`, dry run, refusals (DST not a copy of SRC, other options, DST is SRC, no DST, same hash and profile, locks, `mount.lock`, write log), a done copy is left alone, chain and clone parents, mount of every ref of a copy.
- `hash_change_tests.rs`: a copy to the test keyed hash and back. `header.rs`: two unit tests for the `rehash-of` line.
- 41-DELETED-TESTS.md: the 111 rows of plan 41-05 are removed (the revert restored those tests); 17 rows of plan 41-33 for the in-place tests that were renamed or have no meaning for a copy.

## Gates

- `cargo test --workspace` and the FUSE smoke: `scripts/docker-linux-test/run.sh all` exit 0 (Docker, last line `ctl-clean: ok`).
- `scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=1.100.0 result=ok`, `UNSAFE ... result=ok`.
- `scripts/storage-s3/check-daemon.sh`: ok.
- `scripts/safety/coverage.sh`: `COVERAGE floor=95.00 result=ok` (`COVERAGE tests workspace=95.27 ... metadata=96.84 ... slicefs-cli=94.14`).

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] Callers outside `files_modified` of the changed signatures**
- **Found during:** Task 1
- **Issue:** `run_rehash` and `RehashArgs::new` changed form; `main.rs`, the `cli.rs` unit tests, `boundary_salt_tests.rs`, `store_header_tests.rs` and `cli_error_tests.rs` called the old form.
- **Fix:** each call moved to the copy form (a DST path; `--to` optional).
- **Files modified:** `main.rs`, `cli.rs`, `boundary_salt_tests.rs`, `store_header_tests.rs`, `cli_error_tests.rs`.

**2. [Rule 2 - Missing critical] The `segments/` directory of an unfinished copy**
- **Found during:** Task 1 (crash tests)
- **Issue:** with no `segments/` directory, `scrub` and `mount` answered "store not found" for a copy that is not done, so not every open met the not-done refusal (T-41-58).
- **Fix:** step 2 makes `segments/` (and syncs the directory) right after the header.
- **Files modified:** `crates/slicefs-cli/src/rehash.rs`.

**3. [Rule 2 - Missing critical] SRC with an unknown ro_compat flag**
- **Issue:** a read-only decision on SRC would copy it without the flag and its lines.
- **Fix:** SRC is checked with `Want::Write` rules, as the in-place command did.

### Plan text that I read as shorthand

- `--chunk-profile 64K/256K/1M` in the plan is `64/256/1024` (whole KiB, no unit), as `parse_chunk_profile` takes it. The max chunk is 1 MiB until plan 41-32; plan 41-28 adds the 16 MiB case.
- The plan test "a 40 MiB file" is an 8 MiB file in the test (the check is that chunks pass the 32 KiB maximum of the default profile).

## Deferred Issues

- `scripts/power-loss/` and `scripts/gc-memory/` call the old in-place form (`rehash --to X <store>`). Neither runs in `run.sh all` or in CI. The power-loss loop checks the old switch (old or new roots after a cut) and needs a rewrite for copies (the check becomes: DST is not done, or done and equal).
- A store whose header hash is already the target but that holds objects of other hashes (made by `mount --hash` changes) cannot be copied to the same hash and profile: the command says "nothing to do". A copy through an intermediate hash, or with another profile, normalizes it.
- Plan 41-16 moves `REHASH-DONE` to the create-once tag `sys/rehash-done`; the header rule is in one place (`header::decide`).

## Threat surface

T-41-58 (unfinished DST): mitigated by `rehash-of` plus the marker written last and the refusal in `header::decide` (tests: `crash_after_each_step_then_rerun`, `assert_refused_at_open` over `content::open`, `open_read_only`, scrub, `mount::load_store`, `header::check`). T-41-59 (source tampering): SRC is opened read-only under the shared lock; every test that runs a copy compares a byte hash of SRC before and after. No new network, auth or file-access surface.

## Self-Check: PASSED

Created and modified files exist; commits `a11e4e1` and `27edb92` are on the branch.
