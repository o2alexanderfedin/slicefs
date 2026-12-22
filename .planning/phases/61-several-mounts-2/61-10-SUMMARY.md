---
phase: 61-several-mounts-2
plan: 10
subsystem: macOS unmount watcher, FUSE-T server choice, FSKit host check, CI
tags: [several-mounts, MULTI-06, R5, IN-01, FSKit, unsafe-review]
status: complete
requires:
  - phase: 61-05
    provides: unmount of one mount point with no --store
  - phase: 61-06
    provides: the signal stop of several mounts
provides:
  - unmount::argv_of (macOS sysctl KERN_PROCARGS2, Linux /proc/<pid>/cmdline) and the safe parser procargs2_argv
  - fuse_t_servers_of and own_servers choose a FUSE-T server by its exact last argument
  - FSKit host script rounds for a mount point with a space, unmount-first-no-store, signal-all, signal-after-first-ended
  - the CI step limit of "Multi-mount check (fskit)" from the sum of the bounds (24 min)
affects: [61-13]
actuals:
  tokens: 8372
  tasks: 3
  commits: 3
plan_head_before: edd49aacac03c2e9db16f577338aef59595c468c
plan_head_after: eb66a3a51c5977eba65496804d0c9e53f7127753
tech-stack:
  added: []
  patterns:
    - "The ps text only names the candidate go-nfsv4 pids; the mount point comes from the real argv of the process, compared exactly"
key-files:
  created: []
  modified:
    - crates/slicefs/src/unmount.rs
    - crates/slicefs/src/fuset_watch.rs
    - docs/design/unsafe-review.md
    - scripts/macos-mount-test/multi-mount.sh
    - .github/workflows/macos-mounts.yml
    - scripts/storage-inventory.sh
decisions:
  - "The argv lookup is a parameter of fuse_t_servers_of and own_servers (the real reader in production, a table in tests); a pid whose argv cannot be read is not chosen"
  - "KERN_ARGMAX is the buffer size of the KERN_PROCARGS2 read; the buffer is cut to the size that the kernel wrote"
  - "FUSE-T mounts at a path with a space, so the main FSKit rounds use the space layout (MA = \"$W/p $MB\")"
metrics:
  duration: about 75 min (wall time, the CI run included)
  completed: 2026-12-22
---

# Phase 61 Plan 10: The FUSE-T server of a mount point by its exact argv, and the FSKit rounds of MULTI-06 Summary

On macOS, the unmount watcher of a root and `kill_processes_at_mountpoint` now choose the FUSE-T server (`go-nfsv4`) of a mount point by the exact last element of its argv, read through `sysctl` `KERN_PROCARGS2` (Linux: `/proc/<pid>/cmdline`). The old suffix match of the `ps` command line let the mount point `/w/p /w/q` choose the server of `/w/q` (R5, review IN-01, Pitfall 5). The FSKit host script now uses a mount point that holds a space and ends with ` <mount point of B>`, and it has three new rounds for MULTI-06 on macOS. The old binary fails the new layout at round 3; the new one passes on this host and on a GitHub macOS runner.

## Tasks

| Task | Name | Commit | Files |
|---|---|---|---|
| 1 | The FUSE-T server of a mount point by its exact last argument (R5) | c5d7db77 | unmount.rs, fuset_watch.rs, unsafe-review.md |
| 2 | FSKit host script rounds; the CI step limit | ec1037a0 | multi-mount.sh, macos-mounts.yml |
| 2 fix | The storage inventory classifies the `/proc/<pid>/cmdline` read | eb66a3a5 | storage-inventory.sh |
| 3 | The FSKit CI steps on a GitHub macOS runner | (this SUMMARY) | 61-10-SUMMARY.md |

## Tests (Task 1)

| Test | Result |
|---|---|
| `unmount::tests::the_procargs2_parser_gives_argv_or_none` | pass: argc 3 with `go-nfsv4`, `-x`, `/w/p /w/q` gives the three; an empty buffer, 2 bytes, a negative argc, an argc larger than the strings, no NUL end, no exec path end, padding only: none; each prefix of a good buffer: no panic |
| `unmount::tests::a_mount_point_with_a_space_chooses_only_its_own_server` | pass: `[/w/q]` chooses only 202, `[/w/p /w/q]` only 201, a trailing `/` on either side matches, a pid with no argv (203) is not chosen |
| `unmount::tests::the_argv_of_a_child_reads_back_with_a_spaced_last_argument` | pass on this host: `cat - 'x y'` (synchronized by an echoed line, so its exec is done) reads back 3 args, the last `x y`; the child ends by its pid |
| `unmount::tests::only_the_server_of_the_mount_point_is_selected`, `fuse_t_servers_of_skips_pids_that_are_not_one_other_process` | pass with an argv table |
| `fuset_watch::tests::only_the_own_server_of_the_mount_point_is_chosen` | pass; new case: `.../p .../b` chooses only its own server |
| `cargo test -p slicefs --lib -- unmount:: fuset_watch::` | 33 passed |
| `scripts/safety/unsafe-count.sh` | `UNSAFE files=37 tokens=180 result=ok` (unmount.rs 5 -> 7) |
| `scripts/safety/clippy.sh` | `CLIPPY os=Darwin toolchain=1.100.0 result=ok` |
| `storage-inventory.sh --gate`, `time-inventory.sh --gate` | ok (one new row: `argv_of` `/proc/` not-storage) |

