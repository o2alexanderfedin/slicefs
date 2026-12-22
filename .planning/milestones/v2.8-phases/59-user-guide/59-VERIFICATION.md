---
phase: 59-user-guide
verified: 2026-12-20T07:07:20Z
status: passed
score: 5/5 must-haves verified
covered_files: [".github/ISSUE_TEMPLATE/bug_report.yml", ".github/workflows/ci.yml", ".planning/phases/59-user-guide/59-01-PLAN.md", ".planning/phases/59-user-guide/59-01-SUMMARY.md", ".planning/phases/59-user-guide/59-02-PLAN.md", ".planning/phases/59-user-guide/59-02-SUMMARY.md", ".planning/phases/59-user-guide/59-03-PLAN.md", ".planning/phases/59-user-guide/59-03-SUMMARY.md", ".planning/phases/59-user-guide/59-04-PLAN.md", ".planning/phases/59-user-guide/59-04-SUMMARY.md", "README.md", "crates/slicefs/src/mount.rs", "docs/user/README.md", "docs/user/commands.md", "docs/user/config.md", "docs/user/quick-start.md", "docs/user/reporting-bugs.facts", "docs/user/reporting-bugs.md", "docs/user/troubleshooting.facts", "docs/user/troubleshooting.md", "scripts/docker-linux-test/run.sh", "scripts/docs-check.py", "scripts/docs-quick-start.py"]
covered_digest: "v4:sha256:369f4641a15f5409eb3c22de6d7648283ee2da340ccbd9f4a3c39c9aa6388242"
behavior_unverified: 0
overrides_applied: 0
---

# Phase 59: User guide - Verification Report

**Phase goal:** A first user finds one place to start, and each page of the guide matches the program.
**Verified:** 2026-12-20T07:07:20Z
**Status:** passed
**Re-verification:** No. This is the first verification.

I did not use the SUMMARY files as evidence. I read the pages and the scripts, ran each check on this machine, and ran the quick-start check on Linux FUSE in Docker. I also changed the pages and the source in a scratch copy, to show that each check fails when the page and the program differ.

## Goal Achievement

### Observable truths (roadmap success criteria)

| # | Truth | Status | Evidence |
|---|---|---|---|
| 1 | `docs/user/quick-start.md` takes a new user from no store to a store, a mount, copied files, the dedup ratio and an unmount. Each command was run, and the output is real (GUIDE-01). | VERIFIED | The page has 9 commands: `store create`, `mount`, `mkdir`, `seq`, `cp`, `cp -R`, `ls`, `unmount`, `stats`. `scripts/docker-linux-test/run.sh quick-start` (Linux FUSE, Docker) printed `quick-start: 9 commands run and compared, ok` and exited 0. A second run with `SLICEFS_WORKERS=4` in the environment also passed (9 commands, exit 0). The runner fails on a page with no console commands (mutation M7). |
| 2 | `docs/user/commands.md` lists every command and option. A CI check compares it with `--help` and fails when they differ (GUIDE-02). | VERIFIED | The page has 27 `## slicefs ...` sections. That is the top level and every subcommand that the help shows. `docs-check.py commands target/debug/slicefs` exits 0 on a fresh build. A changed option in the block exits 1 with a diff (mutation M3). The result does not change with `CLICOLOR_FORCE=1 COLUMNS=40 SLICEFS_WORKERS=3`. The macos job of `ci.yml` runs this step on push and on pull requests to main and develop. |
| 3 | `docs/user/troubleshooting.md` covers a mount that does not start, a busy unmount, FUSE-T version problems and a refused store format (GUIDE-03). | VERIFIED | The page has the four sections, with the message, what it means and what to do. The 38 rows of `troubleshooting.facts` tie each quoted message to the source. A changed quote fails (mutations M1 and M2). A changed source message fails (mutation M9). The CI docs step runs this facts check. |
| 4 | `docs/user/reporting-bugs.md` says how to run `slicefs report`, how to get daemon logs and what not to paste (GUIDE-04). | VERIFIED | The page has `slicefs report <store>`, `--json`, and the advice to run it while the mount runs. It says that the mount writes to its terminal and has no log file. It shows the redirect `> mount.log 2>&1` and the FUSE trace (`SLICEFS_FUSE_TRACE`, which agrees with `fuse_callbacks.rs:47`). It has a "What not to paste" section. The 17 rows of `reporting-bugs.facts` pass on this machine, and the CI docs step runs this check. |
| 5 | The README links to the guide. `docs/user/README.md` lists all pages of the guide, and each listed page exists (GUIDE-05). | VERIFIED | README.md line 7 links `docs/user/README.md`, and the "Report a bug" section links `reporting-bugs.md`. The `## The pages` table lists all 12 other pages in `docs/user/`. `docs-check.py index` exits 0. It exits 1 when a row is removed (M4), when a page is not in the table (M5), and when README.md has no link to the index (M6). CI runs `index`. |

