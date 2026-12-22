---
phase: 58-bug-report-command-and-issue-templates
verified: 2026-12-20T04:35:43Z
status: human_needed
score: 27/28 must-haves verified
covered_files:
  - ".github/ISSUE_TEMPLATE/bug_report.yml"
  - ".github/ISSUE_TEMPLATE/feature_request.yml"
  - ".github/workflows/macos-mounts.yml"
  - ".planning/phases/58-bug-report-command-and-issue-templates/58-01-PLAN.md"
  - ".planning/phases/58-bug-report-command-and-issue-templates/58-01-SUMMARY.md"
  - ".planning/phases/58-bug-report-command-and-issue-templates/58-02-PLAN.md"
  - ".planning/phases/58-bug-report-command-and-issue-templates/58-02-SUMMARY.md"
  - ".planning/phases/58-bug-report-command-and-issue-templates/58-03-PLAN.md"
  - ".planning/phases/58-bug-report-command-and-issue-templates/58-03-SUMMARY.md"
  - ".planning/phases/58-bug-report-command-and-issue-templates/58-04-PLAN.md"
  - ".planning/phases/58-bug-report-command-and-issue-templates/58-04-SUMMARY.md"
  - "crates/slicefs-cli/build.rs"
  - "crates/slicefs-cli/src/cli.rs"
  - "crates/slicefs-cli/src/cmd/mod.rs"
  - "crates/slicefs-cli/src/cmd/mount.rs"
  - "crates/slicefs-cli/src/cmd/offline.rs"
  - "crates/slicefs-cli/src/config_file.rs"
  - "crates/slicefs-cli/src/lib.rs"
  - "crates/slicefs-cli/tests/ctl_spool_tests.rs"
  - "crates/slicefs-cli/tests/fuse_mount_tests.rs"
  - "crates/slicefs-cli/tests/report_tests.rs"
  - "crates/slicefs/src/backend/dir.rs"
  - "crates/slicefs/src/ctl.rs"
  - "crates/slicefs/src/lib.rs"
  - "crates/slicefs/src/mount.rs"
  - "crates/slicefs/src/report.rs"
  - "crates/slicefs/src/stats.rs"
  - "scripts/macos-mount-test/report-check.sh"
  - "scripts/release/build.sh"
  - "scripts/storage-inventory.sh"
covered_digest: "v4:sha256:381779357d47f8ad550d45f3758668a938d3fc5a19f00de08a96bfda08f318a0"
behavior_unverified: 0
overrides_applied: 0
human_verification:
  - test: "Run `scripts/docker-linux-test/run.sh all` once at the final commit (a83196dc or later), or accept the CI run of the PR as this gate."
    expected: "Exit 0. The run of 58-04 (exit 0) was at cd905118, before the 19 review-fix commits. These commits changed crates/slicefs/src/mount.rs (25 lines), ctl.rs (60 lines), report.rs and the CLI config load."
    why_human: "The 58-04 gate truth names `run.sh all` and the macOS workspace tests. At the final code these ran: the Linux report tests, the Linux FUSE report test, the coverage run (`run.sh coverage`, the Linux workspace tests in Docker), and the macOS report and unit tests. The full macOS workspace test run and `run.sh all` ran only at cd905118. The verifier did not run `run.sh all` (the task said not to). The owner decides: run it by hand, or let CI be the gate."
  - test: "After the merge to main, open New issue on GitHub and look at both forms."
    expected: "GitHub shows the Bug report and Feature request forms with their fields; the four bug fields and the privacy box are required."
    why_human: "GitHub renders issue forms only from the default branch. The YAML parses and has the form keys, but only GitHub can show that it accepts the forms."
audit_acknowledged:
  milestone: v2.8
  at: 2026-12-22
  status: human_needed
---

# Phase 58: Bug report command and issue templates. Verification report

**Phase goal:** A first user who finds a bug can run one command and paste its output into an issue, with no private data in it.
**Verified:** 2026-12-20T04:35:43Z
**Status:** human_needed (two owner items; no gaps)
**Re-verification:** No. This is the first verification.

