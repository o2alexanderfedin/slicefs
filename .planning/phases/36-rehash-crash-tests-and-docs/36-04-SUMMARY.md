---
phase: 36-rehash-crash-tests-and-docs
plan: 04
subsystem: testing
tags: [crash-tests, refs, ctl-spool, docker, oracle]
status: complete

requires:
  - phase: 36-rehash-crash-tests-and-docs
    provides: "36-03: crash_load refs (create, delete), refs-check, kill on sight, t0"
provides:
  - "crash_load refs: every SC2 command (root create, root clone branch and tag, root delete, root commit -m with and without --snapshot, pin add --ref main, pin add <hash>, pin rm), model with kind and target"
  - "crash_load refs-check --crashed: the commit rule (Oracle 4) and the snapshot tag rule"
  - "crash_load watch and crash_load live: kill on sight of one command class, live labels"
  - "crash.sh: actor in the stop mode, read-only mount of an actor tag or pin (ro=), liveop=, want=, the no-live-kill run rule"
  - "docs: write-log.md 'The ref actor', the ref rules, 'Results'; limits.md 'What the crash tests check' with the 2026-12-01 runs"
affects: [36-05]

actuals:
  tokens: 34000
  tasks: 3
  commits: 7
plan_head_before: 9f01f8f96564c3989b6581b5dc9f76a4cae466ec
plan_head_after: the commit of this summary (the last commit of the branch)

tech-stack:
  added: []
  patterns:
    - "Kill on sight through a pipe: crash_load watch prints the label, the shell reader sends kill -9 at once (no unsafe code)"
    - "The sight class of a round comes from the count of earlier sight rounds of the base seed, so CRASH_ONLY=R gives the same class"

key-files:
  created:
    - .planning/phases/36-rehash-crash-tests-and-docs/runs/36-04/
  modified:
    - crates/slicefs-cli/examples/crash_load/refs.rs
    - crates/slicefs-cli/examples/crash_load/main.rs
    - scripts/docker-linux-test/crash.sh
    - docs/design/write-log.md
    - docs/user/limits.md

key-decisions:
  - "Kill on sight of one class per sight round (clone, commit, snapshot, pin-add, pin-rm in turn), polled every 200 microseconds by crash_load watch; 36-03 polled any ctl/*.running every 10 ms from bash and caught only slow requests"
  - "The target of main before a commit comes from root log (no lock, no ctl request), not root list (that goes through the mount and makes its own .running file)"
  - "The plain-commit rule is weaker than the snapshot rule: a parent is weak, so a GC frees a commit that main moved past and the walk of main can end at a pruned parent before H; such a pass counts as weak=. The snapshot tag keeps its commit, so the tag rule (listed at the printed commit) is strong"
  - "The product fault that the first kill run found was fixed outside this plan (c394c24, branch fix/pruned-parent-read) and fast-forwarded into this branch"

requirements-completed: [OPS-02]

duration: about 2 h (with the stop for the product fault)
completed: 2026-12-01
---

# Phase 36 Plan 04: Every ref command in the crash rounds Summary

**The ref actor runs every SC2 command, the oracle checks each acknowledged commit against the chain of main in a copy of the crashed store, a tag or pin of the actor mounts read-only after each crash, and the stop mode runs the actor. The first kill run found a product fault in `root log` (fixed in `c394c24`). With the fix, a 20-round kill run passed with 8 live kills that cover every command class, and a 5-round stop run passed.**

## Product fault and its fix

The first 20-round kill run (`CRASH_SEED=3604000000000001`, rev `47630d7`) failed in round 2: `root log` of `main` stopped with "commit 1e3932... is in the store but does not read ... object not in the store: ObjectId(1e:8ab94dc4b6bf9ff8)". `1e3932` was a parent commit that no ref names. Scrub was clean, and the error repeated offline on a copy of the kept store.

Cause (from the debug session `.planning/debug/pruned-parent-read.md`): a commit object is two store objects, a chunk with the commit bytes and a manifest node whose ID is the commit key. A GC frees dead objects one at a time; in a mostly live pack it punches only whole 4 KiB blocks between kept records. So a GC can free the chunk of a dead parent and keep its node. `walk_log` took "the node is in the store" as "the commit is there" and called this normal pruned state damage (CMT-03, D14). The fault was on the read side only. The freed commit `r1-19` was made on the live mount before the kill, so the offline `root commit` of round 1 (see the process notes) is not part of the cause.

