---
phase: "37"
slug: "baseline-and-pre-registration"
# status lifecycle: draft (seeded by plan-phase) → validated (set by validate-phase §6)
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-12-02"
---

# Phase 37 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.
> Source: `37-RESEARCH.md` § Validation Architecture.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | bash checks + `python3 scripts/baseline/tolerance.py --self-test` |
| **Config file** | none — Wave 0 creates `scripts/baseline/check-phase37.sh` |
| **Quick run command** | `scripts/baseline/check-phase37.sh --quick` |
| **Full suite command** | `scripts/baseline/check-phase37.sh` |
| **Estimated runtime** | ~10 seconds (quick), ~60 seconds (full, without the long bench runs) |

---

## Sampling Rate

- **After every task commit:** Run `scripts/baseline/check-phase37.sh --quick`
- **After every plan wave:** Run `scripts/baseline/check-phase37.sh`
- **Before `/gsd-verify-work`:** Full check green; `cargo test --workspace` green; no product diff
- **Max feedback latency:** 60 seconds

---

## Per-Task Verification Map

Filled in by the planner per task. Requirement coverage:

| Req | Behavior | Test Type | Automated Command |
|-----|----------|-----------|-------------------|
| BASE-01 | BASELINE.md has warm and cold tables per job; raw CSV has 10 warm and 5 cold rows per (job, place); A/A table; host state per row | script | `check-phase37.sh baseline` |
| BASE-01 | tolerance rule committed and self-testing | unit | `python3 scripts/baseline/tolerance.py --self-test` |
| BASE-02 | inventory regenerates identically | script | `check-phase37.sh inventory` (re-run `scripts/storage-inventory.sh` and diff) |
| BASE-02 | every `MemIo` switch has a row with test names or "no test" | script | `check-phase37.sh inventory` |
| BASE-03 | PREREG.md has all required sections; weights sum to 100 | script | `check-phase37.sh prereg` |
| BASE-03 | PREREG committed before any `labs/storage-lab` commit | git | `check-phase37.sh order` |
| BASE-03 | after freeze, only appended dated amendments | git | `check-phase37.sh freeze` |
| Phase | no product code change | git | `git diff --stat <base>..HEAD -- crates vendor Cargo.toml Cargo.lock` is empty |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] `scripts/baseline/check-phase37.sh` — all checks above
- [ ] `scripts/baseline/tolerance.py` with `--self-test`
- [ ] `scripts/storage-inventory.sh`
- [ ] Docker Boost run (`scripts/docker-linux-test/boost.sh`, `run.sh boost` mode)
- [ ] Pilot run of each job to measure run times

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| Host is idle during baseline windows | BASE-01 | depends on other work on the host | record load before/after each run; owner confirms the window |
| Inventory rows for helper-function hits resolved by hand | BASE-02 | grep cannot follow helper calls | review the rows marked "via helper" |
| Owner reads PREREG.md before the freeze commit | BASE-03 | owner decision gate | checkpoint before the freeze task |

---

## Validation Sign-Off

- [ ] All tasks have `<automated>` verify or Wave 0 dependencies
- [ ] Sampling continuity: no 3 consecutive tasks without automated verify
- [ ] Wave 0 covers all MISSING references
- [ ] No watch-mode flags
- [ ] Feedback latency < 60s
- [ ] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
