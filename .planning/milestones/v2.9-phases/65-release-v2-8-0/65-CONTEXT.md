# Phase 65: Release v2.8.0 - Context

**Gathered:** 2026-12-22
**Status:** Ready for planning
**Mode:** autonomous smart discuss; owner decisions recorded 2026-12-22 ("yes" to release v2.8 from main through release.yml; fixes first, then release)

<domain>
## Phase Boundary

Publish the v2.8 work plus Phases 63 and 64 as release `v2.8.0`, through the documented pipeline (docs/design/release-pipeline.md), then bring the Homebrew formula and the README to v2.8.0 on `main`, then tell the slicecache session.

Not in scope: Phase 66 (#573), new features, enabling tag ruleset 29175082.
</domain>

<decisions>
## Implementation Decisions

### Process (locked by the owner rules and the release pipeline doc)
- **D-01:** Order, as for v2.7.0 (prep PR #684, develop→main #696, formula #701/#702):
  1. Prep PR into `develop` (branch name NOT `ci/...`): workspace version 2.8.0 in the 12 crates, the 3 benchmark crates and `Cargo.lock`; `docs/releases/whats-new.md` rewritten for v2.8.0; any version-bearing docs that `check-version.sh` checks. Merge gate: `gh pr checks N` exits 0 AND the head contains origin/develop.
  2. Local gates before the develop→main PR (as in v2.7.0): clippy, loom, miri, tsan, deadlock, kani, coverage (floor 95.00), inventories (time, unsafe, facts), `cargo audit` / audit-check, `scripts/release/selftest.sh`, `check-version.sh free/tag/members`. A failed gate is fixed at its cause (no raised timeouts, no retries); a flake seen once gets a fix or an issue the same day.
  3. `crash.yml` must have passed on `develop` with its commit inside the release commit. A run was dispatched on develop at b465d4f9 on 2026-12-22 (run 51100790517); if the prep PR merge is after it, that run still counts (its commit is an ancestor). Re-dispatch only if it fails for a cause that is then fixed.
  4. PR "Release v2.8.0: merge develop into main" (develop → main), checks green, merge.
  5. Run `release.yml` on `main` in mode `release` (real run). Tag ruleset 29175082 stays DISABLED (do not enable). Watch to the end with bounded waits.
  6. Formula: `scripts/release/formula.sh` from the published `SHA256SUMS`; PR `release/formula-v2.8.0` → develop, then a develop→main PR (as #701/#702). README release lines name v2.8.0.
  7. Message to the slicecache session (REL-04) — done by the orchestrator, not by an executor.
- **D-02:** Owner OK covers this release only (v2.8.x). No other tag.

### Release notes (whats-new.md) content
- **D-03:** Cover the changes since v2.7.0 for users: store index for branch open (#709, sindex/), journal group commit (#716/#718), bad-copy repair (#719), several mounts per store process (Phases 59-61: one store process, `Op::Mount`, MOUNT column in the root list, per-mount unmount, the first commit of a mount), user kit items of v2.8 (read .planning/milestones/v2.8-* and the v2.8 phase summaries), Phase 63 (`slicefs gc` exit code 3), Phase 64 (`mount.unmount_limit`, bounded stop at the first signal, #608 fixed), the macOS FUSE-T watcher fix (a failed unmount of a busy volume no longer ends its FUSE-T server), and the API changes for programs that embed SliceFS (list them: from the v2.8 phases and the 64 summary: `MountConfig.unmount_limit`, `ConfigBuilder::mount_unmount_limit`, `signals::late_text`, `signals::install` closure; `gc::IndexStepFailed`). Store format stays 11; say so. No heading of level 1 or 2 (make-notes.sh rule). Under 120,000 bytes of notes total.
- **D-04:** whats-new.md goes through af:plain and the docs-check. Public text: no home paths, no e-mails, no license talk, never name the owner's work projects ("a program that embeds SliceFS"); slicecache may be named.

### Claude's Discretion
- Split into plans (for example: 65-01 prep PR + gates; 65-02 develop→main + release run; 65-03 formula + README), wave layout, exact wording.
</decisions>

<code_context>
## Existing Code Insights

- docs/design/release-pipeline.md: modes, jobs, notes, "Before a real release", "After a failed real run".
- scripts/release/: check-version.sh, selftest.sh, crash-gate.sh, dry-run.sh, formula.sh, make-notes.sh, audit-check.sh, safety-report.sh.
- Prior release PRs: #684 (prep v2.7.0), #696 (develop→main), #701/#702 (formula).
- Memory: tags only through release.yml on main with an owner OK; ruleset 29175082 stays disabled; merge only when `gh pr checks N` exits 0 and the head contains develop.
</code_context>

<specifics>
## Specific Ideas

- slicecache message (REL-04): v2.8.0 has #716 (journal group commit), #719 (bad-copy repair) and the v2.8 API changes; include the Phase 64 API changes too.
</specifics>

<deferred>
## Deferred Ideas

- Enabling tag ruleset 29175082 again: owner call, not part of this phase.
</deferred>
