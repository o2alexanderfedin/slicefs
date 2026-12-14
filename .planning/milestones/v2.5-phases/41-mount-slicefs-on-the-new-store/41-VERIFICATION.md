---
phase: 41-mount-slicefs-on-the-new-store
verified: 2026-12-07T09:10:00Z
status: passed
score: 20/20 must-haves verified
covered_files: [".github/workflows/ci.yml",".github/workflows/crash.yml",".github/workflows/storage-s3.yml",".planning/phases/41-mount-slicefs-on-the-new-store/41-01-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-01-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-02-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-02-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-03-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-03-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-04-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-04-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-05-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-05-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-06-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-06-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-07-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-07-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-08-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-08-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-09-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-09-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-10-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-10-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-11-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-11-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-12-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-12-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-13-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-13-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-14-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-14-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-15-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-15-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-16-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-16-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-17-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-17-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-18-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-18-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-19-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-19-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-20-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-20-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-21-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-21-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-22-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-22-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-23-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-23-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-24-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-24-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-25-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-25-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-26-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-26-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-27-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-27-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-28-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-28-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-29-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-29-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-30-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-30-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-31-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-31-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-32-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-32-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-33-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-33-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-34-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-34-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-35-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-35-SUMMARY.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-36-PLAN.md",".planning/phases/41-mount-slicefs-on-the-new-store/41-36-SUMMARY.md","crates/chunk-store/src/engine.rs","crates/chunk-store/src/file.rs","crates/chunk-store/src/lib.rs","crates/chunk-store/src/sync.rs","crates/metadata/src/closure.rs","crates/metadata/src/kinds.rs","crates/metadata/src/names.rs","crates/metadata/src/refs.rs","crates/metadata/src/store.rs","crates/metadata/tests/names_tests.rs","crates/slicefs-cli/Cargo.toml","crates/slicefs-cli/src/cli.rs","crates/slicefs-cli/src/content.rs","crates/slicefs-cli/src/ctl.rs","crates/slicefs-cli/src/filesystem.rs","crates/slicefs-cli/src/follow.rs","crates/slicefs-cli/src/gc.rs","crates/slicefs-cli/src/handlers.rs","crates/slicefs-cli/src/header.rs","crates/slicefs-cli/src/lease.rs","crates/slicefs-cli/src/mount.rs","crates/slicefs-cli/src/mount_target.rs","crates/slicefs-cli/src/rehash.rs","crates/slicefs-cli/src/roots.rs","crates/slicefs-cli/src/scrub.rs","crates/slicefs-cli/src/stats.rs","crates/slicefs-cli/src/store_spec.rs","crates/slicefs-cli/tests/follow_tests.rs","crates/slicefs-cli/tests/gc_cli_tests.rs","crates/slicefs-cli/tests/local_dir_tests.rs","crates/slicefs-cli/tests/rehash_tests.rs","crates/slicefs-cli/tests/root_commands_tests.rs","crates/slicefs-cli/tests/scrub_report_tests.rs","crates/slicefs-cli/tests/temp_branch_tests.rs","crates/storage-engine/src/branch_log.rs","crates/storage-engine/src/collect.rs","crates/storage-engine/src/index.rs","crates/storage-engine/src/liveness.rs","crates/storage-engine/src/store.rs","crates/storage-engine/src/writer.rs","crates/storage-engine/tests/dead_leases.rs","crates/storage-engine/tests/takeover.rs","crates/storage/src/journal.rs","crates/storage/src/shared.rs","crates/storage/src/shared_dir.rs","docs/design/storage-many-writers.md","docs/user/limits.md","docs/user/refs-overview.md","docs/user/scrub.md","scripts/docker-linux-test/limits.sh","scripts/docker-linux-test/two-machine.sh","scripts/docs-check.py","scripts/fault-ledger.sh","scripts/fault-ledger.tsv"]
covered_digest: "v4:sha256:0e102f35649498609ae1defea8c3a0bc12873bdf904d7a90951afa7e8941826d"
behavior_unverified: 0
overrides_applied: 0
re_verification:
  previous_status: human_needed
  previous_score: 19/20
  reason: "PRs #357, #358, #359 and #360 merged after the report of 2026-12-07T02:35:00Z (develop ec00498 -> b17a28f). They close the six human items of that report."
  gaps_closed: []
  gaps_remaining: []
  regressions: []
  human_items_closed:
    - "1 crash rounds: nightly 47735520841 at ec00498 FAILED (HANG: gc, kill round 49, stop round 32). Cause found and fixed in #358 (lock file per lease with no journal). crash.yml run 47764473415 (mode both, 50 rounds each) passed at 91d636d, the head of #358. The only crates/ diff from 91d636d to b17a28f is a doc comment in names.rs (fork_temp)."
    - "2 SC5: #357 measured line coverage 95.16 against the 95.00 floor (COVERAGE floor=95.00 result=ok, run.sh coverage on 0e90af6). Clippy -D warnings on Rust 1.100.0 for the whole workspace and all targets passes at b17a28f (run here)."
    - "3 af:plain: #359 and #360 put scrub.md, limits.md, roots.md, refs-overview.md and the #355/#358 parts of storage-many-writers.md through af:plain; this pass adds the two corrected texts. store-format.md, write-log.md, chunk-store.md, upgrade.md and unsafe-review.md are deferred to Phase 43 (QUAL-05 and docs last)."
    - "4 WR-01/WR-03 review: the open point (names.rs pin walk renewed at renew, not renew_every) is fixed in #357 with the test a_long_pin_walk_renews_the_lease_in_the_watch (passed here). Re-derived at b17a28f against Collector::look and LeaseHome::judge; see 'Lease protocol re-check'. One residual (follow-view holds renew at renew) needs a cloned machine id and a copied journal folder, which row B20 of the design names for branch writers only (holds are outside it); recorded as a warning."
    - "5 WR-02 (b): the rehash part is fixed in #357 (source refs read through holds; test a_collector_round_during_the_copy_frees_nothing_that_the_run_reads, passed here). The ro_compat read-only mount part is issue #356, an owner decision outside the Phase 41 criteria."
    - "6 S3 jobs: storage-s3.yml run 47736929281 at ec00498, all four jobs success. #357 and #358 add no S3 backend call: the lease lock files of #358 are host-local (LeaseHome in journal_dir = --local-dir/store-<digest> for an S3 store, std::fs only)."
