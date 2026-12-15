---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: 11
subsystem: slicefs (seed), slicefs-cli tests, docker-linux-test
tags: [seed, D-4, Q-49-2, OBJ-04, OBJ-07, spill-map, extsort, hard-links, raw-names]
status: complete
requires:
  - "49-05: create_directory_name, link_name, lookup_name (byte names)"
  - "49-07: SeedOptions, run_seed_opts"
  - "49-08: SpillMap, tar::tree::rdev_numbers"
provides:
  - "seed::SeedOptions { scratch, name_budget, link_budget } (new fields; defaults DEFAULT_NAME_BUDGET = 65,536 names, DEFAULT_LINK_BUDGET = 64 MiB, scratch = temp_dir()/slicefs-seed)"
  - "seed::SeedStats (returned by run_seed_opts)"
  - "seed::stored_rdev(host st_rdev) -> Result<u32, (major, minor)> (Q-49-2 form)"
  - "scripts/docker-linux-test/run.sh seed-root"
affects: [49-14, 49-16, 49-17, 49-20]
tech-stack:
  added: []
  patterns: ["explicit stack walk; per-level names in RAM up to a budget, else an extsort file of 256-byte records (name, 0 padding, length byte)", "SpillMap<16, 8> of (dev, ino) -> stored inode for nlink > 1"]
key-files:
  created:
    - crates/slicefs-cli/tests/seed_facts_tests.rs
  modified:
    - crates/slicefs/src/seed.rs
    - crates/slicefs-cli/tests/seed_existing_tests.rs
    - scripts/docker-linux-test/run.sh
    - scripts/storage-inventory.sh
decisions:
  - "A directory's mtime is also its ctime (as the root of 49-07); files, symlinks, FIFOs and devices keep ctime 0 (as files had before)"
  - "Stored nlinks = count of names in the stored tree (start 1, +1 per map hit), not the source nlink()"
  - "A device number that does not fit the stored form (major > 4095, minor > 1048575; a macOS minor has 24 bits) stops the seed with the path; no truncation"
  - "Scratch default = std::env::temp_dir()/slicefs-seed (no public scratch accessor of the store; same choice as 49-08)"
  - "The socket note goes to stderr: 'seed: skipped N socket(s)' (stdout keeps the tag line)"
  - "Tests make FIFOs and devices with the mkfifo and mknod tools, so the test file has no unsafe code"
metrics:
  duration: "about 1 h 45 min (first commit 19:44 local after about 40 min of reading and builds; merge commit 20:06; then tests, PR and SUMMARY)"
  completed: 2026-12-12
estimate:
  tokens: 120000
  tasks: 3
actuals:
  tokens: 12300   # chars/4 of git diff cb088da0..6d5cd7ca (own commits, before the develop merge)
  tasks: 3
  commits: 18     # git rev-list --count cb088da0..HEAD; 9 first-parent (8 own + 1 merge), 9 came with the merge of develop (#552)
plan_head_before: cb088da08a97edaea4b7f6ca4263b6757e6f3c17
plan_head_after: 1a4d0e1f3f6c644ba4861c2a43879f1856e726b0
pr: 554
crash_run: none
---

# Phase 49 Plan 11: the seed keeps file facts (D-4) Summary

The seed walk now follows D-4: lstat below the source root (a symlink is stored as a symlink with its target bytes), hard links as one inode with more links (SpillMap of (dev, ino)), directory mtimes set after the last child, raw byte names, FIFOs, devices by the Q-49-2 rdev rule, and sockets skipped with a note; an explicit stack walk sorts a huge directory in scratch files, so RAM does not grow with the entry count of a directory and the root ID does not depend on the budget.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/554 (base develop, head `1a4d0e1f3f6c644ba4861c2a43879f1856e726b0`, contains origin/develop `b31956e1`). Part of #281. Not merged.
- Crash run: not dispatched. It is optional (owner, 2026-12-10); the exec rules name it for lease/GC/journal/commit/shutdown/store wiring/mount/pool code, and this plan changes only the seed walk.
- Task 3: done (Q-49-2 answered in 49-OWNER-DECISIONS).

