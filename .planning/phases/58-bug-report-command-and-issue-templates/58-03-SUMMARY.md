---
phase: 58-bug-report-command-and-issue-templates
plan: 03
subsystem: cli
tags: [report, bug-report, privacy, json, rpt-01, rpt-02]

requires:
  - phase: 58-01
    provides: "`slicefs report <store>`, token(), SystemProbe, EnvFacts, the privacy fixture"
provides:
  - "report.rs: the typed Report (Serialize), render_text in the key-table order, render_json, Inputs"
  - "the store part: location, format, hash, chunk sizes, flags by class, unknown flags, access, refused word"
  - "the stats part: every `slicefs stats` number, stats.branch host/named, stats.branch_commit"
  - "the mounts part: ctl::mount_probe; `mounts: unknown` (JSON null) for an unreadable lock; `mounts.scope: locked-only` always"
  - "the final `slicefs report --help` text and REPORT_EXIT_HELP"
  - "tests: report_keys_are_the_table, report_json_has_no_private_data, report_failure_paths_have_no_private_data, report_help_says_what_is_never_printed"
affects: [58-04, 59]

actuals:
  tokens: 12600
  tasks: 2
  commits: 2

plan_head_before: d9872e93b6b9f21ab3767c695906d4afadf59f6f
plan_head_after: b3128b2ce76b2da401960abd9ddae102fc8db6f6

tech-stack:
  added: []
  patterns:
    - "one typed Report value, two writers: render_text (fixed key order, yes/no, `none` for an empty list) and render_json (serde; booleans, arrays, null)"
    - "Option<Part> with #[serde(flatten)]: a part that does not apply is left out of both forms"

key-files:
  created: []
  modified:
    - crates/slicefs/src/report.rs
    - crates/slicefs/src/ctl.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/cmd/offline.rs
    - crates/slicefs-cli/tests/report_tests.rs

key-decisions:
  - "The JSON key of `mounts.scope` is the top-level `mounts_scope` (the `mounts` value is a list or null, and a JSON key must match ^[a-z0-9_]+$)."
  - "`store.format: none` (no header yet) is JSON null."
  - "A store whose header cannot be read (`store.status: unreadable`) gets `stats.status: skipped`, as a refused store does."
  - "A store with data and no header prints `store.format: none`, `store.access: refused`, `store.refused: no-header`, and no hash, chunk or flag lines (they do not apply)."
  - "run_report and build_report take an `Inputs` struct (build, probe, env, branch_given), not more arguments."

requirements-completed: []

coverage:
  - id: D1
    description: "The text keys are the PD-01 table in its order; the stats numbers equal those of `slicefs stats --json`"
    requirement: RPT-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/report_tests.rs#report_keys_are_the_table"
        status: pass
    human_judgment: false
  - id: D2
    description: "The JSON form: one object, keys ^[a-z0-9_]+$, no string value with /, no private text"
    requirement: RPT-02
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/report_tests.rs#report_json_has_no_private_data"
        status: pass
    human_judgment: false
  - id: D3
    description: "Failure paths (not a store, refused store, --local-dir/--config, s3:// refused by the start check) print no private text, in text and JSON"
    requirement: RPT-02
    verification:
      - kind: integration
        ref: "report_failure_paths_have_no_private_data on macOS and scripts/docker-linux-test/run.sh cli-test report_tests"
        status: pass
    human_judgment: false
  - id: D4
    description: "W1: an unreadable ctl/mounted.lock gives `mounts: unknown` and JSON null"
    verification:
      - kind: unit
        ref: "crates/slicefs/src/report.rs#the_mounts_part_keeps_an_unreadable_lock_apart"
        status: pass
    human_judgment: false

duration: 35min
completed: 2026-12-20
status: complete
---

# Phase 58 Plan 03: full report, JSON form and help text Summary

**`slicefs report <store>` now prints the whole store part (location, format, hash, chunk sizes, the flags of each class, the flags this build does not know, access and the refusal word), every `slicefs stats` number, and the mounts part with `mounts.scope: locked-only`. `--json` prints the same facts as one JSON object. A test fixes the key list; the failure paths print no private text.**

## Accomplishments