deferred:
  - truth: "QUAL-02: the local bench shows no loss against the BASE-01 baseline beyond the pre-registered tolerance"
    addressed_in: "Phase 43"
    evidence: "Phase 43 success criterion 2. The Phase 37 baseline run is still open, so there is no number to compare in Phase 41."
  - truth: "store-format.md, write-log.md and chunk-store.md match the code (and get their af:plain pass)"
    addressed_in: "Phase 43"
    evidence: "Phase 43 success criterion 4 (QUAL-05). write-log.md 'Write-behind (#170)' still describes the segment writer."
  - truth: "The cas-local crate and the dead BlockStore/DedupIndex traits are gone"
    addressed_in: "Phase 43"
    evidence: "Phase 43 success criterion 3 (QUAL-04). Nothing in the mount path depends on cas-local."
human_verification: []
---

# Phase 41: Mount SliceFS on the new store - Verification Report

**Phase Goal:** SliceFS keeps its data and metadata in `storage-engine` (design C), so a SliceFS folder mounts on the local disk or on S3. Each machine writes its own branch; other machines read that branch by tag or commit, read-only. All S3 work and tests use the S3 emulators (VersityGW, RustFS) through the AWS SDK.
**Verified:** 2026-12-07T09:10:00Z (develop b17a28f, branch `docs/41-close-2`)
**Status:** passed
**Re-verification:** Yes. The report of 2026-12-07T02:35:00Z (ec00498) was `human_needed`, 19/20, with no gaps and six human items. PRs #357, #358, #359 and #360 merged after it. This pass checks each item against the code and the tests at b17a28f, and re-runs the spot-checks.

