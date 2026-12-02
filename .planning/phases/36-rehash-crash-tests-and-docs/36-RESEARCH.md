# Phase 36: Rehash, crash tests and docs - Research

**Researched:** 2026-12-01 (from the code at `c7d231b`, branch `develop`)
**Domain:** offline rehash over commits, scrub over refs, `kill -9` crash rounds with ref commands, design docs
**Confidence:** HIGH for the code facts (each one has a file and a line); MEDIUM for the catch rate of a kill on sight (measured in 36-03)

## Summary

1. Rehash already rewrites the tree and the commit of the head and of every ref target, and remaps the refs and the head (31-09). The only gap of OPS-01 in rehash is the parents: `rewrite_and_switch` copies `c.parents` as they are (`crates/slicefs-cli/src/rehash.rs:296`), and it walks the commits in registry order (`collect_old`, `rehash.rs:215-242`). A parent that is itself a ref target (the tag on the seed commit of `seeded_with_tag`) keeps its old hash after the run and reads as pruned, although its new object exists.
2. Scrub already verifies the objects of every ref (`state.gc_roots_lenient`, `scrub.rs:412`). The root-node check (step 1), the path pass (step 3) and the labels use only the head tree (`roots.push((LIVE, root))`, `scrub.rs:429-431`). A bad chunk that only a tag uses is counted (`a_tag_only_chunk_is_scrubbed`) but gets no path.
3. The crash rounds (`scripts/docker-linux-test/crash.sh`) run a file load on the default branch and kill the daemon. No ref command runs in a round, and the store has one ref (31-REVIEW IN-06). The release binary has no test hook.
4. `docs/design/registry.md` does not exist. `store-format.md` has the header and the root record, but not the commit object, the registry entry, the checkpoint, the `RootUpdate` payload, `roots/` or `ctl/`. `write-log.md` has the record table (format 9) and a crash-test section with results of a format 8 store. `docs/user/limits.md` has the ref limits and the format 8 crash results.

## Rehash today

- Entry: `run_rehash` -> `rehash_report_with` (`rehash.rs:148`). Checks: store lock (`header::lock_offline`), header, no `mount.lock`, empty write log (`state.log.is_empty()`), then `collect_old`.
- `collect_old` (`rehash.rs:215`): reads the head commit, refuses when its tree is not the head root, then reads the commit of each `registry.iter()` entry once (`seen`), in registry order. `Old { roots: RootSet, commits: Vec<(ObjectKey, Commit)> }`; the roots are the distinct trees, head tree first.
- `rewrite_and_switch` (`rehash.rs:253`): `rehash_roots` (engine `crates/metadata/src/rehash/mod.rs`, streams each tree with a cursor and an on-disk old-to-new map in `<store>/rehash-tmp/`), then for each old commit: `if tree != c.tree || key.tag() != target.tag()` write `Commit { tree, parents: c.parents.clone(), time, node, message }` and record `commit_map[key]`. Then `registry.remap_targets`, the head, `cs.sync`, `write_switch_segment`, the header line, the full GC with `registry.gc_roots(Some((&state.commit, &state.root)))`.
- Steps for crash tests: `Step::{Checked, FlagWritten, Rewritten, Synced, Switched, HeaderWritten, GcDone}` with `RehashArgs::stop_after`; test `rehash_tests.rs::crash_after_each_step_then_rerun` (line 733).
- Memory: the commit list is bounded by the registry (hard cap 16,384 refs, `docs/design/limits.md` "Roots and refs"); trees stream. Parent mapping adds one map of at most that size.
- What a live commit is: GC marks the commit object and the tree of each ref and of the head and never reads a parent (`Registry::collect_roots`, `registry.rs:711`; CMT-03; `docs/design/metadata-maps.md` "GC mark": "A commit's parents are never read"). After the full GC of a rehash, a commit that is only a parent is gone. So the live commits are exactly the head commit and the ref targets: the set `collect_old` reads.
- The fix: build `commit_map` in dependency order. For each live commit, its live parents first (an explicit stack over the `Old.commits` keys); the new commit's parents are `p -> commit_map.get(p).unwrap_or(p)`; the write condition adds "or a parent was remapped". A run after a switch sees every key with the target tag, the same trees and parents that are already new, so it reports "no root changed" (the second-run rule holds).
- Tests that assert the old rule and must change: `a_store_with_a_tag_rehashes_every_ref_to_sha256` (`rehash_tests.rs:1035`: "the parents are copied as they are"; lines 1039-1045: "a parent is gone after the GC") and `a_rehash_keeps_the_new_head_commit_and_a_mount_accepts_it` (`rehash_tests.rs:952-953`). In `seeded_with_tag` the tag is on the seed commit and main's commit has the seed commit as parent, so after the fix main's new parent is the tag's new commit and reads; in the second test the parent is not a ref target and stays pruned.
- Texts that say "parents are copied as they are": the module doc of `rehash.rs` (lines 10-12, 285-287), `docs/design/chunk-store.md:229-233` ("Rehash (#62)"). `docs/design/metadata-maps.md` "Rehash" (line 142) does not name parents. `cli.rs:240-243` (help of `Rehash`) does not name parents.
- In-process ref open after a rehash: `slicefs_cli::mount::start(StartArgs { root: Some(<ref>), .. })` and `Started::stop` (used in `mount_roots_tests.rs:515`); `mount::load_store` for the head.

