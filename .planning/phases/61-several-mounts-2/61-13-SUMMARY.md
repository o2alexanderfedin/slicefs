---
phase: 61-several-mounts-2
plan: 13
subsystem: phase gates, docs sweep, FSKit CI
tags: [several-mounts, MULTI-03, MULTI-04, MULTI-06, MULTI-07, MULTI-08, gates, af:plain]
status: complete
requires:
  - phase: 61-12
    provides: gc-cut.sh (R7) and the final code of the phase
provides:
  - every phase gate on the final tree (develop merged in), with times
  - the phase af:plain table
  - the FSKit CI steps on a GitHub macOS runner for the pushed head bd35f5c8
  - the #747 doc fix (stored once after the commit)
  - 61-API-NOTES.md (the public API changes for a program that embeds SliceFS)
affects: [phase PR]
actuals:
  tokens: 6910
  tasks: 3
  commits: 9
plan_head_before: d0cdc2acd1e4c115f85be5fef2f485762d588699
plan_head_after: bd35f5c89e2a3824ea197c595272d47668a4ed38
tech-stack:
  added: []
  patterns: []
key-files:
  created:
    - .planning/phases/61-several-mounts-2/61-API-NOTES.md
  modified:
    - scripts/docker-linux-test/run.sh
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/store_host.rs
    - docs/user/limits.md
    - docs/design/limits.md
decisions:
  - "origin/develop (#739, #746) merged into the phase branch before the gates, so the gates ran on the tree that the PR will have"
  - "The each_step CI time is a projection only: ci.yml does not run on this branch; the PR run gives the real number"
metrics:
  duration: about 3 h 30 min (wall time, the gate runs included)
  completed: 2026-12-22
---

# Phase 61 Plan 13: Final gates Summary

Every phase gate passed on the final tree (with develop merged in), coverage is 95.49 (floor 95.00, floor file unchanged), and the two FSKit CI steps passed on a GitHub macOS runner for the pushed head. The stale-text sweep is clean, the docs of the phase have a full af:plain table, and #747 is fixed in the docs.

The phase PR closes #740.

`commits: 9` counts from the ledger d0cdc2ac: the merge of develop with its four develop commits, and four plan commits (ece2fef1, 73fb372a, c6463afd, bd35f5c8). This SUMMARY commit is the tenth.

## Tasks

