---
phase: 41-mount-slicefs-on-the-new-store
plan: 21
subsystem: slicefs-cli, storage-engine
tags: [gc, collector, engine, mount-thread, ledger, INT-02, INT-03]
requires: [41-20, 41-35]
provides:
  - "slicefs_cli::collector: run_collect, round, run_rounds, round_line, CollectorThread, BUSY_NOTE"
  - "slicefs gc on the engine collector (--grace, --name-grace, --for; no store lock; exit 1 for damaged or missing)"
  - "mount --gc-interval runs a collector thread in a writable mount"
  - "storage_engine::collect_until and Error::Stopped (a round that its caller can stop)"
  - "a takeover and end_dead remove the marker of the dead writer (the collector no longer waits expire for it)"
  - "fault ledger strict in CI (row 18 has its product tests)"
affects: [41-22, 41-23, 41-27]
key-files:
  created:
    - crates/slicefs-cli/src/collector.rs
    - crates/slicefs-cli/tests/collector_tests.rs
    - crates/storage-engine/tests/stop.rs
  modified:
    - crates/slicefs-cli/src/{gc,cli,main,mount,content,header,lib}.rs
    - crates/storage-engine/src/{collect,error,lib,writer}.rs
    - crates/chunk-store/src/engine.rs
    - crates/slicefs-cli/tests/{gc_cli_tests,lease_tests,store_header_tests,engine_layout_tests}.rs
    - crates/storage-engine/tests/takeover.rs
    - crates/chunk-store/tests/front_parity.rs
    - scripts/fault-ledger.tsv
    - .github/workflows/ci.yml
    - scripts/docker-linux-test/{boost,crash}.sh
    - docs/user/{roots,scrub}.md
    - docs/design/storage-many-writers.md
status: complete
actuals:
  tokens: 27622   # chars/4 over git diff plan_head_before..plan_head_after of crates, scripts, docs, .github and 41-DELETED-TESTS.md (110,489 chars)
  tasks: 3
  commits: 5      # measured: git rev-list --count plan_head_before..plan_head_after (this SUMMARY commit follows)
plan_head_before: 25cd92bc3b2a4412d5f96979e5b77576ee108700
plan_head_after: b150ceda2125632e90141bfd025604d69ddec36a
---

# Phase 41 Plan 21: GC on the engine collector

`slicefs gc` and the mount now free space with `storage_engine::collect` and `SliceRefs`. Only the engine deletes objects. Branch `feature/41-21`, worktree `slicefs-41-21`. The PR is not merged here.

## What was built

1. **Task 1 (tracer): `slicefs gc`.** `collector::run_collect` is `storage_engine::collect` with `SliceRefs`. `run_rounds` runs rounds until one does nothing (at most 16, then `--for` seconds more) and prints one line for each round: `gc: freed <packs> packs, <bytes> bytes; copied <bytes>; expired <n>; names freed <n>; damaged <n>; missing <n>`. A busy collector says `gc: another collector runs; this round is skipped` and is no error. The command takes no store lock. It runs the expiry pass first, and then ends the lease of each branch whose writer is dead on this machine (`RefMap::end_dead`, the rule of plan 41-35), so a round does not wait for it. `content::collector_store` makes the engine store from the header (hash and chunk profile, so a SHA-256 store with 16 MiB chunks gets the big sizes) and the lease times of a test.
2. **Task 2: the mount thread, the ledger.** `CollectorThread` runs a round every `--gc-interval` seconds in a writable mount. It has its own engine store and holds no lock of SliceFS. A round that did nothing says nothing; a busy collector, a round that freed or copied, and an error are lines to the sink of the lease; after an error the next round goes on. Ledger row 18 has `a_collect_with_a_failed_remove_leaves_the_store_whole` and `the_collector_thread_says_a_failed_round_and_goes_on`; CI runs `fault-ledger.sh --strict` (`LEDGER ok rows=22 kept=20 retired=2 pending=0`).
3. **Task 3: scripts, docs, gates.** `boost.sh` has `commit-mounted`, `gc-mounted`, `gc-offline-check` and `gc-freed` again, and the metrics `logical_after_gc_bytes` and `cas_after_gc_bytes`. `crash.sh` fails a round when a gc line says `damaged` or `missing` above 0. `docs/user/roots.md` (section Space and GC, the `root delete` sentence) and `docs/user/scrub.md` say that `slicefs gc` frees space.