**Score:** 5/5 truths verified (0 present but not proved by a run).

### Plan must-haves (in addition to the roadmap criteria)

| Plan | Truth | Status | Evidence |
|---|---|---|---|
| 59-01 | The output does not change with the caller's environment (PD-02) | VERIFIED | `commands: ok` with `CLICOLOR_FORCE=1 COLUMNS=40 SLICEFS_WORKERS=3 SLICEFS_BRANCH=x` |
| 59-01 | `pages` does not report `root set` in the generated block, but does in prose (PD-04) | VERIFIED | Selftest cases at `docs-check.py:729-736`; `selftest` exits 0 |
| 59-02 | `run.sh all` and `run.sh smoke` run the quick-start check, so the linux CI job runs it (PD-07) | VERIFIED | `run.sh:52` (smoke) and `run.sh:54` (all) end with `docs-quick-start.py`. `ci.yml` linux job runs `run.sh all` |
| 59-02 | The page says that the output is from Linux and names the macOS differences (PD-08) | VERIFIED | Section "Notes on the output" |
| 59-03 | config.md no longer says that SliceFS ignores the trace variable (PD-11) | VERIFIED | `config.md:51`: "`SLICEFS_FUSE_TRACE` is not a key: this variable turns on the FUSE trace of a mount", with a link to reporting-bugs.md. `config.md:52` excludes the variable from the empty-value rule. No sentence says that the variable is ignored |
| 59-03, 59-04 | The pages went through af:plain | VERIFIED | `docs-check.py summary 59-04-SUMMARY.md origin/develop` gives `summary: ok` |
| 59-04 | The bug report form links reporting-bugs.md (PD-14) | VERIFIED | `.github/ISSUE_TEMPLATE/bug_report.yml:11` |

### Required artifacts

`gsd-tools verify.artifacts` passed for all 4 plans (3/3, 3/3, 3/3, 4/4).

| Artifact | Status | Details |
|---|---|---|
| `docs/user/quick-start.md` | VERIFIED | 98 lines, real output, run on Linux FUSE by me |
| `docs/user/commands.md` | VERIFIED | Short intro, then the generated block between the two marker lines (27 command paths) |
| `docs/user/troubleshooting.md` + `.facts` | VERIFIED | 4 sections, 38 fact rows |
| `docs/user/reporting-bugs.md` + `.facts` | VERIFIED | 17 fact rows |
| `docs/user/README.md` | VERIFIED | The pages table has all pages |
| `scripts/docs-check.py` | VERIFIED | Modes `commands`, `index` and `facts`, and a selftest |
| `scripts/docs-quick-start.py` | VERIFIED | Page runner with a self-test |
| `scripts/docker-linux-test/run.sh` | VERIFIED | Mode `quick-start`, and the check in the `all` and `smoke` chains |
| `.github/workflows/ci.yml` | VERIFIED | Step "Docs check (GUIDE-02, GUIDE-05)" in the macos job |
| `crates/slicefs/src/mount.rs` | VERIFIED | Fix WR-01: on Linux, the ready line comes after `Session::new`. The Linux quick-start run uses this code |