Fix: `c394c24` "fix(roots): a parent that a GC freed in part reads as pruned" (branch `fix/pruned-parent-read`, built on this branch at `e823e29`; `e0d5e06` adds the debug file). This branch took both commits with `git merge --ff-only`. The files of the failed run stay in `runs/36-04/` (`crash-kill-fail-47630d7.log`, `refs.journal`, `refs-check.out`, `refs.model`, `refs.out`, `t0.target`, `mount.log.gz`).

## What was built

- `crash_load refs` (`refs.rs`): seven classes (create, clone, delete, commit, snapshot, pin add, pin rm) with the same weight among the classes that are allowed now. A clone is a branch or a tag (half and half) of `main`, `t0` or an own ref. A pin add is `--ref main` or the hash of `t0` or of an own tag (half and half). At the bound of 16 own refs, only `root delete` and `pin rm`. Snapshot tags are named `c<R>-<k>`. The `S` record of a commit has main's target from `root log`, read before the daemon check. The model line is `<id> <name> <kind> <target>`.
- `refs-check` (`check`, `commit_rule`): rules 1 to 6 and 9 of CONTEXT [Oracle] for all commands; also the kind and printed target of each made ref, the asked hash of `pin add <hash>`, the ID of `pin rm`, the kind and target of model-in refs, the in-flight exemption by name for clone, pin add and snapshot. The commit rule runs on `--crashed`: H in the chain passes; the target before the request in the chain without H fails (main went back); a walk that ends at a pruned parent after at least one commit passes as `weak=`; any other chain fails.
- Why the plain-commit rule is weaker than the snapshot rule: a parent is weak, so a GC frees a commit that main moved past, and the walk of main can end at a pruned parent before it reaches H. The rule cannot then tell a lost H from a freed H. The snapshot tag keeps its commit, so "the tag is listed at H" is a strong check.
- `crash_load watch` (polls `ctl/` every 200 microseconds for a `.running` request of one class) and `crash_load live` (the labels of the `.running` files of the crashed copy); `plan` prints `want=<class>` (the sight rounds of a base seed take clone, commit, snapshot, pin-add, pin-rm in turn).
- `crash.sh`: the stop mode starts the actor (a stop round whose actor ends before the stop fails); `crashed-check` before the remount, removed after refs-check; the read-only mount (`mnt $W/mnt $LIM_MOUNT --root "$id"`, `ls -A`, `umnt`) after refs-check, `ro=`; `want=`, `liveop=` and `ro=` on the round line; `end_run` prints `live rounds=`, a NOTE for each class with no live kill, and fails a run of 10 or more rounds (not `CRASH_ONLY`) with no `live=yes` round.
- Docs: `write-log.md` has "The ref actor", the ref rules in "The check rule", the new "A round", the kept files, the round line, the end lines and a new "Results" subsection; `limits.md` "What the crash tests check" has the ref commands, the ref checks and the new results table. The 2026-11-29 crash tables are replaced. The soak numbers of 2026-11-29 stay (no new soak run), marked as an older store format.

## Results

| Run | Rev | Result | Time | live=yes | Log |
|---|---|---|---|---|---|
| Kill, 20 rounds | `c394c24` | PASS | 813 s | 8 of 20 | `runs/36-04/crash-kill-pass-c394c24.log` |
| Stop, 5 rounds | `47630d7` | PASS | 374 s | - | `runs/36-04/crash-stop-pass-47630d7.log` |
| Kill, 20 rounds | `47630d7` | FAIL round 2 (the fault above) | - | 0 | `runs/36-04/crash-kill-fail-47630d7.log` |
| Kill smoke, `CRASH_ONLY=3` | `47630d7` | PASS | 32 s | 1 (clone) | `runs/36-04/36-04-smoke-kill.log` |
| Stop smoke, 2 rounds | `47630d7` | PASS | 153 s | - | `runs/36-04/36-04-smoke-stop.log` |

All runs: base seed `3604000000000001`, a Mac with OrbStack, kernel `7.2.12-orbstack-00394-gbecdd6130068`, 32 CPUs, `workers=8(default)`, `format: slicefs-store 9`, `dirty=no`. The passing kill run was made by the coordinator after the fix. The stop run used the build before the fix, which changes only how `root log` reads a parent; it passed. The fix and the debug file came after the stop run, and no code of the actor or the driver changed after it.

