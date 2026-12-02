---
phase: 36-rehash-crash-tests-and-docs
plan: 03
subsystem: testing
tags: [crash-tests, refs, ctl-spool, docker, oracle]
status: complete

requires:
  - phase: 35-root-commit-and-live-operations
    provides: ctl/ spool (`.req` -> `.running` -> `.res`), the two Gone texts of `ctl::send`
  - phase: 28-crash-and-soak-tests
    provides: crash.sh rounds, crash_load (plan, run, check)
provides:
  - "crash_load refs: the ref actor (root create, root delete through the live mount, synced S/D/E journal, bound 16)"
  - "crash_load refs-check: the ref oracle (Oracle 1, 2, 3, 5, 6, 9 and a no-phantom rule)"
  - "crash_load plan: fourth field kill=time|sight"
  - "crash.sh kill mode: the actor in each round, kill on sight of ctl/*.running, live=, refs=, kill= on the round line, t0 setup tag checked in every round"
affects: [36-04, 36-05]

actuals:
  tokens: 13500
  tasks: 3
  commits: 5
plan_head_before: 66c3591d0b84b9655e305c28ba8d062292d21f18
plan_head_after: ffdeebad3a7d5312b8c36a4a5540d7ff10edb7b6

tech-stack:
  added: []
  patterns:
    - "Pure oracle function check(steps, listing, model_in) -> Outcome, unit tested with literal journals and root list JSON"
    - "Daemon liveness from /proc/<pid>/stat (a zombie is gone), because kill -0 finds a zombie"

key-files:
  created:
    - crates/slicefs-cli/examples/crash_load/refs.rs
  modified:
    - crates/slicefs-cli/examples/crash_load/main.rs
    - scripts/docker-linux-test/crash.sh
    - docs/design/write-log.md

key-decisions:
  - "The actor checks the daemon through /proc/<pid>/stat: the killed daemon is a zombie until crash.sh reaps it, and kill -0 would say alive, so the actor would run commands offline"
  - "The model out is the listed refs with an actor name r<R>-<k>, not the journal IDs: a create in flight has no known ID"
  - "The oracle also fails on an actor-named ref that the actor did not make, and on a delete D that printed another ID"
  - "kill= goes on the round line, not on the LOAD STARTED line: crash-host.sh parses LOAD STARTED with an anchored regex in the stop mode"
  - "The t0 clone runs in setup for every mode (also the soak); it is offline and harmless"

requirements-completed: [OPS-02]

coverage:
  - id: D1
    description: "Ref actor journal, oracle rules, draw bound, zombie check, kill split"
    requirement: OPS-02
    verification:
      - kind: unit
        ref: "cargo test -p slicefs-cli --example crash_load (63 tests, 17 in refs::tests, 1 new in main tests)"
        status: pass
  - id: D2
    description: "Kill-mode crash rounds with the ref actor, kill on sight and the ref check"
    requirement: OPS-02
    verification:
      - kind: e2e
        ref: "CRASH_SEED=3603000000000001 CRASH_ROUNDS=10 scripts/docker-linux-test/run.sh crash kill"
        status: pass

duration: about 90 min
completed: 2026-12-01
---

# Phase 36 Plan 03: Ref actor and ref oracle in the crash rounds Summary

**Each kill-mode crash round now runs `root create` and `root delete` through the live mount beside the file load. Half of the rounds kill the daemon on sight of a live `ctl/*.running` request. After each crash, an oracle checks every acknowledged ref, every deleted ref, `root log` of every ref and the setup tag `t0`. A 10-round Docker run passed, with all 5 sight rounds killed during a live request.**

## Performance

- Duration: about 90 min
- Completed: 2026-12-01
- Tasks: 3 of 3
- Files: 1 created, 3 modified

## Accomplishments

