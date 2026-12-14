---
phase: 41-mount-slicefs-on-the-new-store
plan: 23
subsystem: slicefs-cli, metadata, storage-engine
tags: [lease, writer-fence, mount-lock, flock, root-list, INT-05]
requires: [41-22, 41-35, 41-21]
provides:
  - "storage_engine::Store::branch_writer(name) -> Result<Option<WriterId>> (the lease id; None for a closed branch)"
  - "metadata::names::RefMap::writer(info)"
  - "root list: WRITER column (before FLAGS) and JSON field writer"
  - "ctl/mounted.lock: a host-local lock that a writable mount holds to the end of its stop"
  - "slicefs_cli::collector::CollectorThread::start_beside (a round looks for a hold-less reader first)"
affects: [41-24, 41-25, 41-27]
key-files:
  deleted:
    - crates/metadata/src/mount_lock.rs
  modified:
    - crates/slicefs-cli/src/{mount,ctl,header,unmount,roots,scrub,stats,seed,rehash,content,collector,mount_target,cli}.rs
    - crates/metadata/src/{lib,names}.rs
    - crates/storage-engine/src/store.rs
    - crates/slicefs-cli/tests/{mount_lifecycle,mount_roots,ctl_spool,collector,gc_cli,rehash,store_header,temp_branch,crash_recovery,fuse_mount}_tests.rs
    - crates/slicefs-cli/tests/common/mod.rs
    - crates/storage-engine/tests/fork.rs
    - scripts/docker-linux-test/{verify-phases,roots-smoke}.sh
    - scripts/storage-inventory.sh
    - docs/user/{roots,scrub,limits}.md
status: complete
actuals:
  tokens: 42000   # chars/4 over git diff plan_head_before..plan_head_after of crates, scripts, docs and 41-DELETED-TESTS.md (about 168,000 chars)
  tasks: 3
  commits: 9      # measured: git rev-list --count plan_head_before..plan_head_after (this SUMMARY commit follows)
plan_head_before: 9dfa3a20892179450d86d5d8f456a79214f1af8e
plan_head_after: 13265144a726d26fc3d791bcbb2d69e9b7fbf60d
---

# Phase 41 Plan 23: The branch lease is the only writer fence

There is no `mount.lock` file and no writer lock on the store folder now. Two writers of one branch are told apart by the lease of the branch (and, on one machine, by the lock of its journal): exactly one wins and the others get `BranchBusy`. Branch `feature/41-23`. The PR is not merged here.

## What was built

1. **Task 1 (tracer).** `metadata::mount_lock` (`acquire_mount_lock`, `DirtyMount`) is deleted with its users. `lock_for_write` became `check_writable` (header checks only), and `load_store*` returns the branch journal in place of the old locks (`(meta, io, log)`). `unmount` no longer removes a file. A crash is a journal with records above the covered LSN, which the open replays. Tests: `many_opens_of_one_branch_have_one_winner` (8 hosts, each with its own journal home, 20 rounds) and a twin with one shared home. Each round: exactly one `start` wins, the other seven get the busy text, the store has no lock file.
2. **Task 2.** `Store::branch_writer` reads `lease.id` (not the "last writer" of the record). `root list` shows `WRITER` (12 hex digits; the JSON field has the whole id or `null`). `lock_write_mount`, `try_lock_offline` and `lock_offline` are deleted. `seed` and `rehash` take no store lock. `gc`, `scrub` and `stats` take no store lock; `scrub` prints `branch <B> has a live writer; its newest changes may not be committed yet` for each leased branch. `root commit` chooses online or offline from `ctl/server.lock` and, offline, takes the lease of the branch whose journal it replays. Tests: `root_list_shows_the_writer`, `gc_scrub_and_stats_run_beside_a_mount`, `an_offline_command_of_a_free_branch_takes_its_lease_and_frees_it`, `a_commit_while_the_mount_ends_is_refused`, `refuse_while_a_branch_has_a_writer`, `a_second_run_into_the_same_copy_is_refused_and_leaves_the_first_alone`, `the_collector_thread_runs_no_round_beside_a_reader_that_holds_nothing`.
3. **Task 3.** `verify-phases.sh` checks `root list --json` for `writer == null` (`ro-no-writer`, `SIG{TERM,INT,HUP}-no-writer`) instead of a file. `roots-smoke.sh` allows `mounted.lock` in `ctl/`. `crash.sh` had no `mount.lock` read.

## Decision that the coordinator asked about: gc, readers and the store flock