Live catches per command (the passing kill run, `live rounds=8 of 20 ops=clone=1,clone-tag=1,commit=2,pin-hash=1,pin-rm=2,snapshot=1`):

| Class | Live kills | Sight rounds |
|---|---|---|
| clone | 2 (clone 1, clone-tag 1) | 3 (`liveop=clone`), 9 (`liveop=clone-tag`) |
| commit | 2 | 4, 13 |
| snapshot | 1 | 5; round 14 reached the 20 s limit (`kill=sight-limit`) |
| pin add | 1 (pin-hash) | 15; round 7 reached the 20 s limit; no `pin-ref` live kill |
| pin rm | 2 | 8, 17 |
| create, delete | 0 | no sight round looks for them |

So each of the five new command classes was caught live at least once. Not caught live: `pin add --ref` (only `pin add <hash>` was), `root create` and `root delete` in this run (36-03 caught `delete` 6 times).

Other numbers of the passing kill run: every round `scrub=clean stats=ok gc=ok`; `ro=ok` in 19 rounds (round 1 `ro=-`); `weak=12`, `9` and `6` in rounds 7, 18 and 19 (the three rounds with `gcs=1`), `weak=0` in the other 17, so 27 acknowledged commits passed only at a pruned parent; no `+m` in `matched=`. The stop run: `refs=` 23/23, 28/28, 19/20, 23/23, 24/25; `ro=` -, ok, ok, ok, ok; `weak=0` in each round; no `+m`.

Each number of the new doc text and its log line:

| Doc text | Log line |
|---|---|
| kill 20 rounds, PASS, 813 s | `RESULT crash-kill: PASS rounds=20 time=813s` |
| 8 of 20 live | `live rounds=8 of 20 ops=clone=1,clone-tag=1,commit=2,pin-hash=1,pin-rm=2,snapshot=1` |
| 10 sight rounds, 2 at the limit (pin-add, snapshot) | round lines 3, 4, 5, 7, 8, 9, 13, 14, 15, 17 (`kill=sight`/`sight-limit`); `NOTE round 7: no live pin-add request`, `NOTE round 14: no live snapshot request` |
| clone 2 (1 + 1), commit 2, snapshot 1, pin add 1, pin rm 2 | the `live rounds=` line above |
| 19 rounds `ro=ok`, round 1 `ro=-` | round lines 1 to 20 |
| 27 weak commits in 3 rounds with `gcs=1` | `refs-check: pass ... weak=12` (round 7), `weak=9` (18), `weak=6` (19); round lines 7, 18, 19 `gcs=1` |
| stop 5 rounds, PASS, 374 s | `RESULT crash-stop: PASS rounds=5 time=374s` |
| stop `refs=` 19/20 to 28/28, `ro=ok` in 4 of 5, `weak=0` | stop round lines 1 to 5, `refs-check: pass` lines |
| 41 s and 75 s per round | 813 / 20 = 40.65; 374 / 5 = 74.8 |
| kernel 7.2.12-orbstack, 32 CPUs, 8 workers | `env kernel=7.2.12-orbstack-00394-gbecdd6130068 cpus=32 workers=8(default)` |
| format 9 | `format: slicefs-store 9 (store header with feature flags, commits and refs)` |
| no `+m` | no `matched=` field with `+` in either log |

## Task Commits

1. Task 1: actor, oracle, watch and live, unit tests: `cb1876f` (feat)
2. Task 2: crash.sh wiring: `47630d7` (feat)
3. Docs, part 1: the design text that the code made false: `833b24c` (docs)
4. First summary (blocked) and the run files: `e823e29` (docs)
5. The fix of the product fault, from `fix/pruned-parent-read`: `c394c24` (fix), `e0d5e06` (debug file), not made in this plan
6. Task 3: the results in the docs, the passing run log, this summary (docs)

`commits: 7` counts `9f01f8f..HEAD` with the commit of this summary, the two fix commits included.

## Deviations from Plan

