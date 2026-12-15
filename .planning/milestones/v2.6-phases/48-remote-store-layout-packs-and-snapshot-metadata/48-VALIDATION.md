---
phase: "48"
slug: "remote-store-layout-packs-and-snapshot-metadata"
# status lifecycle: draft (seeded by plan-phase) → validated (set by validate-phase §6)
# audit-milestone §5.5 distinguishes NOT-VALIDATED (draft) from PARTIAL (validated + nyquist_compliant: false) (#2117)
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-12-11"
---

# Phase 48 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | Rust `cargo test` (unit tests in `src`, integration tests in `crates/*/tests`); `--features conformance` for the engine simulator and model; the in-repo S3 stub (`crates/storage-s3/tests/common/stub.rs`) on paused tokio time; `python3 -I scripts/docs-check.py` for docs |
| **Config file** | none (Cargo workspace; `.github/workflows/ci.yml` runs the PR checks) |
| **Quick run command** | `PATH="$HOME/.cargo/bin:$PATH" cargo test -p storage-engine -p storage -p storage-s3 </dev/null` |
| **Full suite command** | `PATH="$HOME/.cargo/bin:$PATH" cargo test --workspace </dev/null` (in the background under `timeout 1800`), plus `cargo test -p storage-engine --features conformance` and `cargo test -p slicefs-cli --features s3 --test s3_front_tests` |
| **Estimated runtime** | quick: about 3 to 6 minutes on a warm build; full: about 15 to 25 minutes (run `cargo clean` first if test binaries start slowly) |

---

## Sampling Rate

- **After every task commit:** run the task's `<automated>` commands (each plan names a single test target or crate).
- **After every plan wave:** run the full suite command on `develop` after the wave's PRs merged.
- **Before `/gsd-verify-work`:** full suite green on `develop`; the `storage-s3.yml` run of plan 48-14 green.
- **Max feedback latency:** one test target, a few minutes; no task waits for the full suite except the last task of a code plan.

---

## Per-Task Verification Map

