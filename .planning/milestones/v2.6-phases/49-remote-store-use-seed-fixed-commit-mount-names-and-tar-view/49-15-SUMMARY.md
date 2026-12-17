---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: 15
subsystem: slicefs (mount read path, scrub, stats), slicefs-cli tests, docker-linux-test
tags: [D-4, raw-names, OBJ-04, OBJ-05, readdir-cursor, scrub, stats]
status: complete
requires:
  - "49-05: lookup_name, for_each_dir_entry_after_name, link_name, unlink_name, create_directory_name"
  - "49-09: tag mount (fixed commit), tag-cache.sh style"
  - "49-11: the seed keeps raw names"
provides:
  - "SliceFsFilesystem::lookup_bytes(parent, &[u8]) -> Result<(u64, InodeMeta), i32>"
  - "SliceFsFilesystem::readlink_bytes(ino) -> Result<Vec<u8>, i32>"
  - "filesystem::DirVisit: readdir_entries / readdir_handle visit name bytes (&[u8])"
  - "handlers::write_name(&OsStr) -> Result<&str, i32> (EINVAL): the one name check of the FUSE write callbacks"
  - "handle_lookup(fs, parent, impl AsRef<[u8]>); handle_readlink gives target bytes"
  - "scripts/docker-linux-test/raw-names.sh; run.sh raw-names (also in smoke and all)"
affects: [49-18, 49-20]
tech-stack:
  added: []
  patterns: ["byte form is the core; &str form calls it (test_lookup, simulate_readlink, test_readdir give EINVAL on a raw name)", "bounded batch walk resumed after the name bytes of the last entry (scrub path pass, stats)"]
key-files:
  created:
    - crates/slicefs-cli/tests/raw_names_mount_tests.rs
    - scripts/docker-linux-test/raw-names.sh
  modified:
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/handlers.rs
    - crates/slicefs/src/fuse_callbacks.rs
    - crates/slicefs/src/scrub.rs
    - crates/slicefs/src/stats.rs
    - crates/slicefs-cli/tests/follow_tests.rs
    - scripts/docker-linux-test/run.sh
decisions:
  - "A scrub report shows a raw name with each non-UTF-8 byte as \\xNN (valid UTF-8 parts unchanged; UTF-8 names unchanged)"
  - "stats reads a directory in batches of 1,024 entries (DIR_BATCH), resumed after the last name bytes"
  - "The write path keeps refusing a non-UTF-8 name with EINVAL, also unlink, rmdir and the rename source (issue #555)"
  - "raw-names.sh runs in run.sh smoke and all (as tag-cache.sh), so CI runs it"
  - "Known limit of the scrub display: a backslash is not escaped, so a UTF-8 name with the text \\xff and a raw 0xff byte look the same in a report"
metrics:
  duration: "about 1 h 50 min"
  completed: 2026-12-12
estimate:
  tokens: 120000
  tasks: 3
actuals:
  tokens: 13348   # chars/4 of git diff 4ff7f329..4cfb5c91 (own commits, before the develop merge)
  tasks: 3
  commits: 19     # git rev-list --count 4ff7f329..HEAD; 6 first-parent (5 own + 1 merge), 13 came with the merge of develop (#553, 49-06)
plan_head_before: 4ff7f3292f42a317d01fbb6a652308e44991d179
plan_head_after: 4fba559f5f11b2f0d9c5b84844c7b9d494f9a73e
pr: 556
follow_up_issue: 555
crash_run: https://github.com/o2alexanderfedin/slicefs/actions/runs/49071442316
---

# Phase 49 Plan 15: raw byte names on the mount read path, scrub and stats Summary

A mount now looks up, lists (with a byte resume cursor) and reads raw byte names, and readlink gives raw target bytes (D-4 read path); a non-UTF-8 lookup name is no longer mapped to ""; scrub's path pass and stats walk directories through the byte API in bounded batches; the write path still refuses a new raw name with EINVAL (issue #555).