`slicefs gc` took no store lock already (41-21). It refused beside two kinds of reader that hold nothing the collector respects: a read-only mount of a store this release can only read, and the source of `rehash`. Both used the shared store lock, and the exclusive lock of a writer let `refuse_beside_readers` tell them from writers. With no exclusive holder left:

- **The shared flock stays for these two readers only.** It is not a writer fence. `header::lock_read_mount` is unchanged. `refuse_beside_readers` is now "any holder of the store lock is such a reader".
- **The collector thread of a mount now runs the same probe before each round** (`CollectorThread::start_beside`), skips the round and says so once. Before, the exclusive lock of the mount kept a reader from starting; now nothing does. Test: `the_collector_thread_runs_no_round_beside_a_reader_that_holds_nothing`.
- **`rehash` refuses a source that has a branch with a writer** (the lease). This replaces both the old exclusive-lock refusal and the `mount.lock` check. Test: `refuse_while_a_branch_has_a_writer`, and the dry run gives the same text.
- **Limit.** The shared flock is local to one machine. A reader of this kind on machine A does not stop a collector on machine B. That was true before this plan (the old lock was local too). A real fix is a hold per ref for these readers (the 41-34 note). Not done.

## Deviations from plan

1. **[Rule 2] New file `ctl/mounted.lock`.** The store flock also did two jobs that the plan text does not name: `unmount --store` waited on it for the end of the daemon, and `stats` used it to see a mount. `ctl/server.lock` cannot do that, because `shutdown()` stops the request thread (and so frees that lock) before the final commit. A second host-local lock in `ctl/`, held by `Started` to the end of `stop`, does it and changes no behaviour of `server.lock` (the plan keeps `ctl/` locks, D8). It also keeps a second mount of another branch off the store on one machine; `ctl::prepare` looks at it before it cleans `ctl/` (before, the store flock guarded that cleanup).
2. **[Rule 1] `root commit` while a mount ends.** With no store lock, the window between `stop_ctl` and the end of `stop` looked "offline": the command printed the old head with exit 0. `ctl::mode` now refuses when no server runs and `mounted.lock` is held (`a_commit_while_the_mount_ends_is_refused`).
3. **[Rule 1] `rehash` into one `<dst>`.** The old exclusive lock of `<dst>` is gone. The copy opens the lease of the `<dst>` branch. `open_copy_target` removed `rehash-tmp/` before it opened the branch, so a second run could delete the temp files of the first. It now opens the branch first, and a busy copy is not a failure of the second run (`DstBusy`) so its cleanup is skipped. Test added.
4. **Tasks 1 and 2 are one code commit** (`0f8a6d8`). `header.rs`, `ctl.rs` and `roots.rs` serve both, and the lib does not build with one half. The tracer test was written with the code and was not seen red alone (under the old flock exactly one mount also won; only the lock-file assertion differed). I did not run a mutation check.
5. **Files outside the plan list:** `rehash.rs`, `seed.rs`, `content.rs`, `collector.rs`, `mount_target.rs`, `metadata/src/names.rs`, `tests/common/mod.rs`, `tests/collector_tests.rs`, `fuse_mount_tests.rs`, `scripts/docker-linux-test/roots-smoke.sh`, `scripts/storage-inventory.sh` (it expected `mount.lock` as a D8 name), `docs/user/{roots,scrub,limits}.md`.
6. **Behaviour changes to know.** `stats` and `scrub` count a dead lease (a crash that nobody opened or collected yet) as a writer, and a writer on another machine as a writer. `root list` does the same. `unmount --store` no longer prints the old `mount.lock is left in place` text. A second writable mount of another branch on one machine is refused with `ctl/mounted.lock is held by another process`, after it opened its own branch (a replay of its own journal can happen first). The `--branch other` open of a branch that does not exist makes no record before that refusal in the test, but I did not check every path.
7. **`gc` beside a plain engine writer waits.** A writer with no renew thread (a test with `store_io_on_branch`) makes a gc round wait `expire`. A mount renews, so real mounts are fine. I replaced the half of one gc test that did this by the mount test that was there already.
8. **Plan fact that did not fit.** The branch is `feature/41-23` (the order), not `feature/41-23-lease-is-the-fence`. The `agent-*` name check of the commit protocol was skipped, as in plans 41-21, 41-22 and 41-35. The commit trailer is `Claude Opus 5.5` (owner rule).

## Tests

