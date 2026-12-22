---
phase: 61-several-mounts-2
plan: 08
subsystem: root list, pin list, Linux check, help, docs
tags: [several-mounts, MULTI-07, E2, af:plain]
status: complete
requires:
  - phase: 61-07
    provides: ctl::live_mounts and the ctl/mount-<id>.ref links; E4 (every mounted branch is a ref)
provides:
  - the MOUNT column of root list and pin list, and the JSON key `mounts` (schema stays 2)
  - roots::mounts_here (the mounts of this machine; a read error is a note, no failed list)
  - multi-mount.sh steps root-list-mounts, root-list-mounts-json, root-list-after-b
affects: [61-11, 61-13]
actuals:
  tokens: 7591
  tasks: 2
  commits: 3
plan_head_before: d1c61d820fdd3fa3e74bddebc7d77521fbfbab36
plan_head_after: 5e798505ddafd3b4304d472c3279beae5b8f7c90
tech-stack:
  added: []
  patterns:
    - "print_refs prints the lines of ref_lines, so a test reads the table and the JSON with no stdout capture"
key-files:
  created: []
  modified:
    - crates/slicefs/src/roots.rs
    - crates/slicefs/src/pins.rs
    - crates/slicefs/src/ctl.rs
    - scripts/docker-linux-test/multi-mount.sh
    - crates/slicefs-cli/src/cli.rs
    - docs/user/commands.md
    - docs/user/roots.md
    - README.md
decisions:
  - "A link joins its ref by ref ID when it has one, else by engine name; the mounts of a ref are sorted by the printable mount point"
  - "A live lock whose body or link does not read is not shown in MOUNT (it cannot be joined to a ref)"
metrics:
  duration: 35 min (wall time, the Docker run included)
  completed: 2026-12-21
---

# Phase 61 Plan 08: The MOUNT column of root list Summary

`slicefs root list` (and `pin list`) now has a `MOUNT` column between `FLAGS` and `PROPS`: the mount points of each ref on this machine, also of a tag, a pin and a `--read-only` mount, `-` for none. Each JSON row has `mounts` (`mountpoint`, `access`); the JSON `schema` stays 2, and `mounted` keeps its meaning (a writer holds the lease, also on another machine). The rows come from the live `ctl/mount-<id>.lock` files and their `.ref` links of 61-07.

## Tasks

| Task | Name | Commit | Files |
|---|---|---|---|
| 1 | The MOUNT column and the `mounts` key | 8b3a5d93 | roots.rs, pins.rs, ctl.rs |
| 2 | `root list` beside several mounts on Linux; help and docs | f2035740 | multi-mount.sh, cli.rs, commands.md, roots.md, README.md |

The measured range d1c61d82..5e798505 has 3 commits: the two of this plan and the SUMMARY commit of 61-07 (5e798505), made between them.

## Tests

| Test | Result |
|---|---|
| roots `the_mount_column_shows_the_mount_points_of_this_machine` | pass: header words `... WRITER FLAGS MOUNT PROPS`; branch a `/m/a, /m/ro`; tag base `/m/t\u{1b}x` (printable) and no `mounted`; b `-` (its link has a free lock); JSON `mounts` with access, `[]` for b, `schema` 2; `pin list` has the same columns and `mounts`; after the release a shows `-` |
| roots `a_lease_with_no_local_mount_shows_no_mount_point` | pass: a writer of b with no lock in `ctl/` shows `mounted` and MOUNT `-`; JSON `mounted: true`, `mounts: []` |
| `cargo test -p slicefs --lib -- roots:: pins:: ctl::` | 42 passed |
| slicefs-cli root_commands_tests, pin_expiry_tests, mount_roots_tests | 11, 14, 21 passed (no suite compares the whole table; mount_roots_tests checks WRITER before FLAGS, still true) |

`grep -c '"MOUNT"' crates/slicefs/src/roots.rs`: 8 (1 in the code). `JSON_SCHEMA`: 2. `cargo clippy -p slicefs -p slicefs-cli --all-targets -- -D warnings`: ok.

