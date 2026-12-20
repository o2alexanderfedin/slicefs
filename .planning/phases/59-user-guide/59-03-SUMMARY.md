---
phase: 59-user-guide
plan: 03
subsystem: docs
tags: [user-guide, troubleshooting, reporting-bugs, guide-03, guide-04]
status: complete

requires:
  - phase: 58
    provides: "`slicefs report`, its help text and the bug report form"
  - phase: 59-01
    provides: "docs/user/commands.md (anchors slicefs-mount, slicefs-unmount, slicefs-report) and the docs step of the macos CI job"
provides:
  - "docs/user/troubleshooting.md: a refused store format, a mount that does not start, a busy unmount, FUSE-T problems, each message quoted from source"
  - "docs/user/troubleshooting.facts: the fact table of troubleshooting.md, checked by `docs-check.py facts` in the CI docs step (checker fix W2)"
  - "docs/user/reporting-bugs.md: slicefs report, the mount messages and the FUSE trace, what not to paste, the bug form fields (#160)"
  - "docs/user/config.md: the corrected SLICEFS_FUSE_TRACE bullet"
affects: [59-04, 60, 61]

actuals:
  tokens: 5600
  tasks: 3
  commits: 3

plan_head_before: 0bc799841a1340840de55c4696829a6d3fcdd042
plan_head_after: 193e310f8bee5b7f9cd86478c177788c5054b350

tech-stack:
  added: []
  patterns: ["a fact table file next to the page (not .md), checked in CI against the cited source lines"]

key-files:
  created:
    - docs/user/troubleshooting.md
    - docs/user/troubleshooting.facts
    - docs/user/reporting-bugs.md
  modified:
    - docs/user/config.md
    - .github/workflows/ci.yml

key-decisions:
  - "W2: the fact table of troubleshooting.md lives in docs/user/troubleshooting.facts (not .md: `pages docs/user/*.md`, the index rule and the af:plain summary rule do not pick it up); CI runs `facts` on it"
  - "The quotes use placeholders such as <store>, <mountpoint>, <branch>, <n> where the code has {...} (PD-09)"
  - "reporting-bugs.md names no log file (the mount writes to its stdout and stderr) and shows no sample report output (PD-10)"
  - "config.md: SLICEFS_FUSE_TRACE is not a key; it turns on the FUSE trace (PD-11)"

requirements-completed: [GUIDE-03, GUIDE-04]

duration: ~35min
completed: 2026-12-19
---

# Phase 59 Plan 03: Troubleshooting and reporting bugs Summary

**`docs/user/troubleshooting.md` covers a refused store format, a mount that does not start, a busy unmount and FUSE-T problems with 30 source-proved message quotes (the fact table is in `docs/user/troubleshooting.facts` and CI checks it), and `docs/user/reporting-bugs.md` tells how to run `slicefs report`, keep the mount messages, turn on `SLICEFS_FUSE_TRACE`, and what not to paste.**

## Performance

- Tasks: 3 (Task 1 tracer, Tasks 2 and 3 auto)
- Commits: 3
- Files: 5 (3 new, 2 changed)

## Accomplishments

- troubleshooting.md: intro (placeholders), `## A refused store format` (older format, FORMAT file, newer format, incompat feature, read-only store with the `--hash` refusal, write log), `## A mount that does not start` (mount point in use, ctl/mounted.lock, live writer and the renew wait with `--force-takeover`, no header, the store lock, Linux with no FUSE helper), `## A busy unmount` (the Linux and macOS failure, not mounted, the 30 s daemon wait), `## FUSE-T problems (macOS)` (not found, too old, FSKit not available, nfs/smb refused), `## If the problem stays` (link to reporting-bugs.md).
- troubleshooting.facts: 30 rows, path:line and a literal token per quote and per flag span; CI: `python3 -I scripts/docs-check.py facts docs/user/troubleshooting.facts docs/user/troubleshooting.md` in the docs step of the macos job.
- reporting-bugs.md: before you report (issue list, troubleshooting), `slicefs report <store>` and `--json`, while the mount runs, the mounts not in the list and `mounts.scope: locked-only`, what the report shows and never shows, no telemetry, 2.7 and older; the mount messages and the redirect; the FUSE trace; what not to paste; the fields of the bug form.
- config.md: the bullet that said SliceFS ignores `SLICEFS_FUSE_TRACE` now says that it is not a key and turns on the FUSE trace, with a link to reporting-bugs.md#the-fuse-trace.

