---
phase: 41-mount-slicefs-on-the-new-store
plan: 16
subsystem: slicefs-cli, chunk-store, scripts
tags: [format-header, sys-format, rehash-done, int-05, one-way-door]
requires:
  - phase: 41-15
    provides: typed objects, SliceRefs (K_FORMAT has no links)
  - phase: 41-30
    provides: Store::hasher
  - phase: 41-32
    provides: front Options { hasher, profile }
  - phase: 41-33
    provides: rehash-of line
provides:
  - "chunk_store::engine::dir_store(path): the engine Store of a directory, shared by the front and the header"
  - "header text is one K_FORMAT object under the create-once tag sys/format; its id is made with the hash of the store, so the tag byte of the id names the hash; read_text sets the hash before it reads the object and refuses a hash line that names another hash"
  - "header::{read, read_parsed, read_text, create, create_text, create_copy, write_done, rehash_done, rehash_done_in, has_data, only_engine_leftovers, check_with_lines}"
  - "the done marker of slicefs rehash is the create-once tag sys/rehash-done, made last through the front of the copy"
  - "seed --format-line LINE (hidden, repeatable); seed run_seed_full; content::{check_write_full, store_io_unchecked}"
  - "a directory with a FORMAT file is refused with the number in the file"
affects: [41-17, 41-21, 41-23, 41-25, 41-27]
key-files:
  created: []
  modified:
    - crates/chunk-store/src/engine.rs
    - crates/slicefs-cli/Cargo.toml
    - crates/slicefs-cli/src/{header,content,seed,rehash,cli,main,mount,scrub,stats}.rs
    - crates/slicefs-cli/tests/{store_header,engine_layout,boundary_salt,chunk_profile,hash_change,rehash,commit_object}_tests.rs
    - crates/slicefs-cli/tests/common/mod.rs
    - scripts/docker-linux-test/{verify-phases,crash}.sh
    - docs/design/{store-format,chunk-store}.md
    - docs/user/upgrade.md
key-decisions:
  - "Hash, chunk profile, salt and flags stay in the header text, as before. SHA-256 and BLAKE3 stores, slicefs rehash and profiles up to 16 MiB are unchanged (owner order 2026-12-04)."
  - "The header is never rewritten. Tests make the header they need at seed time (--format-line) or through create_text; one unit-test seam (cfg(test)) says that this build knows a flag for one store."
  - "A store has data when segments/, name/ or branch/ has an entry. Packs alone are not data: a crash between the upload of the header pack and the publish of its tag leaves a pack that nothing names, and the store is still new."
  - "The path-level names create and read stay (11 test call sites); the store-level calls are create_text and read_text."
status: complete
completed: 2026-12-05
commits: 4
plan_head_before: 4b468251b5ad230a8df96afa1300206b9609e95f
plan_head_after: 954a16f81827db02cba6e68944395fb4f9fd15cb
actuals:
  tokens: 36800
  tasks: 3
  commits: 4
---

# Phase 41 Plan 16: FORMAT 10 in the create-once tag sys/format Summary

The store header is now an engine object under the create-once tag `sys/format`, so a store has one identity on the local disk and on S3. There is no `FORMAT` file. The hash and the chunk profile of the store are in that record, the id of the record is made with the store hash, and an open reads the tag, sets the hash of the engine store from the tag byte of the id, and only then reads the object. A rehash copy is refused at every open until the create-once tag `sys/rehash-done` exists.

**Must-keep (owner order 2026-12-04):** no SHA-256, BLAKE3, chunk profile or rehash capability changed. One hash test and two header-rewrite unit tests are replaced, not removed (the header cannot be rewritten now); they are in `41-DELETED-TESTS.md` with the test that replaces each. `sha256_ensure_hash_flag_writes_only_the_flag` is now `sha256_ensure_hash_flag_writes_nothing_and_the_flag_is_there_from_the_start`.

`commits: 4` counts the four code commits (`6e30b4d`, `d3322f7`, `45af578`, `954a16f`); the commit of this summary follows.

## What was done

1. **Tasks 1 and 2 (one commit, `6e30b4d`).** `dir_store`; the header over the tag (`read_text`, `create_text`); `seed` makes the tag before any tree and probes it read-only first; every open reads it; FORMAT-file stores are refused by number; the `hash` line must name the hash of the id; `sys/rehash-done` replaces `REHASH-DONE`; the hidden `--format-line` option; the old file create and rewrite code is deleted (the flock helpers stay for plan 41-23). The two tasks share one commit because the header API cannot be changed in two builds that both compile.
2. **Task 3 (`d3322f7`, `954a16f`).** `verify-phases.sh` makes the unknown-flag stores with `seed --format-line`; `crash.sh` reads the number from the `Store format` row of `slicefs stats`; doc notes.
3. **Tests (`45af578`).** `the_salt_is_read_before_any_tree`, the two flag tests through the binary, and `a_format_file_store_is_refused_by_number`.

