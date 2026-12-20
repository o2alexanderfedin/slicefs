---
phase: 58-bug-report-command-and-issue-templates
plan: 01
subsystem: cli
tags: [report, bug-report, privacy, build-info, fuse, rpt-01, rpt-02]

requires: []
provides:
  - "`slicefs report <store>`: Cmd::Report, routed by cmd::run to offline::run, the same store pre-check as `stats`"
  - "crates/slicefs/src/report.rs: BuildInfo, SystemProbe, HostProbe, FuseFacts, EnvFacts, Report, build_report, render_text, run_report, ReportError, token, parse_helper_version, parse_os_release, env_names, FUSER_VERSION"
  - "crates/slicefs-cli/build.rs: SLICEFS_GIT_COMMIT, SLICEFS_BUILD_TARGET, SLICEFS_BUILD_PROFILE for the compiler"
  - "config_file::env_names(): the variable names that SliceFS reads"
  - "crates/slicefs-cli/tests/report_tests.rs: the RPT-02 privacy test with canary names, data, refs and paths"
affects: [58-03, 58-04, 59]

actuals:
  tokens: 8900
  tasks: 3
  commits: 4

plan_head_before: d3023679f47d0c2c399c4de41924ff62c424be9c
plan_head_after: 4c4a01808c4659b642f7d6777e8fc81b26cb711b

tech-stack:
  added: []
  patterns:
    - "an allowlist report: every value is a number, a fixed word, or a system token through token(); an error maps to a fixed word, never its text"
    - "system facts through an injected SystemProbe (HostProbe is the real one; tests use a fake)"
    - "the commit of the build from the build script of the leaf crate, with an env override and `unknown` as the fallback"

key-files:
  created:
    - crates/slicefs/src/report.rs
    - crates/slicefs-cli/tests/report_tests.rs
  modified:
    - crates/slicefs/src/lib.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/cmd/offline.rs
    - crates/slicefs-cli/src/cmd/mod.rs
    - crates/slicefs-cli/src/config_file.rs
    - crates/slicefs-cli/build.rs
    - scripts/release/build.sh
    - scripts/storage-inventory.sh

key-decisions:
  - "The report is an ordered list of (key, value) lines in this plan; plan 58-03 adds the JSON writer and the rest of the key table."
  - "HostProbe is a struct with one field (fusermount_env), not a unit struct: the command layer gives it the fact that FUSERMOUNT_PATH is set, never the value."
  - "The FUSE facts use cfg!() and not #[cfg]: both branches compile on every OS (no dead code on macOS), and the fake-probe unit tests check the Linux and the macOS lines on any host."
  - "build.rs uses SLICEFS_GIT_COMMIT only when it is 7 to 40 hex digits; another value falls back to git (and then to `unknown`)."
  - "RPT-01 and RPT-02 are not marked complete: plan 58-03 completes the store, stats and JSON parts, and plan 58-04 adds the mounts."

requirements-completed: []

coverage:
  - id: D1
    description: "`slicefs report <store>` prints report, slicefs, os, kernel, fuse, env, store, stats and mounts lines"
    requirement: RPT-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/report_tests.rs#report_has_no_private_data"
        status: pass
    human_judgment: false
  - id: D2
    description: "The output has no file names, file data, refs, paths, host name, user name or variable values (stdout and stderr), on macOS and in Linux Docker"
    requirement: RPT-02
    verification:
      - kind: integration
        ref: "cargo test -p slicefs-cli --test report_tests; scripts/docker-linux-test/run.sh cli-test report_tests"
        status: pass
    human_judgment: false
  - id: D3
    description: "The pure parsers and the system lines of a fake probe"
    verification:
      - kind: unit
        ref: "cargo test -p slicefs --lib -- report::"
        status: pass
    human_judgment: false

duration: 10min
completed: 2026-12-20
status: complete
---

# Phase 58 Plan 01: `slicefs report` Summary

**`slicefs report <store>` prints the build (version, git commit, target, profile, features), the OS, the kernel, the FUSE stack (FUSE-T and FSKit on macOS; fuser, the fusermount helper and /dev/fuse on Linux), the names of the set variables, the store format, the logical bytes and the mount count. A test on a store full of canary names, data, refs and paths finds none of them in the output.**

## Performance

- **Duration:** about 10 min
- **Tasks:** 3 of 3
- **Commits:** 4 (Task 3 was TDD: one test commit, one feat commit)

## Accomplishments

