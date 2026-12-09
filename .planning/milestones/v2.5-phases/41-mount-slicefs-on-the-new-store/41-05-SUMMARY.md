---
phase: 41-mount-slicefs-on-the-new-store
plan: 05
subsystem: store-format
tags: [header, hash, chunk-profile, rehash, cleanup]
status: complete
requires:
  - phase: 41-01
    provides: object-core crate with the hash module
  - phase: 41-03
    provides: coverage baseline and predictions (41-COVERAGE-BASE.md)
provides:
  - "BLAKE3-256 is the only hasher; the 4/8/32 KiB profile is the only profile"
  - "a store with another hash or profile is refused at open, with a message that names it"
  - "no rehash command, no --hash, no --chunk-profile"
  - "41-DELETED-TESTS.md (111 rows, started by this plan)"
affects: [41-07, 41-13, 41-25, 43]
plan_head_before: 3e7926a851a47503e2f29ddf004f4d140e6d07ed
plan_head_after: a6bbd2283de9ae39f110b1f86aec958bd9770c13
actuals:
  tokens: 94800
  tasks: 3
  commits: 3
tech-stack:
  added: []
  patterns: ["the header parse refuses what it cannot carry; it never falls back to a default"]
key-files:
  created:
    - .planning/phases/41-mount-slicefs-on-the-new-store/41-DELETED-TESTS.md
  modified:
    - crates/object-core/src/hash.rs
    - crates/slicefs-cli/src/header.rs
    - crates/slicefs-cli/src/content.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/seed.rs
    - crates/slicefs-cli/src/mount.rs
    - crates/chunk-store/src/lib.rs
    - crates/slicefs-cli/tests/store_header_tests.rs
  deleted:
    - crates/metadata/src/rehash/
    - crates/slicefs-cli/src/rehash.rs
    - crates/slicefs-cli/tests/rehash_tests.rs
    - crates/slicefs-cli/tests/hash_change_tests.rs
    - crates/slicefs-cli/tests/chunk_profile_tests.rs
    - crates/chunk-store/src/hash_tests.rs
    - crates/chunk-store/tests/profile_tests.rs
    - crates/chunk-store/examples/chunk_profile_bench.rs
    - scripts/chunk-profiles/
    - scripts/power-loss/
decisions:
  - "The header parse refuses: a hash line that hasher_by_name does not know, the old hash-sha256 flag (named sha256), and a chunks line other than 4/8/32 KiB. No fallback to the default (T-41-07)."
  - "A chunks line with the default profile is read as an unknown setting. This build never writes it."
  - "The functions that took a hash or a profile lost the parameter (run_seed, run_seed_with_salt, load_store, load_store_with, header::marker, header::check_with, run_mount, StartArgs) instead of keeping a None argument."
  - "chunk-store keeps profile() and hasher(); they return the defaults. Options.hasher and Options.profile are gone."
requirements-completed: [INT-01, INT-02]
---

# Phase 41 Plan 05: Drop SHA-256, rehash and non-default chunk profiles Summary

SHA-256 stores, the test hasher, `slicefs rehash` and non-default chunk profiles are gone. The header parse refuses a store that uses one of them, and names the hash or the profile in the message. PR 319.

## What was done

**Task 2 (done first, see the deviation below): delete rehash.**
`metadata::rehash`, `slicefs_cli::rehash`, the `Rehash` command, `remove_rehash_tmp`, the rehash and hash-change test files and the rehash tests in other files are deleted. The "in use" messages no longer name `rehash`. The user docs, the README and `docs/user/upgrade.md` lost their rehash lines. `scripts/power-loss/` (a test of rehash only) is deleted.

**Task 1 (tracer): refusal at open.**
`header::parse` refuses a `hash` line that `hasher_by_name` does not know, the old `hash-sha256` flag, and a `chunks` line that is not 4/8/32 KiB. The messages are:
- `this SliceFS reads only BLAKE3-256 stores; the store uses <name>`
- `this SliceFS reads only the chunk profile 4K/8K/32K; the store uses <min/avg/max>`