- `crash_load refs` (`refs.rs`, `run_actor`): before each command, a daemon check from `/proc/<pid>/stat`. A draw of create (name `r<R>-<k>`) or delete (half and half; always create at 0 refs, always delete at the bound of 16). Then `slicefs --json root create|delete`. The journal records are `S <k> <op> <args>`, `D <k> <id>` and `E <k> <status> <text>`, and each one is synced. The actor exits with 3 when the daemon is gone or after a `Gone` text, and with 1 after any other error text. It pauses 200 to 1000 ms between commands.
- `crash_load refs-check` (`run_check`, pure `check` and `check_tag`): it runs `--json root list` on the unmounted store and applies the rules. A `D` create must be listed with its ID and name, unless a later command of the same journal deleted it. A `D` delete must not be listed. The one command in flight can be either way. An `E` passes only with "ended before it answered request" or "are gone with no answer". Each model-in ref that this round did not delete must stay. An actor-named ref that the actor did not make fails. Then `root log` must read every listed ref, and `t0` must be a tag with its first target. On a pass it writes the model out and prints `refs-check: pass d= s= inflight= refs=`.
- `crash_load plan` prints `kill=time|sight`, from the round seed. A unit test checks that 1,000 rounds give 400 to 600 of each kind.
- `crash.sh`: `setup` makes `t0` (`--json root clone ... --kind tag`), keeps `t0.target` and writes an empty `refs.model`. In the kill mode, `load_round` starts the actor with `setsid`. In a sight round, `kill_round` polls `ctl/*.running` every 10 ms for at most 20 s; at the limit the kill counts as a time kill (`kill=sight-limit` and a NOTE). After the load processes end, it waits up to `LIM_LOAD_EXIT` for the actor and requires status 3. Then it kills the actor's process group, before the copy and the remount. `check_round` gets `live=` from `crashed/ctl/*.running` and `refs=<D>/<S>` from the journal, and runs `refs-check` after the clean unmount and before scrub. On a pass, it moves the model forward. `keep` and `stop_all` cover the actor files and the process group.
- `docs/design/write-log.md`: "### A round" has 8 steps now (the actor, kill on sight, `live=`, the ref check rules). The kept files of a failed round and the round-line fields (`kill=`, `refs=`, `live=`, the `refs-check:` line) are updated too.

## Crash run (Task 3)

Command: `CRASH_SEED=3603000000000001 CRASH_ROUNDS=10 CRASH_WORK_VOL=slicefs-crash-work-3603 SLICEFS_TARGET_VOL=slicefs-target-3603 scripts/docker-linux-test/run.sh crash kill` (log: `target/36-03-crash-kill.log`). Header: `rev=29472437d40a8acaee352c1977e18bcb55878898 dirty=no`, `kernel=7.2.12-orbstack cpus=32 workers=8(default)`, `format: slicefs-store 9`.

```
RESULT crash-kill: PASS rounds=10 time=430s
```

| Round | kill_after_ms | kill | refs (D/S) | live | inflight | commits | time | result |
|---|---|---|---|---|---|---|---|---|
| 1 | 49268 | time | 31/31 | no | - | 1 | 54 s | PASS |
| 2 | 39929 | time | 27/28 | no | create | 1 | 45 s | PASS |
| 3 | 8874 | time | 4/5 | yes | delete | 0 | 32 s | PASS |
| 4 | 72985 | time | 51/51 | no | - | 2 | 78 s | PASS |
| 5 | 8652 | time | 7/7 | no | - | 0 | 20 s | PASS |
| 6 | 35040 | sight | 20/21 | yes | delete | 0 | 44 s | PASS |
| 7 | 10566 | sight | 3/4 | yes | delete | 0 | 22 s | PASS |
| 8 | 41843 | sight | 26/27 | yes | delete | 1 | 46 s | PASS |
| 9 | 38177 | sight | 20/21 | yes | delete | 1 | 44 s | PASS |
| 10 | 34385 | sight | 26/27 | yes | delete | 1 | 39 s | PASS |

Every round had `scrub=clean stats=ok gc=ok`, and each `refs-check` passed.

- Catch rate of a kill on sight: 5 of 5 sight rounds have `live=yes` (100 %), and no round reached the 20 s limit. One time round (3) also hit a live request by chance. The rate is far above one in four, so the `root commit` fallback of CONTEXT [Kill during a live request] was not needed.
- The final journal of round 10 ends with `E 27 1 {"error":"the mount of /work/run/store ended before it answered request ...; the request may or may not have run; ..."}`. This is the Gone path, end to end.
- What the live kills caught: in all 6 `live=yes` rounds (3, 6, 7, 8, 9, 10), the command in flight was a `root delete`. No `root create` was killed live in this run. So the "create in flight" path after a live kill was seen only in round 2 (a time kill, `live=no`) and in the unit tests. 36-04 should know this.
- Actor refs at the end of each round: 1, 4, 5, 4, 9, 5, 5, 2, 3, 0. The bound of 16 was not reached in this run; a unit test covers it.
- Time per round: 430 s / 10 = 43 s (the mean of the `time=` fields is 42.4 s). The 50-round kill run of 2026-11-29 took 2154 s / 50 = 43 s per round, on a GitHub `ubuntu-latest` runner (another host, and no round lines are kept). The mean kill time of this run is 34.0 s, so a round adds 8.4 s on average (median about 5 s). The new steps are small: `refs-check` took 18 ms on the final store in Docker, and the actor stop adds at most about 1.2 s (the pause plus one 200 ms client poll). The large extra times are in rounds with `commits=0` (round 3: 23 s, rounds 5 and 7: 11 s). The steps are not timed one by one, so their cause is not measured here.
- Before the 10-round run, a one-round smoke (`CRASH_ONLY=7`) passed with `kill=sight refs=9/10 live=yes`.

## Task Commits

