---
phase: 35-root-commit-and-live-operations
verified: 2026-12-01T23:39:11Z
status: passed
score: 47/47 must-haves verified after the gap closure (4/4 roadmap success criteria; 43/43 plan truths)
covered_files:
  - ".planning/phases/35-root-commit-and-live-operations/35-01-PLAN.md"
  - ".planning/phases/35-root-commit-and-live-operations/35-01-SUMMARY.md"
  - ".planning/phases/35-root-commit-and-live-operations/35-02-PLAN.md"
  - ".planning/phases/35-root-commit-and-live-operations/35-02-SUMMARY.md"
  - ".planning/phases/35-root-commit-and-live-operations/35-03-PLAN.md"
  - ".planning/phases/35-root-commit-and-live-operations/35-03-SUMMARY.md"
  - ".planning/phases/35-root-commit-and-live-operations/35-04-PLAN.md"
  - ".planning/phases/35-root-commit-and-live-operations/35-04-SUMMARY.md"
  - ".planning/phases/35-root-commit-and-live-operations/35-05-PLAN.md"
  - ".planning/phases/35-root-commit-and-live-operations/35-05-SUMMARY.md"
  - ".planning/phases/35-root-commit-and-live-operations/35-06-PLAN.md"
  - ".planning/phases/35-root-commit-and-live-operations/35-06-SUMMARY.md"
  - ".planning/phases/35-root-commit-and-live-operations/35-07-PLAN.md"
  - ".planning/phases/35-root-commit-and-live-operations/35-07-SUMMARY.md"
  - ".planning/phases/35-root-commit-and-live-operations/35-08-PLAN.md"
  - ".planning/phases/35-root-commit-and-live-operations/35-08-SUMMARY.md"
  - "README.md"
  - "crates/chunk-store/src/sync.rs"
  - "crates/metadata/src/store.rs"
  - "crates/metadata/src/store_io.rs"
  - "crates/metadata/tests/ref_race_tests.rs"
  - "crates/slicefs-cli/src/cli.rs"
  - "crates/slicefs-cli/src/commit_timer.rs"
  - "crates/slicefs-cli/src/ctl.rs"
  - "crates/slicefs-cli/src/expiry.rs"
  - "crates/slicefs-cli/src/filesystem.rs"
  - "crates/slicefs-cli/src/fuse_callbacks.rs"
  - "crates/slicefs-cli/src/gc.rs"
  - "crates/slicefs-cli/src/handlers.rs"
  - "crates/slicefs-cli/src/header.rs"
  - "crates/slicefs-cli/src/mount.rs"
  - "crates/slicefs-cli/src/mount_target.rs"
  - "crates/slicefs-cli/src/online_gc.rs"
  - "crates/slicefs-cli/src/oplog.rs"
  - "crates/slicefs-cli/src/pins.rs"
  - "crates/slicefs-cli/src/roots.rs"
  - "crates/slicefs-cli/tests/ctl_spool_tests.rs"
  - "crates/slicefs-cli/tests/root_commit_tests.rs"
  - "crates/slicefs-cli/tests/temp_branch_tests.rs"
  - "docs/design/limits.md"
  - "docs/design/store-format.md"
  - "docs/design/unsafe-review.md"
  - "docs/design/write-log.md"
  - "docs/user/limits.md"
  - "docs/user/roots.md"
  - "scripts/docker-linux-test/roots-smoke.sh"
  - "scripts/docker-linux-test/run.sh"