## Goal achievement

The goal is met in the code. `slicefs report <store>` exists and prints every fact of RPT-01. The privacy tests use an allowlist of characters on every value, and canaries for names, data, paths, host, user and variable values. They cover the error paths and a running mount, and they pass at HEAD. The two GitHub issue forms exist and ask for the right fields. Two owner items are open: `run.sh all` did not run at the final commit, and the issue forms can be seen on GitHub only after the merge.

### Roadmap success criteria

| # | Success criterion | Status | Evidence |
|---|---|---|---|
| SC1 | `slicefs report <store>` prints the version and git commit, the OS and kernel, the FUSE library and version, the store format and flags, the `stats` numbers, and the mount options of a running mount. With no running mount it still prints the other parts (RPT-01). | VERIFIED | Verifier run of `target/debug/slicefs report` at HEAD: `slicefs.commit: a83196dc5ef5` (= HEAD), `os.*`, `kernel.*`, `fuse.library: fuse-t`, `fuse.version: 1.2.9`, `store.format: 11`, `store.flags.*`, all `stats.*` keys, `mounts: 0`. `report_keys_are_the_table` (crates/slicefs-cli/tests/report_tests.rs:228) checks the key list and compares the stats numbers with `slicefs stats --json` (lines 262-271). Running mount: `report_lists_a_running_mount_without_private_data` (line 565) passes at HEAD. The verifier ran `scripts/macos-mount-test/report-check.sh` with a real FSKit mount at HEAD: `RESULT report-check: PASS`, with `mounts: 1` and 24 `mount.1.*` option lines. Linux: see the note on libfuse below. |
| SC2 | The output has no file names, no file data and no user paths. A test makes a store with distinctive names, data and paths and shows that none of them is in the output (RPT-02). | VERIFIED | report_tests.rs: 8 tests, all pass at HEAD (verifier run, 7.95 s). Canaries (lines 24-34, 105-137): file names, file data, the symlink target, the tag, the branch, a variable value, HOME, TMPDIR, the store path, the temp dir, the host name and its branch, USER and LOGNAME. `assert_lines` and `assert_allowlisted` (lines 148-172) check that every key is `[a-z0-9_.]+` and that every value is a word of `A-Z a-z 0-9 . _ + - =` (no `/`, no space). They also check every JSON key and string. Error paths: a missing path, a regular file, a folder that is not a store, a refused store, `--local-dir` and `--config`, an `s3://` bucket and prefix, a bad config, a symlink loop, and no `--branch`. The tests check stderr too. Running mount: the in-process mount test (line 565), the FSKit check (mount point and seed file name as canaries), and the Linux FUSE test `report_lists_the_live_mount_without_its_path` (fuse_mount_tests.rs). |
| SC3 | `.github/ISSUE_TEMPLATE/` has a bug report template and a feature request template. The bug template asks for the `slicefs report` output, the steps, and the expected and actual result (RPT-03). | VERIFIED | `bug_report.yml` parses as a YAML issue form (keys name, description, labels, body). It has the required textareas `report` ("Output of slicefs report"), `steps`, `expected` and `actual`, an optional `logs` field, and a required privacy checkbox. `feature_request.yml` has the required textareas `problem` and `proposal`. The labels `bug` and `enhancement` exist in the repository. |

**Note on "libfuse" (SC1):** On Linux, SliceFS links no libfuse. The vendored pure-Rust `fuser` mounts through the `fusermount3` or `fusermount` helper. So the report prints `fuse.library: fuser` with the vendored crate version, `fuse.helper` and `fuse.helper_version` (the version of the helper is the libfuse version), and `fuse.device`. A unit test checks the crate version against vendor/fuser/Cargo.toml (`fuser_version_is_the_vendored_one`). Another unit test checks the helper order against fuser (`helpers_are_the_candidates_of_fuser`). The Linux sample in 58-04-SUMMARY.md shows `fuse.helper_version: 2.9.9`. The verifier accepts this as the libfuse version of SC1. No override is needed.

