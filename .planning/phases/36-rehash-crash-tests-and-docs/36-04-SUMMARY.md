---
phase: 36-rehash-crash-tests-and-docs
plan: 04
subsystem: testing
tags: [crash-tests, refs, ctl-spool, docker, oracle, product-fault]
status: blocked

requires:
  - phase: 36-rehash-crash-tests-and-docs
    provides: "36-03: crash_load refs (create, delete), refs-check, kill on sight, t0"
provides:
  - "crash_load refs: every SC2 command (root create, root clone branch and tag, root delete, root commit -m with and without --snapshot, pin add --ref main, pin add <hash>, pin rm), model with kind and target"
  - "crash_load refs-check --crashed: the commit rule (Oracle 4) and the snapshot tag rule"
  - "crash_load watch and crash_load live: kill on sight of one command class, live labels"
  - "crash.sh: actor in the stop mode, read-only mount of an actor tag or pin (ro=), liveop=, want=, the no-live-kill run rule"
affects: [36-05, the fix plan of the product fault below]

actuals:
  tokens: 26000
  tasks: 2
  commits: 4
plan_head_before: 9f01f8f96564c3989b6581b5dc9f76a4cae466ec
plan_head_after: see the commit of this summary (the last commit of the branch)

tech-stack:
  added: []
  patterns:
    - "Kill on sight through a pipe: crash_load watch prints the label, the shell reader sends kill -9 at once (no unsafe code)"
    - "The sight class of a round comes from the count of earlier sight rounds of the base seed, so CRASH_ONLY=R gives the same class"

key-files:
  created:
    - .planning/phases/36-rehash-crash-tests-and-docs/runs/36-04/ (run logs and the small files of the failed round)
  modified:
    - crates/slicefs-cli/examples/crash_load/refs.rs
    - crates/slicefs-cli/examples/crash_load/main.rs
    - scripts/docker-linux-test/crash.sh
    - docs/design/write-log.md

key-decisions:
  - "Kill on sight of one class per sight round (clone, commit, snapshot, pin-add, pin-rm in turn), polled every 200 microseconds by crash_load watch; 36-03 polled any ctl/*.running every 10 ms from bash and caught only slow requests"
  - "The target of main before a commit comes from root log (no lock, no ctl request), not root list (that goes through the mount and makes its own .running file)"
  - "The plain-commit rule is weaker than the snapshot rule: a parent is weak, so a GC frees a commit that main moved past and the walk of main can end at a pruned parent before H; such a pass counts as weak=. The snapshot tag keeps its commit, so the tag rule (listed at the printed commit) is strong"
  - "The plan stopped at the product fault: no result tables in the docs, limits.md not changed"

requirements-completed: []

duration: about 60 min
completed: 2026-12-01
---

# Phase 36 Plan 04: Every ref command in the crash rounds Summary

**The ref actor now runs every SC2 command, the oracle checks acknowledged commits against the chain of main in a copy of the crashed store, a tag or pin of the actor mounts read-only after each crash, and the stop mode runs the actor. The first reported kill run found a product fault in round 2: `root log` of main fails with "commit ... is in the store but does not read" for a parent commit that a GC freed in part. The plan stopped there, as the launch rules say. OPS-02 is not done.**

## Status: blocked by a product fault

Task 1 and Task 2 are done and committed. Task 3 is blocked: the 20-round kill run failed, so the result tables of `write-log.md` and `docs/user/limits.md` were not replaced. The Task 3 acceptance greps fail on purpose (`grep -c 'format 8'` is still 1 in each doc). The description text of `write-log.md` that the code commits made false is updated.

Warning for a merge: with this branch, `crash kill` (and `crash.yml`) fails each time the fault shows, because refs-check runs `root log` of every ref.

## Product fault (for its own fix plan)

Run: `CRASH_SEED=3604000000000001 CRASH_ROUNDS=20 scripts/docker-linux-test/run.sh crash kill` (log `target/36-04-crash-kill.log`, header `rev=47630d788908ebebf9bdbb555b6fc8f158f16522 dirty=no`, `kernel=7.2.12-orbstack-00394-gbecdd6130068 cpus=32 workers=8(default)`).

```
round 1/20 ... kill=time ... refs=23/23 live=no ro=- commits=0 gcs=0 remount_s=1 scrub=clean stats=ok gc=ok store_mib=44 time=29s result=PASS
round 2/20 ... kill=time ... refs=27/27 live=no ro=- commits=1 gcs=0 remount_s=1 scrub=clean stats=ok store_mib=180 time=34s result=FAIL reason=refs-check: refs-check: FAIL command 1 (commit 1e564ca7...): no chain of main from a crashed copy
RESULT crash-kill: FAIL round=2 reason=FAIL: refs-check: ...
```

The full refs-check output (`runs/36-04/refs-check.out`) has two kinds of lines:
- `root log of main in the crashed copy does not read: ... commit 1e3932159f4e33e39c78636ea94a546a675215c418aafb63e6e47924bd05c2a590 is in the store but does not read: commit object ... is missing: object not in the store: ObjectId(1e:8ab94dc4b6bf9ff8)`
- the same error for `root log` of main and of six refs of the actor (snapshot tags c2-5, c2-11, c2-17, c2-18 and pins r2-24, r2-26) in the store after the clean unmount: all chains that go through `1e3932`.