## The big.bin note of plan 41-20: explained, not a bug

With the renew thread off, the collector deleted the pack that only the tag held, and the read of `big.bin` still passed. I reproduced it (a spike test, not kept): the collector result was `packs: 1, bytes: 303553, copied: 103, expired: 1`. A new reader of the same commit failed with `commit object ... is missing`. `lsof` on the test process showed the deleted pack (303549 bytes) still open. `SharedDir` keeps a cache of open pack files (`OPEN_PACKS`). The collector is a second `SharedDir` in the same process: it removes the file by name, and the mount keeps its open descriptor, which a POSIX system lets it read. So the old read proves nothing about the hold, and an S3 store has no such luck. `a_reader_mount_renews_its_hold` asserts on the collector result (`expired 0`, `packs 0`), which is the right check; its text is unchanged.

## Decisions and deviations

1. **[Rule 3] `storage_engine::collect_until` and `Error::Stopped`** (`collect.rs`, `error.rs`, `lib.rs`, the map in `chunk-store/src/engine.rs`, `front_parity.rs`, new `tests/stop.rs`). The engine round could not be stopped, and a round can wait `expire` (15 min) for a dead writer. An unmount would have waited for it. `collect` is `collect_until` with a flag that is never set. The flag is looked at before the round and at each beat. Test: `a_stop_does_not_wait_for_a_round_that_runs`, `stop.rs`.
2. **[Rule 1] A takeover and `end_dead` remove the marker of the dead writer** (`writer.rs`). First crash run, round 1: `slicefs gc` hung for the 60 s of `LIM_GC`. A takeover (or the proof of plan 41-35) ended the branch lease but left `lease/<old writer>`. The collector reads a marker that its branch does not name any more as a dead writer, and waits `expire` for it. Now the takeover (proof or wait of `expire`) and `end_dead` remove it. A forced takeover keeps it, because that writer can be alive. I checked first that no data depends on the marker: `gc_after_a_kill_keeps_what_only_the_write_log_names` (a real `kill -9` child, then gc, then the remount reads all 3 committed and 10 logged files) and `gc_after_a_crash_keeps_what_only_the_write_log_names` pass. The unpublished data is in the journal, not in the packs of the dead writer. Tests: `takeover.rs` (marker there, then gone), `end_dead_leases_ends_a_dead_lease_of_this_kernel`, and gc after a kill under `expire` (3 s) with `expired 0`. Doc: one paragraph in `storage-many-writers.md`.
3. **[Decision] `slicefs gc` takes no store lock** (plan: "needs no mount lock"). It refuses only beside a holder of the shared lock (`header::refuse_beside_readers`): a read-only mount of a store that this release can only read, or `rehash` on its source. Both take no hold. This closes the dependency that 41-34 left for this plan (rehash relied on the exclusive lock of gc). A writable mount, a tag mount and the other writers hold the exclusive lock and have a lease or a hold, so they do not stop gc.
4. **[Decision] Exit status 1 for `damaged` or `missing` above 0** (the plan text said exit 0 and that crash.sh parses the lines). A command that finds a live object with no pack must not exit 0. crash.sh also greps the lines.
5. **[Decision] The thread runs only in a writable mount.** A tag, a pin or a read-only mount writes nothing and runs none. `mount --gc-interval 0` (default) is off.
6. **[Decision] The thread stops in `Started::stop`**, after the final commit and before the renew thread, not before the final commit as the plan says. The engine collector is safe beside a committing writer, and the stop is prompt (deviation 1). The renew thread must live while a round runs: the round waits for the lease of the mount to see it.
7. **`--full` stays as a hidden flag with no effect** (`scripts/gc-memory/measure.sh` uses it). `gc::OFF_LINE` is gone.
8. **Files outside the plan list:** `header.rs`, `content.rs`, `chunk-store/src/engine.rs` (a stale doc comment of `gc_state` and the map of `Stopped`), `metadata/src/gc/mod.rs` (a stale comment), the engine files of deviations 1 and 2, `lease_tests.rs`, `store_header_tests.rs`, `engine_layout_tests.rs` (the new `gc_report` argument), `docs/design/storage-many-writers.md`.
9. **TDD order was not strict.** The code of Task 1 came before its tracer test, and the tests of Task 2 came after the thread. The tests were run and, for the thread and the busy collector, adjusted against real timing (see the flaky test below). I did no mutation run on the new code.
10. **Plan facts that did not fit:** the plan text says branch `feature/41-21-gc-on-engine-collector`; the order of the coordinator gave `feature/41-21`. The `agent-*` branch name check of the commit protocol was skipped (as in plan 41-35). The commit trailer is `Claude Opus 5.5` (owner rule), not the trailer of the harness reminder.

