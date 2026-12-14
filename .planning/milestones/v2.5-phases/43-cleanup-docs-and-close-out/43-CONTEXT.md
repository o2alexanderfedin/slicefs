---
audit_acknowledged:
  milestone: v2.5
  at: 2026-12-09
  questions_digest: debb9c2ca4edc6c8d76f0cbeffd0e0ce1481af210ea1ef8035f68e5abc1cc544
---

# Phase 43: Cleanup, docs and close-out - Context

**Gathered:** 2026-12-08
**Status:** Ready for planning
**Base:** `852bb22d` (origin/develop, after PR #378; Phase 42.1 complete)
**Design:** `docs/design/adr/0001-storage-design-c.md`, `docs/design/adr/0002-composition-root.md`, `docs/design/composition-root.md`

<domain>
## Phase Boundary

The old seam is gone. No `std::fs` storage call is left outside the local backend, local scratch and tests. The design docs describe the traits, the backends and the NVMe 2.0 path as built. Requirements QUAL-01, QUAL-03, QUAL-04, QUAL-05.

No file format change. No new command behavior. No new trait method of the backend traits and no new store-open variant (see the decisions).

Not in this phase: Phases 37 to 40 (the milestone audit handles them), the Phase 37 baseline scripts (`scripts/baseline/*`), the power-loss lab scripts, issue #332 (timed lease tests under load).

</domain>

<decisions>
## Owner Decisions (binding)

- **QUAL-02 is dropped from v2.5 (owner, 2026-12-08).** The no-slowdown bench check against the Phase 37 baseline is removed, because the baseline could not be measured on a quiet machine. The baseline is not run again. Speed checks can come back in a later milestone. REQUIREMENTS.md marks QUAL-02 "Dropped"; ROADMAP.md Phase 43 has no bench criterion. No plan of this phase runs or compares a bench.
- **Scope:** QUAL-01, QUAL-03, QUAL-04, QUAL-05. QUAL-01 and QUAL-03 hold at each merge (each PR), not only at the end.
- **Composition root rules still hold** (`docs/design/composition-root.md`, ADR 0002): plain constructor injection, no DI framework crate; no new global select state (no `static`/`OnceLock` chooser, no env side door); exactly one function builds an engine `Store`, so no new store-open variant. Only the composition root names concrete types.
- **Docs pages go through the af:plain skill (STE).** Every page that a plan writes or rewrites is run through af:plain. The plan SUMMARY has a `## af:plain` table with one row per changed page (`scripts/docs-check.py summary` checks it).
- **IDs in a shared store only as keyed digests.** No raw host, boot or file id goes into a shared store; only a keyed per-store digest.
- **Peak RSS < 512 MiB** for every test and run; per-file daemon memory stays bounded (never O(file size)).
- **Never raise a bound or timeout to make a test pass.** Cure the cause.
- **No store backward compatibility** (no deployments): a probe that only exists to refuse an old store format may be deleted.

## Decided in planning (reversible; the planner may refine, report changes)

- **Dead code to delete (QUAL-04):** the whole `crates/cas-local` crate, and in `crates/slicefs-traits` the modules `block_store`, `dedup_index`, `chunk`, `hash`, `error` (types `BlockStore`, `BlockStoreConfig`, `DedupIndex`, `DedupResult`, `Chunker`, `Chunk`, `ContentHasher`, `ChunkHash`, `CasError`). A grep at `852bb22d` finds no user of these outside `cas-local` and `slicefs-traits`. `slicefs-traits` keeps `key` and `metadata` (used by `metadata`, `slicefs`, `slicefs-cli`, `prolly-bench`). Also: the workspace member in `Cargo.toml`, `Cargo.lock`, the crate description and the lib docs of `slicefs-traits`, `README.md` lines 57-58, and `fastbloom` in `[workspace.dependencies]` if no crate uses it after the delete. Historical docs (`docs/research/*`, `docs/superpowers/*`, `.planning/milestones/*`) are not edited.
- **Coverage:** `41-COVERAGE-BASE.md` has `cas-local=98.42` and `slicefs-traits=100.00`, above the workspace number. The delete can lower the workspace number a little. Issue #376 reports 95.22% (floor 95.00%). The delete plan measures the coverage before its merge; if it is below 95.00%, the same PR adds tests (it does not lower the floor).
- **`scripts/storage-inventory.sh` is the QUAL-04 checker.** It is broken in more places than the two stale names: it reads the deleted `crates/chunk-store/src/mem.rs`, its `role_of` names deleted paths (`metadata/src/wal`, `segment`, `chunk-store/src/pack_io.rs`, `retry.rs`, `run.rs`), and about 20 files with prod hits are `unclassified`. The `MemIo` switches are now in `impl MemShared` of `crates/storage/src/mem_shared.rs`. The D8 names `idx-tmp` and `probe_punch` are gone from the code. Plan: rewrite the roles and the switch source for the current tree, drop the stale names, and add a gate mode that exits non-zero when a prod hit has the class "store-path" or "unclassified". A later plan makes the gate pass and adds it to CI.
- **The disposition of each `std::fs` prod hit (scout at `852bb22d`):**

| Class | Files | Disposition |
|-------|-------|-------------|
| local backend | `crates/storage/src/{local,shared_dir,journal,scratch,mem}.rs` | allowed |
| local by contract / host scratch | `slicefs/src/ctl.rs` (spool, `ctl/`), the `Flock` and `store.lock` of `slicefs/src/header.rs:1040-1102`, `storage-engine/src/liveness.rs`, `storage-engine/src/branch_log.rs` (journal in the host home), `object-core/src/extsort.rs`, `metadata/src/rehash/map.rs`, `chunk-store/src/engine.rs:268,713` (scratch dir), `slicefs/src/open.rs:72` and `rehash.rs:396` (rehash temp in the journal dir), `slicefs/src/backend/s3.rs:99` (local home), `slicefs/src/branch_read.rs:46` and `mount.rs:406` (journal dir) | allowed; classed in the script with a reason |
| user files, not store | `slicefs/src/seed.rs` source tree reads, `storage-engine/src/build.rs` (export to a user dir), `slicefs-cli/src/config_file.rs`, `storage-cli/src/main.rs`, `/dev/urandom` reads, `canonicalize` of a mountpoint, `mount.rs:1272` (mountpoint dir) | allowed; classed "not-storage" |
| store path (to fix) | `slicefs/src/header.rs` (`refuse_format_file`, `has_engine_dirs`, `has_data`, `only_engine_leftovers`, `create_dir_all(store)`), `slicefs/src/content.rs:51` (`require_store` dir probes) and `content.rs:308` (`fs_space`), `slicefs/src/seed.rs:99,188`, `slicefs/src/rehash.rs:249,293,363,370`, the `dictionary.bin` probes in `slicefs/src/mount.rs:182,390`, `stats.rs:240`, `scrub.rs:472`, the `statvfs`/`statfs` of the store dir in `slicefs/src/filesystem.rs:1357-1372` | move behind the backend or delete (below) |

- **How the store-path hits go away:** the `dictionary.bin` probes are deleted (pre-v2 format, no users). `has_data` uses the engine path (`list_tags`/`list_branches`) for every backend, not only S3. Each remaining directory-only step (the FORMAT-file refusal, the engine-leftovers check, the create of the store directory, the free space of the store directory, the empty-target check and sync of `rehash`) moves into the local backend (`crates/storage/src/local.rs` or the `DirBackend` of `slicefs`, the one place that knows a store is a directory) as a function of that backend. This is not a new trait method and not a new open variant. If a step can only move with a new method on a backend trait or a new open variant, the plan stops and asks the owner (ADR 0002 conflict).
- **Docs (QUAL-05):** `storage-backends.md` exists (134 lines) and covers the traits and the local and S3 backends, but has no NVMe 2.0 section and has stale lines (line 10 "the daemon and chunk-store use none of them yet", line 131 "BLAKE3 only"; no link to the composition root). `store-format.md`, `write-log.md` and `chunk-store.md` have Phase 41 banners over old body text. Known stale facts (scout list, a seed, not the full audit): the `FORMAT` file (now the `K_FORMAT` object under the tag `sys/format`), format number 9 (now 10, `incompat engine v2.5`), `mount.lock`, `roots/`, segments, the registry and its checkpoint, `RootUpdate`/`K_HEAD` (retired), the old record frame (now `slfsjrn1`, CRC + length + position, `MAX_RECORD` 16 MiB), RefPut/RefDel (retired), `--hash` rewrites (now refused), zstd default level (1, keep if more than 1/16 smaller), the rehash lock and step list, and in `chunk-store.md` everything from "Pack files" to "Measurements". Each page is rewritten section by section and each fact is checked against the code (a fact table in the SUMMARY, `scripts/docs-check.py facts`, `pages`, `same-facts`, `summary`). Removed designs are cut, not kept as history (git has them). The NVMe 2.0 section describes the path as designed (KV command set and computational programs, mapped onto the traits), states that no NVMe backend code exists, and links `docs/research/nvme2.md`.
- **Small follow-ups folded in:**
  - Issue #376: `config_file_tests::a_bad_key_exits_1_and_names_the_key` fails in coverage mode. Cause: `env_clear()` drops `LLVM_PROFILE_FILE`, so the instrumented child writes a profile error to stderr. Cure: the test helper keeps the `LLVM_PROFILE_FILE` (and `LLVM_*` coverage) variables of the parent; check `crates/storage-cli/tests/s3.rs:26,76` (also `env_clear()`). Do not change the JSON parse to skip lines.
  - Issue #380: `scripts/docker-linux-test/Dockerfile` installs toolchain `1.85` (the channel of `vendor/fuser/rust-toolchain`) in the image (`rustup toolchain install 1.85 --profile minimal`), so a test run does not download it.
  - `scripts/docs-check.py summary` with no SUMMARY argument raises `IndexError` (print usage and exit 2). The 42.1-09 SUMMARY fails `summary` against base `1a7fa442` (8 pages: `adr/0002-composition-root.md`, `chunk-store.md`, `composition-root.md`, `limits.md`, `metadata-maps.md`, `store-format.md`, `unsafe-review.md`, `write-log.md`) and the 42.1-10 SUMMARY against base `8dc73b72` (`adr/0002-composition-root.md`, `composition-root.md`). Cure: run the changed spans of those pages through af:plain, then add the `## af:plain` tables to the two SUMMARYs.

## Gates of every code plan

- `cargo test --workspace`; `cargo clippy --workspace --all-targets -- -D warnings`; the same with `--features s3` for `slicefs-cli` and `slicefs`.
- PR CI green: `gh pr checks <N>` exits 0 (not a text grep).
- Workspace line coverage at or above 95.00% (QUAL-03).
- `scripts/storage-s3/check-daemon.sh` passes (no tokio/TLS/S3 in the default daemon).
- **Crash gate** for a plan that touches store, lease, GC, commit, mount start or shutdown wiring: `gh workflow run crash.yml --ref <branch> -f mode=both -f rounds=50`, then `timeout 590 gh run watch <id> --exit-status` (at most 8 times), green before the merge. Each PLAN says "Crash gate: yes/no".
- Every wait loop has a time limit.

</decisions>

<canonical_refs>
## Canonical References

- `.planning/ROADMAP.md` Phase 43; `.planning/REQUIREMENTS.md` QUAL-01, QUAL-03, QUAL-04, QUAL-05 (QUAL-02 dropped)
- `docs/design/adr/0001-storage-design-c.md`, `docs/design/adr/0002-composition-root.md`, `docs/design/composition-root.md`
- `docs/design/storage-backends.md`, `store-format.md`, `write-log.md`, `chunk-store.md`; `docs/research/nvme2.md`
- `.planning/phases/42.1-composition-root-di-ioc-wiring-in-main/42.1-VERIFICATION.md` (follow-ups list)
- `.planning/phases/41-mount-slicefs-on-the-new-store/41-VERIFICATION.md`, `41-COVERAGE-BASE.md`, `deferred-items.md`
- `.planning/phases/37-baseline-and-pre-registration/37-CONTEXT.md` (D8: names local by contract)
- `scripts/storage-inventory.sh`, `scripts/docs-check.py`, `scripts/docker-linux-test/{Dockerfile,run.sh,coverage.sh}`
- Issues #376, #380

</canonical_refs>

<open_questions>
## Open Questions for the Owner (do not block planning)

- `scripts/baseline/check-phase37.sh` and `scripts/baseline/run-all.sh` call `storage-inventory.sh` and the deleted `index-bench`. They are Phase 37 files; with QUAL-02 dropped they may be deleted or left for the milestone audit. This phase does not change them.

</open_questions>
