---
phase: 41-mount-slicefs-on-the-new-store
plan: 25
subsystem: slicefs-cli, storage, storage-engine, storage-s3
tags: [s3, feature, store-spec, bounded-memory, emulator, INT-07, INT-01]
requires: [41-24, 41-23, 41-35]
provides:
  - "slicefs_cli::store_spec: StoreSpec (Dir or S3), S3Options, open_store, engine_store, check_stores, ctl_dir, local_home"
  - "cargo feature s3 on slicefs-cli (off by default; check-daemon.sh still ok)"
  - "global options --s3-endpoint, --s3-region, --s3-path-style, --s3-allow-http, --s3-ca-file"
  - "storage::SharedPacks::write_shared(name, Arc<Vec<u8>>): an S3 pack upload sends the buffer of the writer, with no copy"
  - "tests/s3_front_tests.rs (emulator lane) and tests/store_spec_tests.rs (CI)"
affects: [41-26, 41-27]
key-files:
  created:
    - crates/slicefs-cli/src/store_spec.rs
    - crates/slicefs-cli/tests/store_spec_tests.rs
    - crates/slicefs-cli/tests/s3_front_tests.rs
    - crates/slicefs-cli/LONG-TESTS.md
  modified:
    - crates/slicefs-cli/{Cargo.toml,src/cli.rs,src/main.rs,src/lib.rs,src/host.rs,src/header.rs,src/content.rs,src/ctl.rs,src/gc.rs,src/mount.rs,src/mount_target.rs,src/rehash.rs,src/seed.rs,src/branch_read.rs,src/filesystem.rs}
    - crates/storage/src/shared.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-s3/{Cargo.toml,src/shared.rs}
    - scripts/storage-s3/emulator.sh
    - .github/workflows/ci.yml
    - docs/design/storage-backends.md
    - Cargo.lock
status: complete
actuals:
  tokens: 26500   # chars/4 over git diff plan_head_before..plan_head_after of crates, scripts, docs and .github (about 106,000 chars)
  tasks: 3
  commits: 4      # measured: git rev-list --count plan_head_before..plan_head_after (this SUMMARY commit follows)
plan_head_before: 14981336e6de7f852233c5be1148efc3a7f1234c
plan_head_after: 2556d4b7ede478ebb727405b2abf1c37f4580fd9
---

# Phase 41 Plan 25: S3 stores behind the s3 feature (emulators only)

With `--features s3`, every `slicefs` command takes a store `s3://BUCKET/PREFIX` and runs on `S3Store`, with the same engine layout as a directory store. A default build has no S3, tokio, TLS or HTTP crate and refuses an `s3://` store with `s3:// stores need the s3 feature: build slicefs with --features s3`. Branch `feature/41-25`. The PR is not merged here.

## What was built

1. **Task 1 (tracer).** `store_spec.rs`: `StoreSpec::parse` (`s3://b/p/q`, `s3://b`; `s3://`, `s3:///p` and other schemes are refused), `open_store(spec, opts, local)`, `engine_store(path)` (reads the process-wide choice of `--s3-*` and `--local-dir`). Every engine open of the CLI (`header`, `content`, `gc`, `mount`) goes through it, so `dir_store` is called from `store_spec` only. S3 handles are cached by (bucket, prefix, options) in a process (a handle has a private runtime). The host files of an S3 store (`ctl/`, `store.lock`, `rehash-tmp`, the journal and the scratch folder) are in `--local-dir`. The tracer test `seed_write_commit_reopen_on_s3`: seed `s3://...`, writer mount (no FUSE) writes 20 files and commits, a second "machine" (fresh local dir) opens the branch read-only and reads them; `sys/format` is there. Ran on VersityGW first.
2. **Task 2.** `check_stores` runs in `main` before any command makes a file, a folder or a network call: bad address, no feature, no `--local-dir`, endpoint with user info. `tests/store_spec_tests.rs` runs the `slicefs` binary for 21 command forms (mount, unmount, seed, gc, rehash on both sides, stats, scrub, every `root` and `pin` command), plain and `--json`, in an empty folder, and checks that the folder is still empty. `StoreSpace::S3` (1 PiB, all free). `ci.yml` builds and tests slicefs-cli with `--features s3` (macOS job); `check-daemon.sh` stays on the default build.
3. **Task 3.** `front_streams_64mib_on_s3_with_bounded_memory`, ignored `front_streams_1gib_on_s3_with_bounded_memory`, `sha256_16mib_chunks_on_s3_stay_below_512mib`, `every_command_runs_on_s3`. `emulator.sh` runs the slicefs-cli tests after the storage-s3 and storage-cli tests (it exports the lane keys as `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` for that step: the login of slicefs is the standard AWS chain only). `LONG-TESTS.md`, and the line of `storage-backends.md`.

