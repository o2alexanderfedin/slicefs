---
phase: 54-read-plan-and-pooled-buffers
plan: 06
subsystem: slicefs
tags: [READ-03, READ-02, fuser-patch-6, iovec-reply, data_iov]
status: complete
requires:
  - phase: 54-05
    provides: content::Reader::read_into, read_root_with, ReadOut path notes (read bytes hook)
  - phase: 54-04
    provides: chunk_store::ReadOut (io_slices, to_vec, from_vec, MAX_SEGMENTS = 64)
  - phase: 52
    provides: test_set_read_bytes_hook, store-v11 fixture and its negative test
provides:
  - fuser ReplyData::data_iov (patch 6), ll::ResponseSlices
  - handlers::DataResult<T = Vec<u8>>, handlers::handle_read_reply
  - SliceFsFilesystem::read_handle_reply, read_reply (private), read_root_out (private)
  - the FUSE READ callback answers with reply.data_iov(&out.io_slices())
affects: [54-07]
actuals:
  tokens: 6500
  tasks: 2
  commits: 2
plan_head_before: 7907974ca0bdcf4f930192a218945d4b7478d9ac
plan_head_after: 012bfd910a8cf929cc5f879b3699d75921341336
tech-stack:
  added: []
  patterns: [one place chooses pooled slices or one owned buffer (read_reply); the callback always sends data_iov]
key-files:
  created: []
  modified:
    - vendor/fuser/src/ll/reply.rs
    - vendor/fuser/src/ll/mod.rs
    - vendor/fuser/src/reply.rs
    - vendor/fuser/PATCHES.md
    - crates/slicefs/src/handlers.rs
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/fuse_callbacks.rs
    - crates/slicefs-cli/tests/follow_tests.rs
    - crates/slicefs-cli/tests/read_buffers_tests.rs
key-decisions:
  - "read_reply is the one place that chooses the reply form: a committed file gives the pooled slices of read_into; a stream, an overlay or a set read bytes hook gives one owned buffer (ReadOut::from_vec). The FUSE callback always sends data_iov; no flag, no global"
  - "The pools switch is not touched: with pools off, Buffers::none gives a new buffer for each take, and the reply is still slices of those buffers"
  - "test_read keeps its old Vec semantics: a committed reply is at most READ_INTO_MAX (16 MiB), so test_read reads on in 16 MiB windows when a reply has exactly that many bytes and the request wants more"
requirements-completed: []
metrics:
  duration: about 75 min (not measured)
  completed: 2026-12-15
---

# Phase 54 Plan 06: The FUSE READ reply is an iovec of pooled slices Summary

A FUSE READ of a committed file now goes out with the new vendored fuser call `ReplyData::data_iov`. The reply is the slices of the pooled extent and decode buffers of the read, with no copy into one reply buffer. The buffers go back to the pool when the `ReadOut` drops, after the send. The bytes of every reply are the same as before: the slicefs tests, the Linux FUSE smoke with the format-11 fixture check, and a FUSE-T large copy on the macOS host pass.

## What was built

- **fuser patch 6** (`vendor/fuser`):
  - `ll::ResponseSlices<'a>(&'a [IoSlice<'a>])`: its payload is the given slices. The header length is 16 plus the sum of the slice lengths, from `with_iovec`, as for every response.
  - `ReplyData::data_iov(self, &[IoSlice<'_>])` sends that response. `data` did not change.
  - `ll/mod.rs` exports `ResponseSlices`.
  - Tests: `ll::reply::test::reply_data_iov` (slices `[de ad]`, `[]`, `[be ef]` give the bytes of `reply_data`), `reply_data_iov_empty` (only the 16-byte header), and `reply::test::reply_data_iov` (an `AssertSender` gets the bytes of `reply_data`).
  - `PATCHES.md`: "all six fixes", and the section `## 6. Reply to READ with many slices (ReplyData::data_iov)`.
- **handlers.rs**: `pub enum DataResult<T = Vec<u8>>` and `impl<T> Fails for DataResult<T>`. `handle_read_reply(fs, ino, fh, offset, size) -> DataResult<chunk_store::ReadOut>`. `handle_read`, `handle_read_fh` and `handle_readlink` keep the `Vec` payload, so no test that binds `DataResult::Ok` as a `Vec` changed.
- **filesystem.rs**:
  - `read_reply(ino, offset, size) -> Result<ReadOut, i32>` has the old body of `test_read`:
    - A served view calls `v.fs().read_reply`.
    - The streaming and overlay branches compose their bytes as before and wrap them with `ReadOut::from_vec`.
    - The committed branch calls `read_root_out`.
  - `read_root_out` = `read_root_with(.., |r| r.read_into(..))`, plus the read bytes hook.
  - `bytes_hook()` is the shared lookup of the hook. It does one atomic load and takes no lock when no hook is set. `read_root` uses it too.
  - `test_read` = `read_reply` as one `Vec`, with the 16 MiB window loop (see the deviations).
  - `read_handle_reply(ino, fh, offset, size) -> Result<ReadOut, i32>` uses the `served_by(fh, false)` rule of `read_handle`. `read_handle` stays the `Vec` wrapper.