## Report test run (macOS host, temporary store in the scratchpad, no mount)

`slicefs store create ./store` (exit 0), `slicefs report ./store` (exit 0), `slicefs report --json ./store` (exit 0, one JSON object with 11 top-level keys). The text output has the keys `slicefs.*`, `os.*`, `kernel.*`, `fuse.*`, `env.*`, `config.status`, `store.*`, `stats.*`, `mounts: 0` and `mounts.scope: locked-only`. A grep for the scratchpad path, the user name and the host name in both outputs found 0 lines.

## Cases left out

- A Linux mount with no `/dev/fuse`: fuser gives an io error with the path (the message goes to the log, vendor/fuser/src/mnt/mod.rs:66-69 and the test at line 482), so there is no fixed text to quote. The page describes the case with no quote ("the error names `/dev/fuse`").
- The development-build refusal (header.rs:450) and the unknown-format text (header.rs:460) are not in the page: they are not among the cases of GUIDE-03.

## Reading of ROADMAP line 277 (PD-09), replaced by W2

PD-09 read ROADMAP line 277 as: the CI check of criterion 2 covers commands.md, and troubleshooting.md has no CI check. Checker fix W2 replaced that reading: CI now also checks every quote of troubleshooting.md against its cited source line. A change of a quoted message in Phase 60 or 61 fails CI until the page and docs/user/troubleshooting.facts are updated in the same PR.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/troubleshooting.md | new | yes | ok |
| docs/user/reporting-bugs.md | new | yes | ok |
| docs/user/config.md | changed bullet | yes | ok |

Same-facts outputs (draft against final): troubleshooting.md part 1 `same-facts: ok`; whole troubleshooting.md (parts 1 and 2) `same-facts: ok`; the closing section `same-facts: ok`; reporting-bugs.md `same-facts: ok`; config.md bullet (draft against the extracted line) `same-facts: ok`.

## Check outputs

```text
pages docs/user/troubleshooting.md docs/user/reporting-bugs.md docs/user/config.md: pages: ok
facts docs/user/troubleshooting.facts docs/user/troubleshooting.md: 30 fact rows, facts: ok
facts 59-03-SUMMARY.md troubleshooting.md reporting-bugs.md: 30 and 17 fact rows, facts: ok
```

Acceptance greps: `upgrade.md` in troubleshooting.md 6; `store format` 5; `^## ` 5; `FUSE-T` 8; `is not mounted; no process was stopped` 1; `reporting-bugs.md` 1; `slicefs report` in reporting-bugs.md 7; `SLICEFS_FUSE_TRACE` 2; `reporting-bugs.md` in config.md 1; ``for example `SLICEFS_FUSE_TRACE` `` in config.md 0; 59-03-FACTS.md does not exist (it was never made: see Deviations).

## Fact check

The rows F1-F30 are a copy of docs/user/troubleshooting.facts at this commit (that file is the one that CI checks). The rows R1-R17 are for reporting-bugs.md. A token has no `|` (it would split the table row).