- `report.rs`: one typed `Report` value (serde `Serialize`) with the parts `slicefs`, `os`, `kernel`, `fuse`, `env`, `store`, `stats`, `mounts`, `mounts_scope`. `render_text` writes the lines in the key-table order. `render_json` writes the same value. `run_report(.., json)` prints one of them.
- The store part reads and parses the header itself, so a refused store still shows its format and flags. `header::decide(.., Want::Read)` gives only the access word. The refusal word comes from the facts, never from the error text: an unknown incompat flag gives `incompat-flag`, else a `rehash-of` line gives `rehash-copy`, else `other`. A store with data and no header gives `no-header`. A flag name that is not a token prints `unknown-flag`.
- The stats part runs `stats::store_stats` only when the store opens. `stats.branch` is `named` when the user gave a branch, else `host`. `stats.branch_commit` is `no` when the branch has no commit (the branch name in `no_commit` is never printed). An error prints its io error kind in kebab case, or `other`.
- Checker fix W1: the mounts part uses the new `ctl::mount_probe` (the probe of `ctl/mounted.lock` that keeps `Server::Unknown`). `ctl::mount_live` now calls it. An unreadable lock prints `mounts: unknown` (JSON `null`).
- Checker fix W2: `mounts.scope: locked-only` is always printed after `mounts:` (JSON `mounts_scope`). It is in the key-list test and in `--help`.
- `cli.rs`: the final help text (through af:plain) and `REPORT_EXIT_HELP`.

## Sample output, macOS (text)

From `report_tests -- --nocapture` on the canary fixture:

```text
report: 1
slicefs.version: 2.7.0
slicefs.commit: d9872e93b6b9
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
store.location: dir
store.format: 11
store.hash: blake3-256
store.chunk_min: 4096
store.chunk_avg: 8192
store.chunk_max: 32768
store.flags.compat: none
store.flags.ro_compat: none
store.flags.incompat: refs,engine
store.flags.unknown: none
store.access: read-write
stats.status: ok
stats.branch: named
stats.branch_commit: yes
stats.logical_bytes: 21510
stats.unique_content_bytes: 21492
stats.cas_bytes: 2089
stats.packs: 3
stats.file_dedup_ratio: 1.00
stats.overall_ratio: 10.30
stats.contents_unique: 2
stats.contents_shared_2: 0
stats.contents_shared_3plus: 0
stats.mounted: no
mounts: 0
mounts.scope: locked-only
```

## Sample output, macOS (JSON)

From the same test run (another fixture, so `cas_bytes` differs by 2):

```json
{"report":1,"slicefs":{"version":"2.7.0","commit":"d9872e93b6b9","target":"x86_64-apple-darwin","profile":"debug","features":[]},"os":{"name":"macos","version":"26.2","build":"25C56"},"kernel":{"name":"Darwin","release":"25.2.0","arch":"x86_64"},"fuse":{"library":"fuse-t","version":"1.2.9","backend":"fskit","fskit":"available"},"env":{"set":["SLICEFS_FUSE_TRACE"],"other":3},"store":{"status":"ok","location":"dir","format":11,"hash":"blake3-256","chunk_min":4096,"chunk_avg":8192,"chunk_max":32768,"flags":{"compat":[],"ro_compat":[],"incompat":["refs","engine"],"unknown":[]},"access":"read-write"},"stats":{"status":"ok","branch":"named","branch_commit":true,"logical_bytes":21510,"unique_content_bytes":21492,"cas_bytes":2091,"packs":3,"file_dedup_ratio":1.0,"overall_ratio":10.29,"contents_unique":2,"contents_shared_2":0,"contents_shared_3plus":0,"mounted":false},"mounts":[],"mounts_scope":"locked-only"}
```

## Output on a path that is not a store

`target/debug/slicefs report <empty folder>` (started outside cargo, so `env.other: 0`):

```text
report: 1
slicefs.version: 2.7.0
slicefs.commit: 0c4be0e48e33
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
env.set: none
env.other: 0
store.status: no-store
stats.status: skipped
mounts: 0
mounts.scope: locked-only
slicefs report error: no SliceFS store at the given path
```

Exit status 1. `slicefs report s3://b/p` in this build prints only `slicefs error: s3:// stores need the s3 feature: build slicefs with --features s3` (exit 1): the shared start check of `run_main` runs before every command (the PD-02 boundary). After review WR-01, a config error no longer stops `report`: it prints `config.status: invalid` or `unreadable` (see the 58-01 SUMMARY).

## Final help text

```text
Print facts for a bug report, with no private data.

The report shows the SliceFS version and git commit, the OS and the kernel, and the FUSE library and its version. It also shows the store format and flags, the numbers of `slicefs stats`, and the options of each mount of the store on this machine.

The report shows no file names, no file data, and no paths. It shows no branch, tag or pin names, no host name, no user name, and no values of variables. Thus you can paste the output into an issue.

SliceFS has no telemetry: this command only prints. It sends no data.

Some mounts are not in the list of mounts: a mount with `--read-only`, a follow mount, and a mount of a store that this release can only read. The line `mounts.scope: locked-only` tells you this.

With `--json`, the command prints the same facts as one JSON object.

Usage: slicefs report [OPTIONS] <STORE>
...
Exit status:
  0    the report was printed
  1    the path is not a SliceFS store; the other parts were printed
```

## af:plain