### Key link verification

`gsd-tools verify.key-links` passed for all 4 plans (2/2 each).

| From | To | Via | Status |
|---|---|---|---|
| `ci.yml` (macos job) | `docs-check.py` | `selftest`, `pages`, `index`, `facts` x2, `commands target/debug/slicefs`, after `cargo build -q -p slicefs-cli` | WIRED |
| `ci.yml` (linux job) | `docs-quick-start.py` | `run.sh all` -> `--self-test`, then `timeout -k 30 300 ... quick-start.md`. The step has `set -o pipefail` before `run.sh all 2>&1 \| tee`, so a failure fails the step | WIRED |
| `docs-check.py` | `commands.md` | `check_commands` compares the block between the marker lines | WIRED |
| `troubleshooting.md` | `crates/slicefs/src/header.rs` and others | `troubleshooting.facts` tokens, each found exactly one time in the cited file | WIRED |
| `reporting-bugs.md` | `fuse_callbacks.rs`, `cli.rs`, `bug_report.yml` | `reporting-bugs.facts` | WIRED (source side only, see Anti-patterns) |
| `README.md` | `docs/user/README.md` | guide link at line 7 and the Documentation list | WIRED |

CI triggers: `on: push` and `pull_request` to `main` and `develop`, and `workflow_call`. Both the macos and the linux job run on each of them. The docs steps have no `if:` condition.

### Data-flow trace

Not applicable. The phase has docs pages and check scripts. It shows no dynamic data.

### Behavioral checks

All checks ran on macOS against `target/debug/slicefs`, built again with `cargo build -q -p slicefs-cli` after the last commit (b362b959).

| Behavior | Command | Result | Status |
|---|---|---|---|
| docs-check selftest | `python3 -I scripts/docs-check.py selftest` | `SELFTEST ok`, exit 0 | PASS |
| Page links and flags | `docs-check.py pages docs/user/*.md README.md` | `pages: ok`, exit 0 | PASS |
| Guide index | `docs-check.py index` | `index: ok`, exit 0 | PASS |
| Troubleshooting facts | `docs-check.py facts docs/user/troubleshooting.facts docs/user/troubleshooting.md` | 38 rows, `facts: ok`, exit 0 | PASS |
| Reporting-bugs facts | `docs-check.py facts docs/user/reporting-bugs.facts docs/user/reporting-bugs.md` | 17 rows, `facts: ok`, exit 0 | PASS |
| commands.md equals `--help` | `docs-check.py commands target/debug/slicefs` | `commands: ok`, exit 0 | PASS |
| Quick-start runner self-test | `python3 -I scripts/docs-quick-start.py --self-test` | `SELFTEST ok`, exit 0 | PASS |
| Quick start on Linux FUSE | `run.sh quick-start` (Docker, in the background, limit 30 min) | `quick-start: 9 commands run and compared, ok`, exit 0 | PASS |
| Quick start on Linux FUSE, second run, `SLICEFS_WORKERS=4` | `SLICEFS_WORKERS=4 run.sh quick-start` | `quick-start: 9 commands run and compared, ok`, exit 0 | PASS |
| af:plain table of the phase | `docs-check.py summary 59-04-SUMMARY.md origin/develop` | `summary: ok` | PASS |

Mutation runs (a scratch copy of the tree from `git archive HEAD`; one change at a time, then restored):

