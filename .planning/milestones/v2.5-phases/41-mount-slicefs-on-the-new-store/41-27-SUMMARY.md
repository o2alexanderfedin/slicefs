---
phase: 41-mount-slicefs-on-the-new-store
plan: 27
subsystem: test-harness, chunk-store
tags: [limits, peak-rss, open-time, file-writer, real-mount, INT-07]
requires: [41-25, 41-26]
provides:
  - "scripts/docker-linux-test/limits.sh dir|versitygw|verdict (run.sh limits)"
  - "chunk-store FileWriter: a streaming file holds less than max + 1 MiB; a clone shares the full blocks"
  - "41-LIMITS.md section Real mount (plan 41-27): the first (failed) result, the cure and the verdict"
affects: [41-28]
key-files:
  created:
    - scripts/docker-linux-test/limits.sh
  modified:
    - crates/chunk-store/src/file.rs
    - crates/object-core/src/lib.rs
    - crates/storage-engine/src/lib.rs
    - crates/slicefs-cli/src/filesystem.rs
    - crates/chunk-store/tests/file_writers_memory.rs
    - crates/chunk-store/tests/profile_tests.rs
    - scripts/docker-linux-test/run.sh
    - docs/design/chunk-store.md
    - .planning/phases/41-mount-slicefs-on-the-new-store/41-LIMITS.md
status: complete
actuals:
  tokens: 12200   # chars/4 over git diff plan_head_before..plan_head_after of crates, scripts and docs (about 48,900 chars)
  tasks: 3
  commits: 5      # measured: git rev-list --count plan_head_before..plan_head_after (this SUMMARY commit follows)
plan_head_before: 423d24f6c93bf53b5e8f8f1f37bb27a378cfc3c5
plan_head_after: 9f075a75fdfbac6c154e67902d9d91416abe099f
---

# Phase 41 Plan 27: Limits on the real mount

The first measurement of the real mount FAILED the owner limit. 8 files written at the same time with 16 MiB chunks peaked at 684 MiB (limit 512 MiB). The cause was found and cured in `FileWriter`; the limit was not changed. After the cure, `limits.sh verdict` gives `LIMITS VERDICT PASS` on all 5 runs of 10 GiB and on both Boost runs. The local index cache stays deferred. Branch `feature/41-27`. The PR is not merged here.

## What was built

1. **Task 1 (tracer), 57246e7.** `limits.sh dir`: one container, release build, seed, mount, write `LIMITS_GIB` GiB as `LIMITS_FILES` files with `LIMITS_WRITERS` at the same time through the FUSE mount, unmount, drop the page cache of every file of the store (`dd iflag=nocache count=0`; `fincore` checks that it worked), then time `slicefs mount` to a ready mount point and one read; the data is read back and compared (first and last file). `run.sh limits` calls it. `VmHWM` of the daemon is read after the write, in the unmount wait, and after the open.
2. **Task 2.** `limits.sh versitygw` (pinned VersityGW image read from `emulator.sh`, private network, `--local-dir`) and `limits.sh verdict` with `--self-test` (good input, an open time of 12 s, exactly 512 MiB, a failed Boost run, a missing file, a 1 GiB result, a wrong writer count, a `FAILED` line: exit codes 0, 1, 2).
3. **Task 3 and the cure.** The verdict decides the plan. The first run failed (see below), so the cure went in before the PR (the plan says to plan a gap plan; the owner order of this run says to find and cure the cause).

## The failed limit and its cause

First result (10 GiB, directory store, profile 1M/4M/16M, 8 files at the same time), copied from the script output:

```text
LIMITS backend=dir profile=1M/4M/16M writers=8 store_gib=10 open_s=0.19 write_peak_rss_mib=684 open_peak_rss_mib=15 files=8 open_warm_s=0.15 write_s=65 page_cache=dropped
```

Trace of the daemon (`LIMITS_TRACE=1`, 5 GiB): peak 657 and 668 MiB, three mappings of about 65 MiB (packs, 192 MiB in all, owner-fixed) and about ten of 32 MiB. Cause: `SliceFsFilesystem::stream_step` clones the stream of a file at each write step (D-02: the step runs with the cell unlocked and installs its result only if the stream did not change). The `FileWriter` buffer was up to 2 x max (32 MiB at 16 MiB chunks), so each file held the buffer and its clone: 8 x 2 x 33 MiB, plus 3 packs. The 41-25 test wrote through `FileWriter` directly, with no write steps, so it did not see this (it measured 490 to 494 MiB with 18 MiB of room).

Cure (`fix(41-27)`, 0fca92d), in `chunk-store/src/file.rs`:

