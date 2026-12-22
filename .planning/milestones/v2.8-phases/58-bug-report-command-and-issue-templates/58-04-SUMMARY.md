---
phase: 58-bug-report-command-and-issue-templates
plan: 04
subsystem: cli
tags: [report, mount-record, ctl, fskit, fuse, rpt-01, rpt-02]

requires:
  - phase: 58-03
    provides: "the typed Report, render_text/render_json, ctl::mount_probe, mounts.scope"
provides:
  - "ctl.rs: MountRecord (schema 1, typed words), write_mount_record, rewrite_mount_record, remove_mount_record, mount_records, RecordRead"
  - "mount.rs: start writes the record after prepare; Started::record_run_facts (pub); Started::stop removes the record before it frees ctl/mounted.lock; StartArgs.pools"
  - "report.rs: the mounts list (mount.<i>.* for each record, 24 keys in MOUNT_KEYS), fuse_word"
  - "scripts/macos-mount-test/report-check.sh and the CI step Report check (fskit)"
  - "tests: report_lists_a_running_mount_without_private_data, report_lists_the_live_mount_without_its_path (Linux FUSE), the ctl and report unit tests of the list form"
affects: [59, 60, 61]

actuals:
  tokens: 14200
  tasks: 3
  commits: 6

plan_head_before: 24005ef6cbbc666a1511fdb663563307e2bfc305
plan_head_after: d614036f8c8e46feffbdef5188a08f2deb4a3c55

tech-stack:
  added: []
  patterns:
    - "a host-local record file next to the lock it belongs to: valid only while the lock is held, removed by the owner before the lock goes, cleaned by the next start"
    - "typed record values (serde enums with kebab-case words); free strings go through token()/fuse_word() at write and at read"

key-files:
  created:
    - scripts/macos-mount-test/report-check.sh
  modified:
    - crates/slicefs/src/ctl.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/report.rs
    - crates/slicefs-cli/src/cmd/mount.rs
    - crates/slicefs-cli/tests/report_tests.rs
    - crates/slicefs-cli/tests/ctl_spool_tests.rs
    - crates/slicefs-cli/tests/fuse_mount_tests.rs
    - .github/workflows/macos-mounts.yml

key-decisions:
  - "The record is written just before the request thread starts (after prepare and the FUSE config), into the folder of Prepared; a write error prints one warning (the io error kind only) and the mount goes on."
  - "The record keeps its value in Started next to its path, so record_run_facts rewrites the whole record (temp file + rename)."
  - "StartArgs gets `pools: Option<bool>` (the record only): the mount services have no config accessor; the CLI fills it from HostConfig.pools."
  - "remove_mount_record ignores errors: a record that stays is read only under a held lock, and the next start removes it."
  - "Record enums fail the parse for a word that this build does not know (`recorded: unreadable`); unknown fields are ignored."

requirements-completed: [RPT-01, RPT-02]

duration: 95min
completed: 2026-12-20
coverage:
  - id: D1
    description: "A running mount shows in the report with its options and no private text; the stop removes the record and the report shows mounts: 0"
    requirement: RPT-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/report_tests.rs#report_lists_a_running_mount_without_private_data (macOS and Linux Docker)"
        status: pass
    human_judgment: false
  - id: D2
    description: "A real FUSE mount through run_mount shows mount.1.workers: 4 and no mount point or store path"
    requirement: RPT-02
    verification:
      - kind: integration
        ref: "scripts/docker-linux-test/run.sh cli-test fuse_mount_tests report_lists_the_live_mount --nocapture"
        status: pass
    human_judgment: false
  - id: D3
    description: "A real FSKit mount shows fuse.library: fuse-t and mount.1.backend: fskit, no private text"
    requirement: RPT-01
    verification:
      - kind: e2e
        ref: "scripts/macos-mount-test/report-check.sh (RESULT report-check: PASS)"
        status: pass
    human_judgment: false
  - id: D4
    description: "List form: two records give mounts: 2; stale records give 0; an unreadable lock with a record gives mounts: unknown; bad, oversize, unknown-schema, symlink and wrong-name files"
    verification:
      - kind: unit
        ref: "cargo test -p slicefs --lib -- ctl:: report::"
        status: pass
    human_judgment: false

