---
phase: 31-registry-commits-and-format-9
verified: 2026-11-30T11:45:16Z
status: passed
score: 5/5 must-haves verified
covered_files: [".github/workflows/ci.yml",".planning/phases/31-registry-commits-and-format-9/31-01-PLAN.md",".planning/phases/31-registry-commits-and-format-9/31-01-SUMMARY.md",".planning/phases/31-registry-commits-and-format-9/31-02-PLAN.md",".planning/phases/31-registry-commits-and-format-9/31-02-SUMMARY.md",".planning/phases/31-registry-commits-and-format-9/31-03-PLAN.md",".planning/phases/31-registry-commits-and-format-9/31-03-SUMMARY.md",".planning/phases/31-registry-commits-and-format-9/31-04-PLAN.md",".planning/phases/31-registry-commits-and-format-9/31-04-SUMMARY.md",".planning/phases/31-registry-commits-and-format-9/31-05-PLAN.md",".planning/phases/31-registry-commits-and-format-9/31-05-SUMMARY.md",".planning/phases/31-registry-commits-and-format-9/31-06-PLAN.md",".planning/phases/31-registry-commits-and-format-9/31-06-SUMMARY.md",".planning/phases/31-registry-commits-and-format-9/31-07-PLAN.md",".planning/phases/31-registry-commits-and-format-9/31-07-SUMMARY.md",".planning/phases/31-registry-commits-and-format-9/31-08-PLAN.md",".planning/phases/31-registry-commits-and-format-9/31-08-SUMMARY.md",".planning/phases/31-registry-commits-and-format-9/31-09-PLAN.md",".planning/phases/31-registry-commits-and-format-9/31-09-SUMMARY.md",".planning/phases/31-registry-commits-and-format-9/31-10-PLAN.md",".planning/phases/31-registry-commits-and-format-9/31-10-SUMMARY.md","README.md","crates/metadata/src/commit.rs","crates/metadata/src/gc/mod.rs","crates/metadata/src/lib.rs","crates/metadata/src/registry.rs","crates/metadata/src/rehash/mod.rs","crates/metadata/src/segment/mod.rs","crates/metadata/src/segment/reader.rs","crates/metadata/src/segment/switch.rs","crates/metadata/src/segment/writer.rs","crates/metadata/src/store.rs","crates/metadata/src/wal/buffered.rs","crates/metadata/src/wal/flush_on_fsync.rs","crates/metadata/src/wal/mod.rs","crates/metadata/src/wal/no_wal.rs","crates/metadata/src/wal/per_op.rs","crates/metadata/src/wal/periodic.rs","crates/metadata/tests/commit_crash_tests.rs","crates/metadata/tests/commit_tests.rs","crates/metadata/tests/gc_prolly_tests.rs","crates/metadata/tests/gc_tests.rs","crates/metadata/tests/segment_frame_tests.rs","crates/metadata/tests/segment_registry_tests.rs","crates/metadata/tests/segment_store_tests.rs","crates/metadata/tests/segment_tests.rs","crates/metadata/tests/wal_tests.rs","crates/metadata/tests/write_log_tests.rs","crates/slicefs-cli/src/cli.rs","crates/slicefs-cli/src/content.rs","crates/slicefs-cli/src/filesystem.rs","crates/slicefs-cli/src/fuse_callbacks.rs","crates/slicefs-cli/src/gc.rs","crates/slicefs-cli/src/header.rs","crates/slicefs-cli/src/lib.rs","crates/slicefs-cli/src/main.rs","crates/slicefs-cli/src/mount.rs","crates/slicefs-cli/src/online_gc.rs","crates/slicefs-cli/src/rehash.rs","crates/slicefs-cli/src/scrub.rs","crates/slicefs-cli/src/seed.rs","crates/slicefs-cli/src/stats.rs","crates/slicefs-cli/tests/boundary_salt_tests.rs","crates/slicefs-cli/tests/chunk_profile_tests.rs","crates/slicefs-cli/tests/commit_object_tests.rs","crates/slicefs-cli/tests/common/mod.rs","crates/slicefs-cli/tests/coverage_boost_tests.rs","crates/slicefs-cli/tests/crash_recovery_tests.rs","crates/slicefs-cli/tests/e2e_filesystem_tests.rs","crates/slicefs-cli/tests/gc_sweep_tests.rs","crates/slicefs-cli/tests/hash_change_tests.rs","crates/slicefs-cli/tests/integration_tests.rs","crates/slicefs-cli/tests/registry_gc_tests.rs","crates/slicefs-cli/tests/rehash_tests.rs","crates/slicefs-cli/tests/replay_memory_tests.rs","crates/slicefs-cli/tests/scrub_report_tests.rs","crates/slicefs-cli/tests/store_header_tests.rs","docs/design/chunk-store.md","docs/design/limits.md","docs/design/metadata-maps.md","docs/design/store-format.md","docs/design/write-log.md","docs/research/prolly-trees.md","docs/user/limits.md","docs/user/scrub.md","docs/user/upgrade.md","scripts/docker-linux-test/crash-host.sh","scripts/docker-linux-test/crash.sh","scripts/docker-linux-test/run.sh","scripts/docker-linux-test/upgrade-copy.sh","scripts/docker-linux-test/verify-phases.sh","scripts/gc-memory/measure.sh","scripts/gc-memory/run.sh","scripts/power-loss/README.md","scripts/power-loss/powerloss.sh"]
covered_digest: "v4:sha256:b4b0a376b1db1ce92e3a28865d3f1aaba5bc0018a2e70fe9ccf577ffb03961a6"
behavior_unverified: 0
overrides_applied: 0
deferred:
  - truth: "A ref made while an online GC runs never loses its commit (review WR-02 part 2)"
    addressed_in: "Phase 32"
    evidence: "Phase 32 criterion 2: 'A ref made from a raw commit hash while a GC runs never loses objects; the protocol (publish-then-verify or an equal one) is chosen by a written spike'"
  - truth: "CMT-01 names `root commit` as a commit source"
    addressed_in: "Phase 35"
    evidence: "Phase 35 holds `root commit` (ROOT-06); the command does not exist in Phase 31. Every commit path that exists (timer, unmount, replay, seed) goes through finish_inner."
  - truth: "CMT-03 / criterion 5 name `root log` ('lists') as a reader that treats a missing parent as pruned"
    addressed_in: "Phase 33"
    evidence: "Phase 33 criterion 3: '`root log` lists a ref's commit chain back to the first pruned parent'"
  - truth: "Crash and power-loss scripts exercise a non-head ref (review IN-06)"
    addressed_in: "Phase 36"
    evidence: "Phase 36 goal: 'kill -9 rounds with the new commands'; the tag command arrives in Phase 33"