## Tests

| Run | Result |
|---|---|
| Host `cargo test --workspace --no-fail-fast` (head `b150ced`) | 2209 passed, 0 failed, 29 ignored, exit 0 |
| Docker `run.sh all` (workspace tests, `mt-linux`, `dedup-probe`, `roots-smoke`), head `b150ced` | exit 0: 2323 passed, 0 failed, 29 ignored |
| Docker `run.sh verify` (after the marker change) | `RESULT verify-phases: PASS`, `ok kill-remount 58 ms` (forced baseline 60 ms), daemon VmHWM 104 MiB (cap 512) |
| Docker `CRASH_ROUNDS=5 run.sh crash kill` (fresh work volume, after the marker change) | `RESULT crash-kill: PASS rounds=5 time=320s`; all rounds `gc=ok`, 4 rounds killed live on sight (commit 2, snapshot 2), 1 killed by time |
| Docker `COVERAGE_FLOOR=95.00 run.sh coverage` | `COVERAGE tests workspace=95.25` (slicefs-cli 94.02, storage-engine 95.94), `COVERAGE floor=95.00 result=ok`, merged 95.25 |
| `scripts/safety/clippy.sh` (toolchain 1.100.0) | `CLIPPY ... result=ok`, `UNSAFE files=35 tokens=137 result=ok` |
| `check-daemon.sh`, `fault-ledger.sh --strict` and `--self-test` | `DAEMON ok`, `LEDGER ok rows=22 kept=20 retired=2 pending=0`, `LEDGER self-test ok` |
| `boost.sh` on a synthetic 27 MiB tree and tar (no Boost data here), Docker | `RESULT boost-linux: 0 failure(s)`; `gc-mounted` freed 3 packs and 16.3 MB; store 16.3 MB to 1.2 KB; `gc-freed: ok` |
| Peak RSS | mount with `--gc-interval 2`, SHA-256, 1/4/16 MiB chunks, 768 MiB written and 512 MiB deleted (release, Docker): VmHWM 217 MiB; `slicefs gc` child 10 MiB. `BIGCHUNK peak_rss_mib=458` (8 writers, no collector), below 512 |

New tests: `gc_frees_deleted_files_and_keeps_every_ref`, `gc_runs_beside_a_writable_mount`, `gc_refuses_beside_a_shared_reader_and_not_beside_an_exclusive_holder`, `test_gc_report_has_the_expiry_line_the_round_lines_and_the_store_size` (`gc_cli_tests.rs`); `a_mount_collects_while_it_writes`, `no_gc_interval_and_a_read_only_mount_run_no_collector`, `a_second_collector_is_skipped_with_a_note`, `a_stop_does_not_wait_for_a_round_that_runs`, `a_collect_with_a_failed_remove_leaves_the_store_whole`, `the_collector_thread_says_a_failed_round_and_goes_on`, `gc_keeps_every_ref_on_a_sha256_store_with_16mib_chunks`, `a_dead_writer_lease_is_expired`, `gc_after_a_crash_keeps_what_only_the_write_log_names` (`collector_tests.rs`); `gc_after_a_kill_keeps_what_only_the_write_log_names` (`lease_tests.rs`); `stop.rs` (two); the marker checks in `takeover.rs`.