- **fuse_callbacks.rs**: the read callback is `serve(&fs, || handle_read_reply(..))`. On Ok it writes the trace line with `out.len()` and calls `reply.data_iov(&out.io_slices())`. The readlink callback stays on `reply.data`.

## Step 0: the Phase 52 read hook

The hook is `SliceFsFilesystem::test_set_read_bytes_hook` (`read_bytes_hook` and `read_bytes_hook_on` in `filesystem.rs`).
- It stays in `read_root`, the `Vec` path that the streaming and overlay branches use.
- It now also runs in `read_root_out`, at the same point (the bytes of the per-inode reader). When the hook is set, `read_root_out` copies the `ReadOut` into a `Vec` with `to_vec`, drops the pooled reply, runs the hook and returns `ReadOut::from_vec`. When no hook is set, the pooled slices go out unchanged.
- The fixture test reads through `handle_read` → `test_read` → `read_reply`, so it runs on the new path. `cargo test -p slicefs --test store_v11_fixture`: 4 passed. These include `a_broken_read_path_fails_the_check` and the "hook ran on each mount" assert of `the_fixture_reads_back_on_every_ref`.

## One place for the reply form (DI rule)

`read_reply` is the only code that chooses between pooled slices and one owned buffer. The FUSE callback always sends `data_iov`, and a `ReadOut::from_vec` is one slice. There is no new flag, config key or global.

The `pools` switch is not touched. `App` still gives `Buffers::none()` with `pools = off`. The test `replies_with_pools_off_and_reads_past_the_reply_cut` runs the pooled reply path with `Buffers::none()` and asserts 0 pool hits.

## Memory bound

The FUSE READ is the only production caller. `content::Reader::read_into` cuts the size to `READ_INTO_MAX` (16 MiB), so a READ holds at most 16 MiB plus one chunk in pooled buffers. Before, one call held 1 MiB windows plus one chunk, but the reply `Vec` had the full request size anyway. A real kernel READ is at most `max_read` (128 KiB to 1 MiB), so it is never cut. A reply has at most `MAX_SEGMENTS` = 64 slices, well below `IOV_MAX` (1024). All other callers of `test_read`, `read_handle`, `handle_read` and `handle_read_fh` in `crates/*/src` are tests.

## Commits

| Task | Commit | Message |
|---|---|---|
| 1 (tracer) + Task 2 tests | b43c3cd0 | feat(54-06): a FUSE READ goes out as an iovec of pooled slices |
| 2 | 012bfd91 | docs(54-06): list fuser patch 6 (ReplyData::data_iov) in PATCHES.md |

## Verification

- fuser lib tests on a temp copy (`PKG_CONFIG_PATH=<repo>/.pkgconfig cargo test --manifest-path <copy>/Cargo.toml --lib reply`): 45 passed. `ll::reply::test::reply_data_iov`, `reply_data_iov_empty` and `reply::test::reply_data_iov` are in the list.
- `cargo test -p slicefs --lib -- handlers:: test_read`: 88 passed, including `handlers::tests::handle_read_reply_gives_the_bytes_of_handle_read`. Whole `cargo test -p slicefs --lib`: 563 passed.
- `cargo test -p slicefs --test store_v11_fixture`: 4 passed.
- `cargo build -p slicefs-cli --tests`: ok.
- `cargo test -p slicefs-cli` with no other load: `follow_tests` 17, `read_buffers_tests` 3, `collector_tests` 11, `e2e_filesystem_tests` 74, `hash_change_tests` 5, `lock_free_io` 32, `memory_bound_tests` 1, `multi_handle_posix` 14, `store_busy_tests` 7, `streaming_tests` 25. All passed.
- Linux FUSE smoke in Docker, run on b43c3cd0: `SLICEFS_TARGET_VOL=slicefs-target-54 timeout 2400 scripts/docker-linux-test/run.sh smoke`. Result: `smoke exit=0`. Every step printed `ok`: mt-linux, roots and tag, and `== fixture-v11: /src/crates/slicefs/tests/fixtures/store-v11` with fixture and fixture-clone sha256sum, listing, read-only and unmount all `ok`. No line has FAIL.
- FUSE-T on the macOS host (FUSE-T is installed: `/usr/local/lib/libfuse-t.dylib`). Release build, then `SIZE=67108864 STEP_TIMEOUT=300 RSS_LIMIT_MIB=512 WORK=<scratch>/lc-54-06-<pid> timeout 1200 scripts/macos-mount-test/large-copy.sh fskit`. Result: `RESULT large-copy: PASS`. Peak RSS was 238 MiB (limit 512). Both cmps (after the copy and after the remount), the renames and the xattrs: ok. Commit 012bfd91. No mount was left.
- `fuse-t-smoke.yml`: pending. This executor opens no PR. The PR changes `vendor/fuser/**`, so the workflow runs there, and the orchestrator records its result.
- `scripts/time-inventory.sh --gate`, `scripts/storage-inventory.sh --gate`, `scripts/fault-ledger.sh --strict`: exit 0.
- `cargo clippy -p slicefs -p slicefs-cli --all-targets`: no new warnings. The `let chain` warning at `multi_handle_posix.rs:58` and the 5 dead-code warnings in fuser `fuse_abi.rs` were there before.
- Acceptance greps: `pub fn data_iov` 1; `ResponseSlices` in ll/reply.rs 4; `data_iov` in fuse_callbacks.rs 1; `reply.data(&data)` 0; `pub enum DataResult<T = Vec<u8>>` 1; `pub fn handle_read_reply` 1; `pub fn read_handle_reply` 1; `^## 6.` 1; `all five fixes` 0; `all six fixes` 1; `fn reply_data_iov` 1 in reply.rs and 2 in ll/reply.rs.
- Coverage in Docker, run on 012bfd91 (`SLICEFS_TARGET_VOL=slicefs-target-54 COVERAGE_FLOOR=95.00 timeout 3600 scripts/docker-linux-test/run.sh coverage`, in the background): `COVERAGE floor=95.00 result=ok`, exit 0. The line coverage is 95.48% (2262 of 50039 lines missed). The region coverage is 93.44% and the function coverage 93.51%.

