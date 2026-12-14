---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: 19
subsystem: slicefs (tar view mount, mount start), slicefs-cli (mount --tar), docker-linux-test
status: complete
tags: [OBJ-07, OBJ-05, D-1, D-7, tar-view, fixed-commit-mount]
requires:
  - "49-09: fixed-commit mount (hold, renew thread, no store lock, FIXED_TTL, FOPEN_KEEP_CACHE, one snapshot GET)"
  - "49-15: raw names (no change needed here)"
  - "49-17: stored tar view (Commit.view, VIEW_TAR_V1), root tar"
  - "49-18: import --tar-view (named in the refusal text)"
provides:
  - "slicefs::tar::mount::{TarViewFs, file_name, DirEntry, FILE_INO, READ_MAX}"
  - "TarViewFs::{of_commit, set_on_destroy, file_name, size, view_root, ttl, attr, lookup_name, entries, open_file, open_dir, read_at}; fuser::Filesystem for TarViewFs"
  - "StartArgs::tar; Started::tar (Option<TarViewFs>); run_mount serves it in place of MountedFs"
  - "slicefs mount --root REF --tar (requires --root; conflicts with --commit, --temp, --read-only, --follow-interval, --force-takeover)"
  - "scripts/docker-linux-test/tar-view.sh; run.sh tar-view (also in smoke and all)"
affects: [49-20]
key-files:
  created:
    - crates/slicefs/src/tar/mount.rs
    - crates/slicefs-cli/tests/tar_view_mount_tests.rs
    - scripts/docker-linux-test/tar-view.sh
  modified:
    - crates/slicefs/src/tar/mod.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/cmd/mount.rs
    - scripts/docker-linux-test/run.sh
    - scripts/storage-inventory.sh
    - .github/workflows/ci.yml
decisions:
  - "File name: tag/pin name + .tar, else the ref ID text + .tar; a name with '/' or longer than 255 bytes with .tar also gives the ID text"
  - "Owner and group of the file and root: those of the root directory of the commit; times: the commit time"
  - "A read is cut to the view size and to READ_MAX = 16 MiB (largest fuser message), never lower, so no short read before EOF"
  - "The tar session starts no worker pool and no retry park (run_mount takes Started::tar first); one Mutex<FileReader> serves reads"
  - "The no-view refusal comes after the hold; the front gives the hold back (cs.close) before the error, so no lease record stays"
  - "A branch REF is refused before the branch open (no writer lease)"
  - "TarViewFs::destroy runs a hook that calls fs.shutdown() on the tree file system, as the tree session's destroy does"
metrics:
  duration: "about 2 h"
  completed: 2026-12-13
estimate:
  tokens: 110000
  tasks: 3
actuals:
  tokens: 16250   # chars/4 of git diff 629653a5..abe775ac (own commits, without the develop merge: 65,014 chars)
  tasks: 3
  commits: 14     # MEASURED: git rev-list --count 629653a5..b348745c; 9 first-parent (8 own + 1 merge), 5 came with the merge of develop (#575)
plan_head_before: 629653a5
plan_head_after: b348745c2f40d8039c53e0242a3753e8eb5405fd
pr: 576
crash_run: https://github.com/o2alexanderfedin/slicefs/actions/runs/49097120322
---

# Phase 49 Plan 19: mount --tar (the stored tar view as one read-only file) Summary

