---
phase: "73"
slug: "close-170-and-docs"
status: complete
nyquist_compliant: true
wave_0_complete: true
created: "2027-01-01"
---

# Phase 73 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution. Source: 73-RESEARCH.md "Validation Architecture".

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | cargo test (toolchain 1.101.0), shell/grep checks for logs and docs, `scripts/docs-check.py` |
| **Config file** | `scripts/safety/coverage-floor.txt` (95.00) |
| **Quick run command** | `timeout 590 cargo +1.101.0 test -p slicefs-cli --test store_busy_tests` and `--test patient_waits` |
| **Full suite command** | `scripts/docker-linux-test/run.sh all` and `scripts/safety/coverage.sh` |
| **Estimated runtime** | quick ~300 s; full suite ~40 min |

---

## Sampling Rate

- **After every task commit:** the DOC-03 grep checks and the one touched test target
- **After every plan wave:** quick list, `scripts/time-inventory.sh --gate`, docs-check for docs waves
- **Before verify:** full gate list on the final head, Linux `run.sh all`, coverage, both S7 logs
- **Max feedback latency:** 600 s per command

---

## Per-Requirement Verification Map

| Req | Behavior | Test Type | Automated Command | Exists |
|-----|----------|-----------|-------------------|--------|
| DOC-03 | no `STORE_WAIT` in crates, docs, scripts | grep | `! grep -rn STORE_WAIT crates docs scripts` | new check |
| DOC-03 | busy with progress never reaches a reply as EIO | unit/integration/e2e | tests named in 73-RESEARCH.md DOC-03 (d)-(i) | yes |
| DOC-03 | each busy-mark consumer mutation turns a test red | mutation | `RESULT Mn: red` lines in the plan mutation log | new log |
| SC4 | each wait of the write path listed with its end and a test that exists | grep loop | each test name in 73-WAITS.md found by `grep -rn "fn <name>" crates` | new |
| DOC-02 | limits.md passes the docs checks | script | `python3 -I scripts/docs-check.py pages docs/user/*.md README.md` (+ selftest, index, commands) | yes |
| DOC-01 | S7 fast: no EIO, no flusher error, exit 0 | by-hand run + grep | pass greps on `runs/s7-doc01.log` | new log |
| DOC-01 | S7 slow disk: same, with the dd probe | by-hand run + grep | pass greps on `runs/s7-doc01-slow.log`, `runs/probe-dd.log` | new log |
| COND-01 | decision with numbers | record | `73-COND-01.md` table | new |

---

## Wave 0 Requirements

Existing infrastructure covers all phase requirements.

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| S7 on a throttled Docker volume | DOC-01 | by-hand only, not in CI (owner rule) | opt-in throttle of `run.sh harness`; build unthrottled first |
| #170 comment | DOC-01 | posts to GitHub | `gh issue comment 170`, text through af:plain |

---

## Validation Sign-Off

- [x] All tasks have `<automated>` verify or Wave 0 dependencies
- [x] Sampling continuity: no 3 consecutive tasks without automated verify
- [x] No watch-mode flags
- [x] Feedback latency < 600s
- [x] `nyquist_compliant: true` set in frontmatter

**Approval:** evidence for every row of the map (73-01 to 73-06); #170 comment posted in 73-06