## Goal Achievement

The code reaches the goal at b17a28f. No must-have failed, and each of the six human items is closed by a CI result, a test run here, or a tracked issue outside the Phase 41 criteria. The nightly crash run at ec00498 failed with a gc hang; #358 found the cause (a lease with no journal had no proof of life, so the collector waited `expire`), fixed it, and passed 50 + 50 crash rounds at its head.

### Observable Truths

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | SC1: `chunk-store` keeps its data in `storage-engine` with the local backend `SharedDir` | VERIFIED | `crates/chunk-store/src/engine.rs` `dir_store` (`SharedDir::shared`, then `Store::new`); `crates/storage/src/shared_dir.rs` `shared`. Run here: `front_parity` 54 passed; `shared_dir::tests` 8 passed. |
| 2 | SC1: the index, run, manifest and trust files leave the store | VERIFIED | `engine_layout_tests` 16 passed (run here), with `a_new_store_has_engine_spaces_and_no_old_files`. No idle index merge outside `cas-local` (`grep IDLE_MERGE` empty); the engine index (`storage-engine/src/index.rs` `settle`) merges runs on scratch only. |
| 3 | SC1: `cargo test --workspace` passes | VERIFIED | CI push runs on develop, all success: 47751613102 (4071196, #357), 47775365055 (c9c82c9, #358), 47780228282 (e4205eb, #359), 47784400171 (b17a28f, #360). `ci.yml` runs `cargo test --workspace` on macOS and the Linux Docker suite. #357 and #358 bodies: host `cargo test --workspace` passes (#358: one timing test, `a_same_host_remount_after_a_kill_is_fast`, failed once under load 30; it fails on develop under the same load too; issue #332 tracks timing tests on busy runners). |
| 4 | SC1: the tests of deleted features are listed | VERIFIED | `41-DELETED-TESTS.md`. #357 to #360 deleted no test. |
| 5 | SC2: head and segments move to the engine | VERIFIED | `ChunkStore::commit_branch`; `K_HEAD` retired (`metadata/src/refs.rs`); no `segment/` or `registry.rs` in `crates/metadata/src`; no `BEHIND_*` constant left in the code. |
| 6 | SC2: FORMAT is the create-once tag `sys/format` | VERIFIED | `crates/slicefs-cli/src/header.rs` `FORMAT_TAG`, `FORMAT_NUMBER = 10`, `writer.publish(FORMAT_TAG, ...)`. `store_header_tests` 22 passed (run here). |
| 7 | SC2: the write log stays a local journal (D1/D2) | VERIFIED | `mount.rs` (`store_io_on_branch_with` gives the `BranchLog`); `content.rs` `journal_dir` (`--local-dir/store-<digest>`, `store_spec.rs` `store_home_in`). Run here: `local_dir_tests` 3 passed, `store_spec::tests` 9 passed, `branch_log_faults` 3 passed. |
| 8 | SC2/INT-05: the mount lock is the branch writer lease, with no exists-then-write race | VERIFIED | No `mount_lock` or `mount.lock` in `crates/`. `mount_lifecycle_tests race::` 2 passed (run here). |
| 9 | SC3: two machines on VersityGW and on RustFS (Boost copy on m1, read-only read on m2, write on m2 fails) | VERIFIED | `scripts/docker-linux-test/two-machine.sh`. storage-s3.yml run 47736929281 (workflow_dispatch, develop ec00498): `S3 backend (versitygw)`, `S3 backend (rustfs)`, `Two machines (versitygw, Boost tree)`, `Two machines (rustfs, Boost tree)` all success. After ec00498, #357 and #358 add no backend call on the S3 path: the #358 lock files are made by `LeaseHome` with `std::fs` in `journal_dir`, which for an S3 store is the host-local `--local-dir/store-<digest>` (`content.rs` `default_local_dir`, `lease_home`). |
| 10 | SC4/INT-03: every `MemIo` fault switch is kept or re-targeted (2 punch switches retired), each with a test that fails when the fault is removed | VERIFIED | `bash scripts/fault-ledger.sh --strict`: `LEDGER ok rows=22 kept=20 retired=2 pending=0` (run here). `front_faults` 8 passed (run here). |
| 11 | SC4: peak RSS stays below 512 MiB | VERIFIED | `41-LIMITS.md` "Real mount (plan 41-27)": highest peak 327 MiB (10 GiB, 8 files, 16 MiB chunks, VersityGW). Guard `file::tests::a_clone_shares_the_full_blocks_and_a_writer_holds_at_most_max_and_a_block` passed; `limits.sh verdict --self-test`: `LIMITS self-test ok` (both run here). #357 and #358 add no write buffer (lock files and a pin-walk timer only). Scope: default `--gc-interval 0` (review IN-06, see Anti-Patterns). |
| 12 | SC4: the open of a 10 GB store takes below 10 s | VERIFIED | `41-LIMITS.md`: 1.33 s at most with the page cache dropped; `LIMITS VERDICT PASS`. |
| 13 | SC4: a crashed machine remounts its own branch without the 15 min wait (#313) | VERIFIED | `crates/storage-engine/src/liveness.rs` (row 1: boot id, device and inode of the journal lock). Run here: `lease_tests` 17 passed, 1 ignored (child helper); `takeover` 27 passed. #358 extends the proof to leases with no journal (`LeaseHome`, `lease+<id>.lock`): `dead_leases` 8 passed; `gc_cli_tests` 9 passed (the 1 ignored test is the child helper `gc_hold_child`), with `gc_does_not_wait_for_the_hold_of_a_killed_process` and `gc_does_not_wait_for_a_killed_rehash_scrub_or_stats_hold` (run here). Issue #313 is still open on GitHub although the fix is in. |
| 14 | SC4/INT-05: the crash tests and the Docker kill tests pass | VERIFIED | crash.yml run 47764473415 (workflow_dispatch, mode both) at 91d636d (head of #358): `PASS rounds=50` kill and `PASS rounds=50` stop. Also passed: 47742767474 (0e90af6, #357), 47748825316, 47752224382, 47756297244 (#358 branch). `git diff 91d636d b17a28f -- crates` is only the doc comment of `fork_temp` in `names.rs`. The nightly 47735520841 at ec00498 failed with `HANG: gc`; #358 is its fix (five whys in its body). Docker kill checks (`verify`: kill -9, kill-remount, panic-replay) are in the CI push runs above, all success. |
| 15 | SC4/INT-06: no backend call runs under `Rank::Store` or a higher lock rank | VERIFIED | `crates/chunk-store/src/sync.rs` ranks; `assert_none_at_least(Rank::Store)` at the engine entries of the front. `front_parity` (with the `should_panic` "lock rank violation: store call" test) passed (run here). #357 and #358 add no ranked lock: the pin-walk renew runs in the `keep_closure` callback as before; `LeaseHome` uses its own flock files. |
| 16 | SC4/INT-07: no trait method reads or writes a whole file in RAM; the bounded-memory test passes on the local backend and on the emulator | VERIFIED | `crates/storage/src/shared.rs` range read. Local: `front_bounded_memory` 2 passed, 1 long test ignored (run here). Emulator: `s3_front_tests.rs` bounded-memory tests in storage-s3 run 47736929281 on both servers (success). |
| 17 | SC5: each PR passed the full tests, clippy and the 95.00% coverage floor | VERIFIED | Tests: CI green on every Phase 41 PR and on each develop push listed in truth 3. Clippy: `cargo +1.100.0 clippy --workspace --all-targets -- -D warnings` exit 0 at b17a28f (run here; only the vendored `fuser` and the workspace manifest print warnings, which `-D warnings` does not cover). Coverage: `run.sh coverage` on 0e90af6 (#357 head) `COVERAGE tests workspace=95.16`, `COVERAGE floor=95.00 result=ok`; earlier heads 95.22 (#334) and 95.20 (#352). Limit of the evidence: #358 (lease lock files, with 11 new tests) and PRs #328, #329, #331, #333, #355 merged with no coverage number of their own; no CI job runs coverage on a PR. The last measured head is above the floor. |
| 18 | Read-only mounts follow another branch; an open handle keeps its commit | VERIFIED | `crates/slicefs-cli/src/follow.rs` `MAX_VIEWS = 4`; `follow_tests` 16 passed (run here), with `an_open_handle_keeps_its_commit`, `the_live_views_stay_at_most_max_views`, `a_lost_hold_reads_as_io_not_corrupt`. |
| 19 | The mount runs on S3 (feature `s3`); the default build has no S3, async or TLS crate | VERIFIED | `crates/slicefs-cli/src/store_spec.rs` `open_store` (`#[cfg(feature = "s3")]`; a default build refuses with `NO_FEATURE`). `ci.yml` `check-daemon.sh` and the `--features s3` build and tests: green on each develop push above. |
| 20 | The branch lease is the only writer fence | VERIFIED | `header.rs`: the store `flock` is only shared (`lock_read_mount`); the exclusive mode is only a probe (`store_lock_held`). Race tests as in truth 8. |

**Score:** 20/20 truths verified (0 present but behavior-unverified, 0 uncertain).

### Lease protocol re-check (human item 4 of the last report)

Re-derived at b17a28f from `Collector::look` (`crates/storage-engine/src/collect.rs:524`) and `LeaseHome::judge` (`liveness.rs`):

- A lease ends at once (row 1) only when the collector takes the flock of its lock file and the proof digest is the same kernel. A live owner holds the flock, so `judge` gives `Unknown`, and the lease waits `expire` (15 min) as before #358.
- Row 2 (`Restarted`, end after `renew + poll` = 32 s with no change) needs a free flock, the same machine id and another boot id. For a live owner this happens only when two running systems share one machine id and a copy of the journal folder. Row B20 of `storage-many-writers.md` covers that case for branch writers ("Each machine needs its own id"); holds are outside it.
- Branch writers renew at `renew_every` = `renew / 2` (`store.rs:118`, `lease.rs:286`). The pin walk of an older commit now does the same (`names.rs:1119`, #357); test `a_long_pin_walk_renews_the_lease_in_the_watch` passed here. The tag lock (WR-01) tests `virtual_time::*` pass in `takeover` (27 passed here).
- Residual (warning, not a gap): the renew thread of follow views (`lease.rs:273`) renews reader holds every `renew`, not `renew_every`, and short holds of ref commands do not renew. Since #358 these holds also have a lock file, so with a cloned machine id and a copied journal folder a collector on the clone can end such a hold after 32 s. The result is an I/O error on the follow view (`a_lost_hold_reads_as_io_not_corrupt`), not other bytes. #358 lists this limit and proposes to the owner to limit `look()` to row 1 for leases with no journal. No GitHub issue tracks it yet.

### Deferred Items

| # | Item | Addressed In | Evidence |
|---|------|-------------|----------|
| 1 | QUAL-02: no speed loss against the BASE-01 baseline | Phase 43 | Phase 43 SC2. The Phase 37 baseline run is open. |
| 2 | `store-format.md`, `write-log.md`, `chunk-store.md` match the code and get af:plain (also `upgrade.md`, `unsafe-review.md`) | Phase 43 | Phase 43 SC4 (QUAL-05), docs last |
| 3 | `cas-local` and the dead traits deleted | Phase 43 | Phase 43 SC3 (QUAL-04) |

### Doc claims checked in this pass

| Page | Claim | Result | Change |
|------|-------|--------|--------|
| `docs/user/scrub.md` | `saturated_blocks`: "GC never removes them" | FALSE. The engine collector marks what the live roots, tags and pins reach (`collect.rs` `mark`) and reads no refcount (`grep -i refcount crates/storage-engine/src` is empty). The refcount map is reached as metadata, but a leaf of it names no object (`metadata/src/kinds.rs`: kind 5, leaf references none), so a saturated count keeps no block. | Row now says that GC does not use refcounts and removes a block when no file or ref uses it. |
| `docs/user/limits.md` | #141: an idle index merge can rewrite GBs | NO LONGER APPLIES. The idle merge was in the old chunk index, which left the store (INT-02). | Bullet removed. Issue #141 stays open on GitHub. |
| `docs/user/limits.md` | #170/#174: busy store, 60 s retry, `EIO`, 1 worker on macOS, ~70 s | STILL APPLIES: `handlers.rs` `busy_retrying`, `filesystem.rs:296` `STORE_BUSY_RETRY_MAX` 60 s, `pool.rs` `default_workers` 1 on macOS. The busy source is now `Error::Busy` after `Tuning::slot_wait` (10 s) for an upload slot. | Kept, with the new busy source. |
| `docs/user/limits.md` | #170: "the write log syncs in the background every 8 MiB ... about 24 MiB unsynced", 40 MB/s result, link to "Write-behind" | FALSE. `BEHIND_START`/`BEHIND_CAP` went with the segment writer (41-29); the journal (`crates/storage/src/journal.rs`) has no write-behind (`deferred-items.md`, 41-29 note). | Sentences replaced: the journal has no write-behind, so a sync on a slow disk waits for all unsynced bytes. |

Both texts went through `af:plain`; `same-facts` against the draft: ok. Not changed (product code, outside a docs pass): the scrub warning `immortal — will not be GC'd` (`crates/slicefs-cli/src/scrub.rs:1026`) and the doc comment of `saturated_refcount_count` (`crates/metadata/src/store.rs:570`) make the same false claim.

### Behavioral Spot-Checks

All run on the host at b17a28f (debug build, Rust 1.100.0).

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| Dead leases, takeover, journal faults | `cargo test -p storage-engine --features conformance --test dead_leases --test takeover --test branch_log_faults` | 8 + 27 + 3 passed | PASS |
| Pin walk renew, pins of older commits | `cargo test -p metadata --test names_tests` | 10 passed | PASS |
| CLI: rehash, gc, lease, header, layout, local dir, follow, scrub, temp branch, root commands | `cargo test -p slicefs-cli --test rehash_tests --test gc_cli_tests --test lease_tests --test store_header_tests --test engine_layout_tests --test local_dir_tests --test follow_tests --test scrub_report_tests --test temp_branch_tests --test root_commands_tests` | rehash 45, gc_cli 9 (+1 ignored), lease 17 (+1 ignored), store_header 22, engine_layout 16, local_dir 3, follow 16, scrub_report 14, temp_branch 17 (+1 ignored), root_commands 21 passed | PASS |
| One winner of many opens | `cargo test -p slicefs-cli --test mount_lifecycle_tests race::` | 2 passed | PASS |
| S3 host-local paths | `cargo test -p slicefs-cli --lib store_spec::tests` | 9 passed | PASS |
| Shared fd cache | `cargo test -p storage --lib shared_dir::tests` | 8 passed | PASS |
| Front parity, faults, bounded memory, INT-06 panic | `cargo test -p chunk-store --test front_parity --test front_faults --test front_bounded_memory` | 54 + 8 + 2 passed (1 long test ignored) | PASS |
| FileWriter clone shares blocks | `cargo test -p chunk-store --lib a_clone_shares_the_full_blocks` | 1 passed | PASS |
| Clippy | `cargo +1.100.0 clippy --workspace --all-targets -- -D warnings` | exit 0 | PASS |
| Limits verdict can fail | `bash scripts/docker-linux-test/limits.sh verdict --self-test` | `LIMITS self-test ok` | PASS |
| FUSE, Docker, S3 emulator, crash rounds, coverage | not run here | CI and agent results cited in truths 3, 9, 14, 17 | SKIP (cited) |

### Probe Execution

| Probe | Command | Result | Status |
|-------|---------|--------|--------|
| `scripts/fault-ledger.sh` | `bash scripts/fault-ledger.sh --strict` | `LEDGER ok rows=22 kept=20 retired=2 pending=0` | PASS |
| `scripts/docs-check.py` | `selftest` | `SELFTEST ok` | PASS |
| `scripts/docs-check.py` | `facts 41-36-SUMMARY.md docs/user/roots.md docs/user/refs-overview.md docs/design/refs.md docs/design/registry.md` | `facts: ok` (235, 127, 147, 4 rows) | PASS |
| `scripts/docs-check.py` | `pages` (roots, refs-overview, refs, README, scrub, limits); `pages --no-stale docs/design/registry.md` | `pages: ok` for both | PASS |
| `scripts/docs-check.py` | `inbound` (the four ref pages, scrub, limits); `summary 41-36-SUMMARY.md origin/develop`; `stale` scrub and limits | `inbound: ok`; `summary: ok`; 0 stale terms on both pages | PASS |

### Requirements Coverage

| Requirement | Description | Status | Evidence |
|-------------|-------------|--------|----------|
| INT-01 | `storage` + `storage-engine` in product code, `SharedDir` local backend, `ChunkStore` front; FORMAT 10; SHA-256/BLAKE3, rehash, chunks to 16 MiB | SATISFIED | Truths 1, 6 |
| INT-02 | Pack data in engine packs; Idx, Run, Manifest, Trust files leave the store | SATISFIED | Truths 1, 2 |
| INT-03 | Fault switches kept or re-targeted, punch retired, each with a test | SATISFIED | Truth 10 |
| INT-04 | A log-side fault mock exists before the log moves | SATISFIED | `branch_log_faults.rs` (#322) before the log move (#339); 3 passed here |
| INT-05 | Log, segments, head, FORMAT, mount lock behind the traits; lease with no race; crash and Docker kill tests pass | SATISFIED | Truths 5 to 8, 13, 14 |
| INT-06 | No backend call under `Rank::Store` or higher | SATISFIED | Truth 15 |
| INT-07 | No whole file in RAM; bounded-memory test on every backend | SATISFIED | Truth 16 |
| QUAL-02 | No speed loss against baseline | DEFERRED | Phase 43 |

No orphaned requirement: REQUIREMENTS.md maps only INT-01 to INT-07 to Phase 41.

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| `crates/slicefs-cli/src/lease.rs` | 273 | follow-view holds renew at `renew`, not `renew_every` | Warning | Only under a cloned machine id with a copied journal folder (B20 covers branch writers, not holds). A follow view then reads `EIO`. #358 proposes the fix (row 1 only for leases with no journal); no issue yet. |
| `crates/slicefs-cli/src/scrub.rs`, `crates/metadata/src/store.rs` | 1026, 570 | "immortal — will not be GC'd" | Warning | False since the engine collector; the user doc is fixed, the warning text is not. |
| `docs/design/write-log.md` | 281 | section "Write-behind (#170)" | Warning | Describes the deleted segment writer. Phase 43 QUAL-05. The journal has no write-behind (`deferred-items.md`). |
| issue #356 | - | read-only mount of an `ro_compat` store writes no lease | Warning | Owner decision; tracked. |
| issue #325 | - | fork/adopt can lose packs in a narrow collector race (5 conditions in one round) | Warning | Open since 41-11; tracked; no crash round has hit it. |
| `41-REVIEW.md` IN-04, IN-06 | - | lease not renewed during a long replay; collector thread not in the RSS rows | Warning | Unfixed Info findings, as in the last report. |
| issue #313 | - | still open | Info | The fix is in and proven (truth 13); the issue can be closed. |

### Human Verification Required

None. The six items of the last report are closed (frontmatter `human_items_closed`).

### Gaps Summary

No gaps. All 20 truths and INT-01 to INT-07 are verified at b17a28f. Three items are deferred to Phase 43 (QUAL-02, QUAL-05 docs, QUAL-04 cleanup). Warnings above are tracked or recommended as follow-ups; none blocks a success criterion.

---

_Verified: 2026-12-07T09:10:00Z_
_Verifier: Claude (gsd-verifier method, re-verification)_