`slicefs mount --store S --root REF --tar MNT` opens the tag or pin as a fixed-commit mount (49-09: hold lease, renew thread, no store lock) and serves `TarViewFs`: one read-only file `<name>.tar` (mode 0444, inode 2) whose bytes are the stored tar view of the commit (D-1), the same bytes as `slicefs root tar`, read on demand through one `FileReader` with `FIXED_TTL` and `FOPEN_KEEP_CACHE`.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/576 (base develop, head `b348745c`, contains origin/develop `9646ef3e` = merge of #575). Part of #281. Not merged. CI pending at open.
- Branch: `feature/49-19-tar-mount`.
- Crash run (optional, `mode=both rounds=10`, dispatched once on head 09652f4f, before the pool fix commit; not waited for; rounds 10 as the plan says, the exec rules name 50; no second run): https://github.com/o2alexanderfedin/slicefs/actions/runs/49097120322

## Commits (first parent)

| Hash | Message |
|------|---------|
| 436d3649 | test(49-19): tar view file reads (RED) |
| cbdee8ee | feat(49-19): TarViewFs (OBJ-07) |
| 4975d049 | test(49-19): mount --tar on a fixed commit and its refusals (RED) |
| 4e17771e | feat(49-19): mount --tar serves the stored view |
| 6a91f93e | chore(49-19): the storage inventory knows the read of the tar view |
| 652432b7 | test(49-19): Linux FUSE check of the .tar mount |
| abe775ac | fix(49-19): a type name for the directory entry of TarViewFs (clippy) |
| 09652f4f | Merge remote-tracking branch 'origin/develop' (#575) |
| b348745c | fix(49-19): a --tar session starts no request pool and no retry thread |

## The --tar option (for plan 49-20 docs)

```
slicefs mount MNT --store S --root REF --tar
```

- REF must be a tag or a pin. The mount shows one file: `NAME.tar` (tag/pin name), else `ID.tar` (ref ID text); a name with `/` or too long for 255 bytes also gives `ID.tar`.
- The bytes equal `slicefs root tar S REF`. Read-only: a write open or O_TRUNC gives EROFS.
- Refusals, exit 1, nothing written:
  - no stored view: `REF has no stored tar view; make one with slicefs seed --tar-view or slicefs import --tar-view`
  - a branch: `--tar mounts a tag or a pin (a fixed commit); REF is a branch`
  - flag mixes (library guard; clap refuses them first): `--tar needs --root TAG (a tag or a pin); it cannot be used with --commit, --temp, --read-only, --follow-interval or --force-takeover`
- The mount prints `Tar view: NAME.tar (N bytes), read-only.` at start.

## D-7 counts (S3 stub, `a_tar_mount_opens_with_one_snapshot_get`, real `mount::start --root rel --tar`)

```
requests of the open of the tar mount: header=25 lease=1 other=3 pack_data_get=0 pack_table_get=0 snap_get=1 value=3 (header reads: 5)
requests of the reads of the tar file: header=0 lease=0 other=0 pack_data_get=41 pack_table_get=0 snap_get=0 value=0
```

The 5 header reads per open are the known #547 (same as 49-09).

## Docker output (Linux FUSE, `SLICEFS_TARGET_VOL=slicefs-target-49-19 run.sh tar-view`, exit 0)

```
  root-tar: ok
  mount: ok
  listing: ok
  mode: ok
  sha256: ok
  tar-list: ok
  tar-list-names: ok
  dd-middle: ok
  dd-tail: ok
  write-refused: ok
  unmount: ok
  daemon-exit: ok
  no-view-refused: ok
  no-view-not-mounted: ok
```

`run.sh smoke` (mt-linux, dedup-probe, roots-smoke, tag-cache, raw-names, tar-view): exit 0, 107 `ok` lines, no FAIL line.

## Tests

- `cargo test -p slicefs-cli --test tar_view_mount_tests`: 6 passed; with `--features s3`: 7 passed (before and after the develop merge).
- `cargo test -p slicefs --no-fail-fast` (before the merge): 11 results, 584 passed, 0 failed.
- `cargo test -p slicefs-cli --no-fail-fast` (before the merge): 81 results, 1160 passed, 0 failed, 14 ignored.
- macOS CI set + new test after the merge: `cargo test -p slicefs-cli --features s3 --test store_spec_tests --test s3_front_tests --test fixed_commit_mount_tests --test tar_view_mount_tests`: 4 + 0 (5 ignored) + 5 + 7 passed.
- `cargo test -p slicefs-cli --lib cli`: 46 passed (new `test_mount_tar_parse`). `cargo test -p slicefs --lib tar::mount`: 1 passed.
- `RUST_STABLE=stable scripts/safety/clippy.sh` (after the merge): `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=35 tokens=144 result=ok`. Clippy of the s3 test target: no warning in the new files.
- `scripts/storage-inventory.sh --self-test` and `--gate`, `scripts/time-inventory.sh --gate`: exit 0 (after the merge).
- `cargo test --workspace` as one command was not run (exec rules: the touched crates in full).
- Linux (Docker, GNU tar, volume slicefs-target-49-19, no FUSE mount): `cargo test -p slicefs-cli --test tar_view_mount_tests` 6 passed; `--features s3` 7 passed.
- After the pool fix (b348745c): `run.sh tar-view` again exit 0 (same 14 ok lines); macOS CI set 4 + 0 (5 ignored) + 5 + 7 passed; `tar_view_mount_tests` + `fixed_commit_mount_tests` 6 + 3 passed; clippy.sh ok; inventory self-test, gate, time gate exit 0.
- The full `slicefs` and `slicefs-cli` runs were before the #575 merge (test-only changes) and before the pool fix.
- No flaky test seen; no issue filed.

## TDD Gate Compliance

- Task 1: RED 436d3649 failed to build (`slicefs_cli::tar::mount` missing). GREEN cbdee8ee.
- Task 2: RED 4975d049 failed to build (`StartArgs::tar`, `Started::tar` missing). GREEN 4e17771e. On the first GREEN run two tests failed: the flag-mix test (the `--follow-interval` guard came before the `--tar` guard; the tar guard moved first) and the no-view test (an empty `lock-branch` file of the directory backend appeared; the `records` helper now skips empty `lock-*` files, which hold no record).
- Task 3: tar-view.sh passed at its first Docker run.

## Deviations from Plan

1. **[Rule 2] `.github/workflows/ci.yml`** (not in `files_modified`): the `--features s3` step also runs `tar_view_mount_tests`, so the D-7 test runs in CI.
2. **[Rule 3] `scripts/storage-inventory.sh`**: one rule (`TarViewFs::read_at` in the FUSE `read` is a chunk-store read, not a std file read); the gate failed without it.
3. **Constructor**: `TarViewFs::of_commit(front, commit_key, file_name, owner)` (plan: fields `{ name, view_root, size, front }`); it reads the commit object and returns `None` when there is no view. Mount builds it on the front of the hold (one hold).
4. **Tree file system kept**: the `--tar` mount still loads the tree root (`Started::fs`), so stop, the ctl request thread and the renew thread work as for a tag mount; `TarViewFs::destroy` calls `fs.shutdown()` through a hook.
5. **"Writable option"** read as the options of a branch or temp mount (`--commit`, `--temp`, `--force-takeover`) plus `--read-only` and `--follow-interval`; options that a tag mount already ignores (`--wal-strategy`, `--gc-interval`, ...) stay accepted, as for a plain tag mount.
6. **Owner** of the file: the root directory of the commit (no new `unsafe` for getuid/getgid).
7. Commit `fix(49-19)` for the clippy `type_complexity` lint (`DirEntry` type alias).
8. **File name fallback is the ref ID, not the commit ID** (plan must-have: "the tag name, else the commit ID text"). Reversible choice: the ref ID is what seed, import and root list print and what `--root` takes; a commit hash is 66 hex digits and names no ref.
9. **Pool fix (advisor review):** the first version started the pool and the retry park and dropped them unused on a `--tar` mount (their `Drop` joins them, so no leak, but wasted threads); b348745c takes the tar file system first and starts neither.
10. **`lock-branch` in the test records:** an empty process-lock file of the directory backend, made at the first open of the refs; `slicefs root list` alone makes it (checked by hand), so it predates this plan. The `records` helper skips empty `lock-*` files.

## Self-Check: PASSED

- Files exist: crates/slicefs/src/tar/mount.rs, crates/slicefs-cli/tests/tar_view_mount_tests.rs, scripts/docker-linux-test/tar-view.sh.
- All commits above are ancestors of b348745c (pushed).
- Acceptance greps: `pub struct TarViewFs` = 1; `fn the_tar_file_reads_the_view_at_any_offset` = 1; `TarViewFs` in mount.rs >= 1; `tar-view.sh` in run.sh = 3.
