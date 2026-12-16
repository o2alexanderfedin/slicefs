---
phase: 53-seed-cli-tag-only-required-name-idempotent
plan: 10
subsystem: test-scripts
status: complete
tags: [docker, macos, fskit, release-image, power-loss, measuring, seed, store-create, root-clone, "#622", "#623"]

requires:
  - "53-05: seed and import refuse a path with no store; seed makes no branch"
  - "53-09: scripts/docker-linux-test/seed-flow.sh (seed_flow BIN STORE SRC NAME BRANCH [store create options])"
provides:
  - "13 more scripts and READMEs on the flow store create -> seed --name -> root clone"
affects: []

tech-stack:
  added: []
  patterns:
    - "host scripts outside docker-linux-test source seed-flow.sh by its repo-relative path"
    - "a container with no /dk (release image, power-loss) writes the three commands inline"
    - "measuring scripts run store create and root clone outside the measured command"

key-files:
  created:
    - .planning/phases/53-seed-cli-tag-only-required-name-idempotent/deferred-items.md
  modified:
    - scripts/docker-linux-test/boost.sh
    - scripts/docker-linux-test/pool-bench.sh
    - scripts/docker-linux-test/s4-waiting.sh
    - scripts/docker-linux-test/s6-smallfsync.sh
    - scripts/release/image.sh
    - scripts/macos-mount-test/boost-test.sh
    - scripts/macos-mount-test/large-copy.sh
    - scripts/macos-mount-test/pool-bench.sh
    - scripts/macos-mount-test/README.md
    - scripts/power-loss/powerloss.sh
    - scripts/gc-memory/measure.sh
    - scripts/pack-measure/seed-measure.sh
    - scripts/pack-measure/README.md
    - docs/design/storage-backends.md
    - docs/design/store-format.md

key-decisions:
  - "pool-bench snap mode (#524) mounts the tag (--root snap), not a read-only clone: a cloned branch has no snapshot object"
  - "every script uses the branch main (export SLICEFS_BRANCH=main), as in 53-09"
  - "gc-memory clones main after the measured seed, because rehash needs a branch"

metrics:
  duration: "about 60 min"
  completed: 2026-12-15
actuals:
  tokens: 4800
  tasks: 3
  commits: 4
plan_head_before: 6a2d11b26629a76ae1b129062901612092cbe943
plan_head_after: 5414b1641e55727de682d654dd22c2f28540364b
---

# Phase 53 Plan 10: bench, macOS, power-loss, release-image and measuring scripts on the seed flow Summary

The last 13 script files make each store with `slicefs store create`, the tag with `slicefs seed --name`, and the branch they mount with `slicefs root clone`. The release image check runs the three commands as named steps, and a run of its mount script in Docker passes. The measuring scripts measure only the seed.

## What was built

- Docker `boost.sh`, `pool-bench.sh`, `s4-waiting.sh` and `s6-smallfsync.sh` source `seed-flow.sh` and export `SLICEFS_BRANCH=main`. In s4 and s6, each command of the flow keeps its 60 s bound (`sb`, as in `crash.sh`).
- Docker `pool-bench.sh` snap mode: the tag `snap` in its own new store (the two modes never share a store, because the script removes the store first). The mount is `--root snap`. The comment at the top says this.
- `scripts/release/image.sh`: the mount script runs `store-create`, `seed` and `root-clone` as their own `step`, so a failure names the step (T-53-20). It exports `SLICEFS_BRANCH=main` for the mount.
- macOS `boost-test.sh`, `large-copy.sh` and `pool-bench.sh` source `../docker-linux-test/seed-flow.sh` and export `SLICEFS_BRANCH=main`. The README shows the three commands and the export.
- `powerloss.sh`: the three commands inline, each with `timeout 60` and its own `die` (its container has only `/pl` and `/src`). The comment at the mount step now says that a seed adds a new tag, not a change of the branch.
- `gc-memory/measure.sh`: `store create` before `meas`, `seed --name base` in `meas`, then `root clone ... --name main` (each outside `meas` with `timeout "$TO"`).
- `pack-measure/seed-measure.sh`: `store create` before `/usr/bin/time -l`; a failed `store create` stops the script with its own text. The README names the two commands and the lowest build, v2.6.1 (`git tag --contains 0fc6145a`).
- Orchestrator extra: the table row of `only_engine_entries` (`docs/design/storage-backends.md`) and the new lock-file sentence (`docs/design/store-format.md`) of 273b6297 went through af:plain. The sentence now says "no file in that store" (the new store): an older store can still get a lock file on demand.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | b0b427d2 | test(53-10): Docker benches, spikes and the release image check use the seed flow |
| 2 | a42b7dce | test(53-10): macOS mount scripts and power-loss use the seed flow |
| 3 | 1ae735c7 | test(53-10): the measuring scripts make the store first and measure the seed alone |
| extra | 5414b164 | docs(53): plain English for the lock-file row and sentence of 273b6297 |

