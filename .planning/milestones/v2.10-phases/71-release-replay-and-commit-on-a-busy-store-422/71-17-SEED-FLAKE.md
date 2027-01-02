# 71-17: the seed flake of the coverage job (PR #893)

Short answer: the cause is in the product and in the rig. The product fix is in `seed.rs` only. The engine rule is unchanged: each wait for an upload still has its own stall limit (71-03). The task asked that a later wait does not restart its stall. The fix removes the later waits of a failed build instead: after a failed build, the seed and the import start no new wait. To carry the start of a stall from one wait to the next is an engine decision for the owner (see "Limits and questions").

## The failure

- Run 52655441301 (safety.yml, coverage job, cargo llvm-cov + nextest), head 49e4cbbf.
- `busy_exit_codes::seed_on_a_busy_store_exits_75` failed at line 547: "the seed gave up after 14.85s, not at the stall limit 7s". The exit code was 75. The bound was `STALL <= took <= 2*STALL` on the ManualClock.
- The error of the seed was the stall error of `f000` ("no pack upload of the store ended for 7 s"). The test ran 0.158 s of real time.
- 14.85 s = 15 s - 0.15 s. The hook arms at the 150 ms hand-back deadline of its last put. The command ended at 15 s, that is, at the end of a second stall limit.

## Root cause: two causes together (AND-gate)

Both causes were necessary for 14.85 s. Each one is fixed.

### 1. Product: a failed seed or import starts new store waits