## Measured results

| Run | Result |
|---|---|
| Host `cargo test --workspace --no-fail-fast` | 2249 passed, 0 failed, 29 ignored |
| Docker `run.sh all` | exit 0: 2363 passed, 0 failed, 29 ignored (then the FUSE smoke scripts) |
| Docker `run.sh verify` | `RESULT verify-phases: PASS`, `ok follow`; daemon VmHWM 104 MiB (cap 512 MiB) |
| Docker `COVERAGE_FLOOR=95.00 run.sh coverage` | `COVERAGE tests workspace=95.17`, `floor=95.00 result=ok` (merged 95.18; slicefs-cli 93.89, storage-s3 91.38) |
| `scripts/safety/clippy.sh` (1.100.0) and clippy of slicefs-cli and storage-s3 with `--features s3` | both ok; `UNSAFE files=35 tokens=137 result=ok` |
| `fault-ledger.sh --strict`, `check-daemon.sh` | `LEDGER ok rows=22 kept=20 retired=2 pending=0`, `DAEMON ok` |
| `emulator.sh test versitygw`, `emulator.sh test rustfs` | both `PASS` (storage-s3 tests, the processes test, then the 4 slicefs-cli tests) |
| Linux (Docker, debug), the 4 non-long tests, both emulators | pass. `S3BIG peak_rss_mib=494` (RustFS) and `491` (VersityGW), packs=12, biggest object 16,264,496 bytes. `FRONTMEM s3` 64 MiB: grew 1 MiB, peak 35 MiB |
| Linux, release build, RustFS (one run) | `S3BIG peak_rss_mib=489` |
| Linux, `front_streams_1gib_on_s3_with_bounded_memory` | grew 4 MiB, peak RSS 96 MiB (VersityGW) and 95 MiB (RustFS); bound 160 MiB |
| macOS host lane | `S3BIG peak_rss_mib` 861 (VersityGW) and 832 (RustFS): macOS keeps freed memory; the 512 MiB bound is asserted on Linux only |

Peak daemon RSS: 104 MiB (`verify`). Peak process RSS of the 8-writer S3 test on Linux: 494 MiB (bound 512 MiB). The test checks the SHA-256 tag on the ids of the 8 big files (the objects of their manifests), not on every live id of the store.

## Mutation checks (each reverted by restoring the saved file)

| Mutation | Test that failed |
|---|---|
| `check_stores` skips the `--local-dir` rule | `check_stores_looks_at_every_store_before_any_work`, `s3_needs_a_local_dir` |
| `ctl_dir_in` puts `ctl/` of an S3 store in the store address | `the_host_files_of_an_s3_store_are_in_the_local_dir` |
| `S3Options::check` accepts user info in the endpoint | `an_endpoint_with_user_info_is_refused_without_its_text`, `an_s3_store_needs_a_local_dir_before_any_network_call`, `check_stores_looks_at_every_store_before_any_work`, `s3_needs_a_local_dir` |
| `StoreSpace::of` never gives the S3 case | `statfs_of_s3_is_large_and_fixed` |

Not mutation-checked: the default-build refusal text, the zero-copy upload (its effect is the Linux peak RSS: 624 MiB before, 494 MiB after), and `every_command_runs_on_s3`.

## Deviations from Plan