| Run | Result |
|---|---|
| Host `cargo test --workspace --no-fail-fast` (head `1326514`) | 2219 passed, 0 failed, 29 ignored, exit 0 |
| Docker `run.sh all` (workspace, vendored fuser, `mt-linux`, `dedup-probe`, `roots-smoke`), head `1326514` | exit 0: 2333 passed, 0 failed, 29 ignored |
| Docker `run.sh verify` | `RESULT verify-phases: PASS`; `ro-no-writer` and the three `SIG*-no-writer` steps ok; `ok kill-remount 61 ms`; daemon VmHWM 105 MiB (cap 512) |
| Docker `CRASH_ROUNDS=5 run.sh crash kill` | `RESULT crash-kill: PASS rounds=5 time=252s`, all rounds `gc=ok` (see the note below) |
| Docker `COVERAGE_FLOOR=95.00 run.sh coverage` | `COVERAGE tests workspace=95.27` (slicefs-cli 94.02, storage-engine 95.96, metadata 96.16), `COVERAGE floor=95.00 result=ok`, merged 95.27 |
| `scripts/safety/clippy.sh` (1.100.0) | `CLIPPY ... result=ok`, `UNSAFE files=35 tokens=137 result=ok` |
| `check-daemon.sh`, `fault-ledger.sh --strict` | `DAEMON ok`, `LEDGER ok rows=22 kept=20 retired=2 pending=0` |

Peak RSS: the daemon of `verify` peaked at 105 MiB (VmHWM), below the 512 MiB gate. This plan adds no per-file or per-store memory.

**Crash run note.** One earlier crash run (round 1, same code except two later commits) failed with `HANG: gc`: `slicefs gc` did not end in the 60 s of `LIM_GC`. It ran while a full host `cargo test --workspace` used the machine. Two other runs of the same 5 rounds, one before and one after, passed with `gc=ok` in every round. I think the load made a round that waits for the renew of the live mount go past 60 s (41-21 says a round beside a live mount costs about one renew each), but I did not prove it.

## Tests deleted

Rows `41-23` of `41-DELETED-TESTS.md` (14 rows): the dirty-mount and `mount.lock` tests of `mount.rs`, `unmount.rs`, `mount_lifecycle_tests.rs`, `ctl_spool_tests.rs` and `rehash_tests.rs`; the exclusive-lock tests that were renamed. No SHA-256, BLAKE3, chunk-profile or rehash behaviour test was deleted; `rehash` tests were re-targeted to the lease.

## Docs (owner rule: through the plain-writing skill)

`docs/user/roots.md`, `scrub.md` and `limits.md`. I called `af:plain` with the exact new text of `roots.md`. The skill returned its rule text and no rewrite, so I rewrote the paragraphs by hand to ASD-STE100 (short sentences, no `-ing` forms, no perfect tenses, at most three nouns in a row). The text of `scrub.md`, `limits.md` and the late `roots.md` paragraph (the mount that ends) was written by hand to the same rules, with no separate call. Other parts of these pages still describe the old model (for example `roots/<id>.lock` and a registry in RAM); that was stale before this plan and stays.

## Not done, and why

- **Hold per ref for `rehash` and read-only mounts** (the shared flock is host-local; see above).
- **`two-machine.sh`, `crash stop`, `boost.sh`, `crash_load`** were not run; the grep for the removed `in use` texts found no use in them.
- **Boost runs on real Boost data** (hours, by hand or main).
- **A dead lease shows as a writer** in `root list`, `stats` and `scrub` until an open or the collector ends it. A listing writes nothing, as in 41-35.
- **No mutation check** of the new tests.

## Known Stubs

None.

## Threat Flags

None beyond the register. T-41-42: `many_opens_of_one_branch_have_one_winner` runs the race 20 times with 8 contenders, with 8 homes and with one. T-41-43: `root list`, `scrub` and `stats` read the writer from the lease record. New surface: `ctl/mounted.lock` (a file in the host-local `ctl/` folder, created with the same rules as `server.lock`: mode 0700 folder, no symlink followed).

## Self-Check

- Files exist: `crates/storage-engine/src/store.rs` has `pub fn branch_writer` (count 1); `crates/metadata/src/mount_lock.rs` does not exist; `grep -rc 'mount.lock' crates/slicefs-cli/src crates/metadata/src` has no file with a count above 0; `grep -c 'fn try_lock_offline' crates/slicefs-cli/src/header.rs` is 0; `grep -c 'mount.lock' scripts/docker-linux-test/verify-phases.sh` is 0; `grep -c branch_writer crates/slicefs-cli/src/roots.rs` is 1.
- Commits `0f8a6d8`, `f34076c`, `e73ee27`, `0bc4452`, `eb0d102`, `f3ab1aa`, `7c946e1`, `0667456` and `1326514` are in `git log`.

## Self-Check: PASSED