status: complete
---

# Phase 58 Plan 04: mount record and mounts list Summary

**A mount that holds `ctl/mounted.lock` now writes `ctl/mount-<32 hex>.json` with its options as typed values. `slicefs report` lists every record while the lock is held (`mounts: N`, `mount.<i>.*`, 24 option keys), with no path, ref name, host or user name. The list form is ready for several mounts (Phases 60 and 61). A real FUSE mount in Linux Docker and a real FSKit mount on macOS show in the report; all phase gates pass.**

## Accomplishments

- `ctl.rs`: `MountRecord` with `schema: 1` and only typed values (serde enums with fixed words, numbers, flags; the FUSE option words and the version strings pass `token`/`fuse_word` at write and again at read). `write_mount_record` (name `mount-<32 hex>.json` from 16 random bytes, temp file with mode 0600 and `create_new`, then a rename), `rewrite_mount_record` (the same temp file and rename), `remove_mount_record`, `mount_records` (regular files with a record name, sorted, `O_NOFOLLOW`, at most 64 KiB; `unreadable` or `unknown-schema` for a bad file, never an error that stops the report). The module doc says how the record lives.
- `mount.rs`: `start` writes the record for each mount that took the `ctl/` locks, just before the request thread starts. The record has the ref kind that `start` resolved (branch, tag, pin, temp; never the name), the access, the FUSE options, the setup values of `StartArgs`, `branch: given|host`, `local_dir: given|default` and `pools: on|off|default`. `Started::record_run_facts` (pub) adds the workers and, on macOS, `backend: fskit` and the FUSE-T version; `run_mount` calls it after `start`. `Started::stop` removes the record before it drops the lock.
- `report.rs`: the mounts part reads the records while the lock is held. Each entry prints `mount.<i>.recorded` and the 24 keys of `MOUNT_KEYS` that it has. A held lock with no record gives `recorded: none` (renamed from `no` by review WR-06: also a mount that is starting or a record write that failed; a re-probe after the listing makes a mount that ended meanwhile `mounts: 0`); a folder that cannot be listed gives `mounts: unknown`. `mounts.scope: locked-only` stays (W1, W2).
- `scripts/macos-mount-test/report-check.sh` and the CI step `Report check (fskit)` after the large copy (5 min limit).

## Sample report of a live mount, macOS (FSKit)

From `report-check.sh` on this host at commit d614036f (debug build; `SLICEFS_BRANCH=main` is set by the script):

```text
report: 1
slicefs.version: 2.7.0
slicefs.commit: d614036f8c8e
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
env.set: SLICEFS_BRANCH
env.other: 0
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
stats.logical_bytes: 13
stats.unique_content_bytes: 13
stats.cas_bytes: 1351
stats.packs: 3
stats.file_dedup_ratio: 1.00
stats.overall_ratio: 0.01
stats.contents_unique: 1
stats.contents_shared_2: 0
stats.contents_shared_3plus: 0
stats.mounted: yes
mounts: 1
mounts.scope: locked-only
mount.1.recorded: yes
mount.1.slicefs_version: 2.7.0
mount.1.ref_kind: branch
mount.1.access: read-write
mount.1.fuse_options: fsname=slicefs,default_permissions,noatime,backend=fskit
mount.1.allow_other: no
mount.1.workers: 4
mount.1.workers_from: default
mount.1.wal_strategy: per-op
mount.1.commit_interval_secs: 30
mount.1.gc_interval_secs: 0
mount.1.zstd_level: 3
mount.1.dirty_budget_bytes: 67108864
mount.1.dirty_limit_bytes: 33554432
mount.1.dirty_idle_secs: 5
mount.1.dirty_expire_secs: 30
mount.1.meta_cache_bytes: 67108864
mount.1.tar: no
mount.1.temp: no
mount.1.force_takeover: no
mount.1.branch: given
mount.1.local_dir: default
mount.1.pools: default
mount.1.backend: fskit
mount.1.fuse_t_version: 1.2.9
```

## FSKit check output

```text
run dir: <scratch>/fskit-work/rpt-56467-939812097
  mounted
  report with the mount: rc=0
  (the report above)
  unmount: rc=0
  report after the unmount: rc=0
RESULT report-check: PASS
```