Plan test names and the tests that hold them: `the_format_lives_in_the_sys_format_tag`, `a_sha256_store_with_16mib_chunks_opens_from_sys_format`, `a_second_seed_is_refused`, `a_hash_line_that_does_not_match_the_id_is_refused` (unit) and `..._at_every_open` (commands), `a_rehash_copy_is_refused_until_sys_rehash_done`, `the_salt_is_read_before_any_tree`, `an_unknown_incompat_flag_refuses_the_store`, `an_unknown_ro_compat_flag_gives_read_only`, `a_format_file_store_is_refused_by_number` (all in `store_header_tests.rs`, `rehash_tests.rs` and `boundary_salt_tests.rs`). Added beyond the plan: `a_seed_goes_on_after_a_crash_before_the_tag_or_before_the_head`, `a_copy_with_engine_directories_and_no_header_is_new`, `two_creates_of_a_store_make_one_header`, the header unit tests on `MemShared` (any engine store, wrong kind, unknown id tag byte, a backend that fails, the done tag).

## Results

| Check | Result |
|---|---|
| `run.sh all` (Docker, Linux: workspace tests, vendor/fuser, mt-linux, dedup-probe, roots-smoke) | exit 0; 2429 passed, 0 failed, 29 ignored (41-15: 2414); `pack-lines: ok`. Run before the last 4 tests of commit `45af578` |
| `cargo test --workspace` (macOS host, debug) | exit 0; 2309 passed, 0 failed, 29 ignored (before the last unit tests and `45af578`) |
| `run.sh verify` (Docker) | exit 0, `RESULT verify-phases: PASS`; the FMT-02 steps (ro-stats, ro-gc-refused, ro-store-unchanged, incompat-refused) are ok |
| `run.sh crash kill` (2 rounds, short) | `RESULT crash-kill: PASS rounds=2`; the setup read the format number from `slicefs stats`; 0 live kills in that short run |
| `rehash_tests`, `store_header_tests`, `boundary_salt_tests`, `hash_change_tests` (host) | 39 (was 37), 22 (was 12), 12 (was 11), 5 (was 5) passed |
| `scripts/safety/clippy.sh` | `CLIPPY os=Darwin toolchain=1.100.0 result=ok`, `UNSAFE files=34 tokens=137 result=ok` |
| `scripts/storage-s3/check-daemon.sh` | `DAEMON ok: slicefs-cli has no async, TLS, HTTP or S3 crate` |
| `scripts/fault-ledger.sh` | `LEDGER ok rows=22 kept=20 retired=2 pending=3` |
| coverage (`COVERAGE_FLOOR=95.00 run.sh coverage`) | `COVERAGE tests workspace=95.43 ... chunk-store=96.11 metadata=96.67 slicefs-cli=94.20 storage-engine=95.40`, `COVERAGE floor=95.00 result=ok`, merged 95.43 |
| 8-writer 16 MiB test (`file_writers_with_16mib_chunks_stay_below_512mib`, Docker) | `FILEWRITERS peak_rss_mib=466 grew_mib=461` (41-15: 471, 41-14: 463). The only change in `chunk-store` is `dir_store` (a move of three lines); no per-writer buffer was added. |

Mutation check: the salt of the header forced to `None` in `content::open_parsed_with` fails `the_salt_is_read_before_any_tree`, `a_salted_store_writes_salted_trees` and `the_node_store_has_the_salt_of_the_header`; the code was restored.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] `seed` must finish a store with an unknown flag.** The seed of the plan opens its own new store with `header::check(Want::Write)`, which refuses an unknown incompat flag. Added `header::check_with_lines` (no flag decision for the store that the call made with lines), `content::store_io_unchecked` and `header::read_parsed`; `seed` reads the node ID without the flag decision.

**2. [Rule 2 - Missing critical] The refused second seed must change nothing.** `create_text` looks at the tag first (read only) and opens a writer only when it is not there; the engine `NameTaken` stays as the guard for a race. Tests compare the file tree before and after.

**3. [Rule 2 - Missing critical] The crash window.** A crash between the pack of the header and its tag leaves engine directories and a pack with no tag. `has_data` therefore means `segments/`, `name/` or `branch/` (not `pack/`), and `slicefs rehash` takes a destination that has only engine directories and no data as new (`only_engine_leftovers`); a directory with any other entry is still "not a copy". Both have a test.

**4. [Rule 3 - Blocking] Tests that edited the FORMAT file.** About 25 tests appended a flag line to the file, rewrote it to another number or hash, or deleted it. A tag is create-once, so they now make the header they need: `seed --format-line` (`seeded_with`), `common::make_header` (any text, with the hash of its `hash` line), and for the unit tests of `mount.rs` a `cfg(test)` seam `header::testing::{know_flag, forget_flag}` (a flag is "known" for one store path, as if this build were newer). The seam is compiled only in test builds.

