---
phase: 52-format-11-fixture-and-stability-promise
plan: 03
subsystem: testing
status: complete
tags: [store-format, fixture, v2.6.0, compat, linux-fuse, ci]
requires:
  - 52-01 (fixture store-v11, MANIFEST, SHA256SUMS, fixture-list.py)
provides:
  - scripts/docker-linux-test/fixture-v11.sh (Linux FUSE check of the format-11 fixture)
  - run.sh mode fixture-v11; fixture-v11.sh in the smoke and all lines (CI on each PR)
affects: [52-04]
tech-stack:
  added: []
  patterns: [copy the fixture before a mount, one read-only mount per MANIFEST ref, sha256sum -c plus full listing compare]
key-files:
  created:
    - scripts/docker-linux-test/fixture-v11.sh
  modified:
    - scripts/docker-linux-test/run.sh
decisions:
  - "The fixture check runs in the Linux CI job through run.sh all (ci.yml unchanged)"
metrics:
  duration: 25m
  completed: 2026-12-16
actuals:
  tokens: 1400
  tasks: 2
  commits: 2
plan_head_before: 6692df53bb20dfe69b093e156e1a6e8f94426822
plan_head_after: 0b6a48413f4fb7f5e42203b5150421c7e0a39753
---

# Phase 52 Plan 03: Linux FUSE check of the format-11 fixture Summary

`fixture-v11.sh` copies the v2.6.0 fixture out of the read-only repo, checks the copy against SHA256SUMS, then mounts each MANIFEST ref read-only through the Linux kernel FUSE (`--root` for the tags `v1` and `fixture-clone`, `--read-only --branch` for `fixture`). For each ref it runs `sha256sum -c` over the regular files, compares the full listing with the MANIFEST block, and checks that a write is refused. `run.sh all` and `run.sh smoke` run it after `tar-view.sh`, so the Linux CI job runs it on each PR.

## Results

### `scripts/docker-linux-test/run.sh fixture-v11` (the Task 1 verify, foreground, `timeout 590`)

```
== fixture-v11: /src/crates/slicefs/tests/fixtures/store-v11
  sums: ok
  fixture sha256sum: ok
  fixture listing: ok
  fixture read-only: ok
  fixture unmount: ok
  v1 sha256sum: ok
  v1 listing: ok
  v1 read-only: ok
  v1 unmount: ok
  fixture-clone sha256sum: ok
  fixture-clone listing: ok
  fixture-clone read-only: ok
  fixture-clone unmount: ok
exit 0
```

CI sets `SLICEFS_WORKERS=4`, so the run was also made with `SLICEFS_WORKERS=4 run.sh fixture-v11`. This adds `--workers 4` to each mount, and the run gave the same 13 lines and exit 0. 52 s for the full run, with the build warm. Lines that end in `sha256sum: ok`: 3. Lines that end in `: FAIL`: 0. The warm-up run (`timeout 1500`, background) gave the same lines and exit 0. `git status --porcelain crates/slicefs/tests/fixtures` printed nothing after the runs.

### Negative run (by hand, not committed)

A scratch copy of the fixture dir had its MANIFEST changed in one line. The line is `data/added.txt` of the `v1` block (that sha256 is used only in `v1`), and the change is `3428719b…` → `0000000b…`. The copy was mounted at `/alt:ro` and the run used `FIXTURE_V11_DIR=/alt` with the `docker run … unshare -m --propagation private` command of the plan, under `timeout 300`:

```
== fixture-v11: /alt
  sums: ok
  fixture sha256sum: ok
  fixture listing: ok
  fixture read-only: ok
  fixture unmount: ok
data/added.txt: FAILED
  v1 sha256sum: FAIL
    7 sums lines, 7 regular files
sha256sum: WARNING: 1 computed checksum did NOT match
  v1 listing: FAIL
    2c2
    < data/added.txt  0000000b7688c78a0cc8ba4b9e80b4e464c815fbccfd4b20695a15ffcefc22af  6  100644
    ---
    > data/added.txt  3428719b7688c78a0cc8ba4b9e80b4e464c815fbccfd4b20695a15ffcefc22af  6  100644
  v1 read-only: ok
  v1 unmount: ok
  fixture-clone sha256sum: ok
  fixture-clone listing: ok
  fixture-clone read-only: ok
  fixture-clone unmount: ok
exit 1
```

The scratch copy was then deleted. After the deletion, `git status --porcelain crates/slicefs/tests/fixtures` printed nothing.

### Acceptance checks

- `git ls-files -s scripts/docker-linux-test/fixture-v11.sh`: mode `100755`.
- `grep -c 'sha256sum -c'`: 5. `FIXTURE_V11_DIR`: 2. `mapfile`: 2. `pkill|pgrep|killall`: 0.
- `grep -c '^  fixture-v11)' run.sh`: 1.
- `grep -c '/dk/tar-view.sh /target/debug/slicefs && /dk/fixture-v11.sh /target/debug/slicefs' run.sh`: 2 (smoke and all).
- The `*)` usage text contains `fixture-v11`. `bash -n` passes on both scripts.
- `git diff --quiet origin/develop -- .github/workflows/ci.yml`: exit 0.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | `ecc60542` | test(52-03): fixture-v11.sh, the Linux FUSE check of the format-11 fixture |
| 2 | `0b6a4841` | ci(52-03): run the format-11 fixture check in the smoke and all lines |

`commits: 2` is `git rev-list --count 6692df53..0b6a4841` and does not count the commit of this SUMMARY.

## Deviations from Plan

### Script details beyond the plan text (no change in scope)

- Each ref prints an extra line, `  NAME unmount: ok` or `FAIL`, from the `step` helper of `tar-view.sh`. The plan's `daemon-exit: FAIL` line prints only on a failure, as specified.
- The write probe also treats exit 137 as a FAIL, because 137 means a write that hung until the kill. The probe must also leave no file behind.
- When a mount fails, the script kills that daemon by PID and lazy-unmounts. This stops a slow daemon from mounting late on the mount point of the next ref.
- Detail lines (the counts, the `diff` output, the log tail) come after the `: FAIL` line, so each failure line ends exactly in `: FAIL`.
- The script prints a header line, `== fixture-v11: <dir>`, so the CI log shows where the check starts.

### Protocol

- The branch is `feature/52-03`, as the orchestrator assigned it. It is not in the `agent-*` namespace that the executor pre-commit allow-list expects. The commits were made there as instructed.
- STATE.md, ROADMAP.md and REQUIREMENTS.md were not changed, as instructed. FMT-01 is left for the orchestrator to mark.
- `run.sh smoke` and `run.sh all` were not run in full here. Their only change is the added `&& /dk/fixture-v11.sh …` call, which `run.sh fixture-v11` runs the same way. The CI job of the PR runs `all`.

## Known Stubs

None.

## Threat Flags

None. Mitigations T-52-06: every wait, read, `sha256sum -c`, listing, write probe and unmount is bounded, and the exit trap kills the daemon by PID. T-52-07: `--strict`, a sums count of one line per regular file (never 0), a full listing compare, and the negative run that exits 1.

## Self-Check: PASSED

- FOUND: scripts/docker-linux-test/fixture-v11.sh, scripts/docker-linux-test/run.sh
- FOUND commits (ancestors of HEAD): ecc60542, 0b6a4841
