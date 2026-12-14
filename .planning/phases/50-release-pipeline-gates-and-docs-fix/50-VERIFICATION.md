---
phase: 50-release-pipeline-gates-and-docs-fix
verified: 2026-12-14T16:30:27Z
status: passed
score: 5/5 criteria verified (criterion 4: the publish step runs for the first time in plan 51-10)
verified_code: "origin/develop e0009446b635131531d0cab2f714874222362633 (merge of PR #610), the head of the D-12 dry run of plan 51-09"
evidence_run: 49330374603
---

# Phase 50: Release pipeline, gates and docs fix: Verification

**Phase goal:** A run of `release.yml` builds, checks and keeps a full set of release files as workflow artifacts in a dry run, with no tag and no release object. The docs have no stale line.

**Evidence:** the D-12 gate dry run of plan 51-09. It is a full dispatch run of `release.yml` in mode dry-run on `develop`, version `v2.6.0`:

- Run 49330374603, attempt 1, head `e0009446b635131531d0cab2f714874222362633` (the `develop` head, with #609 and #610), conclusion `success`, 2026-12-14 16:06 to 16:26 UTC.
- `scripts/release/dry-run.sh develop --version v2.6.0 --expect success` exit code 0. Last line (the evidence folder is local):
  `DRYRUN ok run=49330374603 sha=e0009446b635131531d0cab2f714874222362633 conclusion=success releases=unchanged tags=unchanged write-jobs=skipped`
- 39 jobs `success`, 4 jobs `skipped` (`draft`, `tag`, `publish`, `image-push`), no other conclusion.

## Criteria (ROADMAP Phase 50)

| # | Criterion | Status | Evidence (run 49330374603) |
|---|---|---|---|
| 1 | A dry run builds a macOS universal binary, static musl binaries and glibc binaries for x86_64 and aarch64, and states the minimum glibc. Each archive has the binary, README, shell completions and a man page. `SHA256SUMS` covers all files and verifies. | VERIFIED | Jobs `linux / linux-x86_64-gnu`, `linux-aarch64-gnu`, `linux-x86_64-musl`, `linux-aarch64-musl`, `macos / build-arm64`, `build-x86_64`, `universal`: success. Step "The binary is static (musl)": success on both musl legs. Step "Minimum glibc (gnu)": `MINGLIBC 2.34` on both gnu legs; the notes say "It needs glibc 2.34 or later". `tar tzf` of each of the 5 archives: `slicefs`, `README.md`, `completions/_slicefs`, `completions/slicefs.bash`, `completions/slicefs.fish`, `slicefs.1` and 23 pages in `man/`. Artifact `dist`: 13 files, the list is equal to `manifest.sh v2.6.0`; `shasum -a 256 -c SHA256SUMS`: 12 of 12 lines OK (`SHA256SUMS` does not list itself). |
| 2 | The run stops when the tag, `Cargo.toml` and `slicefs --version` differ, and when `cargo audit` finds a known advisory. A Linux mount smoke test of the release binary passes before upload. | VERIFIED | This run: job `check`, step "The tag matches the version of every workspace crate": `VERSION tag ok version=v2.6.0`. Job `audit`: step "The audit fails on a planted vulnerable lock": `AUDIT planted ok: cargo audit fails on the planted lock`; step "The audit passes on Cargo.lock": `AUDIT gate ok: 0 vulnerabilities in Cargo.lock`. Mount smoke before the upload step of each leg: "Mount smoke of the shipped binary in Debian" success on all 4 Linux legs (gnu: `SMOKE ok image=debian allocator=glibc version=v2.6.0`), "in Alpine (musl)" success on both musl legs; `macos / mount-smoke` success. `slicefs --version` of the shipped binary: `check-binary.sh` runs in the Linux mount smoke (`smoke-linux.sh`, all 4 Linux legs: success) and in the step "Check the shipped binary" of `macos / test-arm64` and `macos / test-x86_64` (success). A green run does not show the stop. Version stop: run 48494366936 (50-01, `--version v0.1.1`) failed in `check`; the self-tests of `check-version.sh` and `check-binary.sh` have the failure cases (job `tests / Release scripts (self-tests)`: success). Advisory stop: the planted-lock step above makes `cargo audit` fail on a known advisory in each run. |
| 3 | The run makes `safety-reports-vX.Y.Z.tar.gz`, `SAFETY-REPORT.md`, a CycloneDX SBOM and build provenance attestations that a user can verify. | VERIFIED | `dist` has `safety-reports-v2.6.0.tar.gz`, `SAFETY-REPORT.md` and `slicefs-v2.6.0.cdx.json` (jobs `reports / safety-report`, `reports / sbom`: success). Job `attest`: success. `gh attestation verify <file> -R o2alexanderfedin/slicefs`: 9 of 9 verified (the 5 archives, the 2 `.deb` and the 2 `.rpm` files). The safety jobs `tsan`, `kani`, `model`, `miri`, `deadlock`, `coverage`, `clippy-macos`, `clippy-linux`: success. |
| 4 | The workflow makes a draft release, uploads all files, and has a publish step that can run only after every upload. A dry run stops before the draft (no release object). The draft has all files and the release notes. The publish step runs for the first time in Phase 51. | VERIFIED for the dry run; the real draft, upload and publish come in plan 51-10 | This run: jobs `draft`, `tag`, `publish`, `image-push`: skipped. `gh release list` before and after: both `[]`. `git ls-remote --tags origin` before and after: 12 lines each, identical. `dry-run.sh` compared its own three lists: `releases=unchanged tags=unchanged`. Artifact `release-meta`: `RELEASE-NOTES.md` (40502 bytes) with the sections What is new, Install (with `xattr -d com.apple.quarantine`), Store format, Runtime needs, Build, Verify, Safety gates, Benchmarks; and `payload.json`. The order draft, upload, tag, publish is shown only by the `publish.sh` self-test (50-05). The publish step runs for the first time in plan 51-10. |
| 5 | Every stale line of #398 is fixed, and `python3 -I scripts/docs-check.py pages` passes. | VERIFIED | #398 is CLOSED (2026-12-13). `python3 -I scripts/docs-check.py pages` on `e0009446`: `pages: ok`. |

## Gates of the same head

| Gate | Command | Result |
|---|---|---|
| Version (D-01) | `bash scripts/release/check-version.sh tag v2.6.0` | exit 0, `VERSION tag ok version=v2.6.0` |
| Crash tests (D-06) | `REPO=o2alexanderfedin/slicefs ENFORCE=true bash scripts/release/crash-gate.sh develop e0009446` | exit 0, `CRASH ok run=49122767757 sha=c9d902210340621c192197ed6f02a3295f5486d7 branch=develop` |

The crash run 49122767757 has the head `c9d90221`, an ancestor of `e0009446`. After `c9d90221`, #609 changed the stop path of a mount (`crates/slicefs/src/mount.rs`, `signals.rs`, `vendor/fuser`). The crash run 49318410574 on the branch of #609 (head `20972b89`, an ancestor of `e0009446`, only docs files and `scripts/docs-check.py` differ from `e0009446`) passed: kill mode and stop mode success.

## Deferred item closed

`deferred-items.md` (50-01): `safety / clippy-linux` and `safety / clippy-macos` failed on `clippy::type_complexity`. Run 48741227686 (50-05) passed both jobs. In run 49330374603 both jobs pass again. The item is closed.

## Limits

- This is a dry run. No release object, draft or tag was made. The first real draft, upload, tag and publish come in plan 51-10.
- The workflow run writes public attestation entries for the 9 files of this run. They are for `refs/heads/develop`, not for a tag.
