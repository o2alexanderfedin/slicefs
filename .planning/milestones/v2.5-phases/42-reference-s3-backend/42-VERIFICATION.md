---
phase: 42-reference-s3-backend
verified: 2026-12-08T00:37:00Z
status: passed
score: 7/7 items verified
behavior_unverified: 0
overrides_applied: 0
develop_head: 1b8fb21836a05bbf766b8014e39ef821174ab91a
ci_run: 47951775500
earlier_ci_runs: [47736929281, 47898561866]
pending_to_owner_release:
  - "The 'on main' part of criterion 2 (S3-02): the first push run of storage-s3.yml on main after the release merge of the owner. Not a blocker of this phase (owner, 2026-12-07)."
owner_decisions:
  - "S3-04 has new words (2026-12-07): GC on S3 uses the engine collector protocol: it condemns packs, waits for each writer lease, waits `grace`, then deletes; a test parks a writer between a dedup hit and the root publish and no object is lost."
human_verification: []
---

# Phase 42: Reference S3 backend - Verification Report

**Phase goal:** SliceFS has a reference S3 backend on the AWS SDK for Rust. It passes the same conformance suite as the local backend, loses no object in GC, and stays out of the default daemon build.
**Verified:** 2026-12-08 at develop `1b8fb218` (PR #363 "lease row 1 only" and the parked-writer test of plan 42-01 are in it).
**Branch:** `docs/42-02-verify`.
**Method:** the goal-backward table of `42-GAPS.md` (at `b7f362c`), with each citation checked again at `1b8fb218`, and new runs of the current code: one CI run and two runs by hand.

## The runs

| Run | Where | Commit | Result |
|---|---|---|---|
| **47951775500** | `storage-s3.yml`, dispatch on develop | `1b8fb218` | success, 4 of 4 jobs |
| By hand | `scripts/storage-s3/emulator.sh test versitygw rustfs`, Docker on macOS | `1b8fb218` | exit 0, `S3 versitygw: PASS`, `S3 rustfs: PASS` |
| `check-daemon.sh` | by hand | `1b8fb218` | exit 0, `DAEMON ok: slicefs-cli has no async, TLS, HTTP or S3 crate` |
| 47898561866 (earlier) | `storage-s3.yml`, dispatch on `feat/42-01-parked-writer` | `ad18329` | success, 4 of 4 jobs |
| 47736929281 (earlier) | `storage-s3.yml`, dispatch on develop | `ec00498` | success, 4 of 4 jobs; older than #357 and #358 |

### Jobs of run 47951775500

| Job | Job id | Result | Time |
|---|---|---|---|
| S3 backend (versitygw) | 147091438590 | success | 00:13:37 to 00:18:55 |
| S3 backend (rustfs) | 147091438824 | success | 00:13:36 to 00:19:22 |
| Two machines (versitygw, Boost tree) | 147091438827 | success | 00:13:37 to 00:35:10 |
| Two machines (rustfs, Boost tree) | 147091438959 | success | 00:13:36 to 00:35:19 |

### Test counts (no count is zero)

| Cargo call | CI versitygw | CI rustfs | By hand versitygw | By hand rustfs |
|---|---|---|---|---|
| `storage-s3 --test emulator` | 5 passed | 5 passed | 5 passed | 5 passed |
| `storage-s3 --test emulator_memory` | 1 passed | 1 passed | 1 passed | 1 passed |
| `storage-cli --test processes --exact an_s3_server` | 1 passed (3 filtered) | 1 passed (3 filtered) | 1 passed (3 filtered) | 1 passed (3 filtered) |
| `slicefs-cli --features s3 --test s3_front_tests` | 4 passed (1 filtered: 1 GiB) | 4 passed (1 filtered) | 4 passed (1 filtered) | 4 passed (1 filtered) |
| Last line | `S3 versitygw: PASS` | `S3 rustfs: PASS` | `S3 versitygw: PASS` | `S3 rustfs: PASS` |

The 5 tests of `emulator` on each server: `store`, `root_create_race`, `full_pages`, `shared_store`, `a_parked_writer_loses_nothing`. Each one prints `ok`. With `--nocapture`, the `ok` of `a_parked_writer_loses_nothing` comes after its four `PARKED` lines.

`a_parked_writer_loses_nothing`, the same on both servers, in CI and by hand:

```
PARKED round Collected { packs: 7, bytes: 996, copied: 0, expired: 0, tombstones: 0, damaged: 0, missing: 0 }
PARKED round Collected { packs: 0, bytes: 0, copied: 0, expired: 0, tombstones: 0, damaged: 0, missing: 0 }   (rounds 2, 3, 4)
```

`FRONTMEM` (product front, 64 MiB):

| Run | Line |
|---|---|
| CI versitygw | `FRONTMEM s3 total_mib=64 back_mib=16 grew_mib=1 peak_rss_mib=35` |
| CI rustfs | `FRONTMEM s3 total_mib=64 back_mib=16 grew_mib=1 peak_rss_mib=35` |
| By hand versitygw | `FRONTMEM s3 total_mib=64 back_mib=16 grew_mib=3 peak_rss_mib=36` |
| By hand rustfs | `FRONTMEM s3 total_mib=64 back_mib=16 grew_mib=2 peak_rss_mib=37` |

Two-machine jobs (Boost tree, 77655 files):

| Server | Result line |
|---|---|
| versitygw | `TWO ok server=versitygw tree=boost hash=518ecdfb... remount_s=0.57 follow_s=0.4 packs_before=2 packs_after=28 m1_peak_rss_mib=147 m2_peak_rss_mib=6` |
| rustfs | `TWO ok server=rustfs tree=boost hash=518ecdfb... remount_s=0.70 follow_s=0.7 packs_before=2 packs_after=29 m1_peak_rss_mib=137 m2_peak_rss_mib=58` |

Each two-machine job also prints `TWO ok` for the steps `m1-copy`, `m2-read`, `kill-remount` (`at_once=yes machine_id=no`), `follow` and `packs`.

## Criteria

| Item | Status | Proof (file:line at `1b8fb218`) | Tests | Runs |
|---|---|---|---|---|
| SC1 / **S3-01**: optional crate on `aws-sdk-s3`; no tokio, TLS or S3 crate in the default daemon | MET | `crates/slicefs-cli/Cargo.toml:27` (`s3 = ["dep:storage-s3"]`), `:36` (`optional = true`); `scripts/storage-s3/check-daemon.sh`; `.github/workflows/ci.yml:101` (check), `:106-110` (build and tests with the feature) | `check-daemon.sh` | by hand at `1b8fb218`: `DAEMON ok`; `ci.yml` on each PR and push to `main` and `develop` |
| SC2 / **S3-02**: the conformance suite passes on the emulator in Docker, on `main` in CI and by hand | MET on develop, by hand, and on `main` (run 49412911126, 2026-12-14) | `scripts/storage-s3/emulator.sh:49-60`; `.github/workflows/storage-s3.yml:7-10` (push to `main`, dispatch) | `emulator.rs:33` `store`, `:41` `root_create_race`, `:53` `full_pages`, `:62` `shared_store`, `:94` `a_parked_writer_loses_nothing`; `emulator_memory.rs:13` `bounded_memory`; `processes.rs:300` `an_s3_server`; `s3_front_tests.rs:299, 402, 429, 555` | **47951775500** (develop, `1b8fb218`); **49412911126** (`main`, `c257befd`); by hand on both servers at `1b8fb218`; earlier 47736929281, 47898561866 |
| SC3 / **S3-03**: parts with bounded memory; conditional writes with one winner; lifecycle rule | MET | one PUT of at most 64 MiB for each pack (`crates/storage-s3/src/shared.rs:92-133`); `if_none_match("*")` at `shared.rs:96`, `lib.rs:548, 592, 646`; `if_match` at `lib.rs:549`, conditional delete `shared.rs:202`; lifecycle rule `docs/design/storage-backends.md:54-57, 83-92` | `conformance.rs:218` `one_winner`, `:230` `pack_race`, `:241` `one_winner_takes_parts`, `:294` `root_race`, `:510` `value_race`; `emulator.rs:41` `root_create_race`; `s3_front_tests.rs:402` (`FRONTMEM`); `emulator_memory.rs:13`; `stub.rs:479` `parts_that_the_bucket_removed` | 47951775500; by hand |
| SC4 / **S3-04** (new words, owner 2026-12-07): GC on S3 uses the engine collector protocol (condemn, wait for each writer lease, wait `grace`, delete); a parked writer loses no object | MET | `crates/storage-engine/src/collect.rs:346-349` (step 6, condemn), `:352-353` (step 7, `self.wait()`), `:354` (`grace`), `:370` (doom); `grace` default 0 at `collect.rs:45` | `emulator.rs:94` `a_parked_writer_loses_nothing` on both servers (round 1 deletes the 7 dead packs, keeps the pack of the hit, `damaged: 0`, `missing: 0`, the tag reads back); red runs of 42-01 (no lease renew; no `self.wait()`) failed on both servers; Sim: `attacks.rs:59, 82` | 47951775500 (both servers); by hand (both servers); 47898561866 |
| INT-06 on S3 | MET | `assert_none_at_least(Rank::Store)` at the engine entries of `crates/chunk-store/src/engine.rs`; no-op only in a release build (`crates/chunk-store/src/sync.rs`); `emulator.sh` runs debug tests | `s3_front_tests` (4 tests, debug build) | 47951775500; by hand |
| INT-07 on S3 | MET | `s3_front_tests.rs:402` (product front, 64 MiB), `emulator_memory.rs:13` (primitive, 1 GiB in 8 MiB parts) | as named | 47951775500 (`grew_mib=1`); by hand (`grew_mib=3`, `grew_mib=2`) |
| #358 lease lock files and #363 (row 1 only) do not weaken S3 | MET | the lock file is local: `LeaseHome::new(&journal_dir(store, None), ..)` at `crates/slicefs-cli/src/content.rs:482`, `journal_dir` at `:455` (for an S3 store, the `--local-dir` home, `:440-446`); no bucket key holds a lock file. The collector ends a lease early only for row 1 (`Verdict::SameKernel`, same kernel, same lock file, free flock): `collect.rs:236, 541`; row 2 and no proof wait `expire` (`collect.rs:543`). A missing file, a held flock or no proof gives `Unknown` (`liveness.rs:316-336`) | `dead_leases.rs:225` `a_proof_of_another_home_is_not_taken`; the parked-writer test (`expired: 0` in each round) | 47951775500 has #358 and #363; both two-machine jobs green |

## The "on main" part of criterion 2

`storage-s3.yml` runs on a push to `main` (`.github/workflows/storage-s3.yml:7-10`). The merge of develop into `main` is a release step of the owner (tags only through `release.yml` on `main`). This phase does not merge into `main`.

- Status: **met** (2026-12-14). The owner merged `develop` into `main` with PR #612 (merge commit `c257befd`). That push started the first run of `storage-s3.yml` on `main`: run **49412911126**, conclusion success.
- The four jobs and their counts in that run:

| Job | Conclusion | Counts |
|---|---|---|
| S3 backend (rustfs) | success | `test result: ok` 6 passed, 1 passed (3 filtered out), 4 passed (1 filtered out); the first `PARKED round`: `packs: 7`, `expired: 0`, `damaged: 0`, `missing: 0`; `FRONTMEM s3 total_mib=64 grew_mib=1`; `S3BIG packs=108 grew_mib=188` |
| S3 backend (versitygw) | success | `test result: ok` 6 passed, 1 passed (3 filtered out), 4 passed (1 filtered out); the first `PARKED round`: `packs: 7`, `expired: 0`, `damaged: 0`, `missing: 0`; `FRONTMEM s3 total_mib=64 grew_mib=1`; `S3BIG packs=108 grew_mib=192` |
| Two machines (rustfs, Boost tree) | success | `TWO ok step=m1-copy files=77655`; `TWO ok server=rustfs tree=boost` with the same hash on both machines, `packs_before=3 packs_after=39` |
| Two machines (versitygw, Boost tree) | success | `TWO ok step=m1-copy files=77655`; `TWO ok server=versitygw tree=boost` with the same hash on both machines, `packs_before=3 packs_after=37` |

- No count is zero where the table above needs a value. The code at `1b8fb218` passed on develop (47951775500) and by hand before this run.

## Notes

- Each two-machine job printed a cache warning at the end (`Failed to save: "/usr/bin/tar" failed with error ... exit code 2`). The step is the save of the build cache, after the test. The jobs are green. It does not change a result.
- The hand run used `scripts/storage-s3/emulator.sh` with no change. The script makes one container for each server with its own name (`slicefs-storage-s3-<server>-<pid>`) and removes it at the end. After the run, `docker ps -a` showed no `slicefs-storage-s3-*` container. No other container was touched.
- The citations of `42-GAPS.md` are at `b7f362c`. At `1b8fb218` the lines of `emulator.rs` moved (the parked-writer test of 42-01: `store` is at `:33`, not `:26`). The other citations of this report are checked at `1b8fb218`.
