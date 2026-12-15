# Release pipeline

`.github/workflows/release.yml` builds, checks and publishes a SliceFS
release. This page describes the pipeline as it is now: the modes, the
jobs, the write rules, the release files, how a user checks them, how to
start a dry run, and what to do after a failed real run. For the user
steps of each channel, see [docs/user/install.md](../user/install.md).

## Modes

The job `plan` (`scripts/release/plan.sh`) selects the mode. The other jobs
read its outputs `mode`, `full`, `release` and `version`.

| Mode | Start | Gates | Attestations | Release objects |
|---|---|---|---|---|
| `pr` | A pull request that changes the release files | version, audit, builds, mount smokes, package, image and Homebrew tests, SBOM, file set | no | none |
| `dry-run` | A manual run of the workflow on a branch (the default mode) | all: also `ci.yml`, `safety.yml` and the benchmark | yes | none |
| `release` | A manual run of the workflow on `main` with mode `release` | all | yes | draft, tag, published release, image in GHCR |

A dry run makes workflow artifacts only. It makes no release object, no
draft and no tag, and it pushes no image. Only the jobs `draft`, `tag` and
`publish` have the permission `contents: write`. Only the job `image-push`
has the permission `packages: write`. These four write jobs run only when
`plan` sets release to `true`. `scripts/release/check-workflow.py` checks
these rules on each pull request (see [Write rules](#write-rules)).

`scripts/release/publish.sh` is the only code that calls a release write
API. Its stages `draft`, `tag` and `publish` stop at once unless they run
in GitHub Actions, from a manual run, on `main`, in mode `release`.

## Jobs

1. `plan` selects the mode. `check` compares the version with each crate.
   In a release run, it stops when the tag or a published release exists
   already. It also checks the crash tests (see
   [Before a real release](#before-a-real-release)).
2. `audit` runs `cargo audit`. `tests` (`ci.yml`) and `safety`
   (`safety.yml`) run in full runs only.
3. `assets` makes the shell completions and the man pages. `linux` builds
   four Linux archives, and `macos` builds the universal macOS archive.
   Each build leg checks its archive and runs a mount smoke (a short mount
   test) of the shipped binary. Only then does it keep the archive.
4. `dist` (`.github/workflows/release-dist.yml`) runs in every mode, after
   `linux` and `macos`, with the read token only. Its jobs:
   - `packages` makes the four Linux packages (`.deb` and `.rpm`, x86_64
     and aarch64) from the two glibc archives (`scripts/release/packages.sh`).
     They are release files.
   - `packages-test` installs, runs and removes each package in clean
     containers (Debian 12, Ubuntu 22.04, Ubuntu 24.04, Fedora 45, Rocky
     Linux 9), on an x86_64 and an aarch64 runner.
   - `image` builds the Docker image of each architecture (amd64 and arm64)
     from the glibc archive, tests `--version` and a real FUSE mount in it,
     and keeps the tested image as the artifact `image-amd64` or
     `image-arm64` for 7 days.
   - `brew` makes the Homebrew formula of the three archives and installs it
     from a local tap on macOS arm64, macOS x86_64, Linux x86_64 and Linux
     aarch64. The Linux aarch64 leg is report only: a failure does not stop
     the run.
5. `reports` makes the SBOM (software bill of materials: the list of the
   crates in the binary). In full runs it also makes `SAFETY-REPORT.md` and
   the safety tarball. `bench` (full runs) runs the benchmark on the shipped
   x86_64 glibc binary.
6. `assemble` puts the files into one set, writes `SHA256SUMS`, writes the
   release notes, and runs `publish.sh check-only`. This stage builds and
   checks the draft payload and makes no write call. The job keeps the
   artifacts `dist` and `release-meta`.
7. `attest` (full runs) makes a build provenance attestation (a signed
   record of the workflow run that built the file) for each file in
   `SHA256SUMS`.
8. Release runs only, in this order: `draft` creates the draft, uploads
   all files and reads the file list back. `tag` pushes the annotated tag
   after all uploads. `publish` publishes the draft with `--verify-tag`.
   `image-push` then pushes the images that the job `image` tested.

`image-push` runs `scripts/release/image.sh push`. Its guard stops it
unless it runs in GitHub Actions, from a manual run, on `main`, in mode
`release`. It checks the two glibc archives against `SHA256SUMS`, and the
version label, the archive label and the architecture of each saved image,
before it logs in to GHCR. It pushes `vX.Y.Z-amd64` and `vX.Y.Z-arm64`, and
then the multi-architecture tag `vX.Y.Z` (and `latest` when the version has
no `-`). Then it pulls the amd64 image and checks `--version`. It uses no
third-party action.

A failure in one step stops the run. A failed real run before `image-push`
leaves at most a draft and a tag. It never leaves a published release with
missing files. A failure of `image-push` leaves a published release with no
image (see [After a failed real run](#after-a-failed-real-run)).

## Write rules

`scripts/release/check-workflow.py` checks `release.yml` and the
`release-*.yml` files that it calls. The job `release-scripts` of `ci.yml`
runs it on every pull request and every push to `develop` and `main`.

- Only `draft`, `tag` and `publish` have `contents: write`. Only
  `image-push` has `packages: write`. Each write job runs only in a release
  run, and it needs all jobs before it (rules R2, R3 and R4).
- R11: no other workflow file in `.github/workflows/` has a write
  permission. The rule fails closed: a file that the checker cannot read
  also fails.
- R12: each step of a write job uses only a first-party `actions/<name>`
  action, and no write job calls a workflow.

R11 does not stop a workflow file on a pushed branch other than `develop`
or `main`: such a push runs no `ci.yml`.

## Release files

| File | Content |
|---|---|
| `slicefs-vX.Y.Z-linux-x86_64-gnu.tar.gz` | Linux x86_64, glibc build: use this Linux build |
| `slicefs-vX.Y.Z-linux-aarch64-gnu.tar.gz` | Linux aarch64, glibc build: use this Linux build |
| `slicefs-vX.Y.Z-linux-x86_64-musl.tar.gz` | Linux x86_64, static musl build: Alpine or an older glibc |
| `slicefs-vX.Y.Z-linux-aarch64-musl.tar.gz` | Linux aarch64, static musl build: Alpine or an older glibc |
| `slicefs-vX.Y.Z-macos-universal.tar.gz` | macOS 26 or later, arm64 and x86_64, not signed |
| `slicefs-vX.Y.Z-linux-x86_64.deb` | Debian and Ubuntu package, x86_64, glibc build |
| `slicefs-vX.Y.Z-linux-aarch64.deb` | Debian and Ubuntu package, aarch64, glibc build |
| `slicefs-vX.Y.Z-linux-x86_64.rpm` | Fedora and RHEL package, x86_64, glibc build |
| `slicefs-vX.Y.Z-linux-aarch64.rpm` | Fedora and RHEL package, aarch64, glibc build |
| `slicefs-vX.Y.Z.cdx.json` | the CycloneDX SBOM of the `slicefs` binary |
| `SAFETY-REPORT.md` | the results of the safety gates |
| `safety-reports-vX.Y.Z.tar.gz` | the logs of the safety gates and the coverage report |
| `SHA256SUMS` | the SHA-256 of each other file |

These are 13 files. A pull request run has 11 files: it has no safety
logs, so the two safety files are not in its set.
`scripts/release/manifest.sh` has the one list of these names. `assemble`
and `publish.sh` stop when the files are not the same as this list.

The Docker image and the Homebrew formula are not release files. They are
not in `SHA256SUMS`. The image is in GHCR as
`ghcr.io/o2alexanderfedin/slicefs`. The formula goes to the branch `main`
after the release (see [Before a real release](#before-a-real-release)).

Use the glibc archives on Linux. They need glibc 2.34 or later (the
release notes give the value that the build measured). The musl archives
are for Alpine or for a host with an older glibc. They are slower: with 2
workers, the musl build reads at about 0.16 of the glibc speed, and random
checks and metadata operations run at about half of the glibc speed. Writes
run at about the same speed. These numbers come from x86_64 in Docker on
one host, 3 rounds.

## Release notes

`scripts/release/make-notes.sh` writes `RELEASE-NOTES.md`. The section
"What is new" is the text of `docs/releases/whats-new.md`. That file has no
version number. Write it again for each release. The run stops in each mode
when the file does not exist, when it is empty, or when it has a heading of
level 1 or 2. The script adds these sections:

- the section "Install": the Homebrew commands, the package names, the
  image tag with the container options, the `xattr` command for the macOS
  archive, and a link to the install guide on `main`;
- the store format, from the one `FORMAT_NUMBER` line of
  `crates/slicefs/src/header.rs`;
- the runtime needs, with the minimum glibc that the build measured;
- the build: targets, Cargo features, Rust version;
- the commands that check the files;
- the content of `SAFETY-REPORT.md`;
- the benchmark table of the job `bench`. The runners are shared, so the
  numbers are indicative only.

The run stops when the notes are longer than 120,000 bytes.

## Verify the files

Check the files against `SHA256SUMS`:

```
sha256sum -c SHA256SUMS
```

On macOS, use `shasum -a 256 -c SHA256SUMS`.

Check the build provenance of an archive:

```
gh attestation verify slicefs-vX.Y.Z-linux-x86_64-gnu.tar.gz -R o2alexanderfedin/slicefs
```

A dry run also makes attestations. They are public entries in the Sigstore
log (the public log of signatures). A dry-run attestation names the branch
of the run (`refs/heads/<branch>`). A real release runs on `main`, so its
attestation names `refs/heads/main`. A file from a dry run is never a
release file.

## Start a dry run

```
scripts/release/dry-run.sh <branch>
```

The script starts `release.yml` on the branch in mode `dry-run`, waits for
the end, and compares the releases and the tags before and after the run.
Its last line starts with `DRYRUN ok` when nothing changed and the jobs
`draft`, `tag`, `publish` and `image-push` did not run. A full dry run takes about one
hour.

## Before a real release

- `crash.yml` is not necessary before a merge, but it must pass on
  `develop` before the real release. In a release run, the job `check`
  stops unless the newest completed `crash.yml` run on `develop` passed and
  its commit is in the release commit.
- The repository has a tag ruleset for `v*` tags. When the ruleset is
  enforced, it blocks the creation, the update and the deletion of a `v*`
  tag. The stage `tag` pushes the tag with the workflow token. In a
  repository of a personal account, GitHub does not accept the GitHub
  Actions app as a bypass actor of a ruleset (HTTP 422). Thus the stage
  `tag` can push the tag only when the ruleset is not enforced. For v2.6.0,
  the owner set the ruleset to disabled before the release. The ruleset
  stays disabled until the owner enables it again. While the ruleset is
  disabled, each workflow with `contents: write` can make a `v*` tag. Rule
  R11 keeps that permission in `release.yml` only.
- The Homebrew formula (`Formula/slicefs.rb`) needs the SHA-256 values of
  the published archives. Thus the formula comes after the release:
  `scripts/release/formula.sh` makes it from the published `SHA256SUMS`, a
  pull request adds it to `develop`, and a second merge of `develop` into
  `main` brings it to `main`. `brew tap` reads the branch `main`. Until
  that merge, `brew install` does not give the new release.

## After a failed real run

A failed real run can leave a draft, a tag, or both. The next run stops in
`check` (a tag or a published release) or in the stage `draft` (a draft
with the same tag), and it names the object.

1. Find the objects that exist:

   ```
   gh release list
   git ls-remote --tags origin refs/tags/vX.Y.Z
   ```

2. Delete the draft:

   ```
   gh release delete vX.Y.Z
   ```

3. If the tag was pushed and no published release uses it, delete the tag:

   ```
   git push origin :refs/tags/vX.Y.Z
   ```

   When the tag ruleset is enforced, it also blocks the deletion of a `v*`
   tag, and the owner is not a bypass actor. Then the owner must disable the
   ruleset before the tag can be deleted.

4. Run the release again.

Never delete a tag that a published release uses.

If only `image-push` failed, the release is published and the image is
not in GHCR. Do not run the release again: `check` stops on the tag. The
owner runs the failed job again in the same run (for example
`gh run rerun RUN_ID --failed`). When a failed job runs again, it keeps
the event and the ref of the manual run. Thus the guard of `image.sh push`
lets the job continue. The job reads the image artifacts of the run. These
artifacts are kept for 7 days.

## What only the first real run can prove

The tests of `publish.sh` use a stub of `gh` and a local bare repository.
Only the first real release shows the real GitHub behavior: the upload to
a draft by its tag name, `--verify-tag`, the fields of the asset list, the
tag ruleset, and the limit of the release body. The tests of
`image.sh push` use a stub of `docker`, so the first real release also
shows the first push to GHCR. After that push, the owner sets the GHCR
package to public.

The first real run was the release of v2.6.0 (run 49427295233). All of its
jobs passed, and the release has 13 files.