## Linux FUSE (`run.sh multi-mount`)

`RESULT multi-mount: PASS` (0 FAIL lines). The table with A (main), B (b2), a tag mount of base and a `--read-only` mount of main:

```text
ID          KIND    NAME  TARGET        PARENT        CREATED               EXPIRES  WRITER        FLAGS    MOUNT                                    PROPS
01a29b3b00  tag     base  28cad9dc6b96  -             2026-12-22T00:51:04Z  -        -             -        /tmp/multi-mount/tag                     -
01a29b3b02  branch  main  a10f0309dd92  01a29b3b008c  2026-12-22T00:51:05Z  -        feaef215c604  mounted  /tmp/multi-mount/a, /tmp/multi-mount/ro  -
01a29b3b05  branch  b2    24c18abdd4f3  01a29b3b008c  2026-12-22T00:51:06Z  -        9d2dce794bc1  mounted  /tmp/multi-mount/b                       -
01a29b3b1   branch  b9    eed74dc04068  -             2026-12-22T00:51:12Z  -        -             -        -                                        -
  root-list-mounts: ok
  root-list-mounts-json: ok
{"name":"base","mounted":false,"mounts":[{"mountpoint":"/tmp/multi-mount/tag","access":"read-only"}]}
{"name":"main","mounted":true,"mounts":[{"mountpoint":"/tmp/multi-mount/a","access":"read-write"},{"mountpoint":"/tmp/multi-mount/ro","access":"read-only"}]}
{"name":"b2","mounted":true,"mounts":[{"mountpoint":"/tmp/multi-mount/b","access":"read-write"}]}
{"name":"b9","mounted":false,"mounts":[]}
```

After `unmount --store` of B (step 3): `root-list-after-b: ok` (b2 MOUNT `-`, `mounts: []`, `mounted: false`; main `/tmp/multi-mount/a`). The run is of the working tree with both tasks of this plan (before their commits), so it also ran the 61-07 steps (`new-branch-is-a-ref: ok`).

Docs: `docs-check.py commands --write target/debug/slicefs`, then `commands`: ok. `pages` on roots.md, README.md, commands.md; both facts checks: ok. `grep -c MOUNT docs/user/roots.md`: 3.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/commands.md | changed (generated from the root list help in cli.rs) | yes | ok |
| docs/user/roots.md | changed (the example table, the FLAGS and MOUNT rows, the JSON keys, pin list) | yes | ok |
| README.md | changed (the root list example output only: the MOUNT column) | yes | ok |

Only console output changed in this page; real output stays out of af:plain (61-07 Task 2), so no rewrite ran on it. `yes` marks that the af:plain rule holds for the page; `same-facts` ran on the before and after text.

## Deviations from Plan

**1. [Rule 2] README.md.** Its `root list` example had the old header; it gets the MOUNT column (output only, no prose).

**2. The ctl.rs dead-code allows** of `live_mount_locks` and `live_mounts` are removed (both now have a production caller). `ctl_dir_of` keeps its allow (only a test uses it).

**3. TDD order:** the roots tests were written together with the code.

**4. [Rule 1] Found after the plan, fixed in 7567a1fb:** `ctl_spool_tests::an_unreadable_server_lock_is_named` asserted that `root list` prints nothing on stderr when `ctl` is a file. `root list` now gives one note there (the MOUNT column cannot be read), as this plan says. The test expects that note. The CLI suites of this plan did not include ctl_spool_tests; the full `cargo test -p slicefs-cli` run at the end of 61-09 found it.

## Known Stubs

None.

## Threat Flags

None. T-61-16: the mount points go through `printable` in the table and the JSON (test with a control character). T-61-17 accepted as planned: the paths are of this machine and user; `report` never prints them (61-09).

## Self-Check: PASSED

- Files: the eight modified files exist.
- Commits: 8b3a5d93, f2035740 are ancestors of HEAD.