covered_digest: "v4:sha256:bf9f919e05ced547cd29049631ead69c671715e874b04c24c2e9bbf516a47db2"
behavior_unverified: 0
overrides_applied: 0
gaps:
  - truth: "No help text, doc or message says that a root or pin command needs a store that is not mounted (35-07, F11); every message and fact of Phase 35 in the docs equals the code (35-08)"
    status: failed
    reason: "Two doc statements do not match the code. (1) docs/design/limits.md still says that the root and pin commands make and remove refs offline; since 35-07 every root and pin command also runs on a mounted store. (2) docs/user/roots.md says that every refusal of an online root commit comes before the mount writes anything. But the tag of --snapshot is made after commit_now, and put_ref can still refuse it (TooManyRefs, CheckpointTooLarge, a failed write log). Then the new commit stays, and the error has no commit hash. roots.md:547-553 already says that a registry limit can refuse a command after the open with no ref record, so the mismatch is narrow: the commit that stays with no printed hash is not documented (35-REVIEW-FIX.md, WR-02, 'Not done')."
    artifacts:
      - path: "docs/design/limits.md"
        issue: "Lines 76-77: '`slicefs root` and `slicefs pin` make and remove refs offline.' Contradicts crates/slicefs-cli/src/roots.rs:616-626, 731-741, 835-846, 1007-1038, 1269-1281 and crates/slicefs-cli/src/pins.rs:104-120, 156-162 (Mode::Online paths), README.md:10 and docs/user/limits.md:156-157. The line dates from 34-05 (commit 164ffd0), and the 35-08 docs sweep did not change it."
      - path: "docs/user/roots.md"
        issue: "Lines 942-943: 'Each refusal comes before the mount writes anything.' Code: crates/slicefs-cli/src/ctl.rs:479-486 commits (commit_now), then ctl.rs:487-490 calls roots::snapshot_tag (roots.rs:854-859), which calls meta.put_ref; crates/metadata/src/store.rs:1734-1740 (put_checks) and 1821-1838 (log_registry_change) can refuse it after the commit is synced."
      - path: "crates/slicefs-cli/src/ctl.rs"
        issue: "Lines 419-420, doc comment of `commit`: 'Every refusal comes before any write'. Same mismatch as roots.md:942-943."
    missing:
      - "docs/design/limits.md:76-77: say that the root and pin commands run on a store that no mount holds, and on a mounted store through the mount (see docs/user/roots.md, 'On a mounted store')"
      - "docs/user/roots.md:942-943 and ctl.rs:419-420: name the exception: a registry limit or a failed write log can refuse the tag of --snapshot after the commit is made; the commit stays, and `root list` or `root log` shows it. Or (code) put the commit hash in that error"
---

# Phase 35: Root commit and live operations Verification Report