- The buffer is a list of 1 MiB blocks (`Arc<Vec<u8>>`). A clone shares the full blocks and copies the last one only (1 MiB at most; at most 64 KiB at the default profile, as before).
- A chunk is cut as soon as `max` bytes are held (`ChunkProfile::first_len`, new in `object-core`: the first chunk of FastCDC ends within `max` bytes, so no later byte moves it). The buffer is less than `max` + 1 MiB (about 17 MiB), not 2 x max, and no byte is scanned twice.
- A chunk above 1 MiB (`storage_engine::BIG_OBJECT`, now `pub`) lies in more than one block, so it is copied to one process-wide scratch buffer, held during the `put` (as the engine compresses big objects one at a time). A chunk in one block is hashed in place, with no copy.
- No `unsafe`, no change to `Tuning`, `seals_in_flight`, pack size or the 512 MiB limit.

Tests (in `file.rs`): `the_key_is_the_key_of_the_whole_data_for_any_write_sizes_and_steps` (3 profiles, random piece sizes, clone-push-install at each step, zero runs longer than max; the key equals the key built from `profile.ranges` of the whole data), and `a_clone_shares_the_full_blocks_and_a_writer_holds_at_most_max_and_a_block`. Mutation check: cutting at `max / 2` makes the first test fail (`4/8/32 KiB pieces of 7`); the file was restored.

## Results after the cure (Linux, Docker, release build, 10 GiB each)

| Run | open_s (cold) | write peak RSS | open peak RSS | write_s |
|---|---|---|---|---|
| dir, default profile, 1000 files, 1 writer | 1.15 | 86 MiB | 18 MiB | 183 |
| VersityGW, default profile, 1000 files, 1 writer | 1.33 | 98 MiB | 32 MiB | 272 |
| dir, 1M/4M/16M, 1000 files, 8 writers | 0.22 | 246 MiB | 16 MiB | 58 |
| dir, 1M/4M/16M, 8 files, 8 writers | 0.19 | 319 MiB (before: 684) | 15 MiB | 54 (before: 65) |
| VersityGW, 1M/4M/16M, SHA-256, 8 files, 8 writers | 0.45 | 327 MiB | 28 MiB | 169 |
| Boost, VersityGW (m1 / m2) | remount 1.03 s | 151 / 57 MiB | | |
| Boost, RustFS (m1 / m2) | remount 0.81 s | 151 / 57 MiB | | |

Open time is a cold open (page cache of the store dropped; `page_cache=dropped` in every line); the warm numbers are in `41-LIMITS.md`. `LIMITS VERDICT PASS` (copied output in `41-LIMITS.md`). Biggest peak 327 MiB, 185 MiB below the limit.

**Speed against QUAL-02.** Phase 41 has no baseline run for QUAL-02 (the Phase 37 baselines are deferred to before Phase 43), so there is no median or p99 number to compare. I measured the thing that changed, `FileWriter` write speed in release, old code (develop 423d24f) against new, 256 MiB of noise, 3 repeats each, median MiB/s, on a noisy VM (two runs of each build):

| Case | old | new |
|---|---|---|
| default profile, 128 KiB writes, no clone | 84, 177 | 150, 166 |
| default profile, 128 KiB writes, clone at each step | 72, 173 | 159, 158 |
| default profile, 4 KiB writes, clone at each step | 92, 117 | 137, 133 |
| 1M/4M/16M, 1 MiB writes, clone at each step | 69, 68 | 287, 306 |

The old default-profile numbers spread (72 to 177) more than the gap to the new ones, so the result is "no loss at the default profile, within noise". At 16 MiB chunks the new code is about 4 times faster (the old code copied up to 33 MiB at each 1 MiB write step). A mount-level A/B at the default profile (4 GiB, 4 files, 1 writer) gave 122 and 86 s (old) against 96 and 150 s (new): the run is bound by the shell that makes the data, not by the mount, so it says nothing. No QUAL-02 median/p99 claim is made.

## Gates

- Host `cargo +1.100.0 test --workspace --no-fail-fast`: 2251 passed, 0 failed, 29 ignored (41-26: 2249; +2 new tests).
- Docker `run.sh all`: 2365 passed, 0 failed, 29 ignored, FUSE smoke scripts exit 0. The first `all` run stopped at `commit_timer::tests::a_timed_commit_holds_the_gate_for_a_small_part_of_the_commit` (gate held 46.9 ms of a 183.8 ms commit; the test needs less than a quarter, 45.9 ms): a timing test with no stream content (empty files), it passed on the host and in the second `all` run. I did not change it.
- Docker `run.sh verify`: `ok kill-remount 170 ms`, `ok follow`, `RESULT verify-phases: PASS`, `RESULT panic-replay: PASS`, daemon VmHWM 104 MiB (cap 512 MiB).
- Coverage `COVERAGE_FLOOR=95.00 run.sh coverage`: workspace 95.20 (merged 95.20), `floor=95.00 result=ok`.
- `scripts/safety/clippy.sh` and `--features s3`: `result=ok`, `UNSAFE files=35 tokens=137 result=ok`. `fault-ledger.sh --strict`: `LEDGER ok rows=22 kept=20 retired=2 pending=0`. `check-daemon.sh`: `DAEMON ok`.
- `emulator.sh test versitygw` and `test rustfs` (macOS host lane, S3 code is not changed but the writer is on its path): both PASS. The macOS peak numbers in them (`S3BIG peak_rss_mib` 869 and 877) are macOS numbers: macOS keeps freed blocks, the 512 MiB bound is asserted on Linux only.