FUSE-T 1.2.9 with FSKit is installed on this host (`/usr/local/lib/libfuse-t-1.2.9.dylib`, `/Applications/fuse-t.app`), so the check ran (not skipped).

## Sample report of a live mount, Linux Docker (real FUSE)

`scripts/docker-linux-test/run.sh cli-test fuse_mount_tests report_lists_the_live_mount --nocapture` (no SKIP line; `run_mount` on a thread, `--workers 4`). The lines from `stats.mounted` on:

```text
fuse.library: fuser
fuse.version: 0.19.0
fuse.helper: fusermount
fuse.helper_version: 2.9.9
fuse.device: present
...
stats.mounted: yes
mounts: 1
mounts.scope: locked-only
mount.1.recorded: yes
mount.1.slicefs_version: 2.7.0
mount.1.ref_kind: branch
mount.1.access: read-write
mount.1.fuse_options: fsname=slicefs,default_permissions
mount.1.allow_other: no
mount.1.workers: 4
mount.1.workers_from: set
mount.1.wal_strategy: per-op
mount.1.commit_interval_secs: 30
mount.1.gc_interval_secs: 0
mount.1.zstd_level: 0
mount.1.dirty_budget_bytes: 67108864
mount.1.dirty_limit_bytes: 33554432
mount.1.dirty_idle_secs: 5
mount.1.dirty_expire_secs: 30
mount.1.meta_cache_bytes: 67108864
mount.1.tar: no
mount.1.temp: no
mount.1.force_takeover: no
mount.1.branch: host
mount.1.local_dir: default
mount.1.pools: default
```

## Phase gates

| Command | Exit | Time | Result |
|---------|------|------|--------|
| `scripts/storage-inventory.sh --gate` | 0 | < 1 min | unclassified=0 (ctl.rs is host-local; no new fs call in mount.rs or report.rs) |
| `scripts/time-inventory.sh --gate` | 0 | < 1 min | unclassified=0, unmarked=0 (no new time use) |
| `scripts/safety/unsafe-count.sh` | 0 | < 1 min | `UNSAFE files=37 tokens=174 result=ok` (no change) |
| `scripts/safety/clippy.sh` | 0 | 52 s | `CLIPPY os=Darwin toolchain=1.100.0 result=ok` |
| `cargo test -q --workspace` (macOS) | 0 | 1821 s | all passed |
| `scripts/docker-linux-test/run.sh all` | 0 | 580 s | workspace tests on Linux, the FUSE scripts and the format-11 fixture passed |
| `scripts/safety/coverage.sh` | 0 | 660 s | `COVERAGE tests workspace=95.55`, `COVERAGE floor=95.00 result=ok` (slicefs 94.43, slicefs-cli 92.99) |
| `scripts/macos-mount-test/report-check.sh` (debug build) | 0 | < 1 min | `RESULT report-check: PASS` |
| `git diff --quiet HEAD -- scripts/safety/coverage-floor.txt` | 0 | - | the floor is 95.00, no diff |

The long gates (macOS workspace tests, `run.sh all`, coverage) ran at cd905118. The later code commit d614036f changes only test code (`#[cfg(test)]` in report.rs and `report_tests.rs`); after it, `scripts/safety/clippy.sh` (result=ok), `cargo test -p slicefs --lib -- report::` (13 passed), `report_tests` on macOS and through `run.sh cli-test report_tests` (5 passed each), both inventories (exit 0) and the FSKit check (PASS, the sample above) ran again.

## TDD (Task 2)

- RED (commit df64e1e8): the record got all fields; `rewrite_mount_record` and `Started::record_run_facts` were stubs that did nothing, and `MOUNT_KEYS` had 3 keys. `cargo test -p slicefs --lib -- ctl:: report:: mount::tests::the_` exited 101: `a_record_is_rewritten_whole_and_removed` failed (`left: ... workers: None ...`, `right: ... workers: Some(4) ...`) and `two_records_render_as_two_mounts_and_stale_ones_as_none` failed (`the mount key list of the plan`, `left: 3`, `right: 24`). `report_lists_a_running_mount_without_private_data` failed on `mount.1.ref_kind`. The tests of the list reader (two records in name order, the bad files, the symlink, the wrong names) passed already in RED: Task 1 built the reader, as the plan orders. The classifier was not run (it refused the cargo format in 58-01).
- GREEN (commit 50b86450): all pass.
- REFACTOR: none.