On a store that makes no progress, the seed gave up only after three stall limits, and an import after two. Each new wait has its own stall limit by the engine rule of 71-03 (D-01: one stall for each wait, from its first turn). The progress snapshot (`progress_at`, #853) is correct. The cause is that the failed build starts the waits at all:

- A worker took the next file after its own busy error, because only the apply thread set `stop`, and only when it came to the failed file in walk order. The put of that next file waited a new stall limit.
- `finish` closed the front after a failed build. `ChunkStore::close` flushes the objects of the build. That flush waited a new stall limit. The build publishes nothing, so this flush has no use.

Evidence (`71-17-nofree-all.log`: the old rig, but the disk stays held for the whole command):

| test | waits | end of the command |
|------|-------|--------------------|
| seed | worker stalls at 8 s; new worker waits from 8 s stall at 15 s; `flush_turn` of the close 15 s to 22 s | 21 s after the arm |
| import (with and with no `--tar-view`) | put stall at 8 s; `flush_turn` of the close 8 s to 15 s | 14 s |
| import `--tar-view` of one directory | the same | 14 s |
| root commit on a mount | one flush wait 1 s to 8 s, then the retry gives up | 7 s |

The import gave exactly 14 s = 2 * STALL. So the old bound (`<=`) let it pass.

### 2. Rig: the old rig hid cause 1, and it had a race of its own

- The old rig ended the hold of the disk at the first give-up. Then the later waits of cause 1 met a free disk, and the store made progress in real time.
- After that free, the rig moved the clock while the released uploads were not yet counted in `Store::progress` (the gap of #851: the write ends in the backend, and the count comes later on the upload thread, off the clock). So a later wait of cause 1 could see no progress for 7 s of the clock and stall a second time.
- One `advance(STEP)` went on past the arm of the hook (0.15 s to 1 s). So `took` got 0.85 s more (`71-17-rig-7.85s.log`).
- The rig moved the clock when one thread of the command waited. A worker that still did real work then started its first wait late.

Local loops of the old rig (70 runs, loaded host): took 7 s (63 runs), 7.85 s (6), 10 s (1). The 10 s run (`71-17-rig-10s.log`): after the free at 8 s, two new worker waits started at 8 s, and the clock moved 8 s, 9 s, 10 s, 11 s while the released uploads ended at 8 s and 11 s.

## The fix

| commit | change |
|--------|--------|
| b955c741 `test(71-17)` | The rig of `on_a_busy_front` keeps the disk held until the command returns (the hook keeps a clone of the front, so the drop of the front, which waits for the held uploads, is not in the command). It moves the clock only while the expected waiters of the command wait (the 4 workers of the seed, now `jobs: Some(4)`; the one thread of an import), and at most to the next deadline. The helpers of the hook have a name and do not count as waiters. The bound is now exact: `took == STALL`, and only the first waits gave up (`busy.slot_wait` grew by the number of first waits). |
| bf6e56f7 `fix(71-17)` | `seed.rs`: a worker drops each job after the first file that failed (`failed_at`, the least job number of a failed file). `finish` does not close after a failed build: the drop of the front gives the lease back with no flush. |
| 518f448c `test(71-17)` | `seed_parallel_tests::a_file_error_stops_the_seed` checks that the failed seed leaves no lease record (a guard of the drop path; the rig of busy_exit_codes keeps a clone of the front, so it does not see that drop). An import shares `finish` and `new_root`, but no import test checks the lease record. |

Why the apply thread never waits for a dropped job: one channel gives the jobs in walk order, and the workers take them under one lock. So each job before a failed one was taken before the failed one. A taken job with a number at or below `failed_at` always runs and sends its result. The apply thread stops at the first failed file in walk order, which is at or below `failed_at`, so it never needs a later job. The seed still reports the first failed file in walk order, so the busy type and exit 75 stay.

The engine is not changed. The rule "one stall for each wait" of 71-03 stays.

The helpers of the hook wait in their own held pack writes, on all hosts: `storage_engine::tasks::enabled()` is false by default (`SLICEFS_IO_MIB` is not set in CI), so a small pack uploads on the thread of its put. So no helper hands back on the clock after the arm, and `busy.slot_wait` counts only the waits of the command. With `SLICEFS_IO_MIB` set, the helpers could hand back after the arm and add to that count.

## Proof

### Red first (`71-17-red.log`)

The committed test on the product of 49e4cbbf:

- seed: 28 s, 8 give-ups (red)
- import: 14 s, 2 give-ups (red)
- import `--tar-view` of one directory: 14 s, 2 give-ups (red)
- root commit: 7 s (green, no change)

The seed shows 28 s, not the 21 s of the DBG run. After the first give-up the new rig moves the clock with one waiter, so the workers take the next files in more rounds, and each round adds one stall limit.

### Mutations (`71-17-mutations.log`)

| mutation | result |
|----------|--------|
| M1: `finish` closes (and so flushes) a failed build again | red: seed 14 s with 5 give-ups; both imports 14 s with 2 |
| M2: `work` does not record the failed file (`failed_at` stays `u64::MAX`) | red: seed 14 s, 14 s, 21 s in 3 runs (6 to 8 give-ups); the imports stay green (an import has no workers) |
| M3: `finish` keeps the lease of a failed build at the drop (`keep_lease_at_drop(true)`) | red: `seed_parallel_tests::a_file_error_stops_the_seed` ("the failed seed left a lease record") |

The 71-15 mutations that these tests kill (WR-02, WR-03), again on the new rig (HEAD 3f4c71ec). The exact text of X7-X10 was not kept in 71-15, so each one is written again from its name:

| mutation | result |
|----------|--------|
| X7c: the seed file error is text only (no `StepFailed` source) | red: seed exit 1 (at 7 s) |
| X8c: the error of the tar view finish is text only | red: import `--tar-view` of one directory exit 1 |
| X9c: the member data error keeps only text as its source | red: import exit 1 |
| X10c: `is_busy_error` does not look through `TarError::Io` | red: import `--tar-view` of one directory exit 1 |

Each mutant failed at the exit-code assert within one run of about 0.1 s. None ended at the 60 s event bound or at `HOLD_CAP`. The source tree was clean after each one.

### Rig proof (`71-17-rig-proof.log`)

Temporary knobs, not committed: `DBG_UPLOAD_DELAY_MS` sleeps in `Core::upload` after `write_pack`, before the count of the upload end (it widens the gap of #851). `DBG_OPEN_DELAY_MS` sleeps in `before_open` of `f002` (a worker that starts late). `DBG_RIG_NEED1` and `DBG_RIG_FULLSTEP` give back the step rules of the old rig.

| rig | product | knob | result |
|-----|---------|------|--------|
| new | fixed | upload delay 30 ms | 7 s in 5 of 5 |
| new | fixed | open delay 200 ms | 7 s in 5 of 5 |
| new, but step with one waiter | fixed | open delay 200 ms | 14 s, 14 s, 14 s, 14 s, 21 s (red) |
| new, but step a whole second | fixed | none | 7.85 s in 1 of 5 (red) |
| old | old (49e4cbbf) | none | 7 s in 6 of 6 |
| old | old (49e4cbbf) | upload delay 30 ms or 100 ms | 14 s to 28 s in 12 of 12 (10 runs above the old bound of 14 s) |
| old | fixed | upload delay 30 ms or 100 ms | 7 s to 14.85 s; one run gave the CI value 14.85 s (red) |

So the forced delay makes the old rig fail and the new rig pass. The fix of the product alone does not fix the old rig.

### Loops (`71-17-loops.log`)

Debug build on the fixed head, macOS host with load average 37 to 53 on 32 cores:

- `seed_on_a_busy_store_exits_75`: 300 runs, 12 in parallel: 300 passed, each at 7 s with 4 give-ups.
- Four loops at the same time: seed 200 runs (16 in parallel), import 150 runs (12 in parallel, 300 imports), import `--tar-view` of one directory 150 runs (12 in parallel), root commit 60 runs (6 in parallel). 0 failed. Each one at 7 s.

### Linux (`71-17-linux.log`)

`scripts/docker-linux-test/run.sh cli-test busy_exit_codes --nocapture`, 15 runs on 518f448c (debug build, OrbStack Linux VM, the 4 tests in parallel in each run): 15 of 15 passed. Each seed gave up at 7 s with 4 give-ups, each import at 7 s with 1, and the root commit at 7 s.

Not run: the instrumented build of the CI coverage job (`run.sh coverage`). The new rig does not depend on speed: the clock moves only while the expected waiters wait, and no upload ends while the disk is held. The forced delays of the rig proof stand in for a slow build.

### Suites (`71-17-suites.log`)

The 101 sets of `slicefs` and `slicefs-cli` (the sets of 71-16 for these two crates: the lib, the doc tests and each test target) on bf6e56f7 with `71-suites.sh`: `SUITES runs=101 failed=0` (2277 tests passed, 15 ignored).

On 518f448c (the lease guard): `cargo test -p slicefs-cli --test seed_parallel_tests`: 3 passed.

Gates on 518f448c: `cargo clippy -p slicefs -p slicefs-cli --all-targets -- -D warnings -D clippy::allow_attributes_without_reason` gives no finding in the two crates (only the 5 old warnings of the vendored `fuser`). `scripts/time-inventory.sh --gate` passes (fixed-wait=0, unmarked=0).

## The other tests of busy_exit_codes.rs

- `import_on_a_busy_store_exits_75` and `import_whose_tar_view_finish_meets_a_busy_store_exits_75` had the same pattern: the close flushed the failed build and waited a second stall limit. They passed only because the end came at exactly 2 * STALL = 14 s. The same two commits fix them, and their bound is now exact too.
- `root_commit_on_a_busy_mount_exits_75` does not have the pattern: one flush wait, then the commit retry gives up (7 s in all runs). Its rig moves the clock only while `slicefs-ctl` waits. No change.

## Limits and questions for the owner

1. A worker that took its file before the first failure, but starts its first wait later on a real clock, still gets its own whole stall limit. On a real clock this delay is the time to read and cut one chunk, so it is small. To end such a wait at once, the engine must carry the start of a stall from one wait to the next. That changes the rule of 71-03 (one stall for each wait). It is an engine decision for the owner.
2. A program that embeds SliceFS and puts, gets the busy error, and then calls `ChunkStore::close` waits a second stall limit in the flush of the close. This is the 71-03 rule. The fix is only in the seed and the import.
3. After a failed seed or import, the drop of the front now gives the lease back, with no flush. The drop ends the upload threads and waits for each one to end its upload (the known limit of 71-03: a backend call that never returns keeps that wait). Before, `close` waited the same way after its flush.
4. Not checked: other commands that close a front after a busy failure (for example `rehash`, `root keep` and the offline replay) can also wait a second stall limit in that close. 71-17 looked only at seed and import.
5. The release note (`docs/releases/whats-new.md`) does not say how long a seed or an import waits on a busy store. A possible line: "A seed or an import on a busy store ends after `mount.stall_limit` with no store progress. After the first file that fails, it starts no other file, and it does not make the objects of the failed build durable." Not added: the owner decides.

## Logs

- `71-17-red.log`, `71-17-mutations.log`, `71-17-rig-proof.log`, `71-17-loops.log`, `71-17-linux.log`, `71-17-suites.log`
- `71-17-nofree-all.log`, `71-17-rig-7.85s.log`, `71-17-rig-10s.log` (DBG runs of the old rig)
- Debug session: `.planning/debug/71-17-seed-busy-two-stalls.md`
