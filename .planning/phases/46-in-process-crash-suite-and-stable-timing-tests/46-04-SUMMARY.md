---
phase: 46-in-process-crash-suite-and-stable-timing-tests
plan: 04
subsystem: ci, docs (crash tests)
tags: [crash-suite, ci, gate-rule, VT-04, VT-05]
requires:
  - 46-02 (seeded rounds, SLICEFS_CRASH_SEEDS / SLICEFS_CRASH_SEED; PR #479)
  - 46-03 (control round; PR #485)
provides:
  - "ci.yml step 'In-process crash suite (VT-04)' in the linux and the macos job, SLICEFS_CRASH_SEEDS 18, timeout-minutes 10"
  - "run.sh case crash-inproc [test-args ...]; SLICEFS_CRASH_SEEDS and SLICEFS_CRASH_SEED forwarded"
  - "the gate rule in the crash.yml header and in write-log.md 'When it runs'"
  - "write-log.md section 'The in-process suite'"
affects: [46-13, 50-05]
key-files:
  created: []
  modified:
    - .github/workflows/ci.yml
    - scripts/docker-linux-test/run.sh
    - .github/workflows/crash.yml
    - docs/design/write-log.md
    - scripts/docs-check.py
requirements: [VT-04, VT-05]
status: complete
pr: 487
branch: feature/46-04-crash-suite-ci
commits: 12
plan_head_before: 030fc90bf2832ae7bdd267bf43ccea459d40ac97
plan_head_after: 9de96733486d8dabe762ceab1724f93be42aad6b
actuals:
  tokens: 3350
  tasks: 2
  commits: 12
---

# Phase 46 Plan 04: In-process crash suite in CI and the crash gate rule Summary

The seeded rounds of `crash_inproc` run as their own step in the linux and the macos job of `ci.yml` on each PR, with `SLICEFS_CRASH_SEEDS: "18"` (3 rounds per stop class) and `timeout-minutes: 10` per step; the job limits stay 30 min. The gate rule (suite in `gh pr checks`; `crash.yml` optional before a merge; nightly run on `develop` is the safety check; a `crash.yml` pass on `develop` before the real release, checked by `release.yml` through `crash-gate.sh`) is in the `crash.yml` header and in `docs/design/write-log.md`.

PR **#487** into `develop`, head `9de96733486d8dabe762ceab1724f93be42aad6b` (contains `origin/develop` 5886e678). `commits` = `git rev-list --count 030fc90b..HEAD` = 12 (the merge of develop brings the commits of #475 and #483); first-parent 4. `actuals.tokens` = chars/4 of `git diff origin/develop...HEAD` (13401 bytes).

## Commits

| Hash | Message |
| ---- | ------- |
| 359705ff | ci(46-04): the in-process crash suite runs on each PR |
| 9dd51887 | docs(46-04): the crash gate rule and the in-process suite |
| 121f231a | ci(46-04): the seed count from the measured step time |
| 9de96733 | Merge develop into 46-04 |

## The CI steps

- Linux: `scripts/docker-linux-test/run.sh crash-inproc --exact crash_rounds the_fixed_seeds_hit_every_kind_of_stop --nocapture`, after "Unit tests and Linux FUSE smoke test" (the test build is in the target volume then).
- macOS: `cargo test -p slicefs-cli --test crash_inproc -- --exact crash_rounds the_fixed_seeds_hit_every_kind_of_stop --nocapture`, after `cargo test --workspace`.
- Only the two tests that read `SLICEFS_CRASH_SEEDS` run in the step. The whole target (52 tests, about 170-250 s locally, the 20-round test of 46-14 is the long pole) already runs in `cargo test --workspace` on both legs with the default 6 seeds; running it again in the step would double that time with no new coverage. The first 6 seeds of `seed_list(18)` are the default 6 (one extra batch of rounds).

## Measurements

| Run | Head | n | Linux step | macOS step | Notes |
|---|---|---|---|---|---|
| local Docker | working tree | 24 | 36.9 s (test time) | - | slowest round 6.9 s; fds 4 |
| CI 48796582142 | 9dd51887 | 24 | 50 s (14:03:54-14:04:44) | **3 min 27 s** (14:09:57-14:13:24) | macOS: 24 rounds in 176.4 s, slowest round 32.3 s (seed 2042bdaf3d2c92b1), fds 8; Linux: 30.5 s, slowest 5.6 s, fds 4 |
| local Docker | working tree | 18 | 29.0 s (test time) | - | slowest 6.9 s |
| CI 48800468403 | 121f231a | 18 | skipped (#486 failed "Unit tests and Linux FUSE smoke test") | 2 min 49 s (14:32:23-14:35:12) | superseded by the merge push |
| CI 48800526559 | 9de96733 (head) | 18 | **45 s** (14:26:47-14:27:32) | **3 min 0 s** (14:32:57-14:35:57) | Linux: 18 rounds in 24.2 s, slowest 5.6 s, fds 4; macOS: 18 rounds in 133.8 s, slowest 31.0 s (seed 1bc1c1874c1dbf95), fds 8 |

First `n` from the plan rule (count x slowest round / 4 <= 2 min, using the 46-02 slowest round 18.6 s): 25, rounded down to 24 (a multiple of 6). The macOS step of run 48796582142 took more than 3 min, so the final `n` is 18 (rule: the largest count with each step at most 3 min; estimate for 18 from the macOS rate of 7.3 s per round plus about 31 s of step overhead: about 163 s).

Final `n` = 18: the macOS step is at the bound (2 min 49 s and 3 min 0 s in the two n=18 samples), with no margin. The next count down is 12 if the owner wants margin; no push was made for it (each push is one more CI run, and the #486 flake fails Linux runs).

Job times: run 48796582142 Linux 17.8 min, macOS 20.8 min; head run 48800526559 Linux 18.2 min, macOS 21.1 min (limit 30). Before this plan (run 48789974541 on develop): Linux 15.0 min, macOS 18.3 min.

Rule 2 / D-09 (a round waits in real time): 6 rounds take well under 3 min on both legs, so the stop condition did not trigger. A macOS round is about 6 times slower than a Linux round (32 s vs 5.6 s slowest); the cause is not investigated (3 cores and 4 workers on the macOS runner; disk sync cost is a candidate). The real-time watchdog of a round is 300 s (`WATCHDOG` in main.rs), so the slowest macOS round has about 9 times headroom; no limit changed.

## Verification

- Task 1 verify: `grep -c "run.sh crash-inproc" ci.yml` 1; `grep -c "cargo test -p slicefs-cli --test crash_inproc" ci.yml` 1; `grep -c "timeout-minutes: 30" ci.yml` 3; both suite steps `success` in the newest run (see the table).
- Acceptance: `SLICEFS_CRASH_SEEDS` in ci.yml 2 (both "18"); in run.sh 3; `crash-inproc)` in run.sh 1.
- Env reaches the container: `SLICEFS_CRASH_SEEDS=0 run.sh crash-inproc --exact the_fixed_seeds_hit_every_kind_of_stop` fails with `SLICEFS_CRASH_SEEDS="0": use a count from 1 to 1000 ...`.
- Task 2 verify: `docs-check.py pages docs/design/write-log.md` `pages: ok`; `grep -c "Not on PRs" write-log.md` 0; `git diff --quiet origin/develop -- .github/workflows/release.yml crates/slicefs-cli/examples` exit 0; `gh pr list --head feature/46-04-crash-suite-ci --base develop` 1.
- Acceptance: `grep -ci optional crash.yml` 1; `crash_inproc` in write-log.md 5; `^### The in-process suite` 1; every added or removed line of `git diff -U0 origin/develop -- .github/workflows/crash.yml` is a comment line.
- `docs-check.py same-facts` (draft page against final page): ok. `docs-check.py selftest`: `SELFTEST ok`.
- `scripts/storage-inventory.sh --gate`: exit 0. `scripts/time-inventory.sh --self-test` and `--gate`: exit 0 (the script of PR #484, copied into the tree for the run only; not committed). `bash -n run.sh`: ok. `shellcheck`: not on PATH.
- `scripts/safety/clippy.sh` and `cargo test` of crates: not run; this plan changes no Rust file.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/design/write-log.md | rewrite | yes | ok |

## Owner call (D-13)

VT-05 in REQUIREMENTS.md says lease, GC, journal, commit, shutdown, store-wiring and mount PRs "need the in-process suite". Under the rule of 2026-12-10 the suite is simply part of `gh pr checks` on each PR (this plan), so no PR needs an extra step. This plan does not change REQUIREMENTS.md; the owner may reword VT-05.

## Deviations from Plan

1. **[Precondition] 45-10 not merged.** (first deviation) PR #484 (45-10) was open with a red Linux job (a flake, see Issues) when this plan started. The coordinator told the executor to carry the plan out. The two ci.yml hunks do not overlap (45-10 adds its step before "Unit tests and Linux FUSE smoke test", this plan after it). Rule 5 ran `time-inventory.sh` from the 45-10 branch. The measured job time does not include the 45-10 step (seconds).
2. **[Design] The step runs only `crash_rounds` and `the_fixed_seeds_hit_every_kind_of_stop`** (`--exact`), not the whole target: the whole target already runs in `cargo test --workspace` on both legs. `run.sh crash-inproc` passes its arguments to the test binary; with no arguments it runs the whole target.
3. **[Rule 3] scripts/docs-check.py** (not in `files_modified`): `--test`, `--exact` and `--nocapture` added to `FLAGS_OTHER` (cargo test options), so the replay command in write-log.md passes `pages`. Self-test ok. 40 other pages still fail `pages` for other flags (pre-existing, out of scope).
4. **[Owner rule] Release wording.** The plan said "a green crash.yml run is needed before each release"; the text uses the coordinator's wording: before the real release, a `crash.yml` run on `develop` must pass, checked by `release.yml` with `scripts/release/crash-gate.sh` (plan 50-05). `crash.yml` stays optional for merges. The plan did not make crash.yml a merge gate, so no further change.
5. **[Wording] "safety check"** in place of "safety net" (af:plain: no idiom). Follow-up wording fix (not pushed): `crash-gate.sh` counts only manual and push runs on `develop` (the nightly run is listed under main), but the docs put the nightly sentence right before "a run on `develop` must pass"; a later docs edit can say that the nightly run does not count for the release check.
6. **Larger seed counts.** The coordinator said larger counts belong in the optional/nightly job. The plan allows only comment changes in crash.yml, so no in-process job was added there; larger counts run by hand (`SLICEFS_CRASH_SEEDS=<n> run.sh crash-inproc ...`). A nightly in-process job with a large count is a possible follow-up.
7. **Process:** develop (#475, #483) merged into the branch before the final push (merge-only-up-to-date rule). Three CI runs on the branch (48796582142 for n=24; 48800468403 on 121f231a, superseded by the merge push; 48800526559 on the head, all jobs success; `gh pr checks 487` exit 0). No STATE/ROADMAP/REQUIREMENTS edits; this SUMMARY is in the main checkout and not committed. No crash.yml dispatch (CI, a script and docs only).

## Issues

- **#486** (bug): `lock_free_io::a_writer_waits_for_a_step_while_it_makes_progress` failed once in the Linux job of CI run 48779981022 (PR #484): `ManualClock::advance_until: the condition is still false after 10s of virtual time (limit 10s)`. Not fixed here (the orchestrator handles it). Seen a second time in CI run 48800468403 of this PR (same message); comment added to #486.

## Known Stubs

None.

## Threat Flags

None. T-46-09: the steps have no `if:` and ci.yml has no path filter. T-46-10: `SLICEFS_CRASH_SEEDS` is a literal; no dispatch input. T-46-11: step limit 10 min, job limits unchanged (`timeout-minutes: 30` count 3), each step at most 3 min measured. T-46-SC: no new dependency.

## Self-Check: PASSED

All five modified files exist on the branch; commits 359705ff, 9dd51887, 121f231a, 9de96733 are ancestors of origin/feature/46-04-crash-suite-ci (9de96733); PR #487 is open with `gh pr checks 487` exit 0.