| Task | Name | Commit | Files |
|---|---|---|---|
| - | Merge origin/develop (#739, #746), no conflict | bef3aba2 | run.sh, Dockerfile, README.md (from develop) |
| 1 | Sweep and the run.sh usage line | ece2fef1 | run.sh, mount.rs, store_host.rs |
| extra | #747: stored once after the commit (Refs #747) | 73fb372a | docs/user/limits.md, docs/design/limits.md |
| extra | The public API notes of the phase | c6463afd | 61-API-NOTES.md |
| 1 | The phase af:plain table and the docs checks | bd35f5c8 | 61-13-SUMMARY.md |
| 2, 3 | Gate results and the FSKit CI run | (this SUMMARY) | 61-13-SUMMARY.md |

## Task 1: sweep and docs checks

- Sweep: `grep -rniE 'more than one root|gc guard' docs README.md crates/slicefs-cli/src/cli.rs`: 0. `grep -rn '#740' docs README.md scripts crates`: 0. The only hits were four E4 code comments in mount.rs and store_host.rs that named the issue; they now say "E4 of Phase 61". No page states the 30 s wait of the first mount point or the old one-answer signal text ("the unmount failed (busy?)").
- run.sh line 11: the usage line of `multi-mount` names MULTI-01, 03, 04, 06, 07, 08 and what each part checks.
- docs-check on the final tree: `commands target/debug/slicefs` ok; `facts` troubleshooting (51 rows) ok; `facts` reporting-bugs (18 rows) ok; `selftest` ok; `index` ok; `pages` (13 changed pages) ok; `inbound` ok; `summary` (this file, origin/develop to HEAD) ok; `stale` (report only): commands.md 4, roots.md 3, every other changed page 0.

## Task 2: phase gates (final tree)

| Command | Exit | Time | Result |
|---|---|---|---|
| `scripts/storage-inventory.sh --gate` | 0 | 24 s | unclassified=0 |
| `scripts/time-inventory.sh --gate` | 0 | 11 s | unclassified=0, unmarked=0 |
| `scripts/safety/unsafe-count.sh` | 0 | 5 s | files=37 tokens=180 result=ok |
| `scripts/safety/clippy.sh` (macOS, 1.100.0) | 0 | 36 s | CLIPPY result=ok |
| `cargo test -q --workspace` (macOS; ran beside the Docker chain) | 0 | 3018 s | 211 test binaries, 3273 passed, 0 failed, 31 ignored |
| `run.sh all` | 0 | 1033 s | 212 test results ok (workspace tests and fuser lib: 896 s, with a cold build in the new target volume of #739); smoke scripts 137 s: `RESULT multi-mount: PASS`, `RESULT gc-cut: PASS`, fixture-v11 ok, quick-start 9 commands ok |
| `run.sh pjdfstest` | 0 | 973 s | Files=237, Tests=8792, Result: PASS; the tests took 205 s (wallclock line). The rest is likely the first release build in the new target volume, beside the macOS tests (`cargo build -q` prints no build lines, so the log does not show it) |
| `SLICEFS_WORKERS=4 run.sh verify` (CI form) | 0 | 269 s | `Workers: 4 (set)` (3 lines); RESULT panic-replay: PASS; RESULT verify-phases: PASS; no FAIL |
| `SLICEFS_CRASH_SEEDS=18 run.sh crash-inproc --exact crash_rounds the_fixed_seeds_hit_every_kind_of_stop two_roots_replay_their_own_logs gc_between_the_crash_and_the_remount_of_a --nocapture` (CI form) | 0 | 65 s | 4 passed; 18 rounds in 1.03 s of real time |
| `run.sh cli-test fuse_mount_tests` | 0 | 71 s | 6 passed |
| `run.sh cli-test sigterm_mount_tests` | 0 | 68 s | 1 passed |
| `TREE=small STEP_TIMEOUT=1800 two-machine.sh versitygw` (R7, R8) | 0 | 357 s | `TWO ok step=s3-one-store-process`, `TWO ok step=gc-cut` (`RESULT gc-cut: PASS`, gc-cut wall time 140 s; gc calls 3, 5, 28, 28, 32, 7 s, bound 60 s), last line `TWO ok server=versitygw tree=small ...` |
| `scripts/macos-mount-test/multi-mount.sh` (debug build, this host) | 0 | 25 s | `RESULT multi-mount-fskit: PASS`, 30 ok lines, no SKIP, no FAIL |
| `scripts/macos-mount-test/report-check.sh` (debug build, this host) | 0 | 9 s | `RESULT report-check: PASS` |
| `git diff --quiet origin/develop -- scripts/safety/coverage-floor.txt` | 0 | - | floor file unchanged (95.00) |
| `scripts/safety/coverage.sh` | 0 | 1339 s | 3259 tests passed; `COVERAGE tests workspace=95.49`; `COVERAGE floor=95.00 result=ok`; merged 95.50 |
| guard greps | - | - | `pub const FORMAT_NUMBER: u32 = 11;` (header.rs:52), ctl `pub(crate) const SCHEMA: u32 = 1;` (ctl.rs:110), `const JSON_SCHEMA: u32 = 2;` (roots.rs:36) |

After the runs: no slicefs mount left on this host, and `~/.local/state/slicefs` does not exist.

## Times of the CI jobs (advisory 1)

`ci.yml` runs only on a PR and on a push to main or develop, so no CI run exists for this head. The numbers below are of three kinds. The PR run gives the real numbers.

**Measured on develop (CI):**

| Run | linux job (limit 1800 s) | its steps | macOS job (limit 1800 s) |
|---|---|---|---|
| 50956898208 (dce08c23) | 1043 s (58 %) | all 568 s, crash-inproc 33 s, verify 116 s, pjdfstest 226 s | 788 s (44 %); cargo test 588 s |
| 50898734149 (4c192998) | 982 s (55 %) | all 504 s, crash-inproc 29 s, verify 124 s, pjdfstest 220 s | 975 s (54 %); cargo test 747 s |

In the develop log of 50956898208, multi-mount.sh took 12 s and the whole smoke part of `all` took 50 s; the slowest test binary was 36 s (Linux) and each_step.rs 35 s (macOS).

**Measured on this host (local, not CI):** multi-mount.sh 59 s and gc-cut.sh 23 s inside `run.sh all` (folder store, no other heavy job at that time); gc-cut.sh 140 s on the S3 emulator. The phase added three sibling cases to `crates/storage-engine/tests/each_step.rs` (61-02). That binary took 164 s in the Docker `run.sh all`, 361 s in the macOS workspace run, and 712 s alone on macOS. Its 8 older tests alone took 193 s on macOS, so the three new cases make the binary about 3.7 times slower.

**Projection (not measured):** each_step on CI about 35 s x 3.7 = 130 s, about 95 s more on each job. With multi-mount.sh (+47 s) and gc-cut.sh (+23 s), which are local times added to a CI baseline, and the other new tests (about +30 s), the linux job is about 1043 + 195 = 1240 s (69 % of 1800 s) and the macOS job about 975 + 125 = 1100 s (61 %). Neither job is above 1440 s (80 %) in this projection. The risk is each_step on macOS: if the macOS runner scales like this host and not like the develop ratio, the macOS job can pass 1440 s. Check the times of the PR run.

**macOS mounts run of this head:** "Multi-mount check (fskit)" 18 s against its 24 min limit (1 %); "Report check (fskit)" 3 s against 8 min.

## Task 3: FSKit CI on a GitHub macOS runner

- Run: https://github.com/o2alexanderfedin/slicefs/actions/runs/50979887348 (workflow_dispatch on `gsd/phase-61-several-mounts-2`, `versions=1_85_0`, `skip_tree=true`)
- SHA: bd35f5c89e2a3824ea197c595272d47668a4ed38 (the pushed head; `git diff --stat bd35f5c8..HEAD` shows only `.planning/` files)
- "Report check (fskit)": success, 3 s
- "Multi-mount check (fskit)": success, 18 s
- "Build slicefs (release)": 103 s; "Large copy (fskit)": 56 s
- The poll saw both conclusions at 05:23:58 UTC and cancelled the run during the Boost round trip (not a gate of this phase); the run shows `cancelled` for that reason.
- The plan's verify command (the count of the two `success` steps for the run of this SHA) gives 2.

## The #747 fix

docs/user/limits.md and docs/design/limits.md said that a file of two roots is stored once after a commit "or an `fsync`" ("after the data is durable" in the design page). An `fsync` syncs only the write log. Both pages now say: stored one time only after the first root commits it; an `fsync` puts no data into the store. No code change. Commit 73fb372a says "Refs #747"; the issue is to be closed by hand after the merge.

## Public API notes

.planning/phases/61-several-mounts-2/61-API-NOTES.md lists the 13 public changes for a program that embeds SliceFS (through af:plain), for the PR text. A diff of the public items (`pub` items of the public modules, trait methods) found no other change: `ctl` and `store_host` are `pub(crate)`, and the `conformance` module of storage-engine is behind its test feature.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| README.md | changed (61-08: the root list example output, the MOUNT column) | yes | ok |
| docs/design/limits.md | changed (61-01: GC beside all mounts; 61-13: stored once after the commit, #747) | yes | ok |
| docs/design/request-handling.md | changed (61-03: the collector row) | yes | ok |
| docs/design/store-format.md | changed (61-01, 61-07, 61-11) | yes | ok |
| docs/design/unsafe-review.md | changed (61-05, 61-10: entries and count lines) | yes | ok |
| docs/user/README.md | changed (61-05, 61-06, 61-07, 61-11) | yes | ok |
| docs/user/commands.md | changed (generated from the help of cli.rs: 61-03, 61-05, 61-06, 61-08, 61-09) | yes | ok |
| docs/user/config.md | changed (61-11: the key run_dir) | yes | ok |
| docs/user/limits.md | changed (61-01, 61-04, 61-05, 61-11; 61-13: stored once after the commit, #747) | yes | ok |
| docs/user/quick-start.md | changed (61-07: console output only) | yes | ok |
| docs/user/reporting-bugs.md | changed (61-09: the list of mounts) | yes | ok |
| docs/user/roots.md | changed (61-07, 61-08, 61-11) | yes | ok |
| docs/user/troubleshooting.md | changed (61-01, 61-05, 61-06, 61-07, 61-11) | yes | ok |

Each row comes from the af:plain table of its plan SUMMARY (61-01 to 61-11). The #747 sentences of 61-13 went through one af:plain pass; `same-facts` draft to final: ok; `pages` ok. The API notes (a .planning file) went through af:plain too; `same-facts` ok.

## Deviations from Plan

**1. [Rule 3] Merge of origin/develop (bef3aba2).** The branch was four commits behind develop (#739 changed run.sh and the Dockerfile; #746 changed README.md). The owner rule is that a PR head contains develop, so the gates ran on the merged tree. No conflict.

**2. Four code comments changed in Task 1.** The `#740` grep of the plan covers `crates`; the four hits were E4 comments in mount.rs and store_host.rs. Only the issue number was removed.

**3. The macOS workspace tests ran beside the Docker chain** (pjdfstest to coverage), to save time. `run.sh all`, with the multi-mount.sh and gc-cut.sh times, ran alone. The pjdfstest and macOS test times are thus longer than on a quiet host.

**4. Extra tasks of the orchestrator:** the #747 doc fix and 61-API-NOTES.md (see above). The R7 order of 61-12 is accepted; MULTI-03 stays complete.

## Observations

- In the pjdfstest build, sccache printed once: "no answer from the server, compiling locally instead ... the sccache server closed the connection without replying". The build went on without the cache and passed. The line was not in any other Docker run of this plan. The cause is not known; filed the same day as https://github.com/o2alexanderfedin/slicefs/issues/748.
- No test failed.

## Known Stubs

None.

## Threat Flags

None. T-61-22: the sweep and all docs checks pass. T-61-23: the floor file has no diff and no bound or timeout changed. T-61-24: `pages` passes on all changed pages; the API notes name no project, person, e-mail or home path.

## Self-Check: PASSED

- Files: 61-13-SUMMARY.md, 61-API-NOTES.md, run.sh, both limits.md pages exist.
- Commits: bef3aba2, ece2fef1, 73fb372a, c6463afd, bd35f5c8 are ancestors of HEAD.
