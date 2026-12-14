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
| Phase | no product code change | git | `check-phase37.sh product` (C0 and the product-code hash in `runs/c0.txt`) |
| Phase | commit trailer on every commit since C0 | git | `check-phase37.sh trailer` |

Per task (plans 37-01 to 37-10):

| Task | Req | Automated Command | Status |
|------|-----|-------------------|--------|
| 37-01 T1 | BASE-01, BASE-03 | `python3 scripts/baseline/tolerance.py --self-test`; `check-phase37.sh --quick` | ⬜ |
| 37-01 T2 | BASE-03 | `check-phase37.sh --self-test`; `check-phase37.sh product trailer` | ⬜ |
| 37-02 T1 | BASE-02 | `scripts/storage-inventory.sh` output diffs clean against `inventory.generated.tsv` | ⬜ |
| 37-02 T2 | BASE-02 | the same diff on the host and in the Docker image; no `check ... missing` record | ⬜ |
| 37-03 T1 | BASE-01 | `tolerance.py spread runs/tracer/chunk-macos.csv` shows chunk metrics | ⬜ |
| 37-03 T2 | BASE-01 | `run-all.sh --dry-run` lists 11 cells; `runs/tracer/index1m-linux.csv` cold row has `syncs_count` above 0 | ⬜ |
| 37-04 T1 | BASE-02 | `grep -n '^| \`hold_syncs\`' INVENTORY.md` | ⬜ |
| 37-04 T2 | BASE-02 | `check-phase37.sh inventory` | ⬜ |
| 37-05 T1 | BASE-01 | `runs/boost-pilot/tracer/metrics.txt` has `tar_to_s` and `failures_count=0` | ⬜ |
| 37-05 T2 | BASE-01 | `runs/boost-workload.txt` has `skip_tree`, pilot time and tar sha256; daemon HWM and pack syncs recorded | ⬜ |
| 37-06 T1 | BASE-01 | every pilot CSV has a successful warm-up, warm and cold row | ⬜ |
| 37-06 T2 | BASE-01 | `runs/queue.txt` total_hours; 11 lines in `runs/timeouts.txt`; 4 checks in `runs/pilot/checks.txt` | ⬜ |
| 37-06 T3 | BASE-01 | manual: owner quiet window or loaded host | ⬜ |
| 37-07 T1 | BASE-03 | `check-phase37.sh prereg` | ⬜ |
| 37-07 T2 | BASE-03 | `check-phase37.sh prereg`; terms Candidate 0, G6, N4, tie margin, skip_tree present | ⬜ |
| 37-08 T1 | BASE-01 | `tolerance.py census --cells chunk-macos` gives warm=10 cold=5 | ⬜ |
| 37-08 T2 | BASE-01 | `tolerance.py census` prints `census ok`; `check-phase37.sh order product` | ⬜ |
| 37-09 T1 | BASE-03 | `check-phase37.sh --self-test`; `check-phase37.sh prereg` | ⬜ |
| 37-09 T2 | BASE-03 | manual: owner approves the freeze or names changes | ⬜ |
| 37-09 T3 | BASE-03 | `check-phase37.sh freeze order prereg` | ⬜ |
| 37-10 T1 | BASE-01 | the A/A block of BASELINE.md diffs clean against `tolerance.py spread --markdown` | ⬜ |
| 37-10 T2 | BASE-01, BASE-02, BASE-03 | `check-phase37.sh` (all checks) | ⬜ |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] `scripts/baseline/check-phase37.sh` — all checks above
- [ ] `scripts/baseline/tolerance.py` with `--self-test`
- [ ] `scripts/storage-inventory.sh`
- [ ] Docker Boost run (`scripts/docker-linux-test/boost.sh` and the launcher `boost-docker.sh`; no `run.sh` change, so the CRASH_CODE paths stay the same)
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