## Scrub today

- `scrub_with` (`scrub.rs:367`): `scan_store`, `gc_roots_lenient` (a missing ref target goes to the verify pass as a bad object; a target that is not a commit is an error line), `roots: Vec<(RootLabel, ObjectKey)>` with `LIVE` only, step 1 `io.get_node(root)` per root, step 2 `scrub_objects` over all GC roots, step 3 `path_pass` per root only when step 2 found damage, step 4 the saturated refcount count of the head tree.
- `RootLabel { root: &'static str, version: Option<u64> }` and `FileUse { root: &'static str, version: Option<u64>, path, xattr, incomplete }` (`scrub.rs:170-235`). The text is `live: <path>`.
- Caps: `BAD_CAP`, `PATH_CAP` (10,000 uses in the whole report), `ERROR_CAP`, `MAX_DEPTH`, `DIR_BATCH`, `NODE_CACHE`. Memory does not grow with the root count (module doc lines 38-48).
- A per-ref root list: `state.registry.iter()` gives `id`, `target`, the name property; the tree of a target is in the `GcRoots` that `gc_roots_lenient` already built (or one `read_commit` per ref; it is one call that `gc_roots_lenient` makes). `Registry::short_prefix_lens` gives the shortest unique prefix of each ID (used by `root list`). Names can repeat (research D16), so the label key is the ID.
- `ScrubReport.roots_verified` counts root nodes read; with per-ref roots it counts each distinct tree.
- Tests: `scrub_report_tests.rs::a_tag_only_chunk_is_scrubbed` (line 285) shows the gap: exit 1 and `bad_objects == 1`, no path assert. `a_pruned_parent_gives_no_scrub_finding` (line 260).
- Docs: `docs/user/scrub.md` lines 10-17 ("Scrub walks the directories of the live root"), the output example, the uses list (`live: <path>`), the JSON table rows `damaged[].files[].root` (`live`) and `version`. The module doc of `scrub.rs` lines 13-35.

## Crash rounds today

- `scripts/docker-linux-test/crash.sh` (592 lines): modes `kill`, `stop-round R`, `stop-final`, `note`, `soak`. `setup` seeds a store (`slicefs seed`), checks format 9, mounts, makes `p0..p<P-1>`, unmounts, writes the empty models. `load_round` plans the round (`crash_load plan`), mounts, starts P `crash_load run` processes. `kill_round` sleeps to the kill time, `kill -9 $MP`, waits for the load processes (exit 3), lazy unmount. `check_round`: counts, `cp -a $W/store $W/crashed`, remount (replay), root listing, `crash_load check` per process, clean unmount, `scrub` (`Status *: clean`), `stats`, offline `gc` on a round that passed. `finish_round` prints the round line and keeps the files of a bad round. The stop mode passes round data in `round.env` (`save_env`, `load_env`).
- `crash-host.sh`: `CODE_PATHS` (the hash of the tested code) lists `crates vendor Cargo.toml Cargo.lock scripts/docker-linux-test/crash.sh scripts/docker-linux-test/crash-host.sh`; a new env knob must go in the `-e` list of `DOPT` (lines 74-79).
- `crates/slicefs-cli/examples/crash_load/` (`main.rs` subcommands `plan`, `init`, `run`, `check`, `manifest`; `journal.rs` records `H`, `S`, `D`, `F`, `E`; a cut last line counts as absent). `[[example]] test = true` in `crates/slicefs-cli/Cargo.toml`, so `cargo test --workspace` runs its unit tests. `coverage.sh` ignores `examples/`, so the actor does not move the coverage floor.
- CI: `.github/workflows/crash.yml` jobs `kill` (timeout 100 min, 50 rounds about 35 min), `stop` (200 min), `soak` (360 min); the build step builds `--example crash_load`.
- `git grep -n 'kill -9\|SIGKILL\|crash' scripts/` also hits `bigwrite.sh` (cleanup only) and `roots-smoke.sh` (the EXIT trap only). There is no `powerloss.sh` in the tree (31-REVIEW IN-06 names one).
- The ctl spool (`crates/slicefs-cli/src/ctl.rs`): `serve_once` renames `<id>.req` to `<id>.running`, runs the handler, writes `<id>.res` and removes `.running` (lines 528-566). So a `.running` file lives exactly while a request runs. A kill of the daemon leaves it; the next mount start removes every file of `ctl/` (35-CONTEXT [Stale files]). `send` (lines 708-760) ends with one of two `Gone` texts: "the mount of {store} ended before it answered request {file}; the request may or may not have run; root list shows the refs now" and "the files of request {file} are gone with no answer: ...". The client polls every 200 ms (`POLL`).
- How long a request runs: a registry change is one record and one sync (ms); `root commit` stores the dirty data of the mount first (longer under load); `pin add <hash>` of a hash that no ref names walks the whole state (7.1 s at 1,000,000 files; `docs/design/limits.md`). The actor uses hashes that a ref names (no `GcRunning` refusal, see below), so the longest request in a round is `root commit` under the file load. The catch rate of a 10 ms poll is not known: 36-03 measures it.
- Refusals the actor must not draw: `pin add <hash>` of a commit that no ref names during a GC (`RefChangeError::GcRunning`, `crates/metadata/src/store.rs:466`); `root delete` of the mounted ref (refused also with `--force`); `root commit` of a tag or pin. `root create` during a GC works (`put_ref_fresh`, 35-06). So the actor draws only commands that the mount accepts, and any `E` other than a `Gone` text is a real fault.
- In-process crash coverage that exists (no product hook needed): `crates/metadata/tests/commit_crash_tests.rs` (`cut_then_crash` over `CommitFault::{AfterApply, AfterCommitObject, BeforeSync, AfterInstall, BeforePreRootSync, BeforeRoot}`), `crates/metadata/tests/segment_registry_tests.rs:231` (`a_crash_window_gives_the_later_checkpoint_and_its_ref_records`), `crates/slicefs-cli/tests/ctl_spool_tests.rs:663` (`registry_changes_under_no_wal_survive_a_crash`), `crates/slicefs-cli/tests/mount_roots_tests.rs:311` (`crash_matrix`), `rehash_tests.rs:733`.