- New subcommand `report` (cli.rs, cmd/offline.rs). It has the same store pre-check as `stats`. Exit 0 when the report prints, exit 1 with `slicefs report error: no SliceFS store at the given path` when the path is not a store (the other parts print first).
- `crates/slicefs/src/report.rs`: the allowlist report. Each value is a number, a fixed word, or a system token through `token` (only `A-Z a-z 0-9 . _ + -`, 1 to 64 characters, else `unknown`). The store and stats errors map to the words `no-store`, `unreadable`, `skipped` and `error`, never to their text.
- `crates/slicefs-cli/build.rs`: the commit of the build (`SLICEFS_GIT_COMMIT` when it is hex, else the first 12 digits of `git rev-parse HEAD` when `--show-prefix` is `crates/slicefs-cli/`, else `unknown`), plus the target and the profile. It reruns on `HEAD` and `logs/HEAD` of the git folder, so a new commit gives a new value. It makes no fs call. `slicefs --version` does not change.
- `scripts/release/build.sh` exports `SLICEFS_GIT_COMMIT` from the checkout.
- `config_file::env_names()`: the variable of each key, `SLICEFS_FUSE_TRACE` and `FUSERMOUNT_PATH`. A grep found no other `SLICEFS_*` variable that the code reads.

## Sample output, macOS (FUSE-T 1.2.9, FSKit)

From the test fixture (`report_tests -- --nocapture`), at commit d5b12259:

```text
report: 1
slicefs.version: 2.7.0
slicefs.commit: d5b12259e7f6
slicefs.target: x86_64-apple-darwin
slicefs.profile: debug
slicefs.features: none
os.name: macos
os.version: 26.2
os.build: 25C56
kernel.name: Darwin
kernel.release: 25.2.0
kernel.arch: x86_64
fuse.library: fuse-t
fuse.version: 1.2.9
fuse.backend: fskit
fuse.fskit: available
env.set: SLICEFS_FUSE_TRACE
env.other: 3
store.status: ok
store.format: 11
stats.status: ok
stats.logical_bytes: 21510
mounts: 0
```

## Sample output, Linux Docker (OrbStack, Debian 12)

`scripts/docker-linux-test/run.sh cli-test report_tests --nocapture`:

```text
report: 1
slicefs.version: 2.7.0
slicefs.commit: d5b12259e7f6
slicefs.target: x86_64-unknown-linux-gnu
slicefs.profile: debug
slicefs.features: none
os.name: linux
os.distro: debian
os.version: 12
kernel.name: Linux
kernel.release: 7.2.12-orbstack-00394-gbecdd6130068
kernel.arch: x86_64
fuse.library: fuser
fuse.version: 0.19.0
fuse.helper: fusermount
fuse.helper_version: 2.9.9
fuse.device: present
env.set: SLICEFS_FUSE_TRACE
env.other: 3
store.status: ok
store.format: 11
stats.status: ok
stats.logical_bytes: 21510
mounts: 0
```

Note on `env.other: 3` in both samples: cargo puts the three `cargo:rustc-env` names of build.rs (`SLICEFS_GIT_COMMIT`, `SLICEFS_BUILD_TARGET`, `SLICEFS_BUILD_PROFILE`) into the environment of `cargo test` and `cargo run`. The binary that the test runs gets them from that environment. The same binary started outside cargo (`target/debug/slicefs report <store>`, no `SLICEFS_*` variable set) prints `env.set: none` and `env.other: 0`. An installed binary is not started by cargo, so it does not show these 3. The code does not change; plans 58-03 and 58-04 must not expect `env.other: 0` in a test that runs under cargo.

## Checks and gates

| Check | Result |
|-------|--------|
| `cargo test -p slicefs-cli --test report_tests` (macOS) | 1 passed |
| `scripts/docker-linux-test/run.sh cli-test report_tests` (Linux) | 1 passed, exit 0 |
| `cargo test -p slicefs --lib -- report::` | 8 passed |
| `cargo test -p slicefs-cli --lib` (with `test_report_subcommand`) | 78 passed |
| `cargo clippy --locked -p slicefs -p slicefs-cli --all-targets -- -D warnings -D clippy::allow_attributes_without_reason` | exit 0 (only the 5 known vendor/fuser warnings) |
| `scripts/storage-inventory.sh --gate` | exit 0; report.rs has 2 prod hits, both `not-storage` by the new rule |
| `scripts/time-inventory.sh --gate` | exit 0, unclassified=0 |
| `scripts/safety/unsafe-count.sh` | exit 0, `UNSAFE files=37 tokens=174 result=ok` (no change) |
| `bash -n scripts/release/build.sh` | ok |
| `report` in this checkout prints `slicefs.commit: <first 12 of HEAD>` | yes (`e2c983539713` at e2c98353) |
| `SLICEFS_GIT_COMMIT=0123456789ab` build, then `report` | `slicefs.commit: 0123456789ab` |
| `SLICEFS_GIT_COMMIT=nothex` build | falls back to git (`e2c983539713`) |
| `slicefs --version` | `slicefs 2.7.0` (no change) |