**5. [Rule 3 - Blocking] Tests that changed in form** (none of the must-keep tests removed): `a_format_6/7/8_store_is_refused` plant a `FORMAT` file and expect the new text (`store format N in a FORMAT file is not supported`); `a_format_9_store_is_refused_by_number` also covers 10 and 11 and a header in the tag with number 9 or 11; `an_unknown_hash_and_a_profile_above_16mib_are_refused_with_their_name` and `refuse_an_unknown_header_hash` make a separate store with the bad header (the `hash` line now disagrees with the id, which is refused at read: the message names both hashes); `data_and_no_header_is_refused*` remove the tags, not the file; `seed_hash_is_recorded_and_unknown_names_are_refused` expects the same refusal text for an unknown recorded hash. The three replaced tests are in `41-DELETED-TESTS.md`.

**6. [Rule 3 - Blocking] `slicefs-cli` depends on `storage-engine` directly** (a workspace crate; `check-daemon.sh` still passes). The plan lists `header.rs` as a user of `storage_engine::Store`.

### Differences from the plan text (decisions)

- **Second seed.** The plan says a second seed is refused because the tag exists. This build refuses it when the tag exists **and** `segments/` already holds a segment (the old M20 rule, now with the text `the store exists: sys/format is there`). A header with no segment is a seed that a crash stopped, or a store that `check_write` made first (`a_store_made_with_a_profile_seeds_with_it` does that), and the same seed goes on. Nothing is written by a refused seed.
- **Names of the header calls.** The plan names `header::create(store, text)` and `header::read(store) -> Header`. The path-level `create(path)` and `read(path) -> Option<String>` stay (11 call sites in tests); the store-level calls are `create_text(label, &Store, text)` and `read_text(label, &Store)`. The text is parsed by the existing `parse`, so `Header` still holds the hash name and the profile and the front still gets them from `content::front_options`.
- **`stats`.** No `format <N>` line was added: the existing row `Store format     : N` (and the `format` field of the JSON) has the number, and `crash.sh` reads that row.
- **Files outside the plan list:** `content.rs`, `main.rs`, `scrub.rs` (unit test), `tests/common/mod.rs`, `chunk_profile_tests.rs`, `commit_object_tests.rs`, `hash_change_tests.rs`, `docs/user/upgrade.md`, `docs/design/chunk-store.md`, `deferred-items.md`, `41-DELETED-TESTS.md`.

### Tests deleted

None removed from the product behavior. Three tests are replaced (the rewrite of the header no longer exists): `a_rewrite_keeps_the_boundary_salt_line`, `compat_flags_and_unknown_lines_are_kept_on_rewrite` (both in `header.rs`) and `sha256_ensure_hash_flag_writes_only_the_flag` (`hash_change_tests.rs`). Rows are in `41-DELETED-TESTS.md`. No SHA-256, BLAKE3, profile or rehash capability was removed or weakened.

## Findings for later plans

- Plan 41-17 (`K_HEAD`) is still the only kind that `SliceRefs` calls "not written yet". `K_FORMAT` has no links (`SliceRefs`), and a test lists it.
- The collector stays off until plan 41-21. The tags `sys/format` and `sys/rehash-done` are live roots for it: the first holds the pack of the header, the second holds the packs of the whole copy (the commit of a tag covers every object that the writer put before).
- Plan 41-27 (speed): the header read adds one `Store::tag` and one pack table read to each `header::check` (at most a few per command, none on the read or write path of a file). `Writer::get_many` still scans the open pack under the `open` lock; this plan did not change it.
- The power-loss lab scripts and the baseline shim still name the `FORMAT` file; they are in `deferred-items.md`.
- Plan 41-23 removes the store-directory flock helpers that stay in `header.rs`.

## Known Stubs

None.

## Threat Flags

None. T-41-26: the tag is create-once (`a_second_seed_is_refused`, `two_creates_of_a_store_make_one_header`) and is made before any tree. T-41-27: `--format-line` only adds lines to the header of a new store, at seed time; an unknown flag makes later opens stricter.

## Self-Check: PASSED

- `grep -c 'sys/format' crates/slicefs-cli/src/header.rs`: 9. `grep -c 'pub fn dir_store' crates/chunk-store/src/engine.rs`: 1. `grep -c 'in a FORMAT file is not supported' crates/slicefs-cli/src/header.rs`: 1. `grep -c 'format-line' scripts/docker-linux-test/verify-phases.sh`: 2. `grep -c 'sys/format' docs/design/store-format.md`: 1.
- Commits 6e30b4d, d3322f7, 45af578 and 954a16f are ancestors of HEAD.