Facts (each checked):
- The error reproduces offline on the host on a copy of the kept `store-crashed`: `slicefs root log <copy> main` prints `r2-22` back to `r2-1`, then `r1-23` (`a567be6aff60`, 03:39:16Z), then the error on its parent `1e3932`.
- `walk_log` (`crates/slicefs-cli/src/roots.rs`) prints `(pruned)` when `contains(to_id(key))` is false. Here `contains` is true, and `read_commit` (`crates/metadata/src/commit.rs`) fails because the chunk `1e:8ab94dc4b6bf9ff8` that the commit object names is not in the store.
- `1e3932` is not the target of any ref in `root list` of the crashed copy; only the parent link of `r1-23` names it.
- `slicefs scrub` of the crashed copy is clean (scrub does not read parents).
- Round 1's refs-check passed, so `root log` of main read at the end of round 1 (before scrub, stats and the offline gc of round 1).
- In round 2, every `S ... commit` and `S ... snapshot` record has `before` `-`: `root log` of main did not read before round 2's first command. In stop round 5 (another run, same binary) the same records have real hashes, so `root log` does read on a live mount; the fault was in the store at the start of round 2.
- The commit `r1-23` has the time 03:39:16Z; the daemon of round 1 was killed at about 03:39:14.5 (the last FUSE lines before the kill). So the actor's `root commit -m r1-23` passed its daemon check just before the kill and ran offline. The offline recovery path of `root commit` replayed the write log and committed it. The round 1 remount found nothing to replay (no replay lines in `mount.log`). So round 1 tested the offline recovery path, not the remount replay.

Likely cause (not proven): a GC (the offline `slicefs gc` at the end of round 1 is the first candidate) freed the chunk of the commit object `1e3932` but left its top object findable, or the offline replay commit wrote the commit object so that a GC frees its parts apart. Either way it breaks the rule of CMT-03 / D14: a parent that is gone must read as pruned, never as damage.

Files: `.planning/phases/36-rehash-crash-tests-and-docs/runs/36-04/` (both run logs, `refs.journal`, `refs-check.out`, `refs.model`, `refs.out`, `t0.target`, `mount.log.gz`, the two smoke logs). The two stores are in `/Users/alexanderfedin/projects/slicefs/.claude/worktrees/agent-a8a9fabe5345cdd8b/target/36-04-evidence/failed-r2/` (`store-crashed/`, `store/`, 412 MiB with the other kept files). A cleanup of this worktree deletes them.

## What was built

- `crash_load refs` (`refs.rs`): the draw has seven classes (create, clone, delete, commit, snapshot, pin add, pin rm) with the same weight among the classes that are allowed now; a clone is a branch or a tag (half and half) of `main`, `t0` or an own ref; a pin add is `--ref main` or the hash of `t0` or of an own tag (half and half). At the bound of 16 own refs only `root delete` and `pin rm`. Snapshot tags are named `c<R>-<k>`. The `S` record of a commit carries main's target from `root log`, read just before the daemon check. The model line is `<id> <name> <kind> <target>`.
- `refs-check` (`check`, `commit_rule`): rules 1 to 6 and 9 of CONTEXT [Oracle] for all commands. New: the kind and the printed target of each made ref, the asked hash of `pin add <hash>`, the ID of `pin rm`, the kind and target of model-in refs, the in-flight exemption by name for clone, pin add and snapshot, and the commit rule on `--crashed` (see key-decisions for why the plain rule is weaker). The pass line has `weak=`.
- `crash_load watch` and `crash_load live`; `plan` prints `want=<class>`.
- `crash.sh`: the stop mode starts the actor (a stop round whose actor ends before the stop fails); `crashed-check` before the remount, removed after refs-check; the read-only mount (`mnt $W/mnt $LIM_MOUNT --root "$id"`, `ls -A`, `umnt`) after refs-check, `ro=`; `want=`, `liveop=` and `ro=` on the round line; `end_run` prints `live rounds=`, a NOTE per class with no live kill, and fails a run of 10 or more rounds (not `CRASH_ONLY`) with no `live=yes` round.

## Runs

| Run | Result | live=yes | Notes |
|---|---|---|---|
| Kill smoke, `CRASH_ONLY=3` (sight, want=clone) | PASS, 32 s | 1 (`liveop=clone`) | `refs=24/25 ro=ok`, `refs-check: pass d=24 s=25 inflight=clone refs=11 weak=0` |
| Stop smoke, 2 rounds | PASS, 153 s | 0 | `refs=23/23`, `refs=28/28`, `ro=-`, `ro=ok` |
| Kill, 20 rounds (reported) | FAIL in round 2 (product fault) | 0 | rounds 1 and 2 were time rounds; no sight round ran |
| Stop, 5 rounds (reported) | PASS, 374 s | 0 | `refs=` 23/23, 28/28, 19/20, 23/23, 24/25; `ro=` -, ok, ok, ok, ok; all `scrub=clean gc=ok` |

