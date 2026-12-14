---
phase: 51-distribution-and-the-real-release
plan: 08
subsystem: docs
tags: [docs, install, release, homebrew, deb, rpm, docker, rel-06]
status: complete
requires: [51-06, 51-07]
provides:
  - docs/user/install.md (install guide for every channel)
  - the row of the install page in docs/user/README.md
  - the README link, the brew-install.yml CI row, the packages and the image in Releases
  - docs/design/release-pipeline.md with dist, image-push, R11, R12, 13 files and the recovery cases
affects: [51-09, 51-10, 51-11]
tech-stack:
  added: []
  patterns: [Docker commands of the page run as written before the PR]
key-files:
  created:
    - docs/user/install.md
  modified:
    - docs/user/README.md
    - README.md
    - docs/design/release-pipeline.md
    - scripts/docs-check.py
decisions:
  - "Every Docker command on the install page has --branch NAME: each container has its own host name, so the branch of this host differs per container"
  - "The page recommends docker stop (SIGTERM, fixed by #606/PR #609) and names #607 and #608 as known limits"
  - "--ignore-missing in the sha256sum and shasum commands, so a user can check only the files that they downloaded"
metrics:
  completed: 2026-12-14
estimate:
  tokens: 75000
  tasks: 3
actuals:
  tokens: 6210    # chars/4 over the diff acf17681..d44b3771 (24840 chars)
  tasks: 2
  commits: 2
plan_head_before: acf17681e32278e3b118528bd89540c88f8c2e0d
plan_head_after: d44b3771
requirements-completed: []
---

# Phase 51 Plan 08: Install docs for v2.6 Summary

A new user page `docs/user/install.md` gives the install steps of each channel (Homebrew, `.deb`, `.rpm`, the Docker image, the archives) and the checks of the files. The README and the pipeline design page now describe the distribution jobs, the push job, the write rules and the recovery cases.

## PR

- PR #610 (`docs/51-08-install` into `develop`). Task 3 (merge) belongs to the orchestrator. Merge SHA: open.

| Commit | Message |
|---|---|
| d90764d8 | docs(51-08): install guide for Homebrew, packages, image and archives (#162, #192, #193, #194) |
| d44b3771 | docs(51-08): README and pipeline page for the distribution channels |

`actuals.commits: 2` = `git rev-list --count acf17681..d44b3771` (before this SUMMARY commit).

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/install.md | new page | yes | ok |
| docs/user/README.md | table row | yes | ok |
| README.md | link, CI row, release lines | yes | ok |
| docs/design/release-pipeline.md | rewrite of sections | yes | ok |

Drafts are in `<worktree>/target/docs-draft/` (not committed): `install.md`, `user-README.md`, `README.md`, `release-pipeline.md`. Each `python3 -I scripts/docs-check.py same-facts DRAFT FINAL` printed `same-facts: ok`.

## New FLAGS_OTHER entries

| Flag | Tool |
|---|---|
| `--cask` | brew install |
| `--rm` | docker run |
| `--device` | docker run |
| `--cap-add` | docker run |
| `--security-opt` | docker run |
| `--ignore-missing` | sha256sum and shasum |
| `--failed` | gh run rerun |

`python3 -I scripts/docs-check.py selftest`: `SELFTEST ok`.

## docs-check outputs

```
$ python3 -I scripts/docs-check.py pages README.md docs/user/install.md docs/user/README.md docs/design/release-pipeline.md
pages: ok
$ python3 -I scripts/docs-check.py inbound docs/user/install.md docs/design/release-pipeline.md
inbound: ok
$ python3 -I scripts/docs-check.py selftest
SELFTEST ok
```

Acceptance greps: `xattr -d com.apple.quarantine` in install.md 1; the tap command 2; `--cap-add SYS_ADMIN` 2; `install.md` in docs/user/README.md 1; `docs/user/install.md` in README.md 2; `No release is published yet` in README.md 1; `brew-install.yml` in README.md 1; `image-push` in release-pipeline.md 8.

## Live check of the Docker commands

The Docker commands of the install page ran as written in OrbStack (x86_64). The image came from `scripts/release/image/Dockerfile` with a release build of `slicefs-cli` (features `s3`) of `acf17681`; local tag `51-08-slicefs:amd64` in place of `ghcr.io/o2alexanderfedin/slicefs:vX.Y.Z`. No `--security-opt` (the OrbStack kernel has no AppArmor).

```
== --version
slicefs 2.6.0
== volume + seed
seed rc=0
== mount
mounted=1 after 1s
hello.txt
seed.bin
write rc=0
== host view (expect no mount on the host side)
0
== docker stop (default timeout)
stop rc=0 after 0 s
exit=0
Signal 15: unmount, then a final commit.
SliceFS unmounted.
== stats after stop
Logical bytes    : 195.34 KiB (200025 bytes)
Mounted          : no
== a new container reads the file
written 1797262537
stop2 rc=0 after 0 s
exit=0
Mounted          : no
```

The stop came 10 s after the mount, inside the first 40 s of the container (the OrbStack case of #606). `docker stop` with its default timeout exited 0. The image, the containers and the volumes of the check were removed after it.

An earlier attempt showed the branch problem: a seed and a mount in two containers with no `--branch` used two branches (`branch 719cceabf3aa has no commit`). The page tells the user to give `--branch NAME` to each command.

`xattr -d` and `xattr -r -d com.apple.quarantine` ran on a test file on macOS (exit 0). `--ignore-missing` works with `shasum` on macOS and with `sha256sum` in `debian:12`.

## Local gates

- `bash scripts/release/selftest.sh`: `SELFTEST ok files=28` (the gate `workflow-structure` and the README check of `make-notes.sh` pass).
- No change under `crates/`: no cargo test, no `scripts/storage-inventory.sh --gate`.

## Deviations from Plan

1. Install page, Docker section: every command has `--branch main`, and a section explains why. The plan did not name this. Without it, a mount in a new container shows an empty branch.
2. Install page: `docker stop` is the stop method, with #607 and #608 as known limits (orchestrator instruction after #606).
3. Install page: the Homebrew text says that `brew install` gives a release only after its formula is on `main` (orchestrator instruction, D-03, Q-4).
4. Install page: the checks use `--ignore-missing`, so a user does not need all release files. Added to `FLAGS_OTHER`.
5. Design page: the recovery for `image-push` names `gh run rerun RUN_ID --failed`, so `--failed` is in `FLAGS_OTHER`. It also says that the image artifacts are kept for 7 days (`retention-days: 7` in `release-dist.yml`).
6. README: the sentence that lists the release files now also names the four packages (it was wrong after 51-06).
7. The SUMMARY is committed on the PR branch, not copied into the main checkout (orchestrator instruction). STATE.md, ROADMAP.md and REQUIREMENTS.md are not changed: the orchestrator owns them in this phase, as in 51-03, 51-06 and 51-07.
8. The PR check wait runs in the background; the result is in the final report of this run, not here.

## Known Stubs

None.

## Threat Flags

None. T-51-25: the page gives only `--device /dev/fuse --cap-add SYS_ADMIN` and the AppArmor option for AppArmor hosts.

## Self-Check: PASSED

- `docs/user/install.md`, `docs/user/README.md`, `README.md`, `docs/design/release-pipeline.md`, `scripts/docs-check.py` exist on the branch.
- Commits d90764d8 and d44b3771 are ancestors of HEAD and pushed.