## Docs today

| Doc | Has | Lacks |
|-----|-----|-------|
| `docs/design/registry.md` | (does not exist) | all of it |
| `docs/design/store-format.md` (925 lines) | header grammar, flags (`refs`), node line, store lock, read-only mode, root record, prolly node format | commit object layout (only in the `commit.rs` module doc), registry entry and checkpoint layout, `RootUpdate` payload, `roots/<id>.lock`, `ctl/` |
| `docs/design/write-log.md` (738 lines) | record table of format 9 (`RootUpdate`, `Cut`, `RefPut`, `RefDel`, `Op`), the owner of the log, temp end, replay order, crash tests (format 8 results) | a link to `registry.md`; crash rounds with refs |
| `docs/user/limits.md` (213 lines) | "Mounts and refs" (soft limit 10,000 refs, caps, GC time), crash guarantees, format 8 crash results | crash rounds with refs |
| `docs/design/limits.md` | "Roots and refs" with the measured costs | (checked by 36-05) |

Sources for the docs (each fact to check): `crates/metadata/src/commit.rs` (layout table, `MAX_MESSAGE`, `MAX_COMMIT_BYTES`), `crates/metadata/src/registry.rs` (`RefId::new_v7`, `RefKind`, `RefEntry::encode`/`decode`, `encode_checkpoint`/`decode_checkpoint`, caps, `validate_name`, `resolve`, `parse_ttl`, `gc_roots*`), `crates/metadata/src/segment/mod.rs` (and `segment/switch.rs`) (`RootState`, record types), `crates/metadata/src/store.rs` (`put_ref`, `put_ref_fresh`, `del_ref`, `update_ref`, `RefChangeError`), `crates/slicefs-cli/src/{roots.rs, pins.rs, expiry.rs, ctl.rs, mount_target.rs, rehash.rs, scrub.rs}`, `docs/research/ref-scale.md` (measured numbers).

## Validation Architecture

- Rust: `cargo test -p slicefs-cli --test rehash_tests`, `--test scrub_report_tests`, `cargo test -p slicefs-cli --example crash_load` (actor and oracle unit tests); host runs, no FUSE mount on the host (in-process `mount::start`).
- Docker: `scripts/docker-linux-test/run.sh test` (workspace tests on Linux) for each code plan; `CRASH_ROUNDS=<n> scripts/docker-linux-test/run.sh crash kill` and `... crash stop` for the crash plans (by hand, a small round count; CI runs 50).
- Docs: grep checks for the new headings and for no "-ing" verb forms in new text; a claim list in each SUMMARY.

## Pitfalls

- P1: a rewrite in registry order gives a child the old hash of a parent that is rewritten later. Fix: dependency order.
- P2: a child whose tree and tag are already right is skipped although its parent moved. Fix: the third clause of the condition.
- P3: the path pass of 10,000 refs after damage. Fix: distinct trees only, and stop at the use cap.
- P4: the actor runs an offline command after the daemon died, beside the remount. Fix: it checks the daemon before each command, and the driver stops it (`kill -9` of its process group) before the remount.
- P5: a `D` that is lost. Fix: the actor syncs `D` (the file load does not, because it has `F`).
- P6: ref growth over 50 rounds. Fix: the bound of 16 actor refs.
- P7: a JSON change of `scrub --json`. Fix: additive only.

## Open Questions

- The catch rate of a kill on sight (36-03 measures it; the fallback is in CONTEXT [Kill during a live request]).