## TDD (Task 3)

- RED (commit d5b12259): 8 unit tests in `report::tests`, with stub parsers. `cargo test -p slicefs --lib -- report::` exited 101: 7 failed on their assertions (for example `left: None, right: Some("3.14.0")` for `parse_helper_version`, `left: ("unknown", "unknown"), right: ("debian", "12")` for `parse_os_release`, and the FUSER_VERSION line `version = "0.19.0"` against `""`). `token_keeps_a_system_word_and_refuses_the_rest` passed, because `token` was already in Task 1. Semantic assessment: each target test ran and failed on its planned assertion, not on a build or a fixture fault. `gsd_run check tdd-red-evidence` was run once on this RED output, after GREEN: it gave `INVALID_RED`, reason `invalid_record`, `report_errors: ["Unsupported report format"]`. The classifier has no adapter for the cargo test text format, so the RED record above is by hand.
- GREEN (commit 4c4a0180): 8 passed.
- REFACTOR: none.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] `run_report` and `build_report` take `&EnvFacts`**
- **Found during:** Task 3
- **Issue:** The signature of the plan (Task 1) has no input for the variable names, but Task 3 must print them and the report must not read the environment itself (DI, no globals).
- **Fix:** Both functions take `env: &EnvFacts`; offline.rs builds it with `report::env_names(&config_file::env_names(), std::env::vars_os().map(|(k, _)| k))`.
- **Commit:** d5b12259

**2. [Rule 3 - Blocking] `HostProbe` has one field**
- **Found during:** Task 3
- **Issue:** The plan says `HostProbe` is a unit struct, and also that the probe gets "FUSERMOUNT_PATH is set" as a bool input.
- **Fix:** `HostProbe { fusermount_env: bool }` with `HostProbe::new`.
- **Commit:** d5b12259

**3. [Rule 2 - Missing] `stats.status` line**
- **Found during:** Task 1
- **Issue:** The plan has `stats.status: error` only for an error. Without a line in the other cases, a reader cannot tell "no stats" from "stats ok".
- **Fix:** `stats.status: ok | skipped | error` (the words of the 58-03 key table); `skipped` when the path is not a store.
- **Commit:** e2c98353

**4. [Rule 1 - Bug] `cargo:rerun-if-changed=build.rs`**
- **Found during:** Task 2
- **Issue:** When the build script prints any `rerun-if-changed` line, cargo stops its default rerun on a change of the package. The script must still rerun when it changes itself.
- **Fix:** The script prints `cargo:rerun-if-changed=build.rs` too.
- **Commit:** 3cdc629f

**5. [Process] TDD classifier not run before GREEN**
- **Found during:** Task 3
- **Issue:** `tdd.md` step 4 asks for a persisted RED record and a `check tdd-red-evidence` pass before GREEN. The check was run only after GREEN, and it refuses the cargo test format (`invalid_record`).
- **Fix:** None possible without a cargo adapter in the classifier. The RED evidence is the by-hand record in the TDD section: 7 target tests failed on their planned assertions.
- **Commit:** none

### Changed by the code review (58-REVIEW WR-01)

The PD-02 boundary changed for the config load. `slicefs report` no longer stops on a bad `SLICEFS_*` value, a bad key or value in the `--config` file, or a `--config` file that cannot be read. `run_main` uses `config_file::load_report` for `report`: it leaves the bad source out, keeps the keys that load, and gives the line `config.status: ok | invalid | unreadable`. The report prints no value, no path and no error text for it. The other commands keep the strict load and its error texts. The `store_spec::check_stores` boundary stays: its texts are fixed and name no path.

## Known Stubs

None. The `mounts` line is `0` or `1` from `ctl::mount_live`. Plan 58-04 replaces it with the mount records, as the plan says.

## Threat Flags

None. The report reads `/etc/os-release`, `/dev/fuse` and the output of `uname`, `sw_vers` and `fusermount* --version`, as the threat model of the plan names (T-58-04: each value goes through `token`).

## Self-Check: PASSED

- FOUND: crates/slicefs/src/report.rs, crates/slicefs-cli/tests/report_tests.rs, crates/slicefs-cli/build.rs
- FOUND commits: e2c98353, 3cdc629f, d5b12259, 4c4a0180