| Task ID | Plan | Wave | Requirement | Threat Ref | Secure Behavior | Test Type | Automated Command | File Exists | Status |
|---------|------|------|-------------|------------|-----------------|-----------|-------------------|-------------|--------|
| 48-01-01 | 01 | 1 | OBJ-02 | T-48-02 (plan register) | see the plan's mitigation column | integration | `cargo test -p slicefs-cli --test count_free_tests` and `cargo test -p slicefs-cli --features lock-stats --test lock_stats_report` | ✅ (made in the task) | ⬜ pending |
| 48-01-02 | 01 | 1 | OBJ-02 | T-48-02 (plan register) | see the plan's mitigation column | integration | `cargo test -p slicefs-cli --test coverage_boost_tests --test dir_link_tests --test e2e_filesystem_tests --test integration_tests --test lock_free_io --test posix_compliance_tests --test race_closed_size_tests --test write_path_tests` | ✅ (made in the task) | ⬜ pending |
| 48-01-03 | 01 | 1 | OBJ-02 | T-48-02 (plan register) | see the plan's mitigation column | integration | `cargo test --workspace` | ✅ (made in the task) | ⬜ pending |
| 48-02-01 | 02 | 1 | OBJ-01 | T-48-03 (plan register) | see the plan's mitigation column | docs | `python3 -I scripts/docs-check.py pages docs/design/store-format.md` | ✅ (made in the task) | ⬜ pending |
| 48-02-02 | 02 | 1 | OBJ-01 | T-48-03 (plan register) | see the plan's mitigation column | docs | `python3 -I scripts/docs-check.py summary .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-02-SUMMARY.md origin/develop HEAD` | ✅ (made in the task) | ⬜ pending |
| 48-03-01 | 03 | 1 | OBJ-08 | T-48-04 (plan register) | see the plan's mitigation column | gh | `gh issue view 281 --comments --json comments --jq '.comments[-1].body' \| grep -cE '^#+ .*(Retention\|Pack key\|metadata object\|Tiers)'` | ✅ (made in the task) | ⬜ pending |
| 48-03-02 | 03 | 1 | OBJ-08 | T-48-04 (plan register) | see the plan's mitigation column | manual | `none (owner checkpoint)` | ✅ (made in the task) | ⬜ pending |
| 48-03-03 | 03 | 1 | OBJ-08 | T-48-04 (plan register) | see the plan's mitigation column | unit | `grep -cE '^decision (retention\|pack-key\|large-chunk\|snapshot-object\|tiers\|large_object_min\|d17) = ' .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-03-SUMMARY.md` | ✅ (made in the task) | ⬜ pending |
| 48-04-01 | 04 | 1 | OBJ-02 | T-48-05 / T-48-06 (plan register) | see the plan's mitigation column | integration | `cargo test -p storage-engine --test snapshot a_small_snapshot_reads_back_by_id` | ✅ (made in the task) | ⬜ pending |
| 48-04-02 | 04 | 1 | OBJ-02 | T-48-05 / T-48-06 (plan register) | see the plan's mitigation column | integration | `cargo test -p storage-engine --test snapshot` | ✅ (made in the task) | ⬜ pending |
| 48-05-01 | 05 | 2 | OBJ-08 | T-48-07 (plan register) | see the plan's mitigation column | docs | `python3 -I scripts/docs-check.py pages docs/design/store-format.md` | ✅ (made in the task) | ⬜ pending |
| 48-05-02 | 05 | 2 | OBJ-08 | T-48-07 (plan register) | see the plan's mitigation column | docs | `python3 -I scripts/docs-check.py pages docs/design/storage-many-writers.md docs/design/store-format.md` | ✅ (made in the task) | ⬜ pending |
| 48-06-01 | 06 | 3 | OBJ-01 | T-48-08 (plan register) | see the plan's mitigation column | unit | `cargo test -p storage -p storage-s3` | ✅ (made in the task) | ⬜ pending |
| 48-06-02 | 06 | 3 | OBJ-01 | T-48-08 (plan register) | see the plan's mitigation column | docs | `python3 -I scripts/docs-check.py pages docs/design/storage-backends.md` | ✅ (made in the task) | ⬜ pending |
| 48-07-01 | 07 | 3 | OBJ-01 | T-48-09 / T-48-10 (plan register) | see the plan's mitigation column | integration | `cargo test -p storage-engine --test seal` | ✅ (made in the task) | ⬜ pending |
| 48-07-02 | 07 | 3 | OBJ-01 | T-48-09 / T-48-10 (plan register) | see the plan's mitigation column | integration | `cargo test -p storage-engine --features conformance` | ✅ (made in the task) | ⬜ pending |
| 48-08-01 | 08 | 4 | OBJ-01 | T-48-11 / T-48-12 / T-48-13 (plan register) | see the plan's mitigation column | integration | `cargo test -p storage-engine --test pack_keys` | ✅ (made in the task) | ⬜ pending |
| 48-08-02 | 08 | 4 | OBJ-01 | T-48-11 / T-48-12 / T-48-13 (plan register) | see the plan's mitigation column | unit | `cargo test -p storage -p storage-s3` | ✅ (made in the task) | ⬜ pending |
| 48-08-03 | 08 | 4 | OBJ-01 | T-48-11 / T-48-12 / T-48-13 (plan register) | see the plan's mitigation column | integration | `cargo test -p storage-engine --test pack_keys` | ✅ (made in the task) | ⬜ pending |
| 48-09-01 | 09 | 5 | OBJ-01 | T-48-14 (plan register) | see the plan's mitigation column | integration | `cargo test -p storage-engine --test tiers` | ✅ (made in the task) | ⬜ pending |
| 48-09-02 | 09 | 5 | OBJ-01 | T-48-14 (plan register) | see the plan's mitigation column | unit | `cargo test -p chunk-store --lib engine::` | ✅ (made in the task) | ⬜ pending |
| 48-10-01 | 10 | 5 | OBJ-01,OBJ-02 | T-48-15 / T-48-16 (plan register) | see the plan's mitigation column | integration | `cargo test -p storage-engine --test snapshot_store` | ✅ (made in the task) | ⬜ pending |
| 48-10-02 | 10 | 5 | OBJ-01,OBJ-02 | T-48-15 / T-48-16 (plan register) | see the plan's mitigation column | unit | `cargo test -p storage-s3` | ✅ (made in the task) | ⬜ pending |
| 48-10-03 | 10 | 5 | OBJ-01,OBJ-02 | T-48-15 / T-48-16 (plan register) | see the plan's mitigation column | unit | `cargo test -p storage -p storage-s3 -p storage-engine` | ✅ (made in the task) | ⬜ pending |
| 48-11-01 | 11 | 6 | OBJ-02 | T-48-17 / T-48-18 (plan register) | see the plan's mitigation column | integration | `cargo test -p storage-engine --test snapshot_publish` | ✅ (made in the task) | ⬜ pending |
| 48-11-02 | 11 | 6 | OBJ-02 | T-48-17 / T-48-18 (plan register) | see the plan's mitigation column | integration | `cargo test -p metadata --test snapshot_tags_tests` | ✅ (made in the task) | ⬜ pending |
| 48-11-03 | 11 | 6 | OBJ-02 | T-48-17 / T-48-18 (plan register) | see the plan's mitigation column | integration | `cargo test -p storage-engine --test snapshot_publish` | ✅ (made in the task) | ⬜ pending |
| 48-12-01 | 12 | 7 | OBJ-08,OBJ-02 | T-48-19 / T-48-20 (plan register) | see the plan's mitigation column | integration | `cargo test -p storage-engine --test collect_snapshots` | ✅ (made in the task) | ⬜ pending |
| 48-12-02 | 12 | 7 | OBJ-08,OBJ-02 | T-48-19 / T-48-20 (plan register) | see the plan's mitigation column | integration | `cargo test -p storage-engine --test collect_snapshots` | ✅ (made in the task) | ⬜ pending |
| 48-12-03 | 12 | 7 | OBJ-08,OBJ-02 | T-48-19 / T-48-20 (plan register) | see the plan's mitigation column | integration | `cargo test -p storage-engine --features conformance` | ✅ (made in the task) | ⬜ pending |
| 48-13-01 | 13 | 7 | OBJ-03 | T-48-21 / T-48-22 (plan register) | see the plan's mitigation column | integration | `cargo test -p storage-engine --test dedup` | ✅ (made in the task) | ⬜ pending |
| 48-13-02 | 13 | 7 | OBJ-03 | T-48-21 / T-48-22 (plan register) | see the plan's mitigation column | integration | `cargo test -p storage-engine --test dedup` | ✅ (made in the task) | ⬜ pending |
| 48-14-01 | 14 | 7 | OBJ-01 | T-48-23 / T-48-24 (plan register) | see the plan's mitigation column | integration | `cargo test -p storage-s3 --test layout` | ✅ (made in the task) | ⬜ pending |
| 48-14-02 | 14 | 7 | OBJ-01 | T-48-23 / T-48-24 (plan register) | see the plan's mitigation column | integration | `cargo test -p storage-s3 --test layout` | ✅ (made in the task) | ⬜ pending |
| 48-14-03 | 14 | 7 | OBJ-01 | T-48-23 / T-48-24 (plan register) | see the plan's mitigation column | docs | `python3 -I scripts/docs-check.py pages docs/design/storage-backends.md` | ✅ (made in the task) | ⬜ pending |
| 48-15-01 | 15 | 8 | OBJ-01,OBJ-02 | T-48-25 / T-48-26 (plan register) | see the plan's mitigation column | integration | `cargo test -p slicefs-cli --test store_header_tests --test engine_layout_tests --test commit_object_tests` | ✅ (made in the task) | ⬜ pending |
| 48-15-02 | 15 | 8 | OBJ-01,OBJ-02 | T-48-25 / T-48-26 (plan register) | see the plan's mitigation column | integration | `cargo test -p slicefs-cli --test rehash_tests --test hash_change_tests` | ✅ (made in the task) | ⬜ pending |
| 48-15-03 | 15 | 8 | OBJ-01,OBJ-02 | T-48-25 / T-48-26 (plan register) | see the plan's mitigation column | integration | `cargo test --workspace` | ✅ (made in the task) | ⬜ pending |
| 48-16-01 | 16 | 9 | OBJ-01,OBJ-02,OBJ-08 | T-48-27 (plan register) | see the plan's mitigation column | docs | `python3 -I scripts/docs-check.py pages docs/design/store-format.md` | ✅ (made in the task) | ⬜ pending |
| 48-16-02 | 16 | 9 | OBJ-01,OBJ-02,OBJ-08 | T-48-27 (plan register) | see the plan's mitigation column | docs | `python3 -I scripts/docs-check.py pages docs/design/store-format.md docs/design/chunk-store.md docs/design/storage-many-writers.md` | ✅ (made in the task) | ⬜ pending |
| 48-16-03 | 16 | 9 | OBJ-01,OBJ-02,OBJ-08 | T-48-27 (plan register) | see the plan's mitigation column | docs | `python3 -I scripts/docs-check.py pages docs/design/refs.md docs/design/metadata-maps.md docs/design/limits.md docs/user/limits.md docs/user/upgrade.md docs/user/README.md` | ✅ (made in the task) | ⬜ pending |
| 48-17-01 | 17 | 2 | OBJ-02 | T-48-28 (plan register) | see the plan's mitigation column | integration | `cargo test -p metadata --test no_refcount_tests` and `cargo test -p metadata --lib` | ✅ (made in the task) | ⬜ pending |
| 48-17-02 | 17 | 2 | OBJ-02 | T-48-28 (plan register) | see the plan's mitigation column | unit | `cargo test -p metadata` | ✅ (made in the task) | ⬜ pending |
| 48-17-03 | 17 | 2 | OBJ-02 | T-48-28 (plan register) | see the plan's mitigation column | integration | `cargo test --workspace` | ✅ (made in the task) | ⬜ pending |
| 48-18-01 | 18 | 3 | OBJ-02 | T-48-01 (plan register) | see the plan's mitigation column | integration | `cargo test -p metadata --test no_refcount_tests` | ✅ (made in the task) | ⬜ pending |
| 48-18-02 | 18 | 3 | OBJ-02 | T-48-01 (plan register) | see the plan's mitigation column | unit | `cargo test -p metadata -p chunk-store` and `cargo test -p slicefs-cli --test rehash_tests` | ✅ (made in the task) | ⬜ pending |
| 48-18-03 | 18 | 3 | OBJ-02 | T-48-01 (plan register) | see the plan's mitigation column | integration | `cargo test --workspace` | ✅ (made in the task) | ⬜ pending |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