## Verification

| Check | Result |
|-------|--------|
| `bash -n` of the 11 scripts; `bash -n` of the extracted `image.sh` heredoc | ok |
| Plan seed regex, files of Task 1 / 2 / 3 | 0 / 0 / 0 (HEAD: 6 / 5 / 3) |
| `grep -c 'store create'`: image.sh / macOS README / three Task 3 files | 1 / 1 / 8 |
| Plan seed regex over `scripts/`, `.github/`, `docs/`, `README.md` | only error texts and `--tar-view` prose; no seed call without `--name` |
| `scripts/release/selftest.sh` | `SELFTEST ok files=28` |
| `run.sh s6 50` in Docker (`SLICEFS_TARGET_VOL=slicefs-target-53c`, background, `timeout`) | `RESULT s6: PASS`, all six store flows and runs ok |
| `image.sh` mount script in the `slicefs-fusetest` container with the Linux build of the 53c volume | `store-create`, `seed`, `root-clone`, mount, write, reads, unmount, daemon-exit ok; `MOUNT ok` |
| `large-copy.sh fskit` on the macOS host, `SIZE=4194304`, fresh `WORK`, `timeout 300` | `RESULT large-copy: PASS`; the store has the tag `base` and the branch `main`; no mount left |
| `seed-measure.sh` on the host, `INPUTS=rand RAND_BYTES=1000000`, 1 run, output to a file | CSV row and median row, `rc=0` |
| Docker `pool-bench.sh` in the `slicefs-fusetest` container (53c volume at `/target`, `/dk` mounted, 45 s wait, `timeout 580`): `POOL_BENCH_QUICK=1` | n=1 and n=2 rows, `mismatches=0`, `quick rc=0` |
| Same, `POOL_BENCH_QUICK=1 POOL_BENCH_SNAP=1 POOL_BENCH_WORKERS=1` | `bench snap n=1 ... read_mbs=220.7`, the `Workers: 1 (set)` check of `mnt()` passes, `snap rc=0` |
| Host, no mount: `store create`, `seed --name base`, `gc`, `gc --full`, `scrub`; then `root clone`, `rehash --dry-run` | ok (see the finding about rehash on a store with tags only) |
| `docs-check.py same-facts` (both pages) and `pages` | ok |
| `fault-ledger.sh --strict`, `storage-inventory.sh --gate`, `time-inventory.sh --gate` | exit 0 (`unclassified=0` in both inventories) |

Only syntax, the regex and review checked these scripts: Docker `boost.sh`, `s4-waiting.sh`; macOS `boost-test.sh`, `pool-bench.sh`; `powerloss.sh`; `gc-memory/measure.sh`. They run by hand, or with their own runners (boost-docker.sh, power-loss/run.sh, gc-memory/run.sh).

## Deviations from Plan

