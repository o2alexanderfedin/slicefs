# Release pipeline

`.github/workflows/release.yml` builds, checks and publishes a SliceFS
release. This page describes the pipeline as it is now: the modes, the
release files, how a user checks them, how to start a dry run, and what to
do after a failed real run.

## Modes

The job `plan` (`scripts/release/plan.sh`) selects the mode. The other jobs
read its outputs `mode`, `full`, `release` and `version`.

| Mode | Start | Gates | Attestations | Release objects |
|---|---|---|---|---|
| `pr` | A pull request that changes the release files | version, audit, builds, mount smokes, SBOM, file set | no | none |
| `dry-run` | A manual run of the workflow on a branch (the default mode) | all: also `ci.yml`, `safety.yml` and the benchmark | yes | none |
| `release` | A manual run of the workflow on `main` with mode `release` | all | yes | draft, tag, published release |

A dry run makes workflow artifacts only. It makes no release object, no
draft and no tag. Only the jobs `draft`, `tag` and `publish` have the
permission `contents: write`. They run only when `plan` sets release to
`true`. `scripts/release/check-workflow.py` checks these rules on each pull
request.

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
4. `reports` makes the SBOM (software bill of materials: the list of the
   crates in the binary). In full runs it also makes `SAFETY-REPORT.md` and
   the safety tarball. `bench` (full runs) runs the benchmark on the shipped
   x86_64 glibc binary.
5. `assemble` puts the files into one set, writes `SHA256SUMS`, writes the
   release notes, and runs `publish.sh check-only`. This stage builds and
   checks the draft payload and makes no write call. The job keeps the
   artifacts `dist` and `release-meta`.
6. `attest` (full runs) makes a build provenance attestation (a signed
   record of the workflow run that built the file) for each file in
   `SHA256SUMS`.
7. Release runs only, in this order: `draft` creates the draft, uploads
   all files and reads the file list back. `tag` pushes the annotated tag
   after all uploads. `publish` publishes the draft with `--verify-tag`.

A failure in one step stops the run. A failed real run leaves at most a
draft and a tag. It never leaves a published release with missing files.

## Release files

| File | Content |
|---|---|
| `slicefs-vX.Y.Z-linux-x86_64-gnu.tar.gz` | Linux x86_64, glibc build: use this Linux build |
| `slicefs-vX.Y.Z-linux-aarch64-gnu.tar.gz` | Linux aarch64, glibc build: use this Linux build |
| `slicefs-vX.Y.Z-linux-x86_64-musl.tar.gz` | Linux x86_64, static musl build: Alpine or an older glibc |
| `slicefs-vX.Y.Z-linux-aarch64-musl.tar.gz` | Linux aarch64, static musl build: Alpine or an older glibc |
| `slicefs-vX.Y.Z-macos-universal.tar.gz` | macOS 26 or later, arm64 and x86_64, not signed |
| `slicefs-vX.Y.Z.cdx.json` | the CycloneDX SBOM of the `slicefs` binary |
| `SAFETY-REPORT.md` | the results of the safety gates |
| `safety-reports-vX.Y.Z.tar.gz` | the logs of the safety gates and the coverage report |
| `SHA256SUMS` | the SHA-256 of each other file |

`scripts/release/manifest.sh` has the one list of these names. `assemble`
and `publish.sh` stop when the files are not the same as this list.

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
`draft`, `tag` and `publish` did not run. A full dry run takes about one
hour.

## Before a real release

- `crash.yml` is not necessary before a merge, but it must pass on
  `develop` before the real release. In a release run, the job `check`
  stops unless the newest completed `crash.yml` run on `develop` passed and
  its commit is in the release commit.
- The tag ruleset of the repository blocks `v*` tags. The stage `tag`
  fails while the ruleset blocks the workflow token. The owner decides
  about the ruleset.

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

4. Run the release again.

Never delete a tag that a published release uses.

## What only the first real run can prove

The tests of `publish.sh` use a stub of `gh` and a local bare repository.
Only the first real release shows the real GitHub behavior: the upload to
a draft by its tag name, `--verify-tag`, the fields of the asset list, the
tag ruleset, and the limit of the release body.
