---
phase: 61-several-mounts-2
plan: 09
subsystem: report, ctl records, join thread, Linux check, help, docs
tags: [several-mounts, MULTI-08, R2, RPT-02, af:plain]
status: complete
requires:
  - phase: 61-08
    provides: multi-mount.sh with the root-list steps (the report step follows them)
provides:
  - slicefs report lists each mount whose own ctl/mount-<id>.lock is held (also a --read-only mount alone), and a record with no lock file while mounted.lock is held
  - the key mount.N.role (first, joined, alone; unknown otherwise)
  - the run facts in the record of a joined mount (workers, workers_from; macOS backend and FUSE-T version)
  - ctl::RoleWord, MountRecord.role, ctl::mount_records_by_id, ctl::mount_lock_ids
  - multi-mount.sh steps report-mounts, report-no-path, report-ro-alone
affects: [61-13]
actuals:
  tokens: 11578
  tasks: 2
  commits: 2
plan_head_before: 153dbd95c37983be66c0391bc1556ff3632389ae
plan_head_after: f26c22229283ba15c71d9c7cdf98e8b9f7d24830
tech-stack:
  added: []
  patterns:
    - "The report reads only lock IDs and lock probes (live_mount_locks, mount_lock_ids), never a lock body or a .ref link, so no path or ref name can reach it"
key-files:
  created: []
  modified:
    - crates/slicefs/src/report.rs
    - crates/slicefs/src/ctl.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs-cli/tests/report_tests.rs
    - scripts/docker-linux-test/multi-mount.sh
    - crates/slicefs-cli/src/cli.rs
    - docs/user/commands.md
    - docs/user/reporting-bugs.md
    - docs/user/reporting-bugs.facts
decisions:
  - "A record is listed when its own lock is held, or when it has no lock file while mounted.lock is held (a bare start); a held lock with no record is one entry `recorded: none`; a store process with no entry is one `recorded: none` (as before)"
  - "A record with no role (an older build) and a role word of another build read as `unknown`"
  - "MountJoiner gets workers_set, so the joined record says whether --workers set the count"
metrics:
  duration: 40 min (wall time, the Docker run included)
  completed: 2026-12-21
---

# Phase 61 Plan 09: One report entry for each mount, with its role Summary

`slicefs report` now lists each mount of the store on this machine that holds its own `ctl/mount-<id>.lock` (the first mount, each joined mount, and a `--read-only` mount alone, which was missing before), plus a record with no lock file while `ctl/mounted.lock` is held (a bare `start()` of a program that embeds SliceFS). Each entry has the new key `mount.N.role` (`first`, `joined`, `alone`), and a joined mount now has the run facts (`workers`, `workers_from`, on macOS `backend` and `fuse_t_version`). The report still has no path and no ref name (R2 wins over the "mount point" words of MULTI-08). `mounts.scope` stays `locked-only`, `REPORT_FORMAT` stays 1, the record `schema` stays 1.

## Tasks

| Task | Name | Commit | Files |
|---|---|---|---|
| 1 | One report entry for each live mount, with its role and run facts | 682fffa2 | report.rs, ctl.rs, mount.rs, report_tests.rs |
| 2 | The report beside several mounts on Linux; help and reporting-bugs.md | f26c2222 | multi-mount.sh, cli.rs, commands.md, reporting-bugs.md, reporting-bugs.facts |

## Tests

| Test | Result |
|---|---|
| report `each_mount_with_a_live_lock_is_listed_with_its_role` | pass: with no store process, a read-only record with a held lock is listed (`role: alone`) and a record with a free lock is not; with a store process, the first mount, a joined mount (`mount.3.workers: 4`) and a bare start (no lock file, `role: first`) are listed; a joined mount that ends between the probe and the listing (record, then lock) is no entry; a role word of another build and no role read `unknown`; no path in the text or the JSON |
| report `an_older_and_a_newer_record_read_field_by_field` | changed for R2: an older record (no role) now has `role: unknown` (comment names R2) |
| report `two_records_render_as_two_mounts_and_stale_ones_as_none` | `MOUNT_KEYS.len()` is 25 (was 24) |
| report `a_mount_that_ends_during_the_listing_is_no_mount`, `the_mounts_part_keeps_an_unreadable_lock_apart` | pass unchanged (WR-06 order and the unknown lock kept) |
| mount `each_mount_has_its_ref_link_while_it_runs` | extended: the record of the joined mount has `role: joined`, `workers: 1`, `workers_from: default` (macOS: `backend: fskit`, `fuse_t_version: 1.2.9`); the first mount has `role: first` |
| `cargo test -p slicefs --lib -- report:: ctl:: mount:: store_host::` | 170 passed |
| slicefs-cli `report_tests` | 8 passed; `report_has_no_private_data` and `report_json_has_no_private_data` unchanged; the mounted case checks `mount.1.role: first` (text and JSON) |