| # | Change | Expected | Result |
|---|---|---|---|
| M1 | troubleshooting.md: `Try: sudo umount -l` -> `Try: sudo rm -rf` | facts fails | exit 1: "matches no quoted row" |
| M2 | troubleshooting.md: `reads format 11, and no migration tool exists` -> `reads format 9, and a migration tool exists` | facts fails | exit 1 |
| M3 | commands.md block: `--store` -> `--stor3` | commands fails | exit 1, with a diff |
| M4 | docs/user/README.md: remove the reporting-bugs row | index fails | exit 1 |
| M5 | add an empty docs/user/newpage.md | index fails | exit 1 |
| M6 | README.md: the index link points to a missing file | index fails | exit 1 |
| M7 | quick-start.md: each `console` fence -> `sh` | the runner fails before it runs anything | exit 1: "no `console` fence" |
| M8 | reporting-bugs.md: `SLICEFS_FUSE_TRACE=1` -> `SLICEFS_FUSE_TRACEX=1` | (no promise) | exit 0: not found (see Anti-patterns) |
| M9 | header.rs: `and no migration tool exists` -> `and no conversion tool exists` | facts fails | exit 1: "does not hold the token" |

These runs cover the review findings that the executor marked "fixed: requires human verification" (CR-01: M1, M2 and M9; CR-02: M7; WR-01 to WR-04: the Linux run and the runner self-test).

### Probe execution

Step 7c: SKIPPED. The phase declares no `probe-*.sh` scripts.

### Requirements coverage

| Requirement | Source plan | Status | Evidence |
|---|---|---|---|
| GUIDE-01 | 59-02 | SATISFIED | Truth 1 |
| GUIDE-02 | 59-01 | SATISFIED | Truth 2 |
| GUIDE-03 | 59-03 | SATISFIED | Truth 3 |
| GUIDE-04 | 59-03 | SATISFIED | Truth 4 |
| GUIDE-05 | 59-04 | SATISFIED | Truth 5 |

`grep "Phase 59" .planning/REQUIREMENTS.md` gives only GUIDE-01 to GUIDE-05. No requirement is orphaned.

### Anti-patterns found

| File | Line | Pattern | Severity | Impact |
|---|---|---|---|---|
| (all changed files) | - | TBD, FIXME, XXX, TODO, HACK | none found | The only hit is the Python name `PLACEHOLDER` in docs-check.py, which is code, not a marker |
| `docs/user/reporting-bugs.md` + `.facts` | - | The facts check compares only the source side | Info | The page's prose is not compared with the source. Mutation M8 changed the variable name on the page, and the check still passed. `reporting-bugs.facts` has no quoted rows, `sh` fences are skipped, and inline spans are checked only for `--flag`, a path or `a::b`. A change in the source still fails (each token must be in the cited file). No roadmap criterion or plan truth promises a check in the other direction. A possible follow-up: a quoted row for the trace command line. |
| `crates/slicefs-cli/src/cli.rs` | 361, 489, 872 | Hidden options, not in commands.md | Info | `--test-panic-create` (debug builds only, test hook), `gc --full` (accepted, has no effect) and `store create --format-line` (test hook). This is intentional. A user never needs them. |
| `crates/slicefs/src/mount.rs` | 1587-1717 | Product change in a docs phase | Info | The Linux ready line now comes after `fuser::Session::new`. The quick-start run on Linux uses it. The full `run.sh all` chain (cargo test and the other mount scripts) did not run here. There is no PR yet, so CI has not run on this branch. The PR CI runs the full chain before the merge. |

### Human verification required

None. Each criterion has a run or a mutation test as evidence. The four PLAN files have no `<human-check>` blocks and no prohibitions.

### Gaps summary

No gaps. All five roadmap criteria and the plan must-haves are true in the code. The three Info items above do not block the phase.

Notes:

- No CI run exists for this branch yet (no PR, no upstream branch). The CI evidence comes from `ci.yml`: the triggers, the docs step in the macos job, and `run.sh all` in the linux job, which runs the quick-start check.
- I ran `run.sh quick-start` on Linux. I did not run `run.sh all` or `smoke`.

---

_Verified: 2026-12-20T07:07:20Z_
_Verifier: Claude (gsd-verifier)_