**Phase Goal:** A user can commit a ref's current state now, on an unmounted or a mounted store, and run every root and pin command against a live mount (#91)
**Verified:** 2026-12-01T23:39:11Z
**Status:** gaps_found
**Re-verification:** No, initial verification
**Branch verified:** `verify/phase-35` from `origin/develop` at `014d990` (PR #273 merged)

## Goal Achievement

The behavior of the phase works. All four roadmap success criteria are
verified with tests that I ran, and the Linux kernel smoke (`roots-smoke`)
passed in Docker. The gap is in the docs only: two doc statements do not
match the code. A plan truth of 35-07 and a plan truth of 35-08 require the
docs to match the code, so these two truths fail.

### Observable Truths (roadmap success criteria)

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| SC1 | `root commit <store> [<ref>] [-m MSG]` commits now and prints the new hash; returns only after objects and record are synced (kill -9 after return keeps it); no change prints the existing hash and writes nothing; `--snapshot [--name N]` also makes a tag | VERIFIED | Offline: `roots.rs:1266-1354` (`run_commit`). Online: `ctl.rs:441-494` -> `commit_timer::commit_now` (`commit_timer.rs:78-124`) -> `finish_commit_outcome`, which syncs the objects and the content before it logs the root (`metadata/src/store.rs:1511-1534`). Tests passed: `online_commit_is_durable_at_the_reply_{flush_on_fsync,per_op}`, `online_commit_under_no_wal_is_durable` (the mount stops with no shutdown and no `flush_wal`, then a fresh scan has the commit, the file and the message), `offline_commit_with_nothing_to_do_writes_nothing` (store listing unchanged), `online_commit_with_no_change_writes_nothing`, `snapshot_makes_a_tag_at_the_printed_commit`, `online_snapshot_tags_the_reply_commit`, `snapshot_with_no_change_tags_the_target`. The kill -9 evidence is a proxy: an in-process `Started::stop` with no shutdown shows that the commit was written before the reply. The sync is shown by code reading of the commit path. A process-level kill -9 round is in Phase 36 SC2 (see "Later work"). |
| SC2 | On an unmounted ref with a crash-left write log, `root commit` replays then commits; the printed commit holds the replayed writes | VERIFIED | `roots.rs:1300-1320` calls `mount_target::recover_pending_log` with the message when the owner is the selected ref. Tests passed: `offline_commit_replays_the_log_of_the_ref_then_commits` (printed hash = head = target of main; `crash.txt` is in the tree; message stored; log empty), `offline_commit_of_another_ref_replays_its_owner_first`, `commit_without_a_ref_takes_the_default_branch`, `commit_json_stays_one_line_after_a_replay`. |
| SC3 | With the store mounted, `root create\|list\|set\|unset\|clone\|delete\|commit` and `pin add\|list\|rm` run through the `ctl/` spool (one file per request, atomic rename, UUIDv7 names, result file); they return while a GC runs (a non-GC thread serves them); stale requests removed at next mount start | VERIFIED | Spool: `ctl.rs:706-754` (`send`: `RefId::new_v7` name, `.req.tmp` -> rename `.req`, waits for `.res`); `ctl.rs:526-580` (`serve_once`: claim by rename to `.running`, `.res.tmp` -> rename `.res`). Server thread `slicefs-ctl` (`ctl.rs:248`) is separate from the online GC thread (`mount.rs:973-980`). Cleanup before the lock: `ctl.rs:179-195`, called at `mount.rs:905-908`. Every command has an `Online` branch: `roots.rs:616-626, 731-741, 784-790, 835-846, 1007-1038, 1269-1281, 145-167`; `pins.rs:104-120, 156-162`. Tests passed: `every_command_returns_while_a_gc_is_parked_in_the_mark` and `..._in_the_sweep` (13 commands, each under a 10 s deadline, GC still active after them, every new ref whole after that GC and one more, `scrub` clean), `stale_spool_files_are_removed_at_mount_start`, and the per-command online tests. Linux kernel: `roots-smoke` passed (live-commit, live-list, live-create, live-log, live2-kept, ctl-clean). |
| SC4 | Online vs offline by the store flock (tries the offline lock first); a read-only mount refuses registry changes with a clear message; under `--wal no-wal` registry records are synced before a request returns | VERIFIED | `ctl.rs:623-643` (`mode`): `header::try_lock_offline` first, then the `server.lock` probe; it never reads `mount.lock`. Read-only refusal: `ctl.rs:383-385, 408-417, 467-469`. Registry records: `log_registry_change` -> `log_durable` (`metadata/src/store.rs:1821-1838`). Sync of a ref record, shown by tests that count disk syncs: `wal::per_op::tests::without_ops_drops_ops_and_keeps_ref_records_and_roots` (`WalConfig::NoWal` is `PerOpWal::without_ops`), and `log_durable_syncs_a_ref_put` for per-op, flush-on-fsync and periodic; all passed. End to end under no-wal: `registry_changes_under_no_wal_survive_a_crash` (stop with no shutdown and no `flush_wal`; the scan has the clone and the property) and `online_commit_under_no_wal_is_durable`. Read-only and mode tests passed: `mode_is_offline_when_the_store_is_free`, `mode_is_in_use_when_an_offline_command_holds_the_lock`, `a_crash_leftover_mount_lock_does_not_decide`, `an_unreadable_server_lock_is_named`, `set_on_a_tag_mount_is_refused`, `unset_and_clone_on_a_tag_mount_are_refused`, `create_on_a_tag_mount_is_refused`, `delete_on_a_tag_mount_is_refused`, `pin_add_and_rm_on_a_tag_mount_are_refused`, `online_commit_on_a_tag_mount`. Note: `root list` and `pin list` probe `server.lock` and never take the store lock (`roots.rs:145-167`). This is the decision at `35-CONTEXT.md:49` (F8), and the docs say it (`roots.md:1287-1291`). A store that this release can only read (ro_compat) has no server; `mode` refuses a change there at `header::check(store, Want::Write)` (`ctl.rs:625`; code reading). |

**Roadmap score:** 4/4 success criteria verified (0 present, behavior-unverified)

### Plan truths (merged, beyond the roadmap SCs)

| Plan | Truths | Status | Notes |
|------|--------|--------|-------|
| 35-01 | 7 | 7 VERIFIED | `CommitOutcome` and the message in `PreparedCommit` (`metadata/src/store.rs:1375, 1570`). The mount still prints `Replayed` on stdout (`mount.rs:803`); `root commit` prints it on stderr (`roots.rs:1313`). Message limit and kind refusals tested. |
| 35-02 | 4 | 4 VERIFIED | `--name` requires `--snapshot` (`cli.rs:484`, test `name_needs_snapshot`). Tag made through `run_locked` (`roots.rs:1326-1331`). The expiry notes are returned (`expiry::notes`). |
| 35-03 | 6 (+1 superseded) | 6 VERIFIED | Order root lock -> `prepare` -> threads -> `start_server` (`mount.rs:888-908, 1010-1015`). `shutdown()` joins ctl before the final commit (`filesystem.rs:3923-3931`). The interim-refusal truth is superseded by 35-07 by design; it is not counted. |
| 35-04 | 6 | 6 VERIFIED | Open-file writes count as a change (`online_commit_takes_the_writes_of_an_open_file`). The ending text for a shut-down mount (`commit_now_after_shutdown_gives_none`, `ctl.rs:404, 481`). |
| 35-05 | 6 | 6 VERIFIED | `update_ref` (F12): `update_ref_applies_to_the_entry_of_now` passed. Promoted temp stays (F13): `promoted_while_mounted_stays` and `promoted_then_crash_stays` passed. |
| 35-06 | 5 | 5 VERIFIED | Scratch `StoreIo` (`roots.rs:584-609`, `create_does_not_take_the_put_error_of_the_mount`). `put_ref_fresh` (`store.rs:1695-1720`). `create_during_a_gc_parked_in_the_{mark,sweep}`, `create_between_two_parts_of_a_partitioned_gc`, `create_retries_when_a_gc_runs_between_its_puts_and_its_publish` passed. |
| 35-07 | 5 | 4 VERIFIED, 1 FAILED | Delete of mounted ref refused also with `--force`. `--gc` goes through `online_gc::request_gc` (`roots.rs:1036`). `pin add <hash>` during GC refused. FAILED: the F11 truth "no doc says ... offline" (`docs/design/limits.md:76-77`). |
| 35-08 | 4 | 3 VERIFIED, 1 FAILED | GC matrix (mark and sweep) passed. Waits are named (`roots.md:1398-1442`). `roots-smoke` passed in Docker. FAILED: "every message and fact of Phase 35 in the docs equals the code" (`docs/design/limits.md:76-77`, `docs/user/roots.md:942-943`). |

**Score:** 45/47 must-haves verified (4/4 SC + 41/43 plan truths; 0 present, behavior-unverified)

### Later work (not a gap)

A process-level `kill -9` right after `root commit` returns is not tested in
this phase. Phase 35 uses the in-process proxy above. Phase 36 SC2 adds it:
"The kill -9 rounds include `root create`, `clone`, `delete`, `commit`,
`pin add`, `pin rm` and a kill during a live request". 35-VALIDATION.md
also names these rounds as the process-level check.

The docs gap is not deferred. Phase 36 SC3 names `docs/design/registry.md`,
`store-format.md`, `write-log.md` and `docs/user/limits.md`. It does not
name `docs/design/limits.md`, and it does not name `docs/user/roots.md`.

### Required Artifacts

`gsd-tools verify.artifacts` on each plan: 20/20 artifacts pass (35-01 3/3,
35-02 2/2, 35-03 3/3, 35-04 3/3, 35-05 3/3, 35-06 2/2, 35-07 2/2, 35-08 2/2).

| Artifact | Expected | Status | Details |
|----------|----------|--------|---------|
| `crates/slicefs-cli/src/ctl.rs` | spool protocol, server, client, mode | VERIFIED | 1141 lines; wired from `mount.rs:906, 1011`, `roots.rs`, `pins.rs` |
| `crates/slicefs-cli/src/roots.rs` | `run_commit`, online branches, `list_registry` | VERIFIED | all `run_*` dispatch on `ctl::mode` |
| `crates/slicefs-cli/src/pins.rs` | online `pin add`/`pin rm` | VERIFIED | `Mode::Online` branches |
| `crates/slicefs-cli/src/commit_timer.rs` | `commit_now` with head lock | VERIFIED | used by `ctl.rs:480` |
| `crates/metadata/src/store.rs` | `CommitOutcome`, `update_ref`, `put_ref_fresh` | VERIFIED | used by ctl/roots/pins |
| `crates/slicefs-cli/tests/ctl_spool_tests.rs` | online + GC matrix tests | VERIFIED | 42 tests, all pass |
| `crates/slicefs-cli/tests/root_commit_tests.rs` | offline + online commit tests | VERIFIED | 24 tests, all pass |
| `scripts/docker-linux-test/roots-smoke.sh` | live Linux check | VERIFIED | exit 0 in Docker |

### Key Link Verification

`gsd-tools verify.key-links` on each plan: 15/15 links verified.

| From | To | Via | Status |
|------|----|-----|--------|
| `roots.rs` / `pins.rs` `run_*` | `ctl::mode` / `ctl::send` | `Mode::Online` branch | WIRED |
| `mount.rs::start` | `ctl::prepare` / `ctl::start_server` | after the root lock; the thread last | WIRED |
| `ctl::handle` `Op::Commit` | `commit_timer::commit_now` | head lock held | WIRED |
| `ctl::change` | `roots::act_*` / `pins::act_*` | the same `decide`/`act` as offline | WIRED |
| `SliceFsFilesystem::shutdown` | `stop_ctl` | before the final commit | WIRED |
| `run_delete` online `--gc` | `online_gc::request_gc` | after the reply | WIRED |

### Data-Flow Trace (Level 4)

| Artifact | Data | Source | Real data | Status |
|----------|------|--------|-----------|--------|
| `root list` online | registry | `fs.meta().registry().encode_checkpoint()` (`ctl.rs:273`) -> hex -> `decode_checkpoint` (`ctl.rs:783-790`) | yes | FLOWING |
| `root commit` online | commit hash | `CommitOutcome.commit` from `finish_commit_outcome` (`ctl.rs:480-482`) | yes | FLOWING |
| `root commit` offline | commit hash | `recover_pending_log` outcome or segment scan target (`roots.rs:1312-1350`) | yes | FLOWING |

### Behavioral Spot-Checks

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| Online/offline commit, spool, GC matrix, read-only, no-wal | `cargo test -p slicefs-cli --test root_commit_tests --test ctl_spool_tests` | 24 + 42 passed, 0 failed | PASS |
| ctl, commit_timer, roots, pins unit tests | `cargo test -p slicefs-cli --lib -- ctl:: commit_timer:: roots::tests pins::tests mount::tests::a_tag_mount` | 31 passed | PASS |
| Ref records synced under each WAL strategy (no-wal too) | `cargo test -p metadata --lib -- log_durable_syncs_a_ref_put without_ops_drops_ops_and_keeps_ref_records_and_roots log_durable_returns_the_error` | 5 passed | PASS |
| F13 promoted temp | `cargo test -p slicefs-cli --test temp_branch_tests -- promoted_while_mounted_stays promoted_then_crash_stays` | 2 passed | PASS |
| F12 update_ref | `cargo test -p metadata --test ref_race_tests -- update_ref_applies_to_the_entry_of_now` | 1 passed | PASS |
| Live Linux kernel | `SLICEFS_TARGET_VOL=slicefs-target-verify35 scripts/docker-linux-test/run.sh roots-smoke` | all steps ok, exit 0 (volume removed afterwards) | PASS |
| CLI help | `target/debug/slicefs root commit --help`, `root --help` | text matches the code (default branch / mounted ref, no-change rule with the expiry exception, --snapshot second line, the mount runs it on a mounted store) | PASS |

### Probe Execution

No `scripts/*/tests/probe-*.sh` exists, and no plan declares a probe. Step 7c: SKIPPED.

### Requirements Coverage

`grep "Phase 35" .planning/REQUIREMENTS.md` maps ROOT-06, LIVE-01 and LIVE-02
to Phase 35 (lines 114, 127, 128). The `requirements:` fields of the plans claim
all three. No requirement is orphaned.

| Requirement | Source Plans | Description | Status | Evidence |
|-------------|-------------|-------------|--------|----------|
| ROOT-06 | 35-01, 35-02, 35-04, 35-08 | `root commit ... [--snapshot [--name N]]` commits now, prints the hash after sync; replays a crash log offline | SATISFIED | SC1, SC2 evidence above |
| LIVE-01 | 35-03, 35-04, 35-05, 35-06, 35-07, 35-08 | `ctl/` spool, UUIDv7, atomic rename, result file, stale removed at mount start, served by a non-GC thread | SATISFIED | SC3 evidence above |
| LIVE-02 | 35-03, 35-04, 35-05, 35-07 | online/offline by the store flock (offline lock first); read-only mount refuses changes clearly | SATISFIED | SC4 evidence above |

### Docs and CLI Help vs Code

| Doc | Status | Notes |
|-----|--------|-------|
| `docs/user/roots.md` | 1 mismatch | Commit section (882-1069), "On a mounted store" (1254-1442), root create during a GC (482-498), "What a refused command writes" (537-553), delete on a mounted store (744-765), pin add errors (1154-1198): the texts match the code strings (`ctl.rs`, `roots.rs`, `store.rs:473-493`). Mismatch: 942-943 (see the gap). |
| `docs/user/limits.md` | matches | 136-142 (no flock: no server lock), 156-168 (online commands, one thread) |
| `README.md` | matches | line 10: "also on a mounted store" |
| `docs/design/store-format.md` | matches | 276-278 (ro_compat: no `ctl/`), 320, 376-391 (server lock order, 0700, owner check, symlinks, thread last, stop before the final commit), 416 |
| `docs/design/limits.md` | 1 mismatch | 76-77: "make and remove refs offline" (see the gap) |
| CLI help (`cli.rs:276-543`) | matches | `root`, `pin`, `root commit`, `root list`, `pin list`, `root delete --gc` texts agree with the code |

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| every non-planning file of `git diff --name-only 534d95b^ HEAD` (code, tests, docs, scripts; the license files and the PDF excepted) | - | TBD/FIXME/XXX (whole word) | none found | - |
| `crates/slicefs-cli/src/ctl.rs` | 487-490 | the tag of `--snapshot` can fail after a synced commit, and the error has no commit hash | Warning | The user does not learn the hash of the commit that stays. 35-REVIEW-FIX.md lists it as "Not done". The doc part is in the gap. |
| `crates/slicefs-cli/src/ctl.rs` | 239-273 (IN-06) | a `root list` reply holds several copies of the registry | Info | Skipped in the review fix. The peak is bounded (about 160 MiB only near the 32 MiB checkpoint cap). |

### Human Verification Required

No item is in the frontmatter, because the status is `gaps_found`. After the
docs gap is closed, these two items make the status `human_needed`.
35-REVIEW-FIX.md marks both "requires human verification".

#### 1. WR-01: stop condition of the request thread

**Test:** Review `ctl.rs:250-261` and `serve_once` `ctl.rs:542-544` together with `filesystem.rs:3892-3907` (`stop_ctl`).
**Expected:** After `stop_ctl` sets its signal, no request is claimed. A request in flight finishes and gets its reply, and the join returns.
**Why human:** The passing test `a_stop_with_no_shutdown_claims_no_more_requests` depends on a 300 ms window, and a test cannot prove that no race exists.

#### 2. WR-02: the head lock in the lock order

**Test:** Review `hold_head` (`filesystem.rs:1620`), `gc_start_with` (`filesystem.rs:2492`), `commit_timer.rs:55, 66`, `ctl.rs:299, 336, 453`.
**Expected:** The order is head lock, gate, `commit_lock`. No FUSE callback, flusher step or destroy step takes the head lock. The GC holds it only up to the gate, never in the mark or the sweep.
**Why human:** The rank tests and `head_requests_return_during_a_gc_parked_in_the_mark` pass, but tests cannot prove that no path deadlocks.

### Gaps Summary

The phase goal is met in the code. A user can commit a ref now, offline
(with the replay of a crash log) and on a live mount (durable at the reply,
also under `no-wal`). Every root and pin command runs against a live mount
through the `ctl/` spool, on a thread that is not the GC thread. Tests that
pass and the Linux kernel smoke show all of this.

One gap remains. It is in the docs, and both parts come from the same
docs-equal-code truth of 35-07 and 35-08:

1. `docs/design/limits.md:76-77` still says that the root and pin commands
   make and remove refs offline. This text is from Phase 34. The 35-08 sweep
   did not update it.
2. `docs/user/roots.md:942-943` and the doc comment `ctl.rs:419-420` say that
   every refusal of an online `root commit` comes before any write. But a
   registry limit or a failed write log can refuse the `--snapshot` tag after
   the commit is synced. The commit then stays, and the error has no hash.

The fix is a change of a few doc lines. Optionally, put the commit hash in
the error of a refused tag.

---

_Verified: 2026-12-01T23:39:11Z_
_Verifier: Claude (gsd-verifier)_

## Gap closure (2026-12-01)

Both doc gaps are closed in the commit that follows this report:

1. `docs/design/limits.md` now says that `slicefs root` and `slicefs pin` make and remove refs offline or through the mount of the store (the `ctl/` spool).
2. `docs/user/roots.md` and the comment on the online `root commit` in `crates/slicefs-cli/src/ctl.rs` now say: a refusal in steps 1 to 4 comes before any write; a refusal of the `--snapshot` tag in step 7 comes after the commit of step 6, the commit stays, and the error has no commit hash (`slicefs root log` shows it).

The status is `human_needed` for the two fixes that the review-fix report asks a human to check: WR-01 (the stop of the request thread) and WR-02 (the head lock in the lock order).

## Human check (2026-12-01)

The owner approved WR-01 (the stop of the request thread) and WR-02 (the head lock, `Rank::Head`, before the gate). The full safety run on develop at 014d990 passed (run 46772578875: model, miri, tsan, deadlock, kani, clippy-linux, clippy-macos, coverage). The status is `passed`.

### Re-attestation (2026-12-02, milestone audit)

Later phases and the v2.4 audit text fixes changed files that this report covers. The v2.4 milestone audit (`.planning/v2.4-MILESTONE-AUDIT.md`) and its cross-phase integration check examined the code at `4ca4b27` and later: 32 of 32 requirements met, 12 of 12 flows pass. The digest below is refreshed for that code.