The af:plain skill rewrote the draft of the plan (with the W2 sentence added). The facts did not change.

| Before | After |
|--------|-------|
| "It prints the SliceFS version and git commit, the OS and kernel, the FUSE library and its version, the store format and flags, the numbers of `slicefs stats`, and the options of each mount of the store that runs on this machine." | Two sentences: "The report shows the SliceFS version and git commit, the OS and the kernel, and the FUSE library and its version. It also shows the store format and flags, the numbers of `slicefs stats`, and the options of each mount of the store on this machine." |
| "It prints no file names, no file data, no paths, no branch, tag or pin names, no host name, no user name and no values of variables, so you can paste the output into an issue." | "The report shows no file names, no file data, and no paths. It shows no branch, tag or pin names, no host name, no user name, and no values of variables. Thus you can paste the output into an issue." |
| "SliceFS has no telemetry: this command only prints." | "SliceFS has no telemetry: this command only prints. It sends no data." |
| "A mount with `--read-only`, a follow mount, and a mount of a store that this release can only read, are not in the list of mounts (the line `mounts.scope: locked-only` says this)." | "Some mounts are not in the list of mounts: a mount with `--read-only`, a follow mount, and a mount of a store that this release can only read. The line `mounts.scope: locked-only` tells you this." |
| "With `--json` the same facts are one JSON object." | "With `--json`, the command prints the same facts as one JSON object." |

## Checks

| Check | Result |
|-------|--------|
| `cargo test -p slicefs-cli --test report_tests` (macOS) | 4 passed |
| `scripts/docker-linux-test/run.sh cli-test report_tests` (Linux) | 4 passed, exit 0 |
| `cargo test -p slicefs --lib -- report::` | 11 passed |
| `cargo test -p slicefs-cli --lib -- cli::tests::report_help_says_what_is_never_printed` | 1 passed |
| `cargo clippy --locked -p slicefs -p slicefs-cli --all-targets -- -D warnings -D clippy::allow_attributes_without_reason` | exit 0 (only the known vendor/fuser warnings) |
| `scripts/storage-inventory.sh --gate`, `scripts/time-inventory.sh --gate` | exit 0, unclassified=0 |
| `scripts/safety/unsafe-count.sh` | `UNSAFE files=37 tokens=174 result=ok` |
| `grep -c REPORT_EXIT_HELP crates/slicefs-cli/src/cli.rs` | 2 |

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] `Inputs` struct and `branch_given`**
- **Found during:** Task 1
- **Issue:** The plan reads the branch from `app.config().host.branch`, but `build_report` is generic over `StoreOpener + HostPlaces + Hashers`, which has no config.
- **Fix:** `report::Inputs { build, probe, env, branch_given }`; offline.rs sets `branch_given` from `config.host.branch.is_some()` (only the fact, never the name).
- **Commit:** 0c4be0e4

**2. [Checker fix W1] `ctl::mount_probe`**
- **Found during:** Task 1
- **Issue:** `probe_file` is private to ctl.rs, and `mount_live` turns `Server::Unknown` into false.
- **Fix:** `pub(crate) fn mount_probe` in ctl.rs (not in the files of the plan); `mount_live` calls it. Unit test with `ctl` as a regular file (the open fails for every user, also root in Docker).
- **Commit:** 0c4be0e4

**3. [Checker fix W2] `mounts.scope` / `mounts_scope`**
- **Found during:** Task 1
- **Fix:** text `mounts.scope: locked-only` after `mounts:`; JSON top-level `mounts_scope`. In the key-list test, the JSON test and `--help`.
- **Commit:** 0c4be0e4, b3128b2c

**4. [Rule 2 - Missing] `mount.1.recorded: no` in the text form**
- **Found during:** Task 1
- **Issue:** The plan gives JSON `[{"recorded": "no"}]` for a live lock, but no text line for it.
- **Fix:** the text has `mount.<i>.recorded` for each entry, so both forms hold the same facts (plan 58-04 fills the records).
- **Commit:** 0c4be0e4

**5. [Rule 1 - Bug in the test draft] no-store JSON check**
- **Found during:** Task 2
- **Issue:** a first draft checked `mounts` in the stderr error object (always null), which proves nothing.
- **Fix:** the test checks `mounts: []` and `mounts_scope` in the stdout JSON.
- **Commit:** b3128b2c

## Known Stubs

None. `mount.<i>.recorded` is `no` for a live lock until plan 58-04 adds the records, as the plan says.

## Threat Flags

None. No new file read or write: the report reads the header, the stats and the `ctl/mounted.lock` probe through existing code.

## Self-Check: PASSED

- FOUND: crates/slicefs/src/report.rs, crates/slicefs-cli/tests/report_tests.rs, crates/slicefs-cli/src/cli.rs
- FOUND commits: 0c4be0e4, b3128b2c