## Deviations from Plan

1. **[Rule 3 - Blocking] `vendor/fuser/src/ll/mod.rs`.** `ResponseSlices` needs a `pub(crate) use` beside `ResponseSlice`. Without it the crate does not build. This file is not in `files_modified`. It is listed under Files in PATCHES.md.
2. **[Rule 1 - Bug] `test_read` reads on past the 16 MiB cut.** With the plan's one-liner (`read_reply(..).map(|o| o.to_vec())`), a committed `test_read` of more than 16 MiB would return only 16 MiB, but before it returned the full range. `test_read` now reads on in windows only when a reply has exactly `READ_INTO_MAX` bytes and the request wants more. The second window is tested in `replies_with_pools_off_and_reads_past_the_reply_cut`, which reads a file of 16 MiB + 5000 bytes. The FUSE path is not affected (`read_handle_reply` makes one reply).
3. **[Rule 2] More tests than planned.**
   - `follow_tests::read_at` reads through `handle_read_reply` and asserts that the `Vec` handler gives the same result. This covers the `Some(view)` arm of `read_handle_reply` (a handle on an old view).
   - `read_buffers_tests::interleaved_reads` also reads through `handle_read_reply` with the Poison pool, and keeps each reply over the next round, as a reply that is still being sent. Its bytes must not change.
   - The new test `replies_with_pools_off_and_reads_past_the_reply_cut` covers pools off and the window loop.
   - The handlers test compares with the model bytes, not only with `handle_read_fh`, because both now go through `read_reply`.
4. **The Task 2 fuser tests are in the Task 1 commit**, in the same files as the patch code. There is no RED commit for them: they test new code that was written in the same step.
5. **Docker runs used their own target volume** (`SLICEFS_TARGET_VOL=slicefs-target-54`), as in 54-05.
6. **Executor branch check.** The worktree is on `feature/54-read-plan-r1`, which the orchestrator named. Only the protected-branch check was applied, as in 54-01 to 54-05.
7. **No STATE.md, ROADMAP.md or REQUIREMENTS.md update.** The orchestrator does these.

## Issue seen once: collector_tests under parallel load

The first run of the cli suites ran at the same time as the full `cargo test -p slicefs --lib` (563 tests) on the host. In that run, `collector_tests::a_mount_collects_while_it_writes` printed "has been running for over 60 seconds", and its 60 s watchdog then stopped the binary (SIGABRT). The log does not show at which step the test was. The test passed alone (7.6 s), and the whole `collector_tests` binary passed with no other load (11 passed, 30 s). The cause is not confirmed. CPU contention from the second suite is likely, because the test waits for the collector round with real-time bounds (`LIMIT` = 60 s), but this run does not prove it. The owner rule "flake seen once: fix now" applies, and a rerun that passed does not close it. The orchestrator should open an issue or decide on a fix.

## Threat model

- T-54-13 (header length): mitigated. `ResponseSlices` takes its length from `with_iovec`. Unit tests cover split slices, an empty slice and no slices. The stream-socket send of patch 3 writes all slices: the FUSE-T large copy passed.
- T-54-14 (disclosure): mitigated. The slices come only from `ReadOut::io_slices`. `handle_read_reply_gives_the_bytes_of_handle_read` compares with the model. The Poison test with held replies shows that a reply that is still being sent keeps its bytes.
- T-54-SC: no new crate.

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: vendor/fuser/src/ll/reply.rs, vendor/fuser/src/ll/mod.rs, vendor/fuser/src/reply.rs, vendor/fuser/PATCHES.md, crates/slicefs/src/handlers.rs, crates/slicefs/src/filesystem.rs, crates/slicefs/src/fuse_callbacks.rs, crates/slicefs-cli/tests/follow_tests.rs, crates/slicefs-cli/tests/read_buffers_tests.rs
- FOUND commits: b43c3cd0, 012bfd91 (both are ancestors of HEAD)