All runs: seed `3604000000000001`, volumes `slicefs-target-3604`, `slicefs-cargo-3604`, `slicefs-crash-work-3604` (removed after the runs), a Mac with OrbStack (32 CPUs).

Live catches per command (the launch rule): `clone` 1 (the smoke only). `commit`, `snapshot`, `pin add` and `pin rm`: 0, because the reported kill run ended in round 2, before its first sight round (round 3). `create`: 0. `delete`: 0 in this plan. The stop mode does no kill on sight. No more rounds were run, because the launch rules say to stop at a product fault. `weak=` was 0 in every refs-check that passed (9 lines: 1 kill smoke, 2 stop smoke, 1 kill run, 5 stop run), so the pruned exemption of the commit rule was not used.

Stop-mode commit rule: the stop rounds acknowledged commits and snapshots with real `before` hashes (stop round 5: `S 5 snapshot c5-5 1ecc44c8...`, `S 22 commit 1e2c6b56...`), and refs-check passed, so the commit rule ran on real chains there. In the failed kill round, `before` was `-`, so only the "H in the chain" half could run.

## Task Commits

1. Task 1: actor, oracle, watch and live, unit tests: `cb1876f` (feat)
2. Task 2: crash.sh wiring: `47630d7` (feat)
3. Docs: the design text that the code made false: `833b24c` (docs)
4. This summary and the run files (docs)

## Deviations from Plan

**1. [Rule 2 - Missing check] Kill on sight of one command class, polled from Rust**
- The launch message asks that each new command is caught live. 36-03's bash poll (every 10 ms, any `.running`) caught only `root delete`. Now `crash_load watch` polls every 200 microseconds for the class `want=`; the sight rounds of a run take the five classes in turn. This changes CONTEXT [Kill during a live request] ("any `ctl/*.running`, every 10 ms"); the design doc says the new rule. Commit `cb1876f`, `47630d7`.

**2. [Rule 3 - Blocking] `main.rs` changed** (not in `files_modified`): new arguments, the `watch` and `live` subcommands, `want=` in `plan`, help texts. Commit `cb1876f`.

**3. [Rule 2] More oracle rules than the plan lists:** the kind and target of each made ref and of each model-in ref, the asked hash of `pin add <hash>`.

**4. [Rule 2] A stop round fails when the actor ends before the stop** (else a short journal would pass and prove nothing).

**5. Scope cut at the product fault:** Task 3 is not done (no new result tables; `docs/user/limits.md` unchanged; its text "What the crash tests check" is not false, only short of the ref rules). The plan's `verify` of Task 3 fails.

### Process notes

- TDD: the tests of Task 1 were written first against `todo!()` bodies; 19 failed (RED), then all 75 passed (GREEN); the want-class change added one test (76). The RED state was not committed alone, because the launch rules need `cargo test --workspace` to pass before each commit.
- An offline sanity run on the host (no mount; `slicefs seed`, the actor for 15 s against a `sleep` PID, then refs-check with `--crashed`) passed 3 rounds, and a negative control (a deleted model ref) failed as it must.
- Branch: `feat/phase-36-plan-04` from `origin/develop`, as the launch message says (the plan text names `feat/phase-36-crash-refs-all`). Not pushed.
- Test weakness seen in round 1: the window between the daemon check and the client's probe of the server lock lets an acknowledged command run offline after the kill (36-03 had the same window). The oracle allows it, but such a round does not test the remount replay.

## Gate Results

- `scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=1.100.0 result=ok`, `UNSAFE files=39 tokens=179 result=ok`, `EXIT=0` (`target/36-04-gate/clippy.log`), on the code of `cb1876f`/`47630d7`.
- Host `cargo test --workspace`: `EXIT=0`, 110 `test result: ok`, no FAILED (`target/36-04-gate/host-test-t1.log`), same code.
- `cargo test -p slicefs-cli --example crash_load`: 76 passed.
- `bash -n scripts/docker-linux-test/crash.sh`: ok. Greps: `no round killed the daemon during a live request` 1, `LIM_MOUNT --root` 1, `crashed-check` 4, `--snapshot` in refs.rs >= 1, `"clone"\|"pin"` in refs.rs >= 2, `^### The ref actor` in write-log.md 1.
- Docker `run.sh test`: `EXIT=0`, 111 `test result: ok`, no FAILED (`target/36-04-gate/docker-test.log`), at `833b24c`, with no crash run or host test beside it.
- Crash runs: see "Runs" (kill FAIL on the product fault, stop PASS).

## Known Stubs

None.

## Threat Flags

None. No new network, auth or store-format surface; the changes are in the test tool and the test driver.

## Self-Check: PASSED

- FOUND: `crates/slicefs-cli/examples/crash_load/refs.rs`, `runs/36-04/refs-check.out`, `target/36-04-evidence/failed-r2/store-crashed/`
- FOUND: `cb1876f`, `47630d7`, `833b24c` (`git log 9f01f8f..HEAD`); the commit of this summary comes after them (`commits: 4`).
- The Docker volumes `slicefs-target-3604`, `slicefs-cargo-3604` and `slicefs-crash-work-3604` are removed.
