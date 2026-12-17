# Phase 53: Seed CLI: tag only, required name, idempotent - Context

**Gathered:** 2026-12-15
**Status:** Ready for planning

<domain>
## Phase Boundary

`slicefs seed` (and `slicefs import`) become safe to repeat. They always make a tag with a name that the operator gives (`--name` is required). They refuse a path with no store. They never make a branch. A repeat with the same name and the same tree writes nothing into the store, exits 0 and prints the same text. The v2.6.1 transition warnings are removed. Store settings move to `store create` only. All scripts and docs move to the flow `store create` → `seed --name` → `root clone`. Issues #622, #623; requirements CLI-01..04.

</domain>

<decisions>
## Implementation Decisions

### Scope of the break
- `import` gets the same change as `seed`: refuse a path with no store, require `--name`, drop its v2.6.1 transition warnings (shares `prepare_store`). — **Reversibility:** costly — public CLI contract that scripts call.
- `--name` is required on `seed` and `import` (clap enforces it; the error says so). No `--no-name` escape flag and no auto name. — **Reversibility:** one-way — once a flag exists, scripts depend on it.
- Breaking change may ship in a patch release (owner, 2026-12-15: no prod seed scripts yet).
- `seed` never makes a branch. Remove `seed_on_branch` and the effect of the global `--branch` on seed. Docs say "only `root create` and `root clone` make a branch" (`root clone --kind branch` also makes one).

### Repeat semantics and texts (#623 table)
- Exit codes stay 0 (success) and 1 (error). — **Reversibility:** one-way — scripts branch on exit codes.
- Same name, same tree: stdout `ID NAME`; stderr `note: tag N exists with the same tree; nothing was made`; exit 0; nothing written. — **Reversibility:** costly — operators grep this text.
- Same name, other tree: `slicefs seed error: tag N is taken by another tree`; exit 1; detected before any write. — **Reversibility:** one-way — error text and exit code are script contract.
- Other name, same tree: a new tag N; stdout `ID NAME`; stderr `note: the tree is the same as tag OTHER` (one note, the oldest live tag with the same tree, tags only). — **Reversibility:** costly — user-visible text.
- No store at the path: `slicefs seed error: no store at P; run slicefs store create P`; exit 1; nothing created on disk (no directory, no header). — **Reversibility:** one-way — scripts match on it.
- Same texts apply to `import` with `import` in place of `seed`.

### Store settings and flags (owner: "sysadmin, least possible surprise")
- `--hash`, `--chunk-profile`, `--boundary-salt` and the hidden `--format-line` are removed from `seed` and `import`. They live only on `store create`. Release notes say where they went. — **Reversibility:** costly — public flags; scripts that pass them break.
- `seed --help` shows only what changes a seed: `--name`, `--dedup-from`, `--jobs`, `--tar-view`.

### How "nothing written" is reached (CLI-04)
- When tag N exists, a hash-only pre-pass (store hash, chunk profile and salt from the header; no writer, no lease) computes the source tree key. Equal to tag N → exit 0, nothing written. Different → exit 1 before any write (this also stops orphan packs in the "taken" case).
- The test: after run 1 made tag N, run the same command 3 more times. Compare the recursive store file list (relative path + size, plus bytes of `name/`, `lease/`, `gc/`) after each run, and compare stdout and stderr of runs 2 and 3 byte for byte.

### Decided autonomously
- [Repeat] Q: "Mechanism for no writes on repeat" → Selected: "hash-only pre-pass when tag N exists" — internal code path; can be swapped for an implicit dedup base later.
- [Repeat] Q: "What 'store unchanged' means in the test" → Selected: "recursive path+size list plus bytes of name/, lease/, gc/" — test-only.
- [Repeat] Q: "dedup-from line on a repeat with no writer" → Selected: "print no dedup-from line when no writer opens; runs 2 and 3 match each other" — follows from the pre-pass; trivial to change.
- [Migration] Q: "How to migrate 67 script calls, Docker example and release/image.sh" → Selected: "update all in this phase to store create → seed --name → root clone --name <branch>; a small shared shell helper is allowed" — scripts are internal.
- [No store] Q: "What counts as no store" → Selected: "no header object (missing path, empty dir, S3 prefix with no header); foreign files keep today's 'not a store' error; header-only store (fresh store create or crashed seed) is a valid store" — matches existing header detection.

### Claude's Discretion
- Exact internal API shape of the pre-pass and how the library wrappers `run_seed*` (about 141 test calls) take a required name.
- Whether the "operator guide" is `docs/user/README.md` (no file named operator guide exists); update `README.md`, `docs/user/README.md`, `docs/user/install.md`, `docs/user/upgrade.md`, `docs/releases/whats-new.md` and the design docs that show seed.

</decisions>

<code_context>
## Existing Code Insights

### Reusable Assets
- `store create` exists: `crates/slicefs-cli/src/cmd/store.rs:12-24`, `slicefs::store_create`; repeat prints `store exists, same settings: nothing was written`. Tests: `crates/slicefs-cli/tests/store_create_tests.rs`.
- Same-tree helpers: `RefMap::same_tree_root` (`crates/metadata/src/names.rs:1102-1127`), `same_tree_tag` / `taken_tag` (`names.rs:1081`, `1130-1149`); one commit-object read per tag.
- Note text today: `crates/slicefs/src/roots.rs:333-335`. `NameTaken` text: `names.rs:710`.
- `fail(json, cmd, …, 1)` prints `slicefs <cmd> error: {e}` and exits 1: `crates/slicefs-cli/src/cmd/mod.rs:32-41`.
- Test helper `pack_bytes(store)`: `crates/slicefs-cli/tests/seed_existing_tests.rs:366-381`. Binary tests use `Command::new(env!("CARGO_BIN_EXE_slicefs"))`, `tempfile::TempDir`, `common::watchdog`, `common::app` (no assert_cmd).