1. **[Rule 1 - Bug] pool-bench snap mode mounts the tag.** The plan put the snap seed "into the same store under another name". The two modes never share a store (the script removes the store before the snap seed), so the snap mode makes its own store with the tag `snap`. The old mount was a read-only mount of the seeded branch, whose head had a snapshot object (#524). A branch from `root clone` stays plain (`RefMap::clone_ref`: only a tag gets a snapshot object). So the mount is now `--root snap` (`MARGS=(--root snap)`). A tag mount opens a reader of the tag commit (`Reader::open_tag`), and a reader of a commit with a snapshot object reads from that object, with no read of a pack table (`crates/storage-engine/src/reader.rs`, lines 245-259). The quick snap run in Docker passes. `--follow-interval 0` is gone: it needs `--read-only`, and a tag mount shows one fixed commit.
2. **[Rule 2 - owner rule] macOS `pool-bench.sh` had `pkill -9 -f "mount --store $R/store"`.** The owner rules forbid `pkill -f` in scripts too. MP is the pid of `/usr/bin/time`, the parent of the daemon, so the script now runs `pkill -9 -P $MP` before `kill -9 $MP` (by parent pid, not by a pattern).
3. **[Rule 3] gc-memory clones the branch main.** `rehash --dry-run` on a store with only a tag fails with "no committed state found on the branch of STORE". The clone runs after `meas seed`, outside the measurement.
4. **[Orchestrator] docs extra** in its own commit, outside the files of the plan.
5. **[Process]** No ROADMAP, STATE or REQUIREMENTS update, as the launch message says. The commits are on `feature/53-seed-tag-only`.

## Issues found

Recorded in `deferred-items.md` (not caused by this plan; outside its files):

- `gc-memory/measure.sh` and `powerloss.sh` run `rehash --to sha256 STORE` in place. On the host, this build refuses that form: "rehash writes a new store: give the path of the new store after the path of the source". This comes from one host `rehash` call and a read of the two scripts; neither script was run.
- `gc-memory/measure.sh` `scrub_damaged` looks for `*.pack` files; format 11 packs have no suffix, so it finds 0 matches.
- `seed-measure.sh` counts `packs/`, `vt0/`, `segments/`, `index/`; format 11 has `pack/` and `snap/`, so these columns are 0.
- Product question: `rehash` (also `--dry-run`) on a store with tags only fails. A seed now makes only a tag, so a user must `root clone` before a rehash. The owner must decide.

## Follow-up

The product question about `rehash` on a store with tags only is closed. The orchestrator decided (reversible): rehash must work on each valid store state. The owner then gave the rule "rehash must work always".

- Commits bb271e3d and a2eaf862: rehash does not need a branch of this host. If the source has no head, the switch commits a holder branch. The holder is the temporary branch `tmp/<uuid>`, and its UUID is the node ID of the store, so the name keeps the format 11 form of a temporary branch. The name is fixed for a store, so its lease is the fence of a second run. The holder is not a kept ref, and it is deleted when the copy is done. It is expired from its start, so an expiry pass removes a holder that a crash leaves. A rerun on the done copy also removes it. A store with no ref (`store create` only) gives an empty copy with the new settings. Temporary branches are now copied too, also an expired one, so the copy loses no data. This changes INT-05 (owner order 2026-12-04): rehash did not copy a temporary branch before, and `RefCopy::copy` in `metadata` now accepts one. The orchestrator permitted rehash to skip an expired temporary branch that was not kept. This change does not skip it. If the write log of a temporary branch on this machine has requests that no commit has, rehash refuses the run, because the copy would lose these writes. The message tells the user to run `root keep` or `root delete`. A store that has the branch of this host is copied as before.
- Tests in `rehash_tests.rs`: one per state (new empty store, tags only, pins only, branches of other hosts only, mixed refs with and without the branch of this host, temporary branches with data (one live, one expired), a branch made by `root keep`, a deleted name in its grace time, a crash after the switch, a crash after the done tag, a temporary branch with write log records). The bytes of each ref are compared with the source. The suite has 58 tests, and all pass. The `metadata` copier test is changed for temporary branches.
- Commits dd471b5d and 944ed116 update `docs/user/README.md` and `docs/design/chunk-store.md`. The sentences of the first round went through af:plain. The sentences of the later rounds were written in STE, but af:plain did not check them. docs-check `pages` passes. docs-check `same-facts` also passes, but it compared drafts that were made again from the final text, so this check is weak.
- Gates ok: `storage-inventory.sh --self-test` and `--gate`, `time-inventory.sh --gate`, `fault-ledger.sh --strict`. Clippy 1.100.0 with `-D warnings` on `metadata`, `slicefs` and `slicefs-cli` is clean.
- Not done here: `gc-memory` still clones `main` before `rehash`. That clone is not necessary now, but it does no harm. The in-place `rehash` form in `gc-memory/measure.sh` and `powerloss.sh` (see Issues found) is still open.

## Follow-up 2

The owner approved this design: rehash first completes the recovery of the source that is not done yet, then copies. There is no second replay path, and no replay into the copy. This replaces the refusal of a2eaf862 for a write log with requests that no commit has.

- Commit 49a2d59e (`crates/slicefs/src/rehash.rs`): rehash examines each branch and temporary branch of the source, and the branch of this host. A lease of a dead writer is ended with `RefMap::end_dead` (the rule of the open of a branch, as `root keep` uses it). A live writer, on this or another machine, refuses the run with `<src> is in use: branch <name> is held by a live writer (a mount on this or another machine); stop that mount, then run the command again`. A write log with requests is replayed and committed by `mount_target::recover_pending_log`, the path of a mount start, `root commit` and `root keep`, so the commit is the commit that a mount would make. No new log parser and no new format. After the recovery, the old checks run on the new refs. A writer that started since the recovery refuses the run.
- `--dry-run` does no recovery and writes nothing. Its report has one line for each branch that a real run replays (with the count of requests) and one line for each branch with a lease. A real run that replayed a log says `The source store got the recovery commit of N branch(es) first, ...` in place of `The source store was not changed.`
- Tests: `a_crashed_temporary_mount_is_replayed_and_copied` (a temp mount writes a file, syncs its log and crashes: the dry-run changes no file, the real run copies the file byte for byte, and the source temporary branch has the recovery commit and an empty log), `write_log_records_after_the_last_root_are_replayed_first` (the branch of this host), `dry_run_with_log_records_changes_nothing`, `refuse_while_a_live_writer_holds_a_branch` (in-use text, no file changes, the dry-run names the lease). In `lease_tests.rs`, `rehash_after_a_kill_replays_the_write_log_of_the_dead_writer`: a child writer is killed with its lease left, and rehash ends the lease by the proof of the same kernel, with no wait for `expire` (`ManualClock`). Each file reads back from the copy. Three old refusal tests are replaced. `rehash_tests` has 58 tests and `lease_tests` has 18, and all pass. No Linux FUSE run was necessary: the tests use `mount::start` in-process.
- Commit 80b814ad: `docs/user/README.md` and `docs/design/chunk-store.md` say that rehash first completes the recovery of the source (the commit that a mount would make), then copies, and that an in-use branch is refused. There is a new section "Recovery of the source". The text went through af:plain. docs-check `same-facts` (pre-af:plain draft against the final text) and `pages` pass.
- Gates ok: `storage-inventory.sh --self-test` and `--gate`, `time-inventory.sh --gate`, `fault-ledger.sh --strict`. Clippy 1.100.0 with `-D warnings --all-targets` on `slicefs` and `slicefs-cli` is clean.
- Also changed: the `rehash` help text in `crates/slicefs-cli/src/cli.rs` (it said that SRC is not changed), the doc comment of `msg_src_busy`, and one example in `docs/design/storage-many-writers.md` (the source of `rehash --dry-run`, not of `rehash`, is a command that only reads).
- `--dry-run` does not refuse a branch with a lease. It reports the lease and goes on. A dry-run cannot prove that a writer is live without a write, so the real run makes that check.
- Limit: rehash does not see a write log on another machine. A branch that a writer of another machine holds, with no proof that the writer is dead, is refused at once as in use (`RefMap::end_dead` does not wait for `expire`). A mount waits for `expire` and then takes the branch; rehash does not.

## af:plain

| file | kind | af:plain | same-facts |
|------|------|----------|------------|
| docs/design/storage-backends.md | changed | yes | ok |
| docs/design/store-format.md | changed | yes | ok |
| docs/user/README.md | changed (follow-up) | partly | ok |
| docs/design/chunk-store.md | changed (follow-up) | partly | ok |
| docs/user/README.md | changed (follow-up 2) | yes | ok |
| docs/design/chunk-store.md | changed (follow-up 2) | yes | ok |
| docs/design/storage-many-writers.md | changed (follow-up 2, one code span) | yes | ok |

## Known Stubs

None.

## Threat Flags

None. T-53-20: each command of the flow is its own `step` in the image check, and the Docker run of that script passes.

## Self-Check: PASSED

- FOUND: the 13 plan files and the two docs pages changed in the commits above
- FOUND: commits b0b427d2, a42b7dce, 1ae735c7 and 5414b164 are ancestors of HEAD