## FSKit host script (Task 2, this host)

Space layout check by hand (2026-12-21): FUSE-T mounts a store at `<run>/p <run>/q-<n>`; mount(8) shows the whole path with the `/private` prefix, a file reads back, `slicefs unmount --store` ends the process with status 0. The `mounted` helper of the script now matches the whole path (` on <dir> (`, with or without `/private`), because the mount point of A ends with the path of B.

`SLICEFS=<new debug build> scripts/macos-mount-test/multi-mount.sh`: `RESULT multi-mount-fskit: PASS`, every line `ok`:

```text
  a-mounted / b-mounted / b-mounted-line: ok
  go-nfsv4 children: process A 2, process B 0
  servers / a-sha / b-sha / own-files / b-exit / a-sha-after-b / a-new-file / a-servers-after-b / a-exit: ok
  u-mounted / unmount-first-no-store / u-b-sha-after-a / u-b-new-file / u-b-exit / u-a-after-last-exit: ok
  sig-mounted / sig-b-exit / sig-a-exit / sig-a-final-commit / sig-a-alone-exit / sig-b-final-commit / sig-b-alone-exit / signal-all: ok
  first-mounted / first-b-exit / first-a-exit / signal-after-first-ended: ok
RESULT multi-mount-fskit: PASS
```

The same script with the binary of edd49aac (the suffix match): `FAIL: process A ended with the unmount of B`, `RESULT multi-mount-fskit: FAIL`. So the space layout proves R5 on FSKit.

Bounds: rounds 1-4 440 s, round 5 275 s, round 6 450 s, round 7 235 s: 1400 s; the EXIT trap 20 s: 1420 s. The step runs the binary of "Build slicefs (release)" (no build in the step: 0 s). `timeout-minutes: 24` (1420 s rounded up), with the sum in the step comment.

## FSKit CI (Task 3)

- Run: https://github.com/o2alexanderfedin/slicefs/actions/runs/50951781071 (workflow_dispatch on `gsd/phase-61-several-mounts-2`, `versions=1_85_0`, `skip_tree=true`)
- SHA: eb66a3a51c5977eba65496804d0c9e53f7127753 (the pushed HEAD)
- "Report check (fskit)": success, 4 s
- "Multi-mount check (fskit)": success, 18 s (limit 24 min)
- "Build slicefs (release)": 104 s; "Large copy (fskit)": 59 s
- The Boost round trip was cancelled after both checks concluded (not a gate of this phase).
- The step log of the runner: `RESULT report-check: PASS`; `unmount-first-no-store: ok`, `signal-all: ok`, `signal-after-first-ended: ok` and every `-exit: ok` line of the rounds; `RESULT multi-mount-fskit: PASS`.

## Full slicefs-cli test set before 61-10 (orchestrator request)

At edd49aac (after fix 7567a1fb): one cargo run per target, each under 580 s: lib and bins, 82 test files, the doc tests, `crash_inproc` and the two examples. Every run exit 0; `ctl_spool_tests` 12 passed (the failure of the 61-09 run is gone). No flake seen.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/design/unsafe-review.md | changed (new entry: `sysctl` in the macOS `argv_of`; count line) | yes | ok |

## Deviations from Plan

**1. [Rule 1 - Bug] The `mounted` helper of the FSKit script matched a substring of the mount table.** With the space layout, `mounted "$MB"` would also match the line of A (whose path ends with the path of B). It now matches ` on <dir> (` exactly, with or without `/private` (mount(8) showed the `/private` form on this host). Commit ec1037a0.

**2. [Rule 3] Storage inventory.** The Linux `argv_of` reads `/proc/<pid>/cmdline`; the row takes the class of the `zombie` and `open_files` reads of the same file (not-storage). Commit eb66a3a5.

**3. The alone mounts of round 6 use new mount point names** (FSKit host tests use fresh names); the plan named no folder.

**4. The plan's `/bin/sh -c 'sleep 30' 'x y'` child became `cat - 'x y'`** with an echoed line as the sync: no sleep, and the read happens after the exec of the child.

## Known Stubs

None.

## Threat Flags

None. T-61-20: exact last-argument match, only children of this process in the watcher, tested with the space layout on FSKit (host and runner). T-61-21: `KERN_ARGMAX` cap, the buffer cut to the size the kernel wrote, a safe parser with bad-blob tests, review entry in unsafe-review.md.

## Self-Check: PASSED

- Files: the six modified files exist.
- Commits: c5d7db77, ec1037a0, eb66a3a5 are ancestors of HEAD.