### Established Patterns
- Clap definition of seed: `crates/slicefs-cli/src/cli.rs:361-422` (`--name: Option<String>` at 403; doc text at 363-364, 395-401 describes the old behaviour). Parser unit tests at `cli.rs:1064-1226` parse seed with no `--name`.
- Handler: `crates/slicefs-cli/src/cmd/offline.rs:20-26` → `seed::run_seed_opts` (`crates/slicefs/src/seed.rs:256-283`): `prepare_store` (297-333, makes a new store via `content::check_write_full` at 321, prints header at 322), transition warnings (271-272), branch at 275 (`seed_new_root` vs `seed_on_branch` 357-381).
- `new_root` (`seed.rs:416-479`) opens a lean writer, lease, renew thread, runs `fill` (535-573) and only then compares trees (438-445). Commit note holds `RefId::new_v7(now)` (424-427), so each run differs. `publish_root` 501-516; `tag_line` 519-524; `--tar-view` special error 459-468.
- Root tree key is deterministic: root mtime from the source dir (549-553); `--jobs` does not change it; depends on hash, profile, salt.
- stderr today: socket skip line (337-343), `dedup-from:` line (484-487), lease renew lines (`lease.rs:39`). No timestamps in the normal path.

### Integration Points
- Transition warnings: `crates/slicefs/src/transition.rs` (module, registered at `crates/slicefs/src/lib.rs:94`); calls at `seed.rs:271-272` and `crates/slicefs/src/import.rs:133-134`; test `crates/slicefs-cli/tests/transition_warning_tests.rs`; filters in `seed_existing_tests.rs:195-207`.
- Library wrappers with no name: `run_seed`, `run_seed_with`, `run_seed_with_salt`, `run_seed_full` (`seed.rs:204-253`), about 141 calls outside seed.rs; 19 test files in `crates/slicefs-cli/tests` call `"seed"` through the binary.
- Tests to update: `seed_existing_tests.rs` (#621 tests 213-361; `:289` asserts empty stderr for other-name-same-tree; `:426-430` asserts data stored again), `seed_snapshot_tests.rs`, `seed_dedup_tests.rs`, `seed_facts_tests.rs`, `seed_parallel_tests.rs`, `store_create_tests.rs:104,113`, `transition_warning_tests.rs`, `cli.rs` unit tests.
- Scripts: 67 `seed` calls under `scripts/` (only 2 use `--name`, `docker-linux-test/tar-view.sh:29-30`), e.g. `release/image.sh:106`, `power-loss/powerloss.sh:25`, `pack-measure/seed-measure.sh:90`, `gc-memory/measure.sh:144`, `docker-linux-test/*.sh` (run, crash:219, two-machine, limits, roots-smoke, raw-names, tag-cache, dedup-probe, panic-replay, pjdfstest, mt-linux, boost, bigwrite, s4-waiting, s6-smallfsync, read-bench, pool-bench, verify-phases), `macos-mount-test/{boost-test,pool-bench,large-copy}.sh`.
- Docs: `README.md:45,111,127-147`; `docs/user/README.md:10,31,59-129` (section "Deprecated forms of seed and import" 118-129; `:85` says a repeat stores data again); `docs/user/install.md:93`; `docs/user/upgrade.md:51-52`; `docs/releases/whats-new.md:10-22`; `docs/user/roots.md`, `refs-overview.md`; `docs/design/{refs,tar-view,chunk-store,store-format(699-701),write-log,storage-many-writers}.md`.
- Homebrew `Formula/slicefs.rb:70-72` only runs `--version`: no impact. `ci.yml` has no direct `slicefs seed` call; `crash.yml` runs `crash.sh` (seed at 219).
- Risk to check: the lean writer's `lease/<id>` marker, `gc/state` and the `local/` journal must not change between runs (the pre-pass avoids opening a writer at all).

</code_context>

<specifics>
## Specific Ideas

Standing owner rules for every agent in this phase:
- No `cargo fmt`; no bare `git stash`; no `pkill -f`, `pgrep -f` or `killall`.
- Linux FUSE tests run only in Docker. FSKit/FUSE-T tests run on the host with fresh mount names and short timeouts.
- Each commit ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Coverage floor is 95.00. Store format 11 is frozen. Tests use virtual time (injected clock or tokio pause), not real sleeps.
- Docs go through af:plain (ASD-STE100) and docs-check.
- Never name the first user of SliceFS or the owner's work-side projects (say "a program that embeds SliceFS"). No license talk, home paths or e-mail addresses in public text.
- Foreground commands stay under 600 s; background waits are bounded.
- Cure causes; do not raise timeouts or add retries.
- Never name a branch `ci/...`. No tags or releases (only release.yml on main with owner OK).

</specifics>

<deferred>
## Deferred Ideas

None — discussion stayed within phase scope

</deferred>
