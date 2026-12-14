---
phase: 51-distribution-and-the-real-release
plan: 03
subsystem: release
tags: [release, packaging, deb, rpm, nfpm, REL-06]
status: complete
requires: [51-01]
provides: [scripts/release/packages.sh, scripts/release/packaging/nfpm.yaml, scripts/release/test-package.sh]
affects: [51-06]
tech-stack:
  added: [nfpm v2.49.0 (pinned Linux binary, sha256-checked download)]
  patterns: [one env-expanded nfpm config; per-entry "packager:" for the zsh path; stub tool in testdata for the offline self-test]
key-files:
  created:
    - scripts/release/packages.sh
    - scripts/release/packaging/nfpm.yaml
    - scripts/release/test-package.sh
    - scripts/release/testdata/packages/nfpm
    - scripts/release/testdata/packages/Cargo.toml
  modified: []
decisions:
  - "nfpm does not expand env vars in the field that rpm requires; packages.sh writes the Cargo.toml value into a temp copy of nfpm.yaml (charset-checked)"
  - "zsh completion per format with per-entry packager: deb|rpm instead of overrides.<fmt>.contents"
  - "packages.sh refuses any metadata value with '@' (Q-6: no email)"
metrics:
  completed: 2026-12-13
  tasks: 2 of 3 (Task 3 is the orchestrator merge)
actuals:
  tokens: 4560    # chars/4 over the diff 0d711ff7..d41070c6
  tasks: 2
  commits: 3
plan_head_before: 0d711ff7d8c4030986f205ddfc47591baa0c7592
plan_head_after: d41070c6931dc9be8e6e303d06836603d5b8d3e3
---

# Phase 51 Plan 03: .deb and .rpm packages Summary

The two glibc release archives become four packages (deb and rpm, x86_64 and aarch64) with a sha256-pinned nfpm v2.49.0; all four install, run and uninstall in clean Debian 12, Ubuntu 22.04/24.04, Fedora 45 and Rocky 9 containers.

PR: #598 (`feature/51-03-packages`, head `d41070c6`). Merge SHA: not yet (Task 3, orchestrator).

## nfpm pin check (Task 1 step 1)

From `https://github.com/goreleaser/nfpm/releases/download/v2.49.0/checksums.txt`, equal to the pin:

```
d4eee71839e92c68cbd3b101640bad32d2856fc551acae0635be9118e48c9d9c  nfpm_2.49.0_Linux_arm64.tar.gz
2afaa5ffb5e3493402e31e7c67a5a1fb42133e3f66fc315ca0051934125561c7  nfpm_2.49.0_Linux_x86_64.tar.gz
```

## Inputs

Artifacts `pkg-linux-x86_64-gnu` and `pkg-linux-aarch64-gnu` of run 48741227686 (version `v0.1.0`). Measured `MIN_GLIBC`: x86_64 `2.34`, aarch64 `2.34`. Packages built by `packages.sh` in a `debian:12` container (real nfpm download path, pin check passed): `PACKAGES ok version=v0.1.0 files=4`.

## Task 1 evidence (x86_64 .deb, debian:12)

`dpkg -L slicefs` (the 20 `man1/slicefs-*.1.gz` sub-command pages left out here):

```
/usr/bin/slicefs
/usr/share/bash-completion/completions/slicefs
/usr/share/fish/vendor_completions.d/slicefs.fish
/usr/share/man/man1/slicefs.1.gz
/usr/share/zsh/vendor-completions/_slicefs
stat /usr/bin/slicefs: root:root 755
slicefs --version: slicefs 0.1.0
fusermount3 version: 3.14.0
```

`dpkg-deb -f ... Maintainer` -> `o2alexanderfedin`. `PKG ok file=slicefs-v0.1.0-linux-x86_64.deb image=debian:12`.

## Red output (Task 2 step 1, commit cb4af0b6)

`SELFTEST FAILED: packages.sh 14 of 34 cases` — the rpm paths, the aarch64 paths, the four-file count, amd64-then-arm64 order, the rc aarch64 rpm, "no aarch64 archive" (exit 0, want 1) and "failed cases wrote no package". Green after d41070c6: `SELFTEST packages.sh ok cases=34`.

## Clean-container tests (10 of 10)

