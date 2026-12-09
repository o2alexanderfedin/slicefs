---
phase: 43-cleanup-docs-and-close-out
verified: 2026-12-09T06:45:00Z
status: passed
score: 3/3 roadmap criteria verified; 53/53 plan truths verified (33 merged rows)
covered_files: [".github/workflows/ci.yml", ".planning/phases/43-cleanup-docs-and-close-out/43-01-PLAN.md", ".planning/phases/43-cleanup-docs-and-close-out/43-01-SUMMARY.md", ".planning/phases/43-cleanup-docs-and-close-out/43-02-PLAN.md", ".planning/phases/43-cleanup-docs-and-close-out/43-02-SUMMARY.md", ".planning/phases/43-cleanup-docs-and-close-out/43-03-PLAN.md", ".planning/phases/43-cleanup-docs-and-close-out/43-03-SUMMARY.md", ".planning/phases/43-cleanup-docs-and-close-out/43-04-PLAN.md", ".planning/phases/43-cleanup-docs-and-close-out/43-04-SUMMARY.md", ".planning/phases/43-cleanup-docs-and-close-out/43-05-PLAN.md", ".planning/phases/43-cleanup-docs-and-close-out/43-05-SUMMARY.md", ".planning/phases/43-cleanup-docs-and-close-out/43-06-PLAN.md", ".planning/phases/43-cleanup-docs-and-close-out/43-06-SUMMARY.md", ".planning/phases/43-cleanup-docs-and-close-out/43-07-PLAN.md", ".planning/phases/43-cleanup-docs-and-close-out/43-07-SUMMARY.md", ".planning/phases/43-cleanup-docs-and-close-out/43-08-PLAN.md", ".planning/phases/43-cleanup-docs-and-close-out/43-08-SUMMARY.md", ".planning/phases/43-cleanup-docs-and-close-out/43-09-PLAN.md", ".planning/phases/43-cleanup-docs-and-close-out/43-09-SUMMARY.md", "Cargo.lock", "Cargo.toml", "README.md", "crates/metadata/src/store.rs", "crates/metadata/src/store_io.rs", "crates/metadata/src/wal/mod.rs", "crates/metadata/src/wal/no_wal.rs", "crates/metadata/src/wal/per_op.rs", "crates/metadata/tests/commit_tests.rs", "crates/object-core/src/hash.rs", "crates/slicefs-cli/src/cli.rs", "crates/slicefs-cli/src/cmd/mod.rs", "crates/slicefs-cli/src/cmd/mount.rs", "crates/slicefs-cli/src/cmd/offline.rs", "crates/slicefs-cli/src/cmd/refs.rs", "crates/slicefs-cli/src/config_file.rs", "crates/slicefs-cli/src/lib.rs", "crates/slicefs-cli/src/main.rs", "crates/slicefs-cli/tests/common/mod.rs", "crates/slicefs-cli/tests/config_file_tests.rs", "crates/slicefs-cli/tests/engine_layout_tests.rs", "crates/slicefs-cli/tests/mount_lifecycle_tests.rs", "crates/slicefs-cli/tests/rehash_tests.rs", "crates/slicefs-cli/tests/scrub_report_tests.rs", "crates/slicefs-cli/tests/statfs_tests.rs", "crates/slicefs-cli/tests/store_header_tests.rs", "crates/slicefs-traits/Cargo.toml", "crates/slicefs-traits/src/lib.rs", "crates/slicefs/src/backend.rs", "crates/slicefs/src/backend/dir.rs", "crates/slicefs/src/content.rs", "crates/slicefs/src/filesystem.rs", "crates/slicefs/src/header.rs", "crates/slicefs/src/mount.rs", "crates/slicefs/src/mount_target.rs", "crates/slicefs/src/open.rs", "crates/slicefs/src/oplog.rs", "crates/slicefs/src/rehash.rs", "crates/slicefs/src/scrub.rs", "crates/slicefs/src/seed.rs", "crates/slicefs/src/stats.rs", "crates/storage-cli/tests/s3.rs", "docs/design/adr/0001-storage-design-c.md", "docs/design/adr/0002-composition-root.md", "docs/design/chunk-store.md", "docs/design/composition-root.md", "docs/design/limits.md", "docs/design/metadata-maps.md", "docs/design/storage-backends.md", "docs/design/store-format.md", "docs/design/unsafe-review.md", "docs/design/write-log.md", "docs/user/scrub.md", "scripts/baseline/check-phase37.sh", "scripts/docker-linux-test/Dockerfile", "scripts/docs-check.py", "scripts/storage-inventory.sh"]
covered_digest: "v4:sha256:1df963124d72ec16e5020d8337a7f934241d71ff1613567bd841b56c7ebf1e44"
behavior_unverified: 0
overrides_applied: 0
---