Each task in the plans has more `<automated>` commands and a `<fails_when>` line for each; the table shows the first one.

---

## Wave 0 Requirements

Existing infrastructure covers all phase requirements. Every new test file is made by the task that needs it (TDD in the task: `tdd="true"` with a `<behavior>` list). No framework install.

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| The owner answers the four D-16 questions (retention, pack key, snapshot commits, tiers) | OBJ-08 | owner decision (one-way doors), `checkpoint:decision` with `gate="blocking-human"` | plan 48-03 Task 2; the answer is recorded as decision lines in `48-03-SUMMARY.md` and machine-checked by the preconditions of plans 48-07 to 48-12 |
| Pack layout on real S3 servers (versitygw, rustfs) | OBJ-01 | `storage-s3.yml` is not a PR check (D-19) | plan 48-14 Task 2: `gh workflow run storage-s3.yml --ref feature/48-14-layout-tests`, wait with `timeout 1800 gh run watch <id> --exit-status`, link the run in the PR |
| Pool bench before and after the refcount removal | OBJ-02 (D-05) | timing on the OrbStack Docker host | plan 48-18 Task 3: `scripts/docker-linux-test/run.sh pool-bench` on the `develop` commit before the merge of plan 48-01 and on the 48-18 head, back to back; compare with the baseline in `.planning/milestones/v2.2-phases/21-worker-pool/runs/pool-bench-NOTES.md` |
| Plain-English review of each changed doc page | OBJ-08, D-12 | the `af:plain` skill is a writing step | the `## af:plain` table of each docs SUMMARY; `docs-check summary` checks that every changed page has a row |

---

## Validation Sign-Off

- [x] All tasks have `<automated>` verify or Wave 0 dependencies (except the owner checkpoint of plan 48-03)
- [x] Sampling continuity: no 3 consecutive tasks without automated verify
- [x] Wave 0 covers all MISSING references (none missing)
- [x] No watch-mode flags (`gh run watch` is bounded by `timeout 1800`)
- [ ] Feedback latency < 48s (not met: a Rust test target takes minutes; accepted for this phase)
- [ ] `nyquist_compliant: true` set in frontmatter (set by validate-phase)

**Approval:** pending