Flaky tests seen and fixed: `a_mount_collects_while_it_writes` (the line of a round comes a moment after its deletes; it waits for both now) and the count of files of its loop (commits are slow on macOS under load). `a_remount_after_a_kill_needs_no_machine_id` (plan 41-35, a 2 s bound) failed once at 2.04 s when the whole workspace ran at the same time; it passed 3 of 3 alone and in the final full run. I did not change it.

## Tests deleted

Rows `41-21` of `41-DELETED-TESTS.md`: `gc_deletes_no_object_and_says_so`, `test_run_gc_locked_store_refuses`, and the rename of `test_gc_report_has_the_off_line_...`. The mount test `a_mount_starts_no_gc_and_writes_no_gc_file` is renamed `a_mount_with_a_gc_interval_writes_no_gc_file`. No SHA-256, BLAKE3, chunk profile or rehash test was deleted.

## Docs (owner rule: through the plain-writing skill)

The new Space and GC section and the two sentences of `docs/user/roots.md` and `docs/user/scrub.md` went through `af:plain` (it loads `af:writing-plainly`). The paragraph that I added to `docs/design/storage-many-writers.md` I wrote by hand to the same rules, with no separate call of the skill. The other sections of `docs/user/roots.md` and `docs/user/scrub.md` still describe the old model (a GC mark, `gc --full`, a head with no ref); that stays deferred, as in plan 41-20.

## Not done, and why

- **The Boost run on the real Boost data** (hours, by hand or main). The new steps ran on a synthetic tree only.
- **`crash stop` and `two-machine.sh`** were not run (the order asked for `crash kill`).
- **Dead leases of other kinds still cost `expire`.** A reader hold or a bare writer lease of a process that was killed, or a branch of another machine, has no liveness proof, so a round waits up to `expire` (15 min) for it, and `slicefs gc` waits the same. A killed `slicefs gc` leaves a collector state that the next collector waits `expire` for (`acquire`). A killed mount of this machine is no case of this now (deviation 2).
- **A round with garbage beside a live mount takes about one renew (30 s) for each round**, because the round waits for the mount to see it. `slicefs gc` beside a mount needs about two rounds.
- **The rehash hold per ref (41-34 note).** gc refuses beside a `rehash` source, so no hold is needed today. A collector that runs beside a rehash would need one.
- **`RefMap::list` memory at very many refs** (41-34 note): `slicefs gc` lists the branches once for `end_dead`. Not changed.

## Known Stubs

None.

## Threat Flags

None beyond the register. T-41-38: only `storage_engine::collect` deletes; tests keep every head, tag and pin (`gc_frees_deleted_files_and_keeps_every_ref`, the SHA-256 test); `damaged` and `missing` above 0 fail gc and crash rounds. T-41-39: `a_second_collector_is_skipped_with_a_note`. New surface: the removal of the marker of a dead writer (deviation 2), which the tests above guard.

## Self-Check

- Files exist: `crates/slicefs-cli/src/collector.rs`, `crates/slicefs-cli/tests/collector_tests.rs`, `crates/storage-engine/tests/stop.rs`; `grep -c 'pub fn run_collect' crates/slicefs-cli/src/collector.rs` is 1; `grep -c 'storage_engine::collect' crates/slicefs-cli/src/collector.rs` is 4; `grep -c 'fault-ledger.sh --strict' .github/workflows/ci.yml` is 1; `grep -c 'gc-freed' scripts/docker-linux-test/boost.sh` is 2.
- Commits `f01d124`, `e47c746`, `321705b`, `b31b13b` and `b150ced` are in `git log`.

## Self-Check: PASSED