### Plan must-haves

| # | Truth (short) | Status | Evidence |
|---|---|---|---|
| 01-1 | `slicefs report <store>` runs offline; `key: value` lines, the first line `report: 1` | VERIFIED | report_tests.rs:193; verifier run |
| 01-2 | Version, git commit (or `unknown`), target, profile and features | VERIFIED | verifier run (`slicefs.commit: a83196dc5ef5`); build.rs `commit()`; report_tests.rs:194-196. A release build sets `SLICEFS_GIT_COMMIT` to 12 hex digits (scripts/release/build.sh:43), so a release binary prints its commit too. |
| 01-3 | OS, kernel, FUSE facts: Linux fuser, helper and helper version, /dev/fuse; macOS FUSE-T version and FSKit | VERIFIED | macOS: verifier run. Linux: `HostProbe::fuse` (report.rs:337-347), the unit tests with `FakeProbe`, and `run.sh cli-test report_tests` at the final code (run by the launching session, not by the verifier) |
| 01-4 | Names of the set SLICEFS_* variables, never a value; a count of the others | VERIFIED | `env_names` (report.rs:386); the canary value of `SLICEFS_FUSE_TRACE` is not in the output, and its name is (report_tests.rs:200) |
| 01-5 | Store format, stats numbers, `mounts: 0/1` from the live lock | VERIFIED | report_tests.rs:201-204, 228 |
| 01-6 | Privacy test with canaries, no private text in stdout or stderr | VERIFIED | `report_has_no_private_data`, now with an allowlist on every value (stronger than the plan's "no `/`") |
| 02-1 | Bug form asks for the report output, steps, expected and actual result; all four required | VERIFIED | bug_report.yml, ids `report`, `steps`, `expected`, `actual`, `required: true` |
| 02-2 | Feature form asks for the problem and the proposal | VERIFIED | feature_request.yml |
| 02-3 | Bug form says do not paste names, paths, data or secrets, and says what to paste with 2.7 and older | VERIFIED | bug_report.yml lines 10, 18-19 |
| 02-4 | Both parse as YAML with the issue-form keys | VERIFIED | Ruby YAML parse; keys and the `validations.required` of each field |
| 02-5 | Plain English, no home paths, no e-mail, no other project names, no license text, no link to a page that does not exist | VERIFIED | Verifier read both files; they contain no links |
| 03-1 | The full store section; a refused store still shows its format and flags | VERIFIED | `store_part` (report.rs:809); refused case, report_tests.rs:421-430 |
| 03-2 | Every `stats` number, and `host` or `named` for the branch, never its name | VERIFIED | report_tests.rs:258, 262-271, 546 |
| 03-3 | `--json`: one object, same facts, no private text | VERIFIED | `report_json_has_no_private_data` |
| 03-4 | A folder that is not a store prints the other parts, then exits 1 with an error that names no path | VERIFIED | report_tests.rs:397-417; verifier run (exit 1, `no SliceFS store at the given path`) |
| 03-5 | An `s3://` path that the start check refuses exits 1 and names neither the bucket nor the prefix | VERIFIED | report_tests.rs:444-448 |
| 03-6 | The text keys are a fixed table; a test fails on a change | VERIFIED | `report_keys_are_the_table` |
| 03-7 | Final `--help`: what is printed, what is never printed, no telemetry, the mounts that are not listed, the exit status | VERIFIED | verifier run of `slicefs report --help` |
| 04-1 | Record `ctl/mount-<32 hex>.json`, schema 1, mode 0600, temp file and rename, no path, ref or host name; the stop removes it before the lock | VERIFIED | ctl.rs:524-525, 850-865; `MountRecord` fields (ctl.rs:754) are words, numbers and flags only; mode test ctl.rs:1389; `mount::tests::the_record_has_the_setup_values_and_no_names` (verifier run, pass); mount.rs:1449-1452; report_tests.rs:612 |
| 04-2 | A running mount gives `mounts: 1` and the `mount.1.*` options; no mount gives `mounts: 0` | VERIFIED | in-process test; FSKit check at HEAD (verifier run, PASS) |
| 04-3 | List form: two records give `mounts: 2`; records under a free lock give 0; a live lock with no record gives `recorded: none` | VERIFIED | `two_records_render_as_two_mounts_and_stale_ones_as_none`, `the_mounts_part_keeps_an_unreadable_lock_apart`, `a_mount_that_ends_during_the_listing_is_no_mount` (the review renamed `no` to `none`, WR-06). The two records are written by hand under one held lock. This is the only form possible before Phase 60. |
| 04-4 | With a running mount, no mount point, store path, branch, file name, data, host or user name | VERIFIED | in-process test with all canaries; FSKit check (mount point and seed file name); Linux FUSE test (mount point, store path, host branch; a deny-list only) |
| 04-5 | `--read-only`, follow and read-only-store mounts are not listed; the help says so | VERIFIED | `mounts.scope: locked-only` in text and JSON; `--help` text. `mount::tests::ro_compat_mount_writes_only_its_hold_lease` asserts that a mount of a store this release can only read holds no `mounted.lock` (verifier run, pass). No test of its own for `--read-only` and follow; the report lists only lock holders by design. Accepted choice. |
| 04-6 | Linux Docker real FUSE mount shows `mount.1.workers: 4`; macOS FSKit shows `fuse.library: fuse-t` and `mount.1.backend: fskit` | VERIFIED | macOS: verifier run at HEAD (PASS). Linux: fuse_mount_tests.rs asserts `mount.1.workers: 4`, and it passed with a real mount at the final code (launching session) |
| 04-7 | Phase gates: inventories, unsafe count, clippy, macOS workspace tests, `run.sh all`, coverage >= 95.00 | UNCERTAIN | At HEAD the verifier ran: storage-inventory (exit 0), time-inventory (exit 0), unsafe-count (`result=ok`). The launching session ran: clippy ok, coverage 95.55 (floor 95.00, ok; scripts/safety/coverage.sh runs `run.sh coverage`, the Linux workspace tests in Docker). The macOS report and unit tests ran at the final code; the full macOS workspace run and `run.sh all` ran only at cd905118, before the review fixes. See Human verification. |

**Score:** 27/28 verified (3 roadmap SC + 25 plan truths); 0 present but behavior-unverified; 1 uncertain (a gate).

### Required artifacts

| Artifact | Status | Details |
|---|---|---|
| crates/slicefs/src/report.rs | VERIFIED | 1728 lines; `SystemProbe`, `HostProbe`, `Report`, the text and JSON writers, `store.flags.unknown`; the 20 `report::` unit tests pass (verifier run, with 18 `ctl::` tests) |
| crates/slicefs-cli/tests/report_tests.rs | VERIFIED | 8 tests pass at HEAD |
| crates/slicefs-cli/build.rs | VERIFIED | `SLICEFS_GIT_COMMIT`; the value at HEAD is printed |
| .github/ISSUE_TEMPLATE/bug_report.yml | VERIFIED | issue form, 4 required fields |
| .github/ISSUE_TEMPLATE/feature_request.yml | VERIFIED | issue form, label `enhancement` |
| crates/slicefs/src/ctl.rs | VERIFIED | `MountRecord`, `write_mount_record`, `rewrite_mount_record`, `remove_mount_record`, `mount_records`, `mount_probe` |
| crates/slicefs/src/mount.rs | VERIFIED | the record is written in `start`, rewritten by `record_run_facts` (from `run_mount`), and removed in `stop` before `drop(ctl_lock)` |
| scripts/macos-mount-test/report-check.sh | VERIFIED | PASS at HEAD (verifier run) |

`gsd-tools verify.artifacts`: all passed for 58-01 (3/3), 58-02 (2/2), 58-03 (2/2) and 58-04 (3/3).

### Key link verification

`gsd-tools verify.key-links`: all verified, 9/9. The verifier also read the code:

| From | To | Status | Details |
|---|---|---|---|
| cli.rs `Cmd::Report` | cmd/offline.rs `report` | WIRED | lib.rs:36-49 routes Report through the lenient config load to `cmd::report` |
| cmd/offline.rs | report.rs `run_report` | WIRED | offline.rs:78-91 builds `BuildInfo` from `env!("SLICEFS_GIT_COMMIT")` and `HostProbe` |
| report.rs | stats.rs | WIRED | `store_stats_with` (the data function), not `run_stats` (which prints) |
| report.rs | header.rs | WIRED | `header::read`, `parse` and `decide` (report.rs:822-836) |
| mount.rs | ctl.rs | WIRED | mount.rs:1208-1209, 1570, 1449-1452 |
| report.rs | ctl.rs | WIRED | `mount_probe`, then `mount_records`, then `mount_probe` again (report.rs:1037-1058); the plan named `mount_live`, which the checker fix W1 changed |
| macos-mounts.yml | report-check.sh | WIRED | step "Report check (fskit)", `timeout-minutes: 8` |

### Data-flow trace

| Value | Source | Real data | Status |
|---|---|---|---|
| `stats.*` | `stats::store_stats_with` on the store | yes; equal to `slicefs stats --json` (report_tests.rs:262-271) | FLOWING |
| `store.*` | `header::read` and `parse` of the store | yes (`store.format: 11`, flags `refs,engine` in the verifier run) | FLOWING |
| `mount.<i>.*` | `ctl/mount-*.json` written by `start` and `run_mount` | yes (FSKit run: `workers: 4`, `fuse_t_version: 1.2.9`, `backend: fskit`) | FLOWING |
| `slicefs.commit` | build.rs, `git rev-parse HEAD` | yes (`a83196dc5ef5`) | FLOWING |

### Behavioral spot-checks (verifier runs at HEAD a83196dc)

| Behavior | Command | Result | Status |
|---|---|---|---|
| Privacy, keys, JSON, error paths, running mount | `cargo test -p slicefs-cli --test report_tests` | 8 passed | PASS |
| Unit tests of report and ctl (two mounts, unknown lock, race, time limit, panic, lease lines) | `cargo test -p slicefs --lib -- report:: ctl::` | 38 passed | PASS |
| Live FSKit mount listed, no private text, `mounts: 0` after unmount | `SLICEFS=target/debug/slicefs bash scripts/macos-mount-test/report-check.sh` | `RESULT report-check: PASS` | PASS |
| Report on a new store and on a folder that is not a store | `slicefs report <store>` | exit 0, all parts; exit 1 for no store, error names no path; no path, file name, data, host or user in the output | PASS |
| `report --help` | `slicefs report --help` | final text and exit status table | PASS |
| Inventories and unsafe count | storage-inventory.sh, time-inventory.sh, unsafe-count.sh | exit 0, exit 0, `result=ok` | PASS |

Not run by the verifier (reported by the launching session at the final code): Linux `run.sh cli-test report_tests`, the Linux FUSE mount report test, clippy, and coverage 95.55.

### Probe execution

Step 7c: no `probe-*.sh` is declared by the plans. `report-check.sh` is the phase check script; see the spot-checks.

### Requirements coverage

| Requirement | Source plans | Description | Status | Evidence |
|---|---|---|---|---|
| RPT-01 | 58-01, 58-03, 58-04 | The report prints the version and git commit, OS and kernel, FUSE library and version, store format and flags, stats numbers, and the mount options of a running mount | SATISFIED | SC1 evidence; the FSKit run at HEAD; the in-process mount test; the list form for Phases 60 and 61 |
| RPT-02 | 58-01, 58-03, 58-04 | No file names, file data or user paths; a test checks this | SATISFIED | SC2 evidence; 8 binary-level tests with an allowlist and canaries |
| RPT-03 | 58-02 | Bug report template (report output, steps, expected and actual result) and feature request template | SATISFIED | SC3 evidence |

No orphaned requirements: REQUIREMENTS.md maps only RPT-01, RPT-02 and RPT-03 to Phase 58, and the plans claim all three.

### Anti-patterns found

No `TODO`, `FIXME`, `XXX`, `HACK`, `todo!()` or `unimplemented!()` in the added lines of the phase (`git diff 29143e32^..HEAD`, crates, scripts and .github). A grep for `TBD|FIXME|XXX` over the whole implementation files in `covered_files` finds only two `mktemp ...XXXXXX` templates in scripts/storage-inventory.sh (lines 184, 280); these are not debt markers.

Direct prints on the report path: the report calls `stats::store_stats_with`, not `run_stats` (which prints). The lease lines go to a counting sink. A grep of non-test `println!` and `eprintln!` in chunk-store, metadata, storage-engine and the slicefs modules of the read path finds no print that the stats walk reaches. The prints in roots.rs, pool.rs, ctl.rs (spool) and content.rs (`select_hash`) are on other commands. The binary tests assert an empty stderr on a healthy store and on the bad-config, unreadable and no-branch cases.

| File | Line | Pattern | Severity | Impact |
|---|---|---|---|---|
| crates/slicefs/src/report.rs | 15-21 | The allowlist filters characters, not sources (review IN-01) | Info | A custom `uname -r` or an OS release `ID` with a private word would pass. Documented in the module doc. |
| crates/slicefs-cli/tests/fuse_mount_tests.rs | report_lists_the_live_mount_without_its_path | deny-list only, no `assert_allowlisted` | Info | The Linux real-mount test checks 4 canaries. The macOS check and the in-process test do the full checks. |
| 58-REVIEW.md | IN-02 | fixed in part | Info | build.rs: one commit length and no rerun on a missing reflog; no dirty mark |
| 58-REVIEW.md | IN-03, IN-05, IN-08 | not fixed | Info | Short refusal and error words; the CLI reads the environment twice; a list where at most one mount exists today (ready for Phases 60 and 61) |
| crates/slicefs/src/report.rs | 822 | store and header part have no time limit | Info | Accepted: only the stats step has a time limit (owner choice) |

### Accepted choices (not gaps)

- `docs/user/reporting-bugs.md` and the README link are Phase 59 (GUIDE-04, GUIDE-05). Issue #160 stays open until then.
- A mistyped CLI option value is refused by the argument parser before `report` runs, and is echoed. `report --help` says this.
- Only the stats step has a time limit.
- Read-only and follow mounts are not listed (`mounts.scope: locked-only`).

### Human verification required

#### 1. `run.sh all` at the final commit

**Test:** Run `scripts/docker-linux-test/run.sh all` at a83196dc or later, or accept the CI run of the PR as this gate.
**Expected:** Exit 0.
**Why human:** The 58-04 gate truth names `run.sh all` and the macOS workspace tests. `run.sh all` ran (exit 0) at cd905118, before the 19 review-fix commits. These commits changed mount.rs, ctl.rs, report.rs and the CLI config load. At the final code these ran: the Linux report tests, the Linux FUSE report test, the coverage run (the Linux workspace tests in Docker), and the macOS report and unit tests. The task told the verifier not to run `run.sh all`.

#### 2. The issue forms on GitHub

**Test:** After the merge to main, open New issue on GitHub and look at both forms.
**Expected:** GitHub shows the Bug report and Feature request forms. The four bug fields and the privacy box are required.
**Why human:** GitHub renders issue forms only from the default branch.

### Gaps summary

There are no gaps. The phase goal is in the code: one command prints the facts of a bug report, the tests prove that no private text is in the output (also on the error paths and with a running mount), and the issue forms ask for that output. Two owner items are open. `run.sh all` (and the full macOS workspace run) did not run at the final commit; one run by hand or CI closes it. The issue forms can be seen on GitHub only after the merge.

---

_Verified: 2026-12-20T04:35:43Z_
_Verifier: Claude (gsd-verifier)_
