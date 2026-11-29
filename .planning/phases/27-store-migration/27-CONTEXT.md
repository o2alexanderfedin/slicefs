# Phase 27: Store migration - Context

**Gathered:** 2026-11-28
**Status:** Ready for planning

<domain>
## Phase Boundary

A user can copy an existing store into a store of the new format with one documented procedure: `scripts/migrate-store.sh` and `docs/user/upgrade.md`. The procedure is tested in Docker between two real formats: store format 7 (flat maps), made by the `v2.3.0` tag, and store format 8 (prolly maps), made by the branch binary (MIGR-01, MIGR-02, MIGR-03; #155).

Not in this phase: an in-place converter, carrying snapshots of the old store over, crash or soak tests (Phase 28), the scrub report (Phase 29), the limits page (Phase 30).

</domain>

<decisions>
## Implementation Decisions

### Decided autonomously (reversible: script, test and docs only, no format effect)
- **Read-only old store.** v2.3.0 has no general read-only mount; a store is mounted read-only only through `--snapshot`. So the script takes a snapshot of the old store with the old binary and mounts that snapshot (the kernel mount is RO). An option lets the user name an existing snapshot instead. This writes one snapshot root to the old store. The doc says so and tells the user to keep a backup.
- **New store.** It is made with the new binary, the way the new binary makes a store. The planner checks whether `seed` or `mount` makes it. The target must be empty or missing; the script refuses a non-empty target.
- **Copy.** `rsync -aHAX` from the old mount to the new mount, then unmount both cleanly so that the new store commits.
- **Compare.** The script exits non-zero on any difference.
  - From `slicefs stats` of each store: the counts of files and directories, and the logical bytes. Stored bytes are not compared, because packing can differ.
  - A manifest of both trees. For each path it lists the type, mode, uid, gid, size, mtime in seconds, the symlink target, the sorted xattr names and values, the hard link group and the SHA-256 of the content. The two manifests must be equal.
  - The compare uses the two mounts or a fresh read-only mount, not memory of the copy.
- **Snapshots.** The snapshots of the old store are not carried over. The doc says this and tells the user to keep the old store, or to copy snapshots one at a time by hand. Carrying them over is a deferred idea.
- **Old binary for the test.** v2.3.0 has no release assets, only a git tag. The Docker test builds v2.3.0 from the tag inside the container (for example with `git archive v2.3.0` into a work dir) and caches the build in the shared target volume or in a separate dir of it.
- **Docker case.** A new `run.sh migrate` case: make a format 7 store with v2.3.0, fill it with a mixed tree (files, empty files, a big file, hard links, symlinks, xattrs, modes, a deep tree, names with odd bytes), run the script into a format 8 store, then check that it passes. A second run plants a difference (change one byte of one file in the new store after the copy, or make the compare see a changed tree) and checks that the script fails with a non-zero exit. The run log is committed under the phase `runs/`. It runs by hand. Whether it can also run in CI (manual dispatch or `ci/**`) is the planner's call, by the time it adds.
- **Platforms.** The script is bash, and it runs on Linux and macOS (FSKit). The test runs only in Docker (Linux), and mounts happen only in Docker for tests.
- **Disk space.** The doc says the new store needs about the stored size of the old store, plus free space for the write log and GC. It also says how to see the old store size.

### Owner rules that apply
- No backward compatibility of stores: the new build refuses format 7 (M-message) and points to `docs/user/upgrade.md`. That stays.
- Public text must not mention licensing and must not hold home paths.
- Merge on green CI. Tags and releases come only from the owner.

### Claude's Discretion
- The manifest format and the tool that makes it (for example `find` plus `stat`/`getfattr` plus `sha256sum` on Linux, with `shasum`/`xattr` on macOS).
- The option names of the script, its log, and its exit codes (0 for done and equal, non-zero for a difference or an error).
- Whether the M-messages need new wording (they already point to the upgrade doc).

</decisions>

<code_context>
## Existing Code Insights

- `crates/slicefs-cli/src/header.rs`: the refusal of format 7 and of interim flat-map format 8 stores (M19), which already points to `docs/user/upgrade.md`.
- `docs/user/upgrade.md`: covers format 7 only and says the copy steps come with #155.
- `scripts/docker-linux-test/run.sh` and its cases; `mt-linux.sh` for mount helpers; the `.claude/worktrees/v230-flat` worktree (v2.3.0 at 582a41d) exists on the host, but the test must not depend on it.
- v2.3.0 `mount --snapshot` gives a read-only mount; v2.3.0 `stats` prints a `Store format` row.

</code_context>

<deferred>
## Deferred Ideas

- Carrying the snapshots of the old store over (copy each snapshot in order, then snapshot the new store).
- A general read-only mount option in the new binary, useful for later format moves.
- An in-place converter.

</deferred>