## Deviations from Plan

### Auto-fixed Issues

**1. [Checker fix W1] The mounts part uses `ctl::mount_probe`, not `mount_live`**
- **Found during:** Task 1
- **Issue:** The key_links of the plan name `ctl::mount_live`, which turns an unreadable lock into "no mount".
- **Fix:** `mount_probe` (from 58-03); `Unknown` and a `ctl/` folder that cannot be listed give `mounts: unknown`. `the_mounts_part_keeps_an_unreadable_lock_apart` tests it with no record and with a record (a `mounted.lock` that is a symlink to itself); `mounts.scope: locked-only` is asserted with records in `two_records_render_as_two_mounts_and_stale_ones_as_none`.
- **Commit:** df7aa32d, d614036f

**2. [Rule 3 - Blocking] `StartArgs.pools`**
- **Found during:** Task 2
- **Issue:** The record must show the `pools` key of the App config, but `start` gets the services through `MountServices`, which has no config accessor.
- **Fix:** `StartArgs.pools: Option<bool>` (the record only); `cmd/mount.rs` fills it from `HostConfig.pools`. `crates/slicefs-cli/src/cmd/mount.rs` is not in the files of the plan.
- **Commit:** df64e1e8

**3. [Rule 3 - Blocking] `Prepared::dir()`**
- **Found during:** Task 1
- **Issue:** The `ctl/` folder of `Prepared` was private; the record must go into the same folder.
- **Fix:** `pub(crate) fn dir(&self) -> &Path`.
- **Commit:** df7aa32d

**4. [Rule 2 - Missing] The FUSE option words come from a mapping in mount.rs**
- **Found during:** Task 1
- **Issue:** fuser's `option_to_string` is crate-private.
- **Fix:** `option_word` maps each `MountOption` variant to its fuser name; a unit test covers every variant. `SessionACL::All` gives `allow_other`, `RootAndOwner` gives `allow_root`.
- **Commit:** df7aa32d, df64e1e8

**5. [Rule 1 - Bug in a test] Clippy `useless_vec` in a new ctl test**
- **Found during:** Task 2
- **Fix:** an array.
- **Commit:** 50b86450

**6. [Rule 2 - Missing] Typo paths in the failure-path test**
- **Found during:** the final check
- **Issue:** the failure-path test used only an existing empty folder.
- **Fix:** it also runs the report on a path that does not exist and on a regular file (text and JSON): exit 1, `store.status: no-store`, no path in stdout or stderr.
- **Commit:** d614036f

### Not done as the rules ask

- The two new warning lines of the mount (`cannot write the mount record into ctl/ ...`, `cannot add the workers to the mount record in ctl/ ...`) did not go through af:plain.

### Not proven by a test

These report values come from the code paths that the tests above do not reach; they are behavior by construction: `store.access: read-only` (an unknown ro_compat flag), `store.refused: no-header` and `rehash-copy`, and `store.format: none` (JSON `null`, a store with no header yet).

### Notes

- The record is written just before the request thread starts, not right after the FUSE config: both are after `prepare`, and this place has the `Started` value for the path.
- The macOS build of `run_mount` passes the FUSE-T version as `Some`; the Linux build passes `None` (a compile-time `#[cfg]`, so the Linux coverage run has no dead macOS line).

## Known Stubs

None.

## Threat Flags

None beyond the threat register of the plan: the new files are the record files in `ctl/` (T-58-12 to T-58-15 mitigations are in place and tested: typed fields, `create_new` + 0600 + rename, `O_NOFOLLOW` + regular files only, 64 KiB bound, read only under a held lock).

## Self-Check: PASSED

- FOUND: crates/slicefs/src/ctl.rs (`fn write_mount_record`, `fn rewrite_mount_record`, `fn remove_mount_record`, `fn mount_records`), scripts/macos-mount-test/report-check.sh, `report-check.sh` in .github/workflows/macos-mounts.yml (1 match)
- FOUND commits: df7aa32d, df64e1e8, 50b86450, cd905118, d614036f