```
PKG ok file=slicefs-v0.1.0-linux-x86_64.deb image=debian:12
PKG ok file=slicefs-v0.1.0-linux-x86_64.deb image=ubuntu:22.04
PKG ok file=slicefs-v0.1.0-linux-x86_64.deb image=ubuntu:24.04
PKG ok file=slicefs-v0.1.0-linux-x86_64.rpm image=fedora:45
PKG ok file=slicefs-v0.1.0-linux-x86_64.rpm image=rockylinux:9
PKG ok file=slicefs-v0.1.0-linux-aarch64.deb image=debian:12
PKG ok file=slicefs-v0.1.0-linux-aarch64.deb image=ubuntu:22.04
PKG ok file=slicefs-v0.1.0-linux-aarch64.deb image=ubuntu:24.04
PKG ok file=slicefs-v0.1.0-linux-aarch64.rpm image=fedora:45
PKG ok file=slicefs-v0.1.0-linux-aarch64.rpm image=rockylinux:9
```

Fedora pinned at 45 (`fedora:latest` -> "Fedora release 45 (Forty Five)"). Rocky 9.9, glibc 2.34. aarch64 ran under emulation (OrbStack on an x86_64 host).

## Depends and Requires

```
dpkg-deb -I (both arches): Depends: fuse3, libc6 (>= 2.34)
rpm -qp --requires (both arches): fuse3, glibc >= 2.34 (+ rpmlib internals)
rpm -qp: Packager o2alexanderfedin, URL https://github.com/o2alexanderfedin/slicefs, Vendor empty, Arch x86_64 / aarch64
```

No `@` in the `dpkg-deb -I` / `rpm -qip` output of the four files (grep count 0). No `scripts:` in nfpm.yaml; `rpm -qp --scripts` empty.

## Assumptions

- A8: held. `arm64` becomes rpm `aarch64`; `-t` takes the exact file name; nfpm does not gzip man pages (packages.sh does, `gzip -9n`).
- A9: held. `rockylinux:9` has glibc 2.34 and `fuse3` in its repos.
- A13: held. zsh `vendor-completions` (deb) and `site-functions` (rpm) install; bash and fish paths as planned.

## Deviations from Plan

1. [Rule 1 - Bug] nfpm v2.49.0 expands env vars only in some fields (source `nfpm.go` `expandEnvVars`): not in the field that rpm requires, and in `contents` only with `expand: true`. Fix: `expand: true` on every content entry; `packages.sh` writes the `[package]` value into a temp copy of `nfpm.yaml` in place of `__PKG_RPM_FIELD__`, after a charset check. The stub logs that line, and a self-test case checks it.
2. zsh path per format uses per-entry `packager: deb|rpm` in `contents`, not `overrides.<fmt>.contents` (avoids a merge-vs-replace question). `overrides` still holds the per-format `depends`.
3. `test-package.sh` got its rpm path already in Task 1 (one script for both). It checks `slicefs-mount.1.gz` besides `slicefs.1.gz`. Env `TEST_PKG_NAME` names the container (51-03-* prefix rule).
4. Extra self-test cases: a metadata value with `@` is refused; `authors` and keys of other sections are not read. 34 cases in total.
5. Not done here: Task 3 (merge) belongs to the orchestrator; STATE.md and ROADMAP.md not touched (owner rule for this run).

## Self-Check: PASSED

- Files exist on `feature/51-03-packages`; commits d355fe02, cb4af0b6, d41070c6 are ancestors of HEAD and pushed.

## Gates and PR state

- `bash scripts/release/selftest.sh`: `SELFTEST ok files=25` on the Mac (bash 3.2 and bash 5) and in the `slicefs-fusetest` image; `packages.sh --self-test`: `SELFTEST packages.sh ok cases=34`.
- `gh pr checks 598` exit 0 at `d41070c6` (runs 49233105842 and 49233105911).
- Open gate: the PR head does not contain the current `develop`. `develop` got PR #592 (`e9dafdc1`, `.planning/` docs only, no overlap with `scripts/release/`) after the branch point. Before the merge: merge `origin/develop` into the branch (executor, on request), push, wait for green checks.
- Merge SHA: open (Task 3, orchestrator).
- Not covered by a real nfpm run: a version with a `-pre` part (`v1.2.3-rc.1` ran only against the stub).