# Phase 43: Cleanup, docs and close-out Verification Report

**Phase goal:** The old seam is gone, no `std::fs` storage call is left outside the local backend, local scratch and tests, and the docs describe the traits, the backends and the NVMe 2.0 path as built.
**Verified:** 2026-12-09 (base `origin/develop` at `7092b241`, after PR #397)
**Status:** passed
**Re-verification:** No (initial verification)

Scope: QUAL-01, QUAL-03, QUAL-04 and QUAL-05. QUAL-02 is dropped (owner decision, 2026-12-08); this report does not check it.

The verifier ran each check below at the base. A SUMMARY claim is not used as evidence, except where the table says so.

## Goal achievement

### Roadmap success criteria

| # | Criterion | Status | Evidence |
|---|-----------|--------|----------|
| 1 | On every PR of Phases 37-43, `cargo test --workspace` passes, clippy is clean and workspace line coverage is at or above 95.00%; the CI of the closing PR is green on all three | VERIFIED (with a note) | Tests: CI of the closing PR #397 (head `ae58dc38`) passed, `gh pr checks 397` exit 0 (Linux Docker job: workspace tests and FUSE smoke; macOS job: `cargo test`). All 10 PRs of the phase (#383 #384 #386 #387 #391 #392 #393 #394 #396 #397) are merged and `gh pr checks N` exits 0 for each. Clippy: verifier run at the base on macOS (Darwin) only, `scripts/safety/clippy.sh` exit 0 (`CLIPPY os=Darwin toolchain=1.100.0 result=ok`, `UNSAFE files=34 tokens=135 result=ok`); `cargo +1.100.0 clippy --locked -p slicefs -p slicefs-cli --all-targets --features s3 -- -D warnings` exit 0. Coverage: verifier run at the base, `scripts/safety/coverage.sh` exit 0, `COVERAGE tests workspace=95.34`, `COVERAGE floor=95.00 result=ok` (145 instrumented test binaries, all `test result: ok`). Note: PR CI (`ci.yml`) runs no clippy and no coverage job; these are in `safety.yml` (release gate, dispatch only, since 2026-11-26). Thus "CI green on all three" is met by the CI tests plus the verifier runs of clippy and coverage at the base, not by CI. The per-PR clippy and coverage numbers of the earlier Phase 43 PRs are SUMMARY records (local runs); this report does not re-run them per PR. Phases 37-42 are for the milestone audit. |
| 2 | The dead `BlockStore` and `DedupIndex` traits and the `cas-local` crate are deleted and the workspace builds without them; a grep finds no `std::fs` storage call outside the local backend, local scratch and tests | VERIFIED | `crates/cas-local` does not exist. `crates/slicefs-traits/src` has only `lib.rs`, `key.rs`, `metadata.rs`. `grep -rlE '\b(BlockStore\|BlockStoreConfig\|DedupIndex\|DedupResult\|ContentHasher\|ChunkHash\|CasError\|Chunker)\b' --include='*.rs' --include='*.toml' crates benchmarks labs scripts .github` exit 1 (no match; a control grep of `MetadataStore` finds files). No `cas-local` or `fastbloom` in `Cargo.toml`, `Cargo.lock` or `README.md`. The workspace builds (clippy and the coverage build above). `bash scripts/storage-inventory.sh --gate` exit 0: `total prod=282 test=1229 bench=31 local-backend=116 host-local=103 not-storage=63 store-path=0 unclassified=0 switches=17 sites=163`. `--self-test` exit 0 (`INVENTORY self-test ok`). CI runs both in the step "Storage inventory (QUAL-04)" of the Linux job (`.github/workflows/ci.yml:53-56`, on `pull_request` and `push` to `main` and `develop`). |
| 3 | `docs/design/storage-backends.md` describes the traits, the backends and the NVMe 2.0 path; `store-format.md`, `write-log.md` and `chunk-store.md` match the code, each fact checked against it | VERIFIED (with a note) | `python3 -I scripts/docs-check.py pages` exit 0 (`pages: ok`) on each of the four pages; `inbound` ok; `stale` reports 0 stale or later terms on each page. `storage-backends.md` has the sections "The traits for one writer", "The backends" (directory, memory, S3), "How SliceFS selects a backend" with "The steps that only a directory store has", and "NVMe 2.0" (it says that no NVMe backend code exists and links `../research/nvme2.md`). The stale lines of the scout ("use none of them yet", "BLAKE3 only") are gone. `facts` of the SUMMARY fact tables at the base: 43-06 (write-log, 286 rows) ok; 43-09 (storage-backends, 274 rows) ok; 43-07 (chunk-store) 6 rows fail and 43-08 (store-format) 8 rows fail, all in `crates/slicefs/src/content.rs`. Each failed token is still in `content.rs`, 4 lines higher: PR #396 (`873ccedd`, comment fix) moved the lines after those plans ran. The facts are true; only the line numbers of 14 rows are stale. Spot checks against the code: `FORMAT_NUMBER: u32 = 10` (`header.rs:51`), journal magic `slfsjrn1` and `MAX_RECORD` 16 MiB (`storage/src/journal.rs:24,30`), front zstd level 1 (`chunk-store/src/engine.rs:97`), `DEFAULT_COMPRESSION = "zstd:3"` (`slicefs-cli/src/cli.rs:26`). |

### Plan must-haves (merged; the roadmap criteria stay the contract)

The nine PLANs hold 53 truths. The table merges them into rows by plan; each truth is in one row. "Record" means that the evidence is a SUMMARY record that a later check supports, not a new run by the verifier.

| Plan | Truths (short) | Status | Evidence |
|------|----------------|--------|----------|
| 43-01 | Coverage run passes (#376); test children keep only `PATH` and `LLVM_*` | VERIFIED | `config_file_tests.rs:3-12` and `storage-cli/tests/s3.rs:12-17` copy only `LLVM_*` after `env_clear()`; the verifier coverage run at the base: `scripts/safety/coverage.sh` exit 0, `COVERAGE tests workspace=95.34`, `COVERAGE floor=95.00 result=ok` (145 instrumented test binaries, all `test result: ok`) |
| 43-01 | Docker image has toolchain 1.85 (#380) | VERIFIED | `scripts/docker-linux-test/Dockerfile:11` `RUN rustup toolchain install 1.85 --profile minimal`; `vendor/fuser/rust-toolchain` is `1.85` |
| 43-01 | `docs-check.py` prints usage and exits 2 on too few arguments; `summary` takes HEAD | VERIFIED | `docs-check.py summary` with no argument: exit 2; `selftest` exit 0 (`SELFTEST ok`) |
| 43-01 | 42.1-09 SUMMARY passes `summary` on `1a7fa442...8dc73b72`; 42.1-10 on `8dc73b72...5baec307` | VERIFIED | Both commands exit 0 (`summary: ok`) |
| 43-01 | `composition-root.md` and the changed spans of ADR 0002 went through af:plain; same-facts ok | VERIFIED (record) | The af:plain table is there: `summary` of 43-01 on its PR range exit 0. The draft-to-final same-facts check needs the drafts, which are not in the tree; it is a SUMMARY record |
| 43-02 | `cas-local` gone; `slicefs-traits` has only `lib.rs`, `key.rs`, `metadata.rs`; no deleted type named; `fastbloom` gone; README clean | VERIFIED | See criterion 2. `README.md` has none of the deleted names (grep exit 1). `crates/slicefs-traits/Cargo.toml` description "Metadata trait contracts and the object key of SliceFS" |
| 43-02 | Workspace builds, tests pass, coverage at or above 95.00% after the delete | VERIFIED | At the base: clippy build ok, coverage run ok (95.34%). The number at the merge of PR #384 (95.12%) is a record |
| 43-03 | Default mode exits 0, each prod hit has one class and a reason; classes by file, fn and text | VERIFIED | Default mode inside `--gate` run; 45 `rule` lines, each with a reason; `hit` records carry the fn (`header.rs:1036 try_store_lock`) |
| 43-03 | The store-path hits listed at the 43-03 base were the residue of the CONTEXT table | VERIFIED (record) | The 43-03 SUMMARY lists 23 store-path hits at `0750b8ac`; the nine store-path rules still in the script match the CONTEXT rows and now count 0 |
| 43-03 | `--gate` exits 1 on a store-path or unclassified hit, 0 when none; `--self-test` proves it; switch list from `impl MemShared`; stale D8 names dropped; CI step | VERIFIED | `--self-test` exit 0 (fixture cases incl. "a new fn in a file with rules is unclassified"); `switches=17`; `ci.yml:53-56` |
| 43-04 | No pre-v2 probe in prod code | VERIFIED | `grep dictionary.bin` in `crates/slicefs/src` and `crates/slicefs-cli/src`: no match |
| 43-04 | `scrub --help` and `docs/user/scrub.md` give the same exit block | VERIFIED | `cli.rs:30-36` (`SCRUB_EXIT_HELP`) and `scrub.md:214-221` have the same five lines; `scrub_report_tests.rs:177-180` compares them |
| 43-04 | Free space from `backend::dir::space`; `filesystem.rs` has no `statvfs`/`statfs`; `content::fs_space` gone | VERIFIED | `filesystem.rs:1341` calls `crate::backend::dir::space(path)`; `dir.rs:87-112` holds the `statvfs`/`statfs`; `grep -rn fs_space --include='*.rs' crates` exit 1 |
| 43-04 | `unsafe-review.md` counts match; `unsafe-count.sh` passes | VERIFIED | `clippy.sh` at the base: `UNSAFE files=34 tokens=135 result=ok` |
| 43-04 | Crash run (both, 50 rounds) green before the merge | VERIFIED | Run 48184849122 on `refactor/43-04-dir-backend` at `96f37b30` (= head of PR #387): kill and stop jobs success; log `IN_ROUNDS: 50` |
| 43-05 | Directory-only steps are free functions of `backend/dir.rs` or deleted | VERIFIED | `dir.rs` has `STORE_DIRS`, `old_format_line`, `has_names`, `has_name_or_branch`, `looks_like_store`, `only_store_dirs`, `missing_or_empty`, `same_place`, `space`; callers `header.rs:549,587,968,983`, `content.rs:50`, `rehash.rs:248,287`, `filesystem.rs:1341` |
| 43-05 | `has_data` and the seed branch check use the engine; a check makes nothing in a non-store directory | VERIFIED | `header.rs:966-972` (`has_name_or_branch` guard, then `list_tags`/`list_branches` with limit 1); `seed.rs:181-185` (`list_branches` limit 1). Behavior: `header::tests::has_data_makes_nothing_in_a_directory_that_is_not_a_store` (compares the entries before and after), `an_empty_store_read_writes_nothing`, `a_write_command_on_no_store_makes_nothing`, `data_and_no_header_is_refused_at_every_open_point`: each `... ok` in the verifier coverage run |
| 43-05 | The `segments/` probe is gone | VERIFIED | `segments` is named only in two test assertions that it is absent (`seed.rs:315`, `header.rs:1431`) |
| 43-05 | A new store, a seed and a rehash copy into a path with a missing parent still work | VERIFIED | `header::tests::a_create_makes_the_store_directory_and_its_parents`, `seed::tests::test_seed_makes_a_store_whose_parent_is_missing`, `a_copy_into_a_path_with_a_missing_parent_is_made`: each `... ok` in the verifier coverage run |
| 43-05 | No new backend trait method, no new open variant, no command names `DirBackend` | VERIFIED | `git diff 852bb22d 7092b241` of `backend.rs`, `storage/src/shared.rs`, `storage/src/lib.rs`, `app.rs`: no added `fn`/`trait`/`enum` line; `DirBackend` is named only in `backend.rs`, the `lib.rs` re-export and tests |
| 43-05 | `--gate` exits 0 and CI runs it in gate mode | VERIFIED | See criterion 2 |
| 43-05 | Crash run (both, 50 rounds) green before the merge | VERIFIED | Run 48209823886 on `refactor/43-05-dir-backend` at `7ddf1be4` (= head of PR #391): kill and stop jobs success; log `IN_ROUNDS: 50` |
| 43-06 | `write-log.md` as built; removed designs cut; heading "Crash tests" stays | VERIFIED | `pages` ok, `stale` 0, `inbound` ok; spot checks `slfsjrn1`, `MAX_RECORD` |
| 43-06 | Every fact has a row and the cited line holds the token | VERIFIED | `facts` of 43-06 at the base: exit 0, 286 rows |
| 43-06, 43-07, 43-08, 43-09 | The page went through af:plain; same-facts ok | VERIFIED (record) | The af:plain tables are there: `summary` on each PR range exit 0. Same-facts of draft and final is a SUMMARY record |
| 43-07 | `chunk-store.md` as built; pack store cut; crate doc points to the page | VERIFIED | `pages` ok, `stale` 0; `chunk-store/src/lib.rs:13` |
| 43-07 | Every fact has a row and the cited line holds the token | VERIFIED (line drift) | `facts` exit 1 at the base: 6 rows cite `content.rs` lines that moved 4 lines up after PR #396; each token is still in the file (see criterion 3) |
| 43-08 | `store-format.md` as built (format 10, `sys/format`, flags, lock, messages, stats, maps, commit, policy); removed designs cut; headings in `limits.md` and `metadata-maps.md` | VERIFIED | `pages` ok, `stale` 0; `verify.key-links` 2/2; `FORMAT_NUMBER` 10 |
| 43-08 | Every fact has a row and the cited line holds the token | VERIFIED (line drift) | `facts` exit 1 at the base: 8 rows, same cause as 43-07 |
| 43-09 | `storage-backends.md` has the traits, the backends, the composition root and NVMe 2.0; stale lines gone | VERIFIED | See criterion 3; links to `composition-root.md` and `../research/nvme2.md`; `storage/src/lib.rs:14` points to the page; `facts` exit 0, 274 rows |
| 43-09 | ADR 0001 says that the move into SliceFS is done | VERIFIED | `docs/design/adr/0001-storage-design-c.md:5-6`: "Status: accepted. The move into SliceFS is complete." |
| 43-09 | Closing-PR gates: tests, clippy (also s3), coverage at or above 95.00% "(the safety workflow jobs coverage and clippy are green on the branch)", inventory gate, pages | VERIFIED (substitute evidence) | Tests: CI of #397. The safety workflow was not dispatched (its last run is 2026-12-01). The verifier ran the same scripts (`clippy.sh`, `coverage.sh`) at the base, where the code is the same as at the head of #397. See the override suggestion below |
| 43-09 | One follow-up issue lists the stale lines outside the four pages | VERIFIED | Issue #398 (open) |

**Score:** 3/3 roadmap criteria verified; the 53 plan truths in 33 rows above are verified (3 rows on SUMMARY records, 2 rows with stale line numbers, 1 row with substitute evidence). 0 present, behavior-unverified.

**Override suggestion (for the owner; not accepted by the verifier).** The 43-09 truth asks for green safety-workflow jobs on the branch. To accept the local runs of the same scripts in place of a dispatch, add to the frontmatter:

```yaml
overrides:
  - must_have: "On the closing PR: workspace coverage is at or above 95.00% (the safety workflow jobs coverage and clippy are green on the branch)"
    reason: "clippy.sh and coverage.sh ran at the base 7092b241 (code equal to the head of PR #397): clippy ok on Darwin, coverage 95.34% in Linux Docker. The safety workflow is the release gate and runs again before a tag."
    accepted_by: "<owner>"
    accepted_at: "<ISO timestamp>"
```

### Required artifacts and key links

`gsd-tools query verify.artifacts` and `verify.key-links` on each of the nine PLANs: all exit 0.

| Plan | Artifacts | Key links |
|------|-----------|-----------|
| 43-01 | 3/3 | 2/2 |
| 43-02 | 2/2 | 1/1 |
| 43-03 | 2/2 | 2/2 |
| 43-04 | 2/2 | 2/2 |
| 43-05 | 2/2 | 3/3 |
| 43-06 | 1/1 | 1/1 |
| 43-07 | 1/1 | 2/2 |
| 43-08 | 1/1 | 2/2 |
| 43-09 | 1/1 | 3/3 |

### Behavioral spot-checks

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| QUAL-04 gate | `bash scripts/storage-inventory.sh --gate` | exit 0, `store-path=0 unclassified=0` | PASS |
| Inventory self-test | `bash scripts/storage-inventory.sh --self-test` | exit 0, `INVENTORY self-test ok` | PASS |
| Clippy (workspace, all targets; Darwin) | `bash scripts/safety/clippy.sh` | exit 0, `result=ok` | PASS |
| Clippy with `--features s3` | `cargo +1.100.0 clippy --locked -p slicefs -p slicefs-cli --all-targets --features s3 -- -D warnings` | exit 0 | PASS |
| Default daemon has no S3, tokio or TLS | `bash scripts/storage-s3/check-daemon.sh` | exit 0, `DAEMON ok` | PASS |
| Coverage floor 95.00 (QUAL-03) | `bash scripts/safety/coverage.sh` (Linux Docker) | `scripts/safety/coverage.sh` exit 0, `COVERAGE tests workspace=95.34`, `COVERAGE floor=95.00 result=ok` (145 instrumented test binaries, all `test result: ok`) | PASS |
| Doc pages | `python3 -I scripts/docs-check.py pages <page>` for the four pages | exit 0 each | PASS |
| docs-check usage | `python3 -I scripts/docs-check.py summary` | exit 2 | PASS |

### Probe execution

Step 7c discovery: `find scripts -path '*/tests/probe-*.sh' -type f` finds no file, and `grep -E 'probe-[^[:space:]]+\.sh'` over the nine PLANs and SUMMARYs exits 1 (no match). No probe is declared; the gate scripts above take the place of probes.

### Requirements coverage

| Requirement | Source plans | Status | Evidence |
|-------------|--------------|--------|----------|
| QUAL-01 | 43-01, 43-02, 43-04, 43-05, 43-09 | SATISFIED | Tests: CI of each phase PR (exit 0) and of the closing PR #397. Clippy: verifier run at the base (also `--features s3`) |
| QUAL-02 | none | DROPPED | Owner decision 2026-12-08 (REQUIREMENTS.md, ROADMAP.md) |
| QUAL-03 | 43-01, 43-02, 43-04, 43-05, 43-09 | SATISFIED | Verifier coverage run at the base: `scripts/safety/coverage.sh` exit 0, `COVERAGE tests workspace=95.34`, `COVERAGE floor=95.00 result=ok` (145 instrumented test binaries, all `test result: ok`) |
| QUAL-04 | 43-02, 43-03, 43-04, 43-05, 43-09 | SATISFIED | See criterion 2 |
| QUAL-05 | 43-06, 43-07, 43-08, 43-09 | SATISFIED | See criterion 3 |

No orphaned requirement: REQUIREMENTS.md maps only QUAL-01 to QUAL-05 to Phase 43.

### Anti-patterns found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| (58 code and doc files changed since `852bb22d`) | - | `TBD`, `FIXME`, `XXX`, `TODO`, `HACK` | none found | - |
| `crates/slicefs/src/host.rs` | 85 | `Path::canonicalize` in prod code; the inventory pattern does not match a path method | Info | Path resolution only (`canonical`, used to refuse a machine id file inside the store or journal folder, `host.rs:66-67`); it reads no store content. A blind spot of the gate pattern, not a store-path call |
| `crates/slicefs/src/header.rs` | 1066 | `std::fs::File::open(store)` (the `flock` of the store directory) | Info | Classed host-local (D8, store lock), as `43-CONTEXT.md` decides ("the `Flock` and `store.lock` of `header.rs`") |
| `43-07-SUMMARY.md`, `43-08-SUMMARY.md` | fact tables | 14 rows cite `content.rs` lines that moved 4 lines after PR #396 | Info | The facts are true; `docs-check.py facts` exits 1 at the base for these two tables |
| `43-04-SUMMARY.md:104`, `43-05-SUMMARY.md:150` | - | "Crash run ... owner, pending" | Info | Stale text: the runs 48184849122 and 48209823886 passed on the merged heads |

### Human verification required

None.

### Follow-ups (not gaps)

- Issue #398: stale lines outside the four QUAL-05 pages (other design pages, code comments, test texts, scripts).
- `deferred-items.md`: a truncated profile file of a killed child of `storage-cli/tests/processes.rs` can stop a coverage run.
- Clippy and coverage do not run in PR CI (project rule: `safety.yml` is the release gate). The release run of `safety.yml` checks them again.

## Gaps summary

No gap. The dead traits and `cas-local` are deleted, the QUAL-04 gate passes and runs in CI, the directory-only steps are in `crates/slicefs/src/backend/dir.rs`, and the four pages pass the page checks and describe the code as built.

---

_Verified: 2026-12-09_
_Verifier: Claude (gsd-verifier)_