- PR: https://github.com/o2alexanderfedin/slicefs/pull/556 (base develop, head `4fba559f`, contains origin/develop `ff9f2c50`). Part of #281. Not merged. CI pending at the time of the report.
- Follow-up issue: https://github.com/o2alexanderfedin/slicefs/issues/555 "Writable mounts refuse new non-UTF-8 names".
- Crash run (optional, mode both, rounds 50, not waited for): https://github.com/o2alexanderfedin/slicefs/actions/runs/49071442316

## Commits (first parent)

| Task | Commit | Message |
|---|---|---|
| 1 RED | ff9c0bc3 | test(49-15): mount read path on raw names (RED) |
| 1 GREEN | 19fe88ac | feat(49-15): lookup, readdir and readlink on name bytes (D-4) |
| 2 RED | f52cefab | test(49-15): scrub, stats and the write limit on raw names (RED) |
| 2 GREEN | fd6967c4 | feat(49-15): scrub and stats on name bytes |
| 3 | 4cfb5c91 | test(49-15): Linux FUSE check of raw names |
| merge | 4fba559f | Merge remote-tracking branch 'origin/develop' (49-06, #553) |

## Tests

- `cargo test -p slicefs-cli --test raw_names_mount_tests --test mount_roots_tests --test scrub_report_tests` (after the develop merge): 4 passed, 11 passed, 15 passed.
- `cargo test -p slicefs --lib` (after the merge): 532 passed, 0 failed.
- `cargo test -p slicefs --no-fail-fast` (before the merge): 582 passed, 0 failed.
- `cargo test -p slicefs-cli --no-fail-fast` (before the merge): 75 test binaries, 1125 passed, 0 failed, 14 ignored.
- `RUST_STABLE=stable scripts/safety/clippy.sh` (after the merge): `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=35 tokens=144 result=ok`.
- `scripts/storage-inventory.sh --self-test` and `--gate`, `scripts/time-inventory.sh --gate`: exit 0.
- `cargo test --workspace` was not run as one command: the touched crates (slicefs, slicefs-cli) ran in full; the other crates are unchanged by this plan.

Docker (Linux FUSE, `SLICEFS_TARGET_VOL=slicefs-target-49-15 scripts/docker-linux-test/run.sh raw-names`, exit 0):

```
  tag-clone: ok
  tag-find: ok
  tag-ls: ok
  tag-cat: ok
  tag-cat-inner: ok
  tag-readlink: ok
  tag-stat-file: ok
  tag-stat-dir: ok
  tag-size: ok
  unmount: ok
  daemon-exit: ok
  branch-find: ok
  branch-ls: ok
  branch-cat: ok
  branch-cat-inner: ok
  branch-readlink: ok
  branch-stat-file: ok
  branch-stat-dir: ok
  branch-size: ok
  branch-new-utf8-name: ok
  branch-new-raw-name-refused: ok
  branch-no-raw-entry: ok
  unmount: ok
  daemon-exit: ok
```

`run.sh smoke` (mt-linux, dedup-probe, roots-smoke, tag-cache, raw-names): exit 0, 93 ok lines, no FAIL line.

## TDD Gate Compliance

- Task 1: RED ff9c0bc3 (byte signatures with the old behavior: `lookup_bytes` mapped a raw name to "" as before) failed on the assertion "lookup of the raw file: errno 2". GREEN 19fe88ac.
- Task 2: RED f52cefab: `scrub_and_stats_count_raw_names` failed ("stats: failed to walk metadata: invalid name: big\xff"), `scrub_names_a_damaged_raw_file` failed (the report had "unreadable metadata: directory (inode 1): invalid name: caf\xe9"). `a_write_of_a_raw_name_is_refused` passed at once: the refusal already existed; the test pins the stated limit through the new `write_name` seam. GREEN fd6967c4.
- Task 3: a script, no RED (the Linux check of the new behavior).

## Deviations from Plan

1. **[Rule 3] The raw tree of the Rust tests is made through the byte API, not by a seed.** The macOS file system refuses a non-UTF-8 name (EILSEQ), so a seed of a host folder cannot make it there. The tests start a writable branch mount in the process, write files under UTF-8 names, then move them to raw names with `link_name`/`unlink_name`, make the raw directory with `create_directory_name`, and set the raw symlink target with `content::put_all` + `set_manifest`; the unmount commits; `root clone --kind tag` makes the tag. The seed path itself is covered on Linux by `raw-names.sh`.
2. **[Rule 3] `handlers::write_name` added (plan: "write calls keep refusing").** A no-kernel test of the refusal needs a seam: all 10 name checks of the FUSE write callbacks (create, mkdir, mknod, symlink name and target, link, unlink, rmdir, rename old and new) now go through it. Behavior unchanged.
3. **Extra test `scrub_names_a_damaged_raw_file`** and the unit test `a_raw_name_is_shown_with_hex_escapes`: the path pass of scrub runs only after damage, so a clean scrub does not prove the byte walk.
4. **stats asserts through existing fields** (`refcount_distribution.unique`, `unique_content_bytes`): `StoreStats` has no file or directory count, and no field was added.
5. **`follow_tests.rs` changed** (not in `files_modified`): `readdir_handle` now gives name bytes, so its two callbacks convert.
6. **raw-names.sh also in `run.sh all`** (plan: smoke), as tag-cache.sh of 49-09, so CI runs it. It also checks a branch mount (read of the raw names, a new UTF-8 name works, a new raw name gives EINVAL).
7. **`test_readdir` gives EINVAL on a raw name** (it returns `String` names; no lossy conversion).
8. **`cargo test --workspace` not run as one command** (plan Task 3 step 4). The touched crates ran in full on `4cfb5c91` (before the develop merge); on the head `4fba559f` only the three named test binaries, `slicefs --lib`, clippy and the gates ran. The Rust raw-name tests ran only on macOS; Linux runs them first in CI.
9. **The write-refusal test is weak.** `a_write_of_a_raw_name_is_refused` proves the `write_name` function; its "tree did not change" assertion cannot fail. The real evidence is the 10 `write_name(` call sites in `fuse_callbacks.rs` and the Docker `touch` (create only).
10. **Process.** Branch `feature/49-15-raw-names-read` (owner prompt), not `feature/49-15-mount-raw-names` (plan). Crash run with rounds=50 (owner exec rules), not 10 (plan). No `agent-*` branch allow-list; STATE.md, ROADMAP.md and REQUIREMENTS.md not updated (plan rule 1 and owner rules); this SUMMARY is in the main checkout and not committed.

## Open row of 49-05

The `&str` name calls in `mount.rs` (3) and `commit_timer.rs` (1) that 49-05 marked "49-15 likely" are in `#[cfg(test)] mod tests` with fixed UTF-8 names: no move needed.

## Known limit (issue #555)

A writable mount refuses a non-UTF-8 name with EINVAL in create, mkdir, mknod, symlink (name and target), link, rename (both names), unlink and rmdir. So a raw name from a seed cannot be removed or renamed on a writable mount. A fix needs byte names in the handlers, the write log records (`oplog.rs`, `String` names) and the replay.

## Known Stubs

None.

## Issues filed

- #555 (follow-up for the write path). No flake was seen.

## Threat Flags

None beyond the plan. T-49-34 is mitigated and tested (lookup on bytes; `b""` gives ENOENT, also through the handler). T-49-35: readdir replies only stored names, which `check_name_bytes` of 49-05 checked at creation.

## Self-Check: PASSED

- Checked at report time: `raw-names.sh` mode 100755 in git; the head contains origin/develop `ff9f2c50`; worktree clean.

- FOUND: crates/slicefs-cli/tests/raw_names_mount_tests.rs (`fn a_mount_reads_raw_names`: 1), crates/slicefs/src/filesystem.rs (`fn lookup_bytes`: 1), scripts/docker-linux-test/raw-names.sh.
- Acceptance greps: `handle_lookup(&fs, parent, name_str)` in fuse_callbacks.rs: 0; `list_directory` in stats.rs: 0; `raw-names.sh` in run.sh: 3.
- FOUND commits ff9c0bc3, 19fe88ac, f52cefab, fd6967c4, 4cfb5c91, 4fba559f on the PR head.