**1. [Rule 2 - Missing check] Kill on sight of one command class, polled from Rust**
- The launch message asks that each new command is caught live. 36-03's bash poll (every 10 ms, any `.running`) caught only `root delete`. Now `crash_load watch` polls every 200 microseconds for the class `want=`, and the sight rounds of a run take the five classes in turn. This changes CONTEXT [Kill during a live request] ("any `ctl/*.running`, every 10 ms"); the design doc says the new rule. Commits `cb1876f`, `47630d7`.

**2. [Rule 3 - Blocking] `main.rs` changed** (not in `files_modified`): new arguments, the `watch` and `live` subcommands, `want=` in `plan`, help texts. Commit `cb1876f`.

**3. [Rule 2] More oracle rules than the plan lists:** the kind and target of each made ref and of each model-in ref, the asked hash of `pin add <hash>`.

**4. [Rule 2] A stop round fails when the actor ends before the stop** (else a short journal would pass and prove nothing).

**5. Product fault:** the plan stopped at the failed kill run as the launch rules say; the fix came from another branch (`c394c24`), and the passing 20-round kill run was made by the coordinator at `c394c24`, not by this agent. The stop run of this plan is at `47630d7`.

**6. `target/36-04-crash-kill.log`:** the plan's verify reads this file. It is now a copy of the passing run log; the failed run log is `target/36-04-crash-kill-fail-47630d7.log`.

### Process notes

- TDD: the tests of Task 1 were written first against `todo!()` bodies; 19 failed (RED), then all 75 passed (GREEN); the want-class change added one test (76). The RED state was not committed alone, because the launch rules need `cargo test --workspace` to pass before each commit.
- An offline sanity run on the host (no mount; `slicefs seed`, the actor for 15 s against a `sleep` PID, then refs-check with `--crashed`) passed 3 rounds, and a negative control (a deleted model ref) failed as it must.
- Branch: `feat/phase-36-plan-04` from `origin/develop`, as the launch message says (the plan text names `feat/phase-36-crash-refs-all`). Not pushed.
- Test weakness seen in round 1 of the failed run: the window between the daemon check and the client's probe of the server lock lets a command run offline after the kill (`r1-23`, time 03:39:16Z, after the kill at about 03:39:14.5). The oracle allows it, but such a round tests the offline recovery path of `root commit`, not the remount replay. 36-03 had the same window.
- The Docker volumes of this plan (`slicefs-target-3604`, `slicefs-cargo-3604`, `slicefs-crash-work-3604`) are removed. The kept stores of the failed round are in `target/36-04-evidence/failed-r2/` of this worktree only.

## Gate Results

- `scripts/safety/clippy.sh` on the final tree (`e0d5e06` plus the doc changes): `CLIPPY os=Darwin toolchain=1.100.0 result=ok`, `UNSAFE files=39 tokens=179 result=ok`, `EXIT=0` (`target/36-04-gate/clippy-final.log`)
- Host `cargo test --workspace` on the final tree: `EXIT=0`, 110 `test result: ok`, no FAILED (`target/36-04-gate/host-test-final.log`)
- Earlier, at `47630d7`: clippy ok, host tests `EXIT=0` (110 ok), Docker `run.sh test` `EXIT=0` (111 ok, at `833b24c`, alone).
- `cargo test -p slicefs-cli --example crash_load`: 76 passed.
- Task 3 verify: `RESULT crash-kill: PASS rounds=20` in `target/36-04-crash-kill.log`, `RESULT crash-stop: PASS` in `target/36-04-crash-stop.log`, `^### The ref actor` in `write-log.md`: all ok.
- Acceptance greps: `^### The ref actor` 1; `format 8` 0 in `docs/user/limits.md` and 0 in `docs/design/write-log.md`; `no round killed the daemon during a live request` 1 and `LIM_MOUNT --root` 1 in `crash.sh`; `--snapshot` >= 1 and `"clone"\|"pin"` >= 2 in `refs.rs`.

## Known Stubs

None.

## Threat Flags

None. No new network, auth or store-format surface; the changes are in the test tool, the test driver and the docs.

## Self-Check: PASSED

- FOUND: `crates/slicefs-cli/examples/crash_load/refs.rs`, `runs/36-04/crash-kill-pass-c394c24.log`, `runs/36-04/crash-stop-pass-47630d7.log`
- FOUND: `cb1876f`, `47630d7`, `833b24c`, `e823e29`, `c394c24`, `e0d5e06` (ancestors of HEAD)