1. Task 1: actor, journal, oracle, unit tests (and the `kill=` field of `plan`): `d31fbff` (test)
2. Task 2: crash.sh wiring and write-log.md: `75371bb` (feat)
3. Task 3: fix found by the Docker smoke: `2947243` (fix)
4. First summary: `5b99d4b` (docs)
5. Review follow-up, unit tests and doc text only: `ffdeeba` (test)

`commits: 5` counts `66c3591..ffdeeba`. The commit of this updated summary comes after it.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] The oracle flagged a ref that this round made and then deleted**
- Found during: Task 1. An offline sanity run of the actor and `refs-check` on a seeded store, on the host, with no mount.
- Issue: the presence rule for a `D` create did not look at a later delete in the same journal.
- Fix: the oracle applies the presence rule after the whole journal is read. New test: `a_create_then_a_delete_in_one_round` (RED, then GREEN).
- Files: `refs.rs`. Commit: `d31fbff`.

**2. [Rule 1 - Bug] The setup refused a good t0 target**
- Found during: Task 3, the first Docker smoke (`SETUP FAILED: the tag t0 ()`).
- Issue: an object key prints as 66 hex digits, but the setup check wanted 64. The `--tag-target` help text also said "64 hex".
- Fix: the check now accepts any non-empty hex, and the help text says "its hex as `root list` prints it".
- Files: `crash.sh`, `main.rs`. Commit: `2947243`.

**3. [Rule 2 - Missing check] Two oracle rules more than the plan lists**
- An actor-named ref that is not in the model in, has no `D`, and is not the create in flight fails ("was not made by the actor"). A delete `D` must print the deleted ID.
- Both are tested (`a_ref_that_the_actor_did_not_make_fails`, `an_acknowledged_delete_must_not_be_listed`). The test of the delete ID, and the test of two refs named `t0` in `the_setup_tag_must_name_its_first_target`, came in a later commit, after a review of this summary.

### Process notes

- TDD: the RED state was shown locally: 15 tests failed on `todo!()` bodies, and the create-then-delete test failed once more later. It was not committed alone, because the launch rules require `cargo test --workspace` to pass before each commit.
- `main.rs` belongs to Tasks 1 and 2. The `kill_kind` change of Task 2 step 1 went into the Task 1 commit, because both edits were in one file.
- Branch: `feat/phase-36-plan-03` from `origin/plan/phase-36`, as the launch message said. The plan text names `feat/phase-36-crash-refs` from `develop`.
- `run.sh crash kill` used its own volumes: `slicefs-target-3603` and `slicefs-crash-work-3603`. Both were removed after the runs.

## Gate Results

- `scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=1.100.0 result=ok`. It ran before each commit; the last run is in `target/36-03-gate/clippy.log` (`EXIT=0`).
- Host `cargo test --workspace`: `EXIT=0` before commits 1 and 2 (`target/36-03-gate/host-test-t1.log`), before commit 3 (`target/36-03-gate/host-test.log`), and before the last code commit (`target/36-03-gate/host-test-final.log`).
- `cargo test -p slicefs-cli --example crash_load`: 63 passed.
- The crash run and the Docker `run.sh test` ran at `2947243`. The later commit changes only unit tests (`refs.rs`) and `write-log.md`, so neither run was made again.
- Not run in this plan: the stop mode and the soak. `setup` and `check_round` changed for them too (the `t0` clone, and the ref check with no journal). 36-04 runs the stop mode.
- `bash -n scripts/docker-linux-test/crash.sh`: ok. The acceptance greps (`grep -c`): `'\$T refs'` gives 2 (the actor line and the `$T refs-check` line), `'name t0'` gives exactly 1, and the `live=` pattern gives 2.
- Docker `run.sh test`: `EXIT=0` (`target/36-03-gate/docker-test.log`). The first try failed in `chunk-store` `index_tests::a_spilled_idx_is_the_same_as_one_from_ram` with `StoreWaitTimeout` (a 10 s store wait). That try ran at the same time as the host test run and the other agents. The rerun with no other load from this plan passed. No file of this plan touches that code.
- Docker `CRASH_ROUNDS=10 run.sh crash kill`: `RESULT crash-kill: PASS rounds=10 time=430s`.

## Product Faults

None. No crash round found a fault of the product.

## Left for Later Plans

- 36-04: the actor in the stop mode, the run-level rule "10 or more kill rounds with no `live=yes` fails", the `### The ref actor` subsection and the oracle rules 4, 7 and 8 in write-log.md, and the new result runs that replace the 2026-11-29 numbers in `write-log.md` and `docs/user/limits.md`.
- `docs/user/limits.md` is not in this plan, and nothing in it became false here.

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/examples/crash_load/refs.rs
- FOUND: d31fbff, 75371bb, 2947243, 5b99d4b, ffdeeba (ancestors of HEAD)
- FOUND: `RESULT crash-kill: PASS rounds=10` in target/36-03-crash-kill.log