human_verification:
  - test: "Run `scripts/docker-linux-test/run.sh crash kill` (kill -9 rounds over commit and WAL rotation)"
    expected: "Every round mounts again; the head and the registry read back from one RootUpdate checkpoint; no data loss and no scrub finding"
    why_human: "Manual-only check per 31-VALIDATION.md (long run, test-time budget). Unit coverage exists (a_commit_stopped_at_any_point_keeps_head_and_registry_together, all CommitFault points). Note: after the snapshot removal these rounds hold only the default branch, so they do not exercise a second ref (review IN-06; tag rounds come with Phase 33/36)."
---

# Phase 31: Registry, commits and format 9 Verification Report

**Phase Goal:** A store has a ref registry outside the metadata tree, every commit writes an immutable content-addressed commit object, snapshots are replaced by tags, and GC gets its roots from the registry alone (#86)
**Verified:** 2026-11-30T11:45:16Z
**Status:** passed (the kill -9 rounds ran on 2026-11-30: `run.sh crash kill` PASS, 50 rounds, 2093 s, store format 9)
**Re-verification:** No (initial verification)

## Goal Achievement

### Observable Truths (ROADMAP success criteria)

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | `seed` makes a format 9 store with a random per-store node ID in `FORMAT` and one default branch; format 8 or older is refused with a clear message; an older release refuses format 9 | VERIFIED | `header.rs:28` `FORMAT_NUMBER = 9`; `header.rs:97` writes `node <hex>` + `incompat refs`; node drawn from `/dev/urandom` at `header.rs:836`; refusal arms per old format at `header.rs:490-502` (format 8: "no commits or refs"). Seed: UUIDv7 owner (`seed.rs:111-112`), owner Branch with `name=main` set as default (`seed.rs:146-151`); refuses an existing store (`seed.rs:91-94`). Older release: base commit 007a024 has `FORMAT_NUMBER = 8` and `n > FORMAT_NUMBER` refuses, plus the unknown incompat flag. Tests pass: `seed_makes_a_node_and_one_default_branch`, `two_new_stores_have_two_node_ids`, `a_second_seed_is_refused_and_changes_nothing`, `a_format_8_store_is_refused`. |
| 2 | After mount/write/unmount (and a timer commit) the store holds a commit object that decodes to tree, parent, Unix-seconds time, node ID and message; an unchanged tree writes nothing and returns the current commit hash | VERIFIED | `commit.rs:52-63` struct, canonical encode/decode with bounded lengths (`commit.rs:80-148`), `read_commit` size gate before read (`commit.rs:168-178`). All commit paths (timer `commit_timer.rs:84-88`, unmount `destroy` -> `shutdown` -> `self.meta.commit()` at `filesystem.rs:5749`, GC start `commit_cut` at `filesystem.rs:2449`, replay `mount.rs:576-580`, seed) go through `finish_inner`, which writes the commit on the node writer before the sync and the RootUpdate (`store.rs:1339-1355`, `store.rs:1376-1380`). CMT-02 branch: `Some((c, t)) if t == root_digest => (r.owner, c, None)` at `store.rs:1341`. Tests pass: `an_unchanged_tree_writes_no_commit` (object count unchanged, same key, same head in segments), `a_reload_keeps_the_parent_chain`, `a_commit_after_seed_and_load_names_the_seed_commit_as_parent`, `a_commit_after_a_mount_load_carries_the_node_and_moves_the_default_branch`. |
| 3 | After kill -9 at any point of a commit or rotation, head and registry read back together from one RootUpdate; RefPut/RefDel are synced before return, also under `--wal no-wal`; a registry that does not decode refuses the mount | VERIFIED (kill -9 rounds: human) | RootState carries owner, commit, root and the whole checkpoint (`segment/mod.rs:509-559`); registry copied under `commit_lock` (`store.rs:1361`). `put_ref`/`del_ref` take `commit_lock` and call `log_durable` = append + write_out + flush_and_sync (`wal/mod.rs:123-127`, `store.rs:1487-1564`); `--wal no-wal` maps to `PerOpWal::without_ops` (`wal/mod.rs:464`). Replay: checkpoint decode failure and any CRC-valid undecodable record are hard errors (`segment/mod.rs:166-215`); mount uses `scan_store` (`mount.rs:134-135`). Tests pass: `put_ref_is_on_disk_when_it_returns` (loops PerOp, FlushOnFsync, Periodic, NoWal; no flush/commit before scan), `a_commit_stopped_at_any_point_keeps_head_and_registry_together` (all CommitFault points), `a_torn_last_record_gives_the_previous_state`, `a_record_that_does_not_decode_is_a_hard_error`, `a_bad_registry_refuses_every_reader`, `a_bad_checkpoint_refuses_the_load`. The real kill -9 rounds are manual (see Human Verification). |
| 4 | Snapshot commands, `SnapshotRecord`, `snapshot_roots`, `--auto-snapshot` are gone; every GC path takes roots from one registry function; a fixture with one ref of each kind survives every path; GC refuses when the registry did not load whole | VERIFIED | `grep -rn "snapshot_roots\|SnapshotRecord\|SnapshotEntry\|auto_snapshot\|WalEntry::Snapshot\|create_snapshot" crates` = 0 hits (tests included); record type 0x03 removed (`segment/mod.rs:438-458`); CLI rejects `snapshot`, `--snapshot`, `--auto-snapshot` (`cli.rs:542-545`). Roots: `Registry::gc_roots` (`registry.rs:381`) used by online exact and partitioned (`filesystem.rs:2460` via `gc_start_with`), offline `gc` / `gc --full` / partitioned (`gc.rs:189-200`), rehash GC (`rehash.rs:346`); scrub uses `gc_roots_lenient` (`scrub.rs:412`), which shares `collect_roots` with `gc_roots` (`registry.rs:413`). Offline GC refuses on a scan error (`gc.rs:189`) and on a missing ref commit (`gc.rs:199`). Test pass: `every_gc_path_keeps_every_ref` (branch, tag, pin, temp through online exact, online partitioned, offline, `--full`, offline partitioned, scrub), `rehash_keeps_every_ref`, `deleting_a_ref_frees_its_unique_objects`, `a_ref_whose_commit_is_gone_stops_the_gc_and_deletes_nothing`. The "background" GC was deleted (research OQ8), see note below. |
| 5 | A commit whose parent object is gone mounts, scrubs and lists without a damage report; GC marks a commit but never walks to its parents | VERIFIED ("lists" deferred to Phase 33) | `check_head` reads only the head commit (`mount.rs:234-273`); `collect_roots` reads the target and pushes only `(commit, commit.tree)` (`registry.rs:413-428`, `gc/mod.rs:37-43`); scrub never reads parents; rehash copies parents as they are (`rehash.rs:287-296`). Tests pass: `a_pruned_parent_mounts_and_scrubs_clean`, `gc_marks_commits_not_parents`, `a_pruned_parent_gives_no_scrub_finding`, `commit_chain_gc_keeps_only_ref_commits` (1000 commits, tag in the middle: exactly head and tag target remain), `a_store_with_a_tag_rehashes_every_ref_to_sha256`. |

**Score:** 5/5 criteria verified (0 present-but-behavior-unverified). Plan-level truths (31-01..31-10 must_haves) were merged in; none adds a failing item.

### Deferred Items

| # | Item | Addressed In | Evidence |
|---|------|-------------|----------|
| 1 | A ref made during a running online GC can lose its commit (WR-02 part 2) | Phase 32 | Criterion 2: publish-then-verify protocol, forced interleavings |
| 2 | `root commit` as a commit source (CMT-01) | Phase 35 | ROOT-06 |
| 3 | `root log` treats a missing parent as pruned (CMT-03, criterion 5 "lists") | Phase 33 | Criterion 3: "`root log` lists a ref's commit chain back to the first pruned parent" |
| 4 | Crash and power-loss scripts with a second ref (IN-06) | Phase 36 | Kill -9 rounds with the new commands |

### Required Artifacts

| Artifact | Expected | Status | Details |
|----------|----------|--------|---------|
| `crates/metadata/src/commit.rs` | Commit object codec, write/read | VERIFIED | 287 lines; wired from store.rs, registry.rs, mount.rs, rehash.rs |
| `crates/metadata/src/registry.rs` | RefId v7, RefKind, RefEntry, Registry, checkpoint codec, gc_roots | VERIFIED | 821 lines; unit and proptest pass (18) |
| `crates/metadata/src/segment/mod.rs` | RootState v2, RefPut/RefDel, scan_store | VERIFIED | strict replay |
| `crates/metadata/src/wal/mod.rs` | log_durable, NoWal -> without_ops | VERIFIED | lib wal tests pass (34) |
| `crates/metadata/src/store.rs` | put_ref/del_ref, owner ref follows head, fault points | VERIFIED | guards for owner/default ref, caps (WR-01, WR-04) |
| `crates/slicefs-cli/src/header.rs` | format 9, node line, refs flag | VERIFIED | |
| `crates/slicefs-cli/src/seed.rs` | node, UUIDv7 owner, default branch | VERIFIED | |
| `crates/metadata/src/gc/mod.rs` | GcRoots | VERIFIED | |
| `crates/slicefs-cli/tests/registry_gc_tests.rs` | fixture with one ref per kind | VERIFIED | 12 tests pass |
| `crates/metadata/tests/gc_prolly_tests.rs` | 1000-commit chain | VERIFIED | |

`verify.artifacts`: 26/26 across the ten plans.

### Key Link Verification

`verify.key-links`: 17/20 by pattern. The three misses are pattern drift, not broken wiring:

| From | To | Via | Status | Details |
|------|----|-----|--------|---------|
| store.rs | segment/mod.rs | commit seed is a RootUpdate(RootState) | WIRED | Code is `let state = RootState {..}; vec![WalEntry::RootUpdate(state.clone())]` (`store.rs:1376-1377`), so the one-line pattern misses (31-01, 31-10) |
| filesystem.rs | store.rs | gc_start_with uses the store roots | WIRED | Now `self.meta.gc_roots_at()` (`filesystem.rs:2460`) after the WR-06 fix; pattern `meta.gc_roots()` is stale (31-08) |

### Data-Flow Trace (Level 4)

| Artifact | Data | Source | Real Data | Status |
|----------|------|--------|-----------|--------|
| mount registry | `state.registry` | `scan_store` of segment files -> `attach_refs` (`mount.rs:134-155`) | yes | FLOWING |
| commit node ID | `r.node_id` | FORMAT `node` line -> `node_of` -> `attach_refs` (`mount.rs:153-155`, `seed.rs:107-116`) | yes | FLOWING |
| GC roots | `GcRoots` | live registry + head (`store.rs:1595-1606`) or `StoreState` (`segment/mod.rs:114`) | yes | FLOWING |

### Behavioral Spot-Checks (host cargo, one binary or named test each)

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| CMT-01/02 | `cargo test -p metadata --test commit_tests` | 11 passed | PASS |
| REG-02 records, sync, no-wal, faults | `cargo test -p metadata --test segment_registry_tests` | 28 passed | PASS |
| log_durable per strategy | `cargo test -p metadata --lib wal` | 34 passed | PASS |
| crash + wal | `cargo test -p metadata --test commit_crash_tests --test wal_tests` | 10 + 10 passed | PASS |
| REG-01 codec | `cargo test -p metadata --lib registry` | 18 passed | PASS |
| CMT-03 chain | `cargo test -p metadata --test gc_prolly_tests commit_chain_gc_keeps_only_ref_commits` | ok | PASS |
| GC-01 fixture, seed, header | `cargo test -p slicefs-cli --test registry_gc_tests --test commit_object_tests --test store_header_tests` | 12 + 7 + 12 passed | PASS |
| header pairing rule (node line + `incompat refs v2.5`) | `cargo test -p slicefs-cli --lib header` | 33 passed | PASS |
| background GC and compactor deleted | `grep -rni "GarbageCollector\|compactor" crates` | one doc comment in a test only | PASS |
| scrub pruned parent | `cargo test -p slicefs-cli --test scrub_report_tests` | 8 passed | PASS |
| rehash with a tag | `cargo test -p slicefs-cli --test rehash_tests a_store_with_a_tag_rehashes_every_ref_to_sha256` | ok | PASS |

The full Docker suite passed after the review fixes (2051 passed, 0 failed); not re-run here.

### Probe Execution

No probe scripts are declared by this phase. SKIPPED.

### Requirements Coverage

| Requirement | Source Plan | Description | Status | Evidence |
|-------------|-------------|-------------|--------|----------|
| CMT-01 | 31-01 | Immutable content-addressed commit object per commit | SATISFIED | `commit.rs`, `store.rs:1339-1355`; `root commit` source deferred to Phase 35 |
| CMT-02 | 31-01 | Unchanged tree writes no commit, returns current hash | SATISFIED | `store.rs:1341`; `an_unchanged_tree_writes_no_commit`. Note: the RootUpdate is still logged to close the log generation (31-01 truth, OQ1) |
| CMT-03 | 31-08, 31-09, 31-10 | Weak parents; GC and readers treat a missing parent as pruned | SATISFIED | `registry.rs:413-428`, `mount.rs:234`; `root log` deferred to Phase 33 |
| REG-01 | 31-02 | Registry outside the tree; UUIDv7, kind, target, time, parent, props | SATISFIED | `registry.rs:67`, `:132`, `:153` |
| REG-02 | 31-02, 31-03, 31-04 | Checkpoint in each RootUpdate; RefPut/RefDel synced under every `--wal` | SATISFIED | `segment/mod.rs:166-215`, `wal/mod.rs:123`, `:464`; kill -9 rounds manual |
| REG-03 | 31-05 | Format 9, node ID, default branch, older formats refused | SATISFIED | `header.rs:28`, `:97`, `:490-502`; `seed.rs:105-151` |
| REG-05 | 31-06, 31-07, 31-10 | Snapshots removed | SATISFIED | zero identifier hits in `crates`; CLI rejects the commands |
| GC-01 | 31-03, 31-08, 31-09 | Every GC path takes roots from one registry function; refuses on a partial registry | SATISFIED | see criterion 4 |

No orphaned requirements: REG-04 and REG-06 are mapped to Phases 33 and 32.

**Wording fix (not a gap):** GC-01 and ROADMAP criterion 4 still list a "background" GC path. The background GC was deleted in this phase on purpose (research OQ8, plan 31-03). Remove "background" from both texts.

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| (all files changed since 007a024) | - | TBD / FIXME / XXX / TODO / todo!() | none found | - |
| `crates/slicefs-cli/src/rehash.rs` | 215-242 | `collect_old` walks the registry beside `gc_roots` (review IN-07) | Info | Not a safety bug today; the rehash GC itself uses `gc_roots` (`rehash.rs:346`) |
| `crates/metadata/src/gc/mod.rs` | 37-43 | `push_commit` dedups with `Vec::contains` (O(refs^2)) | Info | Cost at many refs is Phase 32's measurement (criterion 3) |
| 31-08 / 31-04 plan grep gates | - | text gates that count 1 or wrap | Info | Known; behavior checked by `check_head` and the tests above |

### Human Verification Required

### 1. kill -9 crash rounds

**Test:** `scripts/docker-linux-test/run.sh crash kill`
**Expected:** Every round mounts again; head and registry read back together from one RootUpdate; no lost writes; scrub is clean.
**Why human:** Manual-only by 31-VALIDATION.md (long run). The fault-point unit test covers each CommitFault point. These rounds now hold only the default branch, so they do not exercise a second ref (IN-06, deferred to Phase 36).

### Gaps Summary

No gaps. All five roadmap criteria and all eight requirements in scope hold in the code, and the named tests behind each pass on the host. The items that the requirement texts name but this phase does not build (`root commit`, `root log`, the GC race of a new ref) are deferred to Phases 35, 33 and 32 by the roadmap. The only open item is the manual kill -9 run.

The fingerprint covers the clippy fixes in `crates/slicefs-cli/src/mount.rs` and `crates/slicefs-cli/tests/common/mod.rs` (commit 5fac12f).

---

_Verified: 2026-11-30T11:45:16Z_
_Verifier: Claude (gsd-verifier)_

### Human Verification Result (2026-11-30)

`scripts/docker-linux-test/run.sh crash kill`: `RESULT crash-kill: PASS rounds=50 time=2093s`, store format 9, feature flag `incompat refs`. The rounds hold only the default branch (IN-06, Phase 36).

### Re-attestation (2026-12-02, milestone audit)

Later phases and the v2.4 audit text fixes changed files that this report covers. The v2.4 milestone audit (`.planning/v2.4-MILESTONE-AUDIT.md`) and its cross-phase integration check examined the code at `4ca4b27` and later: 32 of 32 requirements met, 12 of 12 flows pass. The digest below is refreshed for that code.