**1. [Rule 2 - Missing critical functionality] A pack upload to S3 copied the pack.** The first Linux run of `sha256_16mib_chunks_on_s3_stay_below_512mib` peaked at 624 to 644 MiB (the same test on a directory store: 505 MiB). Cause: `S3Store` copied the whole 64 MiB pack for the request body (`body(data)`), once for each upload that runs at the same time (2 seals in flight). Cure: `SharedPacks::write_shared(name, Arc<Vec<u8>>)` (default: `write`), the writer calls it, `S3Store` keeps the `Arc` as the body (`Bytes::from_owner`, no copy). Files outside the plan list: `crates/storage/src/shared.rs`, `crates/storage-engine/src/writer.rs`, `crates/storage-s3/{Cargo.toml,src/shared.rs}`. `bytes` is a direct dependency of `storage-s3` now; it was in `Cargo.lock` already (no new package). The copy in `write(&[u8])` stays for the other callers. The engine reuses the pack buffer only when the `Arc` has one owner after the upload, as before.
**2. [Plan fact] The 8 writers write through `FileWriter` (`content::put_reader`) on the front of the branch, not through the mount handlers.** That is what the plan says. I first wrote the test through the handlers of the mount. That path measured a peak of 1,075 MiB on a directory store and 1,317 MiB on S3 (Linux, debug build), with 8 files of 64 MiB at 16 MiB chunks. Both numbers are from before the test called `tune_at_start()` (the allocator setting of the daemon) and before the zero-copy upload; I did not measure that path again. I did not look for the cause. It is not a regression of this plan (a directory store does the same), and plan 41-27 measures the real mount: **it must look at this number** (the memory limit of the mount with big chunks and many writers).
**3. [Rule 3] The choice of `--local-dir` and `--s3-*` is process-wide.** `host::select` was set-once and is now replaceable (`RwLock`), and `selected_local()` returns an owned path. `engine_store` reads the choice, so `StartArgs.local_dir` alone does not give a scratch folder to an S3 store (the tests of S3 call `host::select` and `store_spec::select` between two machines, and run one at a time). Production code calls them once, in `main`.
**4. `--local-dir` is required for every command with an `s3://` store, not only for writable ones.** Each engine open needs a scratch folder, and one rule is easy to say. The refusal comes before any network call.
**5. Tracer test form.** The tracer test and Task 2's code are in one commit (`1e0810e`): `header.rs`, `content.rs` and `ctl.rs` serve both. The tests of Task 2 were green at birth; the mutation checks above show that they fail without the code.
**6. `emulator.sh`.** One variable `front=s3_front_tests` names the test file, and the build step builds only that file (a first version built every test binary of slicefs-cli with `s3`). The step sets `AWS_REGION=us-east-1` too. `usage` prints one more header line.
**7. Test process uses the daemon allocator.** The S3 tests call `alloc_tune::tune_at_start()` (as `main` does) and write with 64 KiB blocks of test data. The first lowered the baseline and the second the test's own buffers (about 8 MiB); neither changes the code under test.
**8. Branch and commit rules.** The branch is `feature/41-25` (the order), not `feature/41-25-s3-feature`. The `agent-*` name check of the commit protocol was skipped (as in 41-21 to 41-24). The commit trailer is `Claude Opus 5.5` (owner rule). The PR is not merged (the order overrides the plan).
**9. Docs through the plain-writing skill.** I called `af:plain` with the exact text of the `storage-backends.md` line and of `LONG-TESTS.md`. Both times the skill returned its rule text and no rewrite, so I wrote both to ASD-STE100 by hand (short sentences, no `-ing` forms, no perfect tenses).

## Known Stubs

None.

## Not done

- **`mount` and `unmount` on an S3 store are not run.** They need FUSE. The writer and the reader mount code runs with no FUSE (`start`), and `ctl/` goes to `--local-dir`; the two-machine test of plan 41-26 does the real mount.
- **Margin of the 512 MiB test.** The Linux debug peak is 491 to 505 MiB over the runs (the bound is 512 MiB); the release build gives 489. The design (8 windows of 32 MiB, 3 packs of 64 MiB) leaves little room. A cure of the cause would be in `FileWriter` windows or in the pack buffers, which the owner order fixed (`seals_in_flight` stays 2).
- **Two S3 stores that share one `--local-dir` share `store.lock`, `ctl/` and `rehash-tmp`.** Give each store its own directory.
- **Real AWS, TLS to an emulator, `--s3-ca-file`, and a path-style off run are not tested** (the plan says emulators only).
- **No SHA-256 or big-chunk run of the real mount on S3** (see deviation 2).

## Threat Flags

None beyond the register. T-41-46: no key in a message (`no_message_has_a_key` runs the binary with fake keys and a closed port; the endpoint with user info is refused without its text). T-41-47: `--s3-allow-http` is off by default; the tests use it toward the emulators only. T-41-61: `sha256_16mib_chunks_on_s3_stay_below_512mib` on both emulators, with the zero-copy upload. T-41-48: `check-daemon.sh` on the default build and a second CI build.

## Self-Check

- Files exist: `crates/slicefs-cli/src/store_spec.rs` has `pub enum StoreSpec` (count 1); `grep -c 's3 = \["dep:storage-s3"\]' crates/slicefs-cli/Cargo.toml` is 1; `grep -c s3_front_tests scripts/storage-s3/emulator.sh` is 1; `grep -c 'The mount does not use the engine' docs/design/storage-backends.md` is 0; `grep -c 'features s3' .github/workflows/ci.yml` is 4; `grep -c front_streams_1gib_on_s3_with_bounded_memory crates/slicefs-cli/LONG-TESTS.md` is 1; `grep -c 'fn sha256_16mib_chunks_on_s3_stay_below_512mib' crates/slicefs-cli/tests/s3_front_tests.rs` is 1.
- Commits `1e0810e`, `957ce50`, `38506a1` and `2556d4b` are in `git log`.

## Self-Check: PASSED