## Commits (first parent)

| Task | Commit | Message |
|---|---|---|
| 1 RED | a3741ec4 | test(49-11): the seed keeps symlinks, raw names and dir mtimes (RED) |
| 1 GREEN | 50933d39 | feat(49-11): the seed follows D-4 for symlinks, names and dir mtimes |
| 2 RED | 22c4ca0b | test(49-11): hard links, FIFOs, sockets and a huge directory (RED) |
| 2 GREEN | b404e2d5 | feat(49-11): hard links, FIFOs, and a bounded seed walk (D-4) |
| 3 RED | e7fe4513 | test(49-11): devices by the rdev rule of Q-49-2 (RED) |
| 3 GREEN | ae2213c6 | feat(49-11): devices in the seed (Q-49-2) |
| gate fix | ec90ee01 | test(49-11): no unsafe word in the seed facts tests |
| docs | 6d5cd7ca | docs(49-11): the seed module text names the D-4 walk and the budgets |
| merge | 1a4d0e1f | Merge remote-tracking branch 'origin/develop' (#552) |

## Seed options struct (for plan 49-14)

```rust
pub struct SeedOptions {
    pub hash, profile, salt, lines, name, dedup_from, hooks,   // 49-07
    pub scratch: Option<PathBuf>,      // None: std::env::temp_dir()/slicefs-seed
    pub name_budget: Option<usize>,    // None: DEFAULT_NAME_BUDGET = 1 << 16 names per open level
    pub link_budget: Option<usize>,    // None: DEFAULT_LINK_BUDGET = 64 MiB of the hard-link map
}
pub fn run_seed_opts(..) -> SeedResult<SeedStats>;
pub struct SeedStats { files, dirs, symlinks, fifos, devices, hard_links, sockets, names_in_ram_high_water, name_spills, links: SpillStats }
```

`SeedOptions` still derives `Default`; the budgets are `Option` so that `..SeedOptions::default()` keeps the defaults. No new CLI flag.

## Tests

- `cargo test -p slicefs-cli --test seed_facts_tests` (macOS): `test result: ok. 5 passed; 0 failed; 1 ignored` (device test ignored: needs root). The raw-name case is skipped on APFS with a NOTE line (APFS gives EILSEQ for `caf\xe9`).
- `scripts/docker-linux-test/run.sh seed-root` (Linux, root, `SLICEFS_TARGET_VOL=slicefs-target-49-11`):
  ```
  running 6 tests
  ......
  test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.92s
  ```
  A separate Linux run of the tracer with `--nocapture` printed no NOTE line, so the raw-name case ran there. The Linux `stored_rdev_at_the_field_edges`: `ok. 1 passed`.
- `cargo test -p slicefs-cli --test seed_facts_tests --test seed_existing_tests` (Task 2 verify): 8 passed and 5 passed.
- At the merged head 1a4d0e1f: `cargo test -p slicefs --no-fail-fast`: 581 passed, 0 failed (11 test binaries and doctests). `cargo test -p slicefs-cli --no-fail-fast`: 75 test binaries, 1121 passed, 0 failed, 14 ignored.
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=35 tokens=144 result=ok` (run before the docs-only commit and the develop merge).
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0 (also after the merge). `scripts/time-inventory.sh --gate`: exit 0 at the PR head.
- CI of PR #554 at the time of the report: Release scripts pass; Linux (Docker) and macOS pending (not waited for).
- `cargo test --workspace` was not run as one command. The touched crates (slicefs, slicefs-cli) were run in full; the other crates are unchanged by this plan.

## TDD Gate Compliance

- Task 1: RED a3741ec4 failed on the assertion "the link is stored as a symlink: mode 40755" (the seed followed the link). GREEN 50933d39.
- Task 2: RED 22c4ca0b (stub fields and `SeedStats::default()`) failed 4 tests on assertions (`(4, 6)` inodes for hard links, missing socket note, `name_spills`, `links.spills`). GREEN b404e2d5.
- Task 3: RED e7fe4513 (`stored_rdev` stub `Err((0, 0))`): the unit test failed on `Err((0, 0))` vs `Ok(0)`; the Docker root run failed on `stats.devices` 0 vs 2. GREEN ae2213c6.

## Deviations from Plan

1. **[Rule 3] `seed-root)` runs `-- --include-ignored`, not `-- --ignored`.** The macOS temp volume refuses non-UTF-8 names, so the raw-name case of the tracer must run on Linux too; `--include-ignored` runs the whole file as root (6 tests).
2. **[Rule 3] `seed_existing_tests.rs` changed** (not in `files_modified`): `run_seed_opts` now returns `SeedStats`, so its `Result<(), String>` field needs `.map(drop)`.
3. **[Rule 3] `scripts/storage-inventory.sh`** (not in `files_modified`): the walk functions (`run`, `list`, `entry`, `link_key`, `seed_symlink`, `special_inode_meta`, `set_dir_mtime`) and the `use std::os::unix::fs::` line are classified as the source tree of a seed (not-storage).
4. **FIFO and device fixtures use the `mkfifo` and `mknod` tools**, not libc calls: no `unsafe` in the test file, so `docs/design/unsafe-review.md` needs no new entry. Commit ec90ee01 removed the word from a comment (the count gate counts comments).
5. **"High-water count ≤ 100 plus one run"** is asserted as `names_in_ram_high_water <= 100` with `name_spills >= 1`. The count covers the names in open levels and the sorter buffer; the fixed merge read buffers of extsort (fan-in × 64 KiB) are not names and are not counted. A structural counter, no `static` allocator (plan rule 3).
6. **Directory mtime** is set with `modify_inode` when the level ends (after its last child), and the directory ctime takes the same value, as the root of 49-07 does.
7. **Crash run not dispatched** (optional by owner rules; no lease/GC/commit code). **`cargo test --workspace` not run as one command**; see Tests.
8. **Process**: branch `feature/49-11-seed-facts` (owner rules, not the executor `agent-*` allow-list); STATE.md, ROADMAP.md and REQUIREMENTS.md not updated (plan rule 1); this SUMMARY is in the main checkout and not committed (owner rules).

## Open decision: the scratch default (for 49-14 and 49-17)

The default scratch folder `std::env::temp_dir()/slicefs-seed` is reversible, but it has three known costs:
- On a Linux host that many users share, the first user makes the fixed folder; a second user's seed that spills can fail with a permission error.
- Where `/tmp` is tmpfs, the sort runs of a huge directory stay in RAM.
- Nothing removes the runs that a crash leaves (the store's own scratch `local/scratch` is cleaned at a writable open).
The store's scratch folder is set per backend (`backend::Parts::scratch`) and has no accessor that the seed can use in one line, so this plan keeps the 49-08 choice. A later plan can pass the store scratch (or a per-user folder) through `SeedOptions::scratch`.

## Known Stubs

None.

## Issues filed

None. No flake was seen.

## Threat Flags

None beyond the plan. T-49-23 (symlink out of the source) is mitigated and tested with a link to an outside folder; T-49-24 (huge directory, many hard links) is mitigated by the scratch sort and the SpillMap with high-water tests; T-49-25 is covered by `check_name_bytes` and a name-length check in `name_record`.

## Self-Check: PASSED

- Measured at the PR head 1a4d0e1f:
- FOUND: crates/slicefs-cli/tests/seed_facts_tests.rs (`fn a_seed_keeps_symlinks_links_mtimes_and_raw_names`: 1, `fn a_huge_directory_is_sorted_in_scratch`: 1), crates/slicefs/src/seed.rs (`to_string_lossy`: 0, `symlink_metadata`: 1, `Symlinks and other special files are skipped`: 0, `SpillMap`: 3), `seed-root)` in run.sh: 1.
- FOUND commits a3741ec4, 50933d39, 22c4ca0b, b404e2d5, e7fe4513, ae2213c6, ec90ee01, 6d5cd7ca, 1a4d0e1f on the PR head.