| id | page | claim | source | token |
|---|---|---|---|---|
| F1 | docs/user/troubleshooting.md | the refusal of an older store format | crates/slicefs/src/header.rs:443 | store format {n} is not supported: this SliceFS reads format {known}, and no migration tool exists. Copy the files out with the older SliceFS, then into a new store (docs/user/upgrade.md). |
| F2 | docs/user/troubleshooting.md | this release reads format 11 | crates/slicefs/src/header.rs:52 | pub const FORMAT_NUMBER: u32 = 11; |
| F3 | docs/user/troubleshooting.md | the refusal of a store with a FORMAT file | crates/slicefs/src/header.rs:418 | store format {n} in a FORMAT file is not supported: this SliceFS keeps the format in the store engine; no migration tool exists. |
| F4 | docs/user/troubleshooting.md | the refusal of a newer store format | crates/slicefs/src/header.rs:455 | {store} was made by a newer SliceFS (store format {n}). This SliceFS reads store format {known} only. |
| F5 | docs/user/troubleshooting.md | the refusal of an unknown incompat feature | crates/slicefs/src/header.rs:465 | {store} uses the feature {name}, which needs SliceFS {release} or later. This SliceFS cannot open it. |
| F6 | docs/user/troubleshooting.md | the line of a read-only mount of a ro_compat store | crates/slicefs/src/header.rs:471 | Mounting read-only: {store} uses the feature {name}, which needs SliceFS {release} or later to write. |
| F7 | docs/user/troubleshooting.md | the refusal of a write on a ro_compat store | crates/slicefs/src/header.rs:478 | {store} uses the feature {name}, which needs SliceFS {release} or later to write. This SliceFS can only read it. |
| F8 | docs/user/troubleshooting.md | `--hash` refused on a ro_compat mount | crates/slicefs/src/header.rs:484 | so the option --hash is refused. A store has one hash for all its life. |
| F9 | docs/user/troubleshooting.md | a write log that needs a newer release | crates/slicefs/src/header.rs:490 | {store} has {n} request(s) in its write log. They must be replayed, but this SliceFS can only mount the store read-only (feature {name} needs SliceFS {release} or later). Mount it once with SliceFS {release} or later. |
| F10 | docs/user/troubleshooting.md | the mount point is in use | crates/slicefs/src/mount.rs:663 | mountpoint {} is already in use: |
| F11 | docs/user/troubleshooting.md | another mount of the store on this machine holds ctl/mounted.lock | crates/slicefs/src/ctl.rs:295 | is held by another process: another mount of this store runs on this machine |
| F12 | docs/user/troubleshooting.md | a live writer holds the branch; `--branch` mounts another branch | crates/slicefs/src/lease.rs:151 | is held by a live writer; use --branch to mount another branch, or stop that mount |
| F13 | docs/user/troubleshooting.md | the mount waits for a renew; `--force-takeover` if the writer is dead | crates/slicefs/src/lease.rs:157 | waiting up to {} for it to renew (waited {}); if that process is dead, use --force-takeover |
| F14 | docs/user/troubleshooting.md | a takeover loses the data that no commit has | crates/slicefs/src/lease.rs:167 | that writer loses the data that no commit has |
| F15 | docs/user/troubleshooting.md | a mount of a store with no header | crates/slicefs/src/mount.rs:186 | store not found at {}: it has no header (the tag sys/format); make one with: slicefs store create |
| F16 | docs/user/troubleshooting.md | a store with data and no header | crates/slicefs/src/header.rs:410 | has data but no store header (the tag sys/format is missing). This SliceFS does not open a store with no header. |
| F17 | docs/user/troubleshooting.md | another command holds the store lock | crates/slicefs/src/header.rs:1104 | is in use: a command that holds the store lock runs now. Run the command again when it ends. |
| F18 | docs/user/troubleshooting.md | Linux: no FUSE mount helper | vendor/fuser/src/mnt/fuse_pure.rs:169 | no FUSE mount helper found, tried {} (set FUSERMOUNT_PATH to override) |
| F19 | docs/user/troubleshooting.md | the unmount failed (macOS) | crates/slicefs/src/unmount.rs:79 | Failed to unmount {mp}. Try: sudo diskutil unmount force {mp} |
| F20 | docs/user/troubleshooting.md | the unmount failed (Linux) | crates/slicefs/src/unmount.rs:81 | Failed to unmount {mp}. Try: sudo umount -l {mp} |
| F21 | docs/user/troubleshooting.md | the path is not mounted | crates/slicefs/src/unmount.rs:87 | is not mounted; no process was stopped. |
| F22 | docs/user/troubleshooting.md | the daemon did not exit in time | crates/slicefs/src/unmount.rs:454 | is still in use {} s later: the SliceFS daemon has not exited. |
| F23 | docs/user/troubleshooting.md | the daemon wait is 30 s | crates/slicefs/src/unmount.rs:312 | const EXIT_WAIT: Duration = Duration::from_secs(30); |
| F24 | docs/user/troubleshooting.md | `--store`: the unmount waits until the mount does not use the store | crates/slicefs/src/unmount.rs:13 | with `--store`, until the lock of |
| F25 | docs/user/troubleshooting.md | FUSE-T too old; minimum 1.2.0 | crates/slicefs/src/fuset_backend.rs:147 | is too old. Minimum required: 1.2.0 (for the FSKit backend). |
| F26 | docs/user/troubleshooting.md | FSKit not available | crates/slicefs/src/fuset_backend.rs:154 | FSKit backend not available. It requires macOS 26+ and fuse-t.app installed at |
| F27 | docs/user/troubleshooting.md | the System Settings path | crates/slicefs/src/fuset_backend.rs:41 | Login Items & Extensions > File System Extensions |
| F28 | docs/user/troubleshooting.md | FUSE-T not found | crates/slicefs/src/fuset_backend.rs:173 | FUSE-T not found. Install from https://github.com/macos-fuse-t/fuse-t/releases |
| F29 | docs/user/troubleshooting.md | `--backend nfs` and `--backend smb` are refused; `--backend fskit` is the only backend | crates/slicefs/src/fuset_backend.rs:52 | backend was removed; SliceFS uses fskit (the default and only backend) |
| F30 | docs/user/troubleshooting.md | the FUSE-T install command (`brew install --cask`) | docs/user/install.md:24 | brew install --cask macos-fuse-t/cask/fuse-t |
| R1 | docs/user/reporting-bugs.md | the report shows version, commit, OS, kernel, FUSE library and version | crates/slicefs-cli/src/cli.rs:552 | The report shows the SliceFS version and git commit, the OS and the |
| R2 | docs/user/reporting-bugs.md | the report shows no file names, data, paths, ref names, host or user name, variable values | crates/slicefs-cli/src/cli.rs:557 | The report shows no file names, no file data, and no paths. It shows |
| R3 | docs/user/reporting-bugs.md | no telemetry; the command only prints | crates/slicefs-cli/src/cli.rs:561 | SliceFS has no telemetry: this command only prints. It sends no data. |
| R4 | docs/user/reporting-bugs.md | `--read-only` mounts and others are not in the list of mounts | crates/slicefs-cli/src/cli.rs:574 | Some mounts are not in the list of mounts: a mount with `--read-only`, |
| R5 | docs/user/reporting-bugs.md | the line `mounts.scope: locked-only` | crates/slicefs-cli/src/cli.rs:577 | `mounts.scope: locked-only` tells you this. |
| R6 | docs/user/reporting-bugs.md | `--json` prints the same facts as one JSON object | crates/slicefs-cli/src/cli.rs:579 | With `--json`, the command prints the same facts as one JSON object. |
| R7 | docs/user/reporting-bugs.md | `SLICEFS_FUSE_TRACE` turns on the trace; `0` is off | crates/slicefs/src/fuse_callbacks.rs:47 | std::env::var_os("SLICEFS_FUSE_TRACE").is_some_and( |
| R8 | docs/user/reporting-bugs.md | the variable is read one time, at the first request | crates/slicefs/src/fuse_callbacks.rs:41 | It is read once, at the first request. |
| R9 | docs/user/reporting-bugs.md | an ENTRY and an EXIT line per request, to stderr under one global lock | crates/slicefs/src/fuse_callbacks.rs:43 | global lock, so with the lines on, every request of every worker writes |
| R10 | docs/user/reporting-bugs.md | the trace lines are written with eprintln (stderr) | crates/slicefs/src/fuse_callbacks.rs:56 | eprintln!($($arg)*); |
| R11 | docs/user/reporting-bugs.md | the lookup lines show the file name | crates/slicefs/src/fuse_callbacks.rs:400 | lookup: ENTRY parent={}, name={:?} |
| R12 | docs/user/reporting-bugs.md | the mount writes its messages to stdout (no log file) | crates/slicefs/src/mount.rs:1503 | println!("Workers: {n_workers} ({how})"); |
| R13 | docs/user/reporting-bugs.md | the bug form asks for the report output | .github/ISSUE_TEMPLATE/bug_report.yml:14 | label: Output of slicefs report |
| R14 | docs/user/reporting-bugs.md | for 2.7 and older: version, OS, FUSE-T or libfuse version | .github/ISSUE_TEMPLATE/bug_report.yml:18 | (version 2.7 and older), give this data |
| R15 | docs/user/reporting-bugs.md | the form fields steps, expected, actual, logs | .github/ISSUE_TEMPLATE/bug_report.yml:25 | label: Steps to reproduce |
| R16 | docs/user/reporting-bugs.md | the privacy checkbox | .github/ISSUE_TEMPLATE/bug_report.yml:59 | label: Private data |
| R17 | docs/user/reporting-bugs.md | for 2.7 and older, the output of `slicefs --version` | .github/ISSUE_TEMPLATE/bug_report.yml:18 | the output of `slicefs --version` |

## Deviations from Plan

- **[W2, checker fix] Fact table file:** the plan said to keep a working file 59-03-FACTS.md and move its table into the SUMMARY. Checker fix W2 needs a table that CI can read on each push and PR. The table of troubleshooting.md is in `docs/user/troubleshooting.facts` from Task 1 on, and 59-03-FACTS.md was never made. The name does not end in `.md`, so `pages docs/user/*.md`, the index rule of plan 59-04 (every docs/user/*.md is in the guide table) and the af:plain summary rule (every changed docs/*.md) do not pick it up. The SUMMARY has a copy of its rows plus the rows of reporting-bugs.md, so the plan's verify (`facts` on the SUMMARY) still runs.
- **[W2] ci.yml changed by this plan:** the line `python3 -I scripts/docs-check.py facts docs/user/troubleshooting.facts docs/user/troubleshooting.md` was added to the docs step of the macos job (the step comment says what it checks). The plan's files_modified did not list ci.yml.
- **Fact window:** `check_facts` looks for the token within 2 lines of the cited line. With the CI check, a cited line that moves by more than 2 lines fails CI even when the message is the same. This was not changed (an owner decision, see the phase report).
- **Store lock section:** the plan named the store lock "held by another command". The code (header.rs:1102-1105) gives this message only for the shared reader lock of a read-only mount of a store that this release can only read (and the source of `rehash`), so the page says that.
- **Post-review fix (after 59-04):** two page sentences did not match the source. (1) troubleshooting.md said that the error of a missing `/dev/fuse` names the path; vendor/fuser/src/mnt/mod.rs:71-80 returns an OS error unchanged and sends the message with the path to the log only, so the sentence now gives the condition only. (2) reporting-bugs.md said "one line for each FUSE request"; fuse_callbacks.rs:41-42 prints an ENTRY line and an EXIT line per request, so the sentence says that (row R9 changed to match). Both sentences went through af:plain, and same-facts passed (draft against final). Row F18 stays: vendor/fuser has no default features, so Linux builds use `fuse_pure.rs` (build.rs: pure-rust when the `libfuse` feature is off). The fix is one extra commit after the plan; the `plan_head_*` values above are the ones of the plan run.
- **Tokens:** the plan estimated 80000; the realized diff is about 22600 characters (about 5600 tokens).

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: docs/user/troubleshooting.md, docs/user/troubleshooting.facts, docs/user/reporting-bugs.md, docs/user/config.md
- FOUND: 6b5a829f, 65500dbc, 193e310f (ancestors of HEAD)