`seed` and `mount` have no `--hash` and no `--chunk-profile`. The tracer tests `a_sha256_store_is_refused_by_name`, `a_non_default_chunk_profile_is_refused` and `seed_has_no_hash_or_chunk_profile_option` pass (every command refuses, and the store tree does not change). Tracer gate: verified end to end, then expanded.

**Task 3: delete SHA-256, the test hasher and non-default profiles.**
object-core has only `Blake3_256` (no `Sha256`, `TestKeyedBlake3`, `test-hasher` feature or `sha2` dependency). chunk-store lost `Options.hasher` and `Options.profile`, its multi-hash and profile tests, the `chunk_profile_bench` example and `scripts/chunk-profiles/`. The `chunk-profiles-smoke` mode of `run.sh` is gone. `metadata::Registry::remap_targets` and `segment_file_count` (used only by rehash) are deleted.

## Verification

| Check | Result |
|-------|--------|
| `cargo +1.100.0 test --workspace` (macOS) | exit 0, 0 failed |
| `scripts/safety/clippy.sh` | `CLIPPY os=Darwin toolchain=1.100.0 result=ok`, `UNSAFE files=39 tokens=179 result=ok` |
| `scripts/storage-s3/check-daemon.sh` | `DAEMON ok` |
| `scripts/safety/coverage.sh` (Linux Docker, own target volume) | `COVERAGE tests workspace=95.46 ...`, `COVERAGE floor=95.00 result=ok` |
| `grep -rIl 'Sha256' crates`, `grep -rIl 'TestKeyedBlake3' crates` | 0 and 0 |
| `grep -c 'test-hasher' crates/chunk-store/Cargo.toml` | 0 |
| `grep -c '| 41-05 |' 41-DELETED-TESTS.md` | 111 (acceptance: 10 or more) |

The coverage number (95.46) equals the prediction in 41-COVERAGE-BASE.md (line a).

## Deviations from Plan

**1. [Order] Task 2 was committed before Task 1.** Task 1 removes the `hash` and `profile` parameters that the rehash code and its tests use. Deleting rehash first kept every commit buildable. The tracer tests ran after Task 2, before Task 3.

**2. [Rule 3 - Blocking] Callers of the changed functions.** About 60 call sites (`run_seed(.., None)`, `load_store(.., None)`) in tests and in `benchmarks/prolly-bench` lost the `None` argument. `slicefs-cli` moved `tempfile` to dev-dependencies (nothing outside tests used it after rehash went; the new `unused_dependencies` warning showed it).

**3. [Scope] Files outside the plan list.** `README.md` (two lines named the removed options), `docs/user/upgrade.md`, `scripts/power-loss/`, `scripts/docker-linux-test/run.sh`, `benchmarks/prolly-bench`, and comments that name rehash. `docs/design/` is not touched (Phase 43).

**4. [Rule 2] Dead rehash helpers.** `remap_targets` and `segment_file_count` in `metadata` had no caller after rehash, so they are deleted with their tests. This keeps the coverage number from dropping.

**5. [Plan detail] A default `chunks 4096 8192 32768` line** is read as an unknown setting (refused by `decide`), not accepted as the default profile. The plan said to accept the default profile. No store that this build or an older one wrote has this line.

**6. Two chunk-store tests were trimmed and renamed** (`zero_runs_cut_at_max`, `a_splice_over_zeros_gives_the_key_of_a_full_write`): they now run the default profile only. The old names are in 41-DELETED-TESTS.md with a note.

## Deferred (out of scope)

- `scripts/gc-memory/` still measures `rehash`, and `scripts/storage-inventory.sh` still maps the deleted rehash paths. Both are old-store tools that go with the old engine (41-13) or Phase 43.
- `docs/design/store-format.md` still lists `rehash` in the M13 to M15 message rows. Phase 43 owns the design docs.

## Known Stubs

None.

## Threat Flags

None. The change only narrows what the header parse accepts (T-41-07 is mitigated by the tests above).

## Self-Check: PASSED

- `41-DELETED-TESTS.md`, `crates/slicefs-cli/tests/store_header_tests.rs`, `crates/object-core/src/hash.rs`: found.
- Commits 9fa2e17, 49efd68 and a6bbd22 are in the branch history.