`grep -c 'pub const MOUNTS_SCOPE: &str = "locked-only";' crates/slicefs/src/report.rs`: 1. `cargo clippy -p slicefs -p slicefs-cli --all-targets -- -D warnings`: ok. Inventory gates: ok.

## Linux FUSE (`run.sh multi-mount`)

`RESULT multi-mount: PASS` (0 FAIL lines); `report-two-mounts: ok` kept. With A (main), B (b2, joined) and a joined `--read-only --follow-interval 0` mount of main:

```text
  report-mounts: ok
  report-no-path: ok
mounts: 3
mounts.scope: locked-only
mount.1.recorded: yes
mount.1.role: joined
mount.1.ref_kind: branch
mount.1.access: read-write
mount.1.workers: 4
mount.1.workers_from: default
mount.2.recorded: yes
mount.2.role: joined
mount.2.ref_kind: branch
mount.2.access: read-only
mount.2.workers: 4
mount.2.workers_from: default
mount.3.recorded: yes
mount.3.role: first
mount.3.ref_kind: branch
mount.3.access: read-write
mount.3.workers: 4
```

In step 5 (b), the `--read-only` mount of main alone: `report-ro-alone: ok` (`mounts: 1`, `mount.1.role: alone`, no path).

## macOS FSKit (`scripts/macos-mount-test/report-check.sh`, this host)

`RESULT report-check: PASS` with `mounts: 1`, `mounts.scope: locked-only`, `mount.1.recorded: yes`, `mount.1.role: first`, `mount.1.workers: 4`, `mount.1.backend: fskit`, `mount.1.fuse_t_version: 1.2.9`.

Docs: `docs-check.py commands --write target/debug/slicefs`, then `commands`: ok. `same-facts` (reporting-bugs.md), `pages`, both facts checks (reporting-bugs: 18 rows, R18 new; troubleshooting: ok), `selftest`, `inbound`, `index`: ok. `stale` on the pages of 61-07..09: 0 terms, except roots.md 3 and commands.md 4, the same counts as before this phase.

## Phase checks at the end of 61-09 (HEAD 843262f0)

- `run.sh smoke`: rc 0 (mt-linux, dedup-probe, roots-smoke, `RESULT multi-mount: PASS`, tag-cache, raw-names, tar-view, fixture-v11, `SELFTEST ok`, `quick-start: 9 commands run and compared, ok`). This is the first smoke run that exits 0 for 61-07 Task 1; the run at 7d31c9d7 stopped at the quick-start compare (61-07 deviation 1).
- `cargo test -p slicefs-cli --no-fail-fast`: 88 test results; one failure, `ctl_spool_tests::an_unreadable_server_lock_is_named`: it asserted an empty stderr of `root list` with `ctl/` as a file, but 61-08 gives one note there by plan. Fix commit 7567a1fb (a 61-08 fix): the test expects the one note; `ctl_spool_tests` 12 passed. Every other suite passed.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/commands.md | changed (generated from the report help in cli.rs) | yes | ok |
| docs/user/reporting-bugs.md | changed (the paragraph on the list of mounts) | yes | ok |

reporting-bugs.facts is a fact table (R4 changed, R18 new; line hints of R5, R6, R12), not prose.

## Deviations from Plan

**1. [Rule 2] A held own lock with no record** gives one `recorded: none` entry (a mount whose record write failed is still counted), and a store process with no entry at all keeps its one `recorded: none` entry (the old rule).

**2. [Rule 3] `ctl::mount_records`** has no production caller any more (the report uses `mount_records_by_id`); it is `#[cfg(test)]`.

**3. The report step uses the read-only mount of the root-list step.** The tag mount of that step is unmounted first, so the report sees exactly A, B and the read-only mount (`mounts: 3`).

**4. Known edge case (not new):** a stop removes the record, then the lock. If the record removal fails (its error is ignored, as before) and the lock file is then removed, the record has no lock file and counts as a bare start while `mounted.lock` is held, up to the next start of a store process (`prepare` removes it).

**5. TDD order:** the report tests were written together with the code.

## Known Stubs

None.

## Threat Flags

None. T-61-18: the report reads only lock IDs and probes and the typed records, never a lock body or a `.ref`; the RPT-02 tests pass unchanged; the Linux `report-no-path` step and the unit test check that no path of the run is in the output. T-61-19 accepted as planned (unknown words read `unknown`).

## Self-Check: PASSED

- Files: the nine modified files exist.
- Commits: 682fffa2, f26c2222 are ancestors of HEAD.