## Deviations from Plan

**1. [Rule 1 - Bug] Code changed in a "no code" plan.** The plan says a failed limit gives a gap plan and no code in this plan (and `git diff origin/develop -- crates` must be empty). The run order said to find and cure the cause, so the cure is here. The acceptance check `git diff --exit-code --stat origin/develop -- crates` therefore does not hold: crates changed in `chunk-store`, `object-core`, `storage-engine` (one `pub use`) and a comment in `slicefs-cli`.
**2. [Rule 2] Verdict inputs added.** The verdict also needs `dir-1M-4M-16M-f8` (8 files, 8 writers, 16 MiB chunks) and `versitygw-1M-4M-16M-sha256-f8` (the case that the owner order names: real mount on S3, SHA-256). The plan's 1,000 files of about 10 MiB hardly fill a 16 MiB chunk, so only the 8-file runs show the worst case. Names carry `-f<files>`, `-<hash>` and `-g<gib>`.
**3. Cold open.** The plan times the open once. The script drops the page cache first (and also times a warm open: `open_warm_s`). `open_s` is the cold one.
**4. Trace.** `LIMITS_TRACE=1` (not in the plan) prints the memory of the daemon and its biggest mappings; it found the cause.
**5. Task commits.** Tasks 1 and 2 share `limits.sh`, which was written whole in the first commit (the versitygw and verdict modes are in it); a second commit adds the hash, the trace and the new verdict input. The tracer rule (run the expansion after a green proof) was met: the 1 GiB run passed before the 10 GiB runs.
**6. Docs.** I called `af:plain` (and `af:writing-plainly`) with the exact text of the `chunk-store.md` paragraph; I used the rewrite it returned. The prose of the `41-LIMITS.md` section is mine, written to ASD-STE100 by hand (short sentences, no `-ing` forms, no perfect tenses); the result lines are copied by command, not typed.
**7. Branch and commit rules.** Branch `feature/41-27` (the order), not `feature/41-27-limits`. The `agent-*` name check of the commit protocol was skipped (as in 41-21 to 41-26). The commit trailer is `Claude Opus 5.5` (owner rule). The PR is not merged (the order overrides the plan). `ROADMAP.md` and `STATE.md` are not edited (the order).
**8. Docker volumes.** The runs used the private target volume `slicefs-target-41-27` (removed at the end) and per-run data volumes and networks that the script removes.

## Known Stubs

None.

## Not done

- **Linux run of the 41-25 test `sha256_16mib_chunks_on_s3_stay_below_512mib`** (the `FileWriter` path with the new code). The real-mount runs on S3 (SHA-256, 8 files) give 327 MiB, so the margin is clear, but the Linux number of that test with the new code was not re-measured.
- **`splice` still uses its own window of 2 x max** (`chunk_store::file::splice`, rebase of an overlay at 16 MiB chunks: random writes in a big file). It is not on the sequential-write path that the limits measure. Not measured.
- **Real disk, real S3, RustFS in `limits.sh`.** Only the directory backend and VersityGW; the open time is for a virtual block disk (page cache dropped in the guest; the host of the VM may still cache).
- **A mount-level QUAL-02 number.** See above: no baseline exists in this phase.
- **The `commit_timer` test is timing sensitive** (it failed once in 3 runs on a loaded VM); not changed.
- CI: the `limits` mode is by hand and not in CI (it writes 10 GiB).

## Threat Flags

None. T-41-51: numbers come from `VmHWM` of the daemon and a timed mount in Linux Docker; the verdict is a script with a self-test; its output is copied, not typed; a missing or wrong input exits 2. T-41-SC: the emulator image is pinned by digest (read from `emulator.sh`).

## Self-Check: PASSED

- `scripts/docker-linux-test/limits.sh` exists; `grep -c VmHWM` is 1 or more; `grep -c 'LIMITS VERDICT FAIL'` is 1 or more.
- `grep -c 'store_gib=10 ' target/limits/dir.result` is 1; `grep -c 'profile=1M/4M/16M writers=8 store_gib=10 ' target/limits/dir-1M-4M-16M.result` is 1; `grep -c 'store_gib=10 ' target/limits/versitygw.result` is 1.
- `grep -c '^LIMITS VERDICT' 41-LIMITS.md` is 1; `limits.sh verdict --self-test` prints `LIMITS self-test ok`; `limits.sh verdict` exits 0.
- Commits 57246e7, 0fca92d, d7c667d, 43f0637 and 9f075a7 are in `git log`. No `slicefs-limits` container, network or volume is left.
